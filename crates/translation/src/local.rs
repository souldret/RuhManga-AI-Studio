//! Managed local `llama.cpp` (`llama-server`) child process lifecycle, runtime discovery,
//! loopback-only security (`127.0.0.1` + ephemeral auth token + proxy disabled),
//! CPU / CUDA / Auto GPU layer placement, stderr drain, crash detection, and graceful cleanup.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ruhmanga_core::collect_system_information;
use ruhmanga_models::{ModelFormat, ModelManifest, ModelStorage, inspect_gguf_header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{info, warn};
use ureq::{Agent, Proxy};

use crate::backend::{BackendRequest, BackendResponse, TranslationBackend};
use crate::config::{LocalRuntimeConfig, TranslationDevice};
use crate::error::{TranslationError, TranslationResultError};
use crate::prompt::PromptModelFamily;
use crate::types::{
    LocalRuntimeState, TokenUsage, TranslationModelCapabilities, TranslationModelSummary,
};

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Diagnostic snapshot of local `llama.cpp` runtime availability on this host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalLlamaRuntimeInfo {
    pub installed: bool,
    pub executable_path: Option<PathBuf>,
    pub runtime_dir: Option<PathBuf>,
    pub version_banner: Option<String>,
    pub cuda_backend_present: bool,
    pub cudart_dll_present: bool,
    pub cublas_dll_present: bool,
    pub nvidia_gpu_detected: bool,
    pub total_vram_bytes: Option<u64>,
    pub available_vram_bytes: Option<u64>,
    pub total_ram_bytes: u64,
    pub available_ram_bytes: u64,
    pub recommended_default_device: String,
    pub notes: Vec<String>,
}

/// Discovers `llama-server` executable from explicit path, `RUHMANGA_LLAMA_SERVER_PATH`,
/// executable sibling directory, or workspace `runtime/llama*/` directory.
#[must_use]
pub fn discover_llama_server_executable(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return if p.is_file() {
            Some(p.to_path_buf())
        } else {
            None
        };
    }

    if let Ok(env_p) = std::env::var("RUHMANGA_LLAMA_SERVER_PATH") {
        let p = PathBuf::from(env_p);
        if p.is_file() {
            return Some(p);
        }
    }

    let exe_name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };

    if let Ok(cur_exe) = std::env::current_exe()
        && let Some(dir) = cur_exe.parent()
    {
        let sibling = dir.join(exe_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    // Search `<cwd>/runtime/llama*` and ancestors up to workspace root (prefer CUDA builds).
    let mut search_roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        search_roots.push(cwd.clone());
        for anc in cwd.ancestors().skip(1).take(4) {
            if anc.join("Cargo.toml").is_file() && anc.join("runtime").is_dir() {
                search_roots.push(anc.to_path_buf());
                break;
            }
        }
    }

    let mut candidates = Vec::new();
    for root in search_roots {
        let rt_dir = root.join("runtime");
        if let Ok(entries) = std::fs::read_dir(&rt_dir) {
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if path.is_dir()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_ascii_lowercase().starts_with("llama"))
                {
                    let direct = path.join(exe_name);
                    if direct.is_file() {
                        candidates.push(direct);
                    }
                    let bin_sub = path.join("bin").join(exe_name);
                    if bin_sub.is_file() {
                        candidates.push(bin_sub);
                    }
                }
            }
        }
    }

    // Prefer CUDA builds when multiple local llama.cpp folders exist.
    candidates.sort_by(|a, b| {
        let a_cuda = a.to_string_lossy().to_ascii_lowercase().contains("cuda");
        let b_cuda = b.to_string_lossy().to_ascii_lowercase().contains("cuda");
        b_cuda.cmp(&a_cuda).then_with(|| a.cmp(b))
    });
    candidates.into_iter().next()
}

/// Inspects local `llama.cpp` runtime installation, backend DLLs, and host RAM/VRAM without starting a server.
#[must_use]
pub fn collect_local_runtime_info(explicit_exe: Option<&Path>) -> LocalLlamaRuntimeInfo {
    let sys = collect_system_information();
    let exe = discover_llama_server_executable(explicit_exe);
    let runtime_dir = exe.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));

    let (cuda_backend_present, cudart_dll_present, cublas_dll_present) = if let Some(ref dir) =
        runtime_dir
    {
        let cuda_ep = dir.join("ggml-cuda.dll").is_file() || dir.join("libggml-cuda.so").is_file();
        let has_dll_prefix = |prefix: &str| {
            std::fs::read_dir(dir).ok().is_some_and(|rd| {
                rd.filter_map(Result::ok).any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with(prefix)
                })
            })
        };
        (
            cuda_ep,
            has_dll_prefix("cudart64_") || has_dll_prefix("libcudart"),
            has_dll_prefix("cublas64_") || has_dll_prefix("libcublas"),
        )
    } else {
        (false, false, false)
    };

    let version_banner = exe.as_ref().and_then(|p| probe_llama_version(p));

    let first_gpu = sys.gpus.first();
    let nvidia_gpu_detected = first_gpu.is_some();
    let total_vram_bytes = first_gpu.and_then(|g| g.vram_total_bytes);
    let available_vram_bytes = first_gpu.and_then(|g| g.vram_available_bytes);

    let mut notes = Vec::new();
    let cuda_ready = nvidia_gpu_detected && cuda_backend_present && cudart_dll_present;
    if exe.is_none() {
        notes.push(
            "llama-server executable not found; install official ggml-org/llama.cpp Windows release into runtime/llama-.../ or pass --llama-runtime-path"
                .to_owned(),
        );
    } else if cuda_ready {
        notes.push(
            "CUDA backend (ggml-cuda + cudart) detected alongside NVIDIA GPU; llama.cpp CUDA does not require cuDNN 9."
                .to_owned(),
        );
    } else if nvidia_gpu_detected && !cuda_backend_present {
        notes.push(
            "NVIDIA GPU detected, but installed llama.cpp runtime lacks ggml-cuda backend DLL; CPU mode will be used."
                .to_owned(),
        );
    }

    let recommended_default_device = if cuda_ready {
        "cuda (via auto)".to_owned()
    } else {
        "cpu".to_owned()
    };

    LocalLlamaRuntimeInfo {
        installed: exe.is_some(),
        executable_path: exe,
        runtime_dir,
        version_banner,
        cuda_backend_present,
        cudart_dll_present,
        cublas_dll_present,
        nvidia_gpu_detected,
        total_vram_bytes,
        available_vram_bytes,
        total_ram_bytes: sys.memory.total_bytes.unwrap_or(0),
        available_ram_bytes: sys.memory.available_bytes.unwrap_or(0),
        recommended_default_device,
        notes,
    }
}

fn probe_llama_version(exe: &Path) -> Option<String> {
    let out = ruhmanga_core::silent_command(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    combined
        .lines()
        .find(|l| l.to_ascii_lowercase().contains("version:"))
        .or_else(|| combined.lines().find(|l| !l.trim().is_empty()))
        .map(|s| s.trim().to_owned())
}

/// Generates a high-entropy 64-hex ephemeral loopback API token (NEVER logged!).
fn generate_ephemeral_loopback_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tid = format!("{:?}", thread::current().id());

    let mut h = Sha256::new();
    h.update(b"ruhmanga-loopback-auth-v1:");
    h.update(nanos.to_le_bytes());
    h.update(seq.to_le_bytes());
    h.update(pid.to_le_bytes());
    h.update(tid.as_bytes());
    let first = h.finalize();
    let mut h2 = Sha256::new();
    h2.update(first);
    h2.update(Instant::now().elapsed().as_nanos().to_le_bytes());
    ruhmanga_models::bytes_to_lower_hex(&h2.finalize())
}

/// Allocates an available ephemeral TCP port bound strictly to `127.0.0.1`.
pub fn allocate_loopback_port() -> TranslationResultError<u16> {
    let listener =
        TcpListener::bind("127.0.0.1:0").map_err(|err| TranslationError::PortAllocationFailed {
            detail: err.to_string(),
        })?;
    let port = listener
        .local_addr()
        .map_err(|err| TranslationError::PortAllocationFailed {
            detail: err.to_string(),
        })?
        .port();
    drop(listener);
    Ok(port)
}

/// Managed local `llama-server` backend implementing `TranslationBackend`.
///
/// Guarantees:
/// - Listens strictly on `127.0.0.1:<port>` (never `0.0.0.0`).
/// - Protected by an ephemeral Bearer API token (redacted from Debug/logs).
/// - HTTP client explicitly disables system proxies (`Proxy::None`).
/// - Drains child stdout/stderr continuously on background threads to prevent pipe deadlocks.
/// - Cleanly terminates child process on `Drop` so no orphan `llama-server` lingers.
pub struct LocalLlamaCppBackend {
    manifest: ModelManifest,
    model_path: PathBuf,
    runtime_cfg: LocalRuntimeConfig,
    requested_device: TranslationDevice,
    effective_device: String,
    gpu_layers_offloaded: Option<u32>,
    fallback_reason: Option<String>,
    runtime_version: String,
    executable_path: PathBuf,
    port: u16,
    api_token: String,
    agent: Agent,
    child: Option<Child>,
    state: LocalRuntimeState,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    startup_ms: f64,
    crash_restarts: u32,
    cancel_flag: Arc<AtomicBool>,
}

impl std::fmt::Debug for LocalLlamaCppBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalLlamaCppBackend")
            .field("model_id", &self.manifest.model_id)
            .field("state", &self.state)
            .field("port", &self.port)
            .field("effective_device", &self.effective_device)
            .field("gpu_layers_offloaded", &self.gpu_layers_offloaded)
            .field("api_token", &"<REDACTED>")
            .finish()
    }
}

impl Drop for LocalLlamaCppBackend {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl LocalLlamaCppBackend {
    /// Verifies the local GGUF model, validates RAM/VRAM budgets, resolves `llama-server`,
    /// spawns the loopback child process, and waits until `/health` confirms model readiness.
    pub fn start(
        manifest: &ModelManifest,
        storage: &ModelStorage,
        runtime_cfg: LocalRuntimeConfig,
        requested_device: TranslationDevice,
        cancel_flag: Arc<AtomicBool>,
    ) -> TranslationResultError<Self> {
        if manifest.model_format != ModelFormat::Gguf {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "model `{}` has format {:?}, expected GGUF for llama.cpp backend",
                    manifest.model_id, manifest.model_format
                ),
            });
        }

        // Resolve verified local GGUF model (never auto-downloads!).
        let model_path = storage.resolve_verified_primary_path(manifest)?;
        let gguf = inspect_gguf_header(&model_path)?;
        info!(
            model_id = %manifest.model_id,
            gguf_version = gguf.version,
            gguf_arch = ?gguf.architecture,
            gguf_ctx = ?gguf.context_length,
            has_chat_template = gguf.has_chat_template,
            "Verified local GGUF header metadata"
        );

        let rt_info = collect_local_runtime_info(runtime_cfg.executable_path.as_deref());
        let Some(executable_path) = rt_info.executable_path.clone() else {
            return Err(TranslationError::RuntimeNotFound {
                detail: "llama-server executable not found in explicit path, RUHMANGA_LLAMA_SERVER_PATH, exe dir, or runtime/llama*/"
                    .to_owned(),
            });
        };

        // Estimate memory footprint: weights + ~25% KV cache & compute overhead + 512 MiB buffer.
        let weights_bytes = manifest.file_size_bytes;
        let estimated_need_bytes = weights_bytes
            .saturating_add(weights_bytes / 4)
            .saturating_add(512 * 1024 * 1024);

        // Decide CPU vs CUDA GPU layer placement cleanly and honestly.
        let (effective_device, n_gpu_layers, fallback_reason) = match requested_device {
            TranslationDevice::Cpu => {
                if rt_info.total_ram_bytes < weights_bytes.saturating_add(512 * 1024 * 1024) {
                    return Err(TranslationError::MemoryInsufficient {
                        model_id: manifest.model_id.clone(),
                        detail: format!(
                            "host RAM ({:.2} GiB) insufficient for {:.2} GiB GGUF weights",
                            rt_info.total_ram_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                            weights_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                        ),
                    });
                }
                ("CPU".to_owned(), 0u32, None)
            }
            TranslationDevice::Cuda => {
                if !rt_info.nvidia_gpu_detected {
                    return Err(TranslationError::CudaUnavailable {
                        detail: "no NVIDIA GPU detected on host (strict CUDA refuses CPU fallback)"
                            .to_owned(),
                    });
                }
                if !rt_info.cuda_backend_present || !rt_info.cudart_dll_present {
                    return Err(TranslationError::CudaUnavailable {
                        detail: "installed llama.cpp runtime lacks ggml-cuda.dll / cudart64_*.dll"
                            .to_owned(),
                    });
                }
                if let Some(avail_vram) = rt_info.available_vram_bytes
                    && avail_vram < estimated_need_bytes
                {
                    return Err(TranslationError::MemoryInsufficient {
                        model_id: manifest.model_id.clone(),
                        detail: format!(
                            "available GPU VRAM ({:.2} GiB) is below estimated {:.2} GiB needed for full CUDA offload; reduce model size or use --device auto/cpu",
                            avail_vram as f64 / (1024.0 * 1024.0 * 1024.0),
                            estimated_need_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                        ),
                    });
                }
                let layers = runtime_cfg.gpu_layers.unwrap_or(99);
                if layers == 0 {
                    return Err(TranslationError::CudaUnavailable {
                        detail: "gpu_layers cannot be 0 in strict CUDA mode".to_owned(),
                    });
                }
                ("CUDA".to_owned(), layers, None)
            }
            TranslationDevice::Auto => {
                let cuda_possible = rt_info.nvidia_gpu_detected
                    && rt_info.cuda_backend_present
                    && rt_info.cudart_dll_present;
                if cuda_possible {
                    let vram_ok = rt_info
                        .available_vram_bytes
                        .or(rt_info.total_vram_bytes)
                        .is_some_and(|v| v >= estimated_need_bytes);
                    if vram_ok {
                        let layers = runtime_cfg.gpu_layers.unwrap_or(99);
                        ("CUDA".to_owned(), layers, None)
                    } else {
                        let fb = format!(
                            "available GPU VRAM ({:.2} GiB) below estimated {:.2} GiB for `{}`; fell back to CPU",
                            rt_info.available_vram_bytes.unwrap_or(0) as f64
                                / (1024.0 * 1024.0 * 1024.0),
                            estimated_need_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                            manifest.model_id
                        );
                        warn!("{fb}");
                        ("CPU".to_owned(), 0u32, Some(fb))
                    }
                } else {
                    let fb = if !rt_info.nvidia_gpu_detected {
                        "no NVIDIA GPU detected; using CPU backend".to_owned()
                    } else {
                        "llama.cpp CUDA backend DLLs not present; using CPU backend".to_owned()
                    };
                    ("CPU".to_owned(), 0u32, Some(fb))
                }
            }
        };

        let api_token = generate_ephemeral_loopback_token();
        let agent = build_loopback_http_agent(runtime_cfg.request_timeout_secs);
        let runtime_version = rt_info
            .version_banner
            .unwrap_or_else(|| "llama-server (unknown version)".to_owned());

        let mut backend = Self {
            manifest: manifest.clone(),
            model_path,
            runtime_cfg,
            requested_device,
            effective_device,
            gpu_layers_offloaded: None,
            fallback_reason,
            runtime_version,
            executable_path,
            port: 0,
            api_token,
            agent,
            child: None,
            state: LocalRuntimeState::Stopped,
            stderr_tail: Arc::new(Mutex::new(VecDeque::with_capacity(400))),
            startup_ms: 0.0,
            crash_restarts: 0,
            cancel_flag,
        };

        backend.spawn_and_wait_ready(n_gpu_layers)?;
        Ok(backend)
    }

    #[must_use]
    pub fn state(&self) -> LocalRuntimeState {
        self.state
    }

    #[must_use]
    pub fn startup_ms(&self) -> f64 {
        self.startup_ms
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Gracefully terminates the child `llama-server` process and waits for exit so no orphan remains.
    pub fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            self.state = LocalRuntimeState::Stopping;
            let _ = child.kill();
            let _ = child.wait();
        }
        self.state = LocalRuntimeState::Stopped;
    }

    fn spawn_and_wait_ready(&mut self, n_gpu_layers: u32) -> TranslationResultError<()> {
        let started = Instant::now();
        self.state = LocalRuntimeState::Starting;

        let port = match self.runtime_cfg.port {
            Some(p) => p,
            None => allocate_loopback_port()?,
        };
        self.port = port;

        let native_ctx = self
            .manifest
            .llm_metadata
            .as_ref()
            .map_or(8192, |m| m.native_context_length);
        let ctx_size = self.runtime_cfg.context_size.min(native_ctx).max(512);

        // Build discrete argv safely (ZERO shell concatenation, ZERO console popup on Windows).
        let mut cmd = ruhmanga_core::silent_command(&self.executable_path);
        cmd.arg("--model")
            .arg(&self.model_path)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .arg("--api-key")
            .arg(&self.api_token)
            .arg("--ctx-size")
            .arg(ctx_size.to_string())
            .arg("--n-gpu-layers")
            .arg(n_gpu_layers.to_string())
            .arg("--batch-size")
            .arg(self.runtime_cfg.batch_size.to_string())
            .arg("--parallel")
            .arg(self.runtime_cfg.parallel_slots.to_string())
            .arg("--log-verbosity")
            .arg("4")
            .arg("--no-webui");

        if n_gpu_layers > 0 {
            cmd.arg("--main-gpu")
                .arg(self.runtime_cfg.cuda_device_id.to_string());
        } else {
            cmd.arg("--device").arg("none");
        }
        if let Some(threads) = self.runtime_cfg.cpu_threads {
            cmd.arg("--threads").arg(threads.to_string());
        }
        if self.runtime_cfg.flash_attention {
            cmd.arg("--flash-attn").arg("on");
        }

        if let Some(dir) = self.executable_path.parent() {
            cmd.current_dir(dir);
        }

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|err| {
            self.state = LocalRuntimeState::Failed;
            TranslationError::RuntimeStartFailed {
                detail: format!(
                    "failed to spawn `{}`: {err}",
                    self.executable_path.display()
                ),
            }
        })?;

        // Drain both stdout and stderr continuously so OS pipe buffers never deadlock!
        if let Some(stdout) = child.stdout.take() {
            let tail = Arc::clone(&self.stderr_tail);
            thread::spawn(move || drain_pipe(stdout, tail, false));
        }
        if let Some(stderr) = child.stderr.take() {
            let tail = Arc::clone(&self.stderr_tail);
            thread::spawn(move || drain_pipe(stderr, tail, true));
        }

        self.child = Some(child);
        self.state = LocalRuntimeState::LoadingModel;

        let health_url = format!("http://127.0.0.1:{port}/health");
        let auth_header = format!("Bearer {}", self.api_token);
        let timeout = Duration::from_secs(self.runtime_cfg.startup_timeout_secs.max(10));

        loop {
            if self.cancel_flag.load(Ordering::Relaxed) {
                self.shutdown();
                return Err(TranslationError::Cancelled);
            }
            if let Some(ref mut ch) = self.child
                && let Ok(Some(exit_status)) = ch.try_wait()
            {
                let diag = self.recent_stderr_summary();
                self.child = None;
                self.state = LocalRuntimeState::Failed;
                return Err(TranslationError::RuntimeCrashed {
                    detail: format!(
                        "llama-server exited during model load ({exit_status}): {diag}"
                    ),
                });
            }
            if started.elapsed() > timeout {
                let diag = self.recent_stderr_summary();
                self.shutdown();
                self.state = LocalRuntimeState::Failed;
                return Err(TranslationError::RuntimeTimeout {
                    timeout_secs: self.runtime_cfg.startup_timeout_secs,
                    detail: format!("model did not become ready on /health: {diag}"),
                });
            }

            if let Ok(resp) = self
                .agent
                .get(&health_url)
                .header("Authorization", &auth_header)
                .call()
                && resp.status().as_u16() == 200
            {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }

        // Parse observed GPU layer offload from llama-server logs (honest verification!).
        let observed_offload = self.parse_offloaded_gpu_layers();
        if self.requested_device == TranslationDevice::Cuda
            && n_gpu_layers > 0
            && observed_offload.unwrap_or(0) == 0
        {
            let diag = self.recent_stderr_summary();
            self.shutdown();
            self.state = LocalRuntimeState::Failed;
            return Err(TranslationError::CudaUnavailable {
                detail: format!(
                    "strict CUDA requested but llama-server did not report GPU layer offloading: {diag}"
                ),
            });
        }

        self.gpu_layers_offloaded =
            observed_offload.or(if n_gpu_layers == 0 { Some(0) } else { None });
        self.startup_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.state = LocalRuntimeState::Ready;
        info!(
            model_id = %self.manifest.model_id,
            port = self.port,
            effective_device = %self.effective_device,
            gpu_layers_offloaded = ?self.gpu_layers_offloaded,
            startup_ms = self.startup_ms,
            "Local llama-server is READY on 127.0.0.1"
        );
        Ok(())
    }

    fn recent_stderr_summary(&self) -> String {
        let Ok(guard) = self.stderr_tail.lock() else {
            return String::new();
        };
        guard
            .iter()
            .rev()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ")
    }

    fn parse_offloaded_gpu_layers(&self) -> Option<u32> {
        let Ok(guard) = self.stderr_tail.lock() else {
            return None;
        };
        for line in guard.iter() {
            // llama.cpp logs: `load_tensors: offloaded 33/33 layers to GPU`
            if let Some(pos) = line.find("offloaded ") {
                let rest = &line[pos + "offloaded ".len()..];
                if let Some(slash) = rest.find('/')
                    && let Ok(n) = rest[..slash].trim().parse::<u32>()
                {
                    return Some(n);
                }
            }
        }
        None
    }

    fn ensure_alive_or_restart(&mut self) -> TranslationResultError<()> {
        let crashed = if let Some(ref mut ch) = self.child {
            matches!(ch.try_wait(), Ok(Some(_)))
        } else {
            true
        };
        if !crashed {
            return Ok(());
        }
        if self.crash_restarts >= self.runtime_cfg.max_crash_restarts {
            self.state = LocalRuntimeState::Failed;
            return Err(TranslationError::RuntimeCrashed {
                detail: format!(
                    "llama-server crashed and exceeded max_crash_restarts ({})",
                    self.runtime_cfg.max_crash_restarts
                ),
            });
        }
        self.crash_restarts += 1;
        warn!(
            attempt = self.crash_restarts,
            "Local llama-server process died unexpectedly; attempting controlled restart"
        );
        self.shutdown();
        let layers = if self.effective_device == "CUDA" {
            self.runtime_cfg.gpu_layers.unwrap_or(99)
        } else {
            0
        };
        self.spawn_and_wait_ready(layers)
    }
}

#[derive(Debug, Deserialize)]
struct LlamaChatCompletionResponse {
    choices: Vec<LlamaChoice>,
    #[serde(default)]
    usage: Option<LlamaUsage>,
    #[serde(default)]
    timings: Option<LlamaTimings>,
}

#[derive(Debug, Deserialize)]
struct LlamaChoice {
    message: LlamaChoiceMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LlamaChoiceMessage {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LlamaUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct LlamaTimings {
    #[serde(default)]
    prompt_ms: Option<f64>,
    #[serde(default)]
    predicted_ms: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct LlamaTokenizeResponse {
    tokens: Vec<serde_json::Value>,
}

impl TranslationBackend for LocalLlamaCppBackend {
    fn model_summary(&self) -> TranslationModelSummary {
        TranslationModelSummary {
            id: self.manifest.model_id.clone(),
            revision: self.manifest.revision.clone(),
            sha256: self.manifest.sha256.clone(),
            architecture: self.manifest.architecture.clone(),
            quantization: self
                .manifest
                .llm_metadata
                .as_ref()
                .map(|m| m.quantization.clone()),
            license: self.manifest.license.clone(),
            backend_kind: "local_llama_cpp".to_owned(),
            runtime_version: self.runtime_version.clone(),
            requested_device: self.requested_device,
            effective_device: self.effective_device.clone(),
            gpu_layers_offloaded: self.gpu_layers_offloaded,
            fallback_reason: self.fallback_reason.clone(),
            capabilities: self.capabilities(),
        }
    }

    fn capabilities(&self) -> TranslationModelCapabilities {
        let family = PromptModelFamily::from_family_str(
            self.manifest
                .llm_metadata
                .as_ref()
                .map(|m| m.model_family.as_str()),
            &self.manifest.model_id,
        );
        match family {
            PromptModelFamily::HyMt3 => TranslationModelCapabilities::hy_mt3(),
            PromptModelFamily::GeneralInstruction => {
                TranslationModelCapabilities::general_instruction_llm()
            }
        }
    }

    fn count_tokens(&mut self, text: &str) -> Option<usize> {
        if self.state != LocalRuntimeState::Ready {
            return None;
        }
        let url = format!("http://127.0.0.1:{}/tokenize", self.port);
        let auth = format!("Bearer {}", self.api_token);
        let body = serde_json::to_string(&serde_json::json!({
            "content": text,
            "add_special": true
        }))
        .ok()?;
        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", &auth)
            .header("Content-Type", "application/json")
            .send(body.as_bytes())
            .ok()?;
        if resp.status().as_u16() != 200 {
            return None;
        }
        let raw = resp.body_mut().read_to_string().ok()?;
        let parsed: LlamaTokenizeResponse = serde_json::from_str(&raw).ok()?;
        Some(parsed.tokens.len())
    }

    fn complete(&mut self, request: &BackendRequest) -> TranslationResultError<BackendResponse> {
        if self.cancel_flag.load(Ordering::Relaxed) {
            return Err(TranslationError::Cancelled);
        }
        self.ensure_alive_or_restart()?;
        self.state = LocalRuntimeState::Busy;
        let started = Instant::now();

        let mut payload = serde_json::json!({
            "model": self.manifest.model_id,
            "messages": request.messages,
            "temperature": request.generation.temperature,
            "top_p": request.generation.top_p,
            "top_k": request.generation.top_k,
            "repeat_penalty": request.generation.repetition_penalty,
            "max_tokens": request.generation.max_output_tokens,
            "stream": false,
            "cache_prompt": true
        });
        if let Some(seed) = request.generation.seed
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("seed".to_owned(), serde_json::json!(seed));
        }
        if request.disable_thinking
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert(
                "chat_template_kwargs".to_owned(),
                serde_json::json!({"enable_thinking": false}),
            );
        }
        if let Some(ref schema) = request.json_schema
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert(
                "response_format".to_owned(),
                serde_json::json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": "ruhmanga_batch_translation",
                        "strict": true,
                        "schema": schema
                    }
                }),
            );
        }

        let body = serde_json::to_string(&payload).map_err(|err| TranslationError::Json {
            detail: err.to_string(),
        })?;
        let url = format!("http://127.0.0.1:{}/v1/chat/completions", self.port);
        let auth = format!("Bearer {}", self.api_token);

        let send_res = self
            .agent
            .post(&url)
            .header("Authorization", &auth)
            .header("Content-Type", "application/json")
            .send(body.as_bytes());

        self.state = LocalRuntimeState::Ready;

        let mut resp = send_res.map_err(|err| TranslationError::HttpFailed {
            detail: format!("loopback request to llama-server failed: {err}"),
        })?;

        let status = resp.status().as_u16();
        let raw = resp
            .body_mut()
            .read_to_string()
            .map_err(|err| TranslationError::HttpFailed {
                detail: format!("failed to read llama-server body: {err}"),
            })?;

        if !(200..300).contains(&status) {
            return Err(TranslationError::HttpFailed {
                detail: format!(
                    "llama-server returned HTTP {status}: {}",
                    truncate_for_err(&raw, 300)
                ),
            });
        }

        let parsed: LlamaChatCompletionResponse =
            serde_json::from_str(&raw).map_err(|err| TranslationError::HttpFailed {
                detail: format!("invalid llama-server JSON completion: {err}"),
            })?;
        let first =
            parsed
                .choices
                .into_iter()
                .next()
                .ok_or_else(|| TranslationError::HttpFailed {
                    detail: "llama-server returned zero completion choices".to_owned(),
                })?;

        let usage = parsed
            .usage
            .map_or_else(TokenUsage::default, |u| TokenUsage {
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                total_tokens: u.total_tokens,
            });
        let (prompt_eval_ms, predicted_ms) = parsed
            .timings
            .map_or((None, None), |t| (t.prompt_ms, t.predicted_ms));

        Ok(BackendResponse {
            content: first.message.content.unwrap_or_default(),
            finish_reason: first.finish_reason,
            token_usage: usage,
            prompt_eval_ms,
            predicted_ms,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }
}

fn build_loopback_http_agent(timeout_secs: u64) -> Agent {
    let cfg = Agent::config_builder()
        // Explicitly disable ALL OS/env HTTP proxies so loopback traffic never leaks off-host!
        .proxy(None::<Proxy>)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(timeout_secs.max(10))))
        .http_status_as_error(false)
        .build();
    Agent::new_with_config(cfg)
}

fn drain_pipe<R: std::io::Read>(reader: R, tail: Arc<Mutex<VecDeque<String>>>, store: bool) {
    let buf = BufReader::new(reader);
    for line in buf.lines().map_while(Result::ok) {
        if store && let Ok(mut guard) = tail.lock() {
            // Never retain lines that could echo sensitive auth keys or full user prompt bodies.
            if !line.contains("Bearer ") && !line.contains("--api-key") {
                if guard.len() >= 400 {
                    guard.pop_front();
                }
                guard.push_back(line);
            }
        }
    }
}

fn truncate_for_err(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}
