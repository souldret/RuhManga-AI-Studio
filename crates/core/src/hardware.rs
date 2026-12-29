//! Type-safe host hardware detection, memory inspection, and native dependency probing.
//!
//! All memory sizes are stored internally in bytes (`u64`) and wrapped in `Option`
//! whenever detection is unavailable so unknown values are never conflated with zero.

use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

use crate::error::{CoreError, CoreResult};

const BYTES_PER_MIB: u64 = 1024 * 1024;
const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const EXTERNAL_CMD_TIMEOUT: Duration = Duration::from_secs(3);

/// CPU hardware and ISA extension information.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CpuInformation {
    pub model: Option<String>,
    pub architecture: &'static str,
    pub physical_cores: Option<usize>,
    pub logical_processors: Option<usize>,
    pub avx: Option<bool>,
    pub avx2: Option<bool>,
    pub avx512f: Option<bool>,
}

/// System RAM figures stored in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MemoryInformation {
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
}

/// Information for a single detected GPU device.
///
/// VRAM fields are stored in bytes and remain `None` when not reported.
/// `driver_reported_cuda_version` reflects the maximum CUDA driver API version
/// reported by the display driver (`nvidia-smi`), not the installed CUDA Toolkit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GpuInformation {
    pub index: u32,
    pub vendor: String,
    pub model: String,
    pub vram_total_bytes: Option<u64>,
    pub vram_used_bytes: Option<u64>,
    pub vram_available_bytes: Option<u64>,
    pub driver_version: Option<String>,
    pub driver_reported_cuda_version: Option<String>,
}

/// Outcome of the NVIDIA GPU probe (`nvidia-smi`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GpuProbeStatus {
    Detected { device_count: usize },
    NotAvailable { reason: String },
    Timeout { timeout_ms: u64 },
    Failed { reason: String },
}

/// Presence check for a native dynamic library on the host search paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeLibraryProbe {
    pub library_name: String,
    pub category: String,
    pub found: bool,
    pub resolved_path: Option<PathBuf>,
    pub note: Option<String>,
}

/// Observable CUDA toolchain / driver metadata on the host.
///
/// Presence of a driver or CUDA Toolkit does not imply ONNX Runtime CUDA inference
/// has been verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CudaHostInfo {
    pub driver_reported_cuda_version: Option<String>,
    pub cuda_path_env: Option<PathBuf>,
    pub nvcc_version: Option<String>,
}

/// High-level hardware capabilities summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HardwareCapabilities {
    pub cpu_inference_supported: bool,
    pub avx2_supported: bool,
    pub avx512f_supported: bool,
    pub nvidia_gpu_present: bool,
    pub nvidia_gpu_count: usize,
    pub cuda_hardware_capable: bool,
}

/// Complete host hardware snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SystemInformation {
    pub os_name: String,
    pub os_family: &'static str,
    pub os_version: Option<String>,
    pub architecture: &'static str,
    pub current_dir: Option<PathBuf>,
    pub executable_path: Option<PathBuf>,
    pub cpu: CpuInformation,
    pub memory: MemoryInformation,
    pub gpu_probe: GpuProbeStatus,
    pub gpus: Vec<GpuInformation>,
    pub cuda_host: CudaHostInfo,
    pub capabilities: HardwareCapabilities,
}

/// Granular lifecycle state of an execution provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionProviderState {
    NotCompiled,
    RuntimeUnavailable,
    HardwareUnavailable,
    DependenciesMissing,
    RegistrationFailed,
    Registered,
    InferenceVerified,
    NotVerified,
}

impl fmt::Display for ExecutionProviderState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::NotCompiled => "NOT COMPILED",
            Self::RuntimeUnavailable => "RUNTIME UNAVAILABLE",
            Self::HardwareUnavailable => "HARDWARE UNAVAILABLE",
            Self::DependenciesMissing => "DEPENDENCIES MISSING",
            Self::RegistrationFailed => "REGISTRATION FAILED",
            Self::Registered => "REGISTERED",
            Self::InferenceVerified => "INFERENCE VERIFIED",
            Self::NotVerified => "NOT VERIFIED",
        };
        f.write_str(label)
    }
}

/// Detailed status for a single execution provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExecutionProviderStatus {
    pub name: String,
    pub state: ExecutionProviderState,
    pub detail: String,
}

/// Summary of the most recent actual inference verification run, if performed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InferenceVerificationRecord {
    pub requested_device: String,
    pub effective_provider: Option<String>,
    pub verified: bool,
    pub detail: String,
}

/// Observable ONNX Runtime and provider status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeInformation {
    pub os: &'static str,
    pub architecture: &'static str,
    pub onnxruntime_loaded: bool,
    pub onnxruntime_version: Option<String>,
    pub onnxruntime_build_info: Option<String>,
    pub onnxruntime_library_path: Option<PathBuf>,
    pub cpu_provider: ExecutionProviderStatus,
    pub cuda_provider: ExecutionProviderStatus,
    pub native_libraries: Vec<NativeLibraryProbe>,
    pub last_inference_verification: Option<InferenceVerificationRecord>,
}

/// Formats a byte count in MiB with one decimal place.
#[must_use]
pub fn format_bytes_mib(bytes: u64) -> String {
    let mib = (bytes as f64) / (BYTES_PER_MIB as f64);
    format!("{mib:.1} MiB")
}

/// Formats a byte count in GiB with two decimal places.
#[must_use]
pub fn format_bytes_gib(bytes: u64) -> String {
    let gib = (bytes as f64) / BYTES_PER_GIB;
    format!("{gib:.2} GiB")
}

/// Collects real system hardware information (CPU, RAM, GPU, OS, CUDA host cues).
#[must_use]
pub fn collect_system_information() -> SystemInformation {
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::nothing())
            .with_memory(MemoryRefreshKind::everything()),
    );
    sys.refresh_memory();

    let cpu_model = sys
        .cpus()
        .first()
        .map(|cpu| cpu.brand().trim().to_owned())
        .filter(|brand| !brand.is_empty());

    let physical_cores = System::physical_core_count();
    let logical_processors = std::thread::available_parallelism()
        .ok()
        .map(std::num::NonZeroUsize::get)
        .or_else(|| {
            let count = sys.cpus().len();
            if count > 0 { Some(count) } else { None }
        });

    let (avx, avx2, avx512f) = detect_cpu_simd_features();

    let cpu = CpuInformation {
        model: cpu_model,
        architecture: std::env::consts::ARCH,
        physical_cores,
        logical_processors,
        avx,
        avx2,
        avx512f,
    };

    let total_mem = sys.total_memory();
    let available_mem = sys.available_memory();
    let used_mem = sys.used_memory();
    let memory = MemoryInformation {
        total_bytes: if total_mem > 0 { Some(total_mem) } else { None },
        available_bytes: if total_mem > 0 {
            Some(available_mem)
        } else {
            None
        },
        used_bytes: if total_mem > 0 { Some(used_mem) } else { None },
    };

    let os_name = System::long_os_version()
        .or_else(System::name)
        .unwrap_or_else(|| std::env::consts::OS.to_owned());
    let os_version = System::os_version().or_else(probe_os_version_fallback);

    let driver_cuda_version = probe_nvidia_smi_driver_cuda_version();
    let (gpu_probe, mut gpus) = probe_nvidia_gpus();
    if let Some(ref cuda_ver) = driver_cuda_version {
        for gpu in &mut gpus {
            if gpu.driver_reported_cuda_version.is_none() {
                gpu.driver_reported_cuda_version = Some(cuda_ver.clone());
            }
        }
    }

    let cuda_path_env = std::env::var_os("CUDA_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let nvcc_version = probe_nvcc_version();

    let nvidia_gpu_count = gpus.len();
    let nvidia_gpu_present = nvidia_gpu_count > 0;
    let capabilities = HardwareCapabilities {
        cpu_inference_supported: matches!(std::env::consts::ARCH, "x86_64" | "aarch64"),
        avx2_supported: avx2.unwrap_or(false),
        avx512f_supported: avx512f.unwrap_or(false),
        nvidia_gpu_present,
        nvidia_gpu_count,
        cuda_hardware_capable: nvidia_gpu_present,
    };

    SystemInformation {
        os_name,
        os_family: std::env::consts::FAMILY,
        os_version,
        architecture: std::env::consts::ARCH,
        current_dir: std::env::current_dir().ok(),
        executable_path: std::env::current_exe().ok(),
        cpu,
        memory,
        gpu_probe,
        gpus,
        cuda_host: CudaHostInfo {
            driver_reported_cuda_version: driver_cuda_version,
            cuda_path_env,
            nvcc_version,
        },
        capabilities,
    }
}

/// Probes current process resident memory in bytes using `sysinfo`.
#[must_use]
pub fn current_process_memory_bytes() -> Option<u64> {
    let pid = sysinfo::get_current_pid().ok()?;
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_memory(),
    );
    let bytes = sys.process(pid)?.memory();
    if bytes > 0 { Some(bytes) } else { None }
}

/// Probes host search paths (plus optional extra runtime directories) for key native libraries.
#[must_use]
pub fn probe_native_libraries(extra_dirs: &[PathBuf]) -> Vec<NativeLibraryProbe> {
    let search_dirs = build_library_search_dirs(extra_dirs);

    #[cfg(target_os = "windows")]
    let targets: &[(&str, &str, Option<&str>)] = &[
        (
            "onnxruntime.dll",
            "onnxruntime",
            Some(
                "Core ONNX Runtime dynamic library (note: Windows System32 may contain an older WinML inbox DLL)",
            ),
        ),
        (
            "onnxruntime_providers_cuda.dll",
            "onnxruntime_cuda",
            Some("ONNX Runtime CUDA Execution Provider plugin"),
        ),
        (
            "onnxruntime_providers_shared.dll",
            "onnxruntime_cuda",
            Some("ONNX Runtime shared provider bridge"),
        ),
        ("vcruntime140.dll", "msvc_runtime", None),
        ("vcruntime140_1.dll", "msvc_runtime", None),
        ("msvcp140.dll", "msvc_runtime", None),
        ("nvml.dll", "nvidia_driver", None),
        ("cudart64_13.dll", "cuda_13", None),
        ("cublas64_13.dll", "cuda_13", None),
        ("cublasLt64_13.dll", "cuda_13", None),
        ("cufft64_12.dll", "cuda_13", None),
        ("cudart64_12.dll", "cuda_12", None),
        ("cublas64_12.dll", "cuda_12", None),
        (
            "cudnn64_9.dll",
            "cudnn_9",
            Some("Required by ONNX Runtime CUDA EP (cuDNN 9.x)"),
        ),
    ];

    #[cfg(not(target_os = "windows"))]
    let targets: &[(&str, &str, Option<&str>)] = &[
        ("libonnxruntime.so", "onnxruntime", None),
        ("libonnxruntime_providers_cuda.so", "onnxruntime_cuda", None),
        ("libcudart.so", "cuda", None),
        ("libcudnn.so.9", "cudnn_9", None),
    ];

    targets
        .iter()
        .map(|(name, category, note)| {
            let resolved = find_file_in_dirs(name, &search_dirs);
            NativeLibraryProbe {
                library_name: (*name).to_owned(),
                category: (*category).to_owned(),
                found: resolved.is_some(),
                resolved_path: resolved,
                note: note.map(ToOwned::to_owned),
            }
        })
        .collect()
}

fn build_library_search_dirs(extra_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut dirs = Vec::new();

    let mut push_unique = |path: PathBuf| {
        if path.as_os_str().is_empty() {
            return;
        }
        if seen.insert(path.clone()) {
            dirs.push(path);
        }
    };

    for dir in extra_dirs {
        push_unique(dir.clone());
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        push_unique(parent.to_path_buf());
    }

    if let Some(cuda_path) = std::env::var_os("CUDA_PATH") {
        let cuda_root = PathBuf::from(cuda_path);
        push_unique(cuda_root.join("bin"));
        push_unique(cuda_root.join("bin").join("x64"));
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for entry in std::env::split_paths(&path_var) {
            push_unique(entry);
        }
    }

    dirs
}

fn find_file_in_dirs(filename: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn detect_cpu_simd_features() -> (Option<bool>, Option<bool>, Option<bool>) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        (
            Some(std::arch::is_x86_feature_detected!("avx")),
            Some(std::arch::is_x86_feature_detected!("avx2")),
            Some(std::arch::is_x86_feature_detected!("avx512f")),
        )
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        (None, None, None)
    }
}

/// Output captured from a bounded external command execution.
#[derive(Debug)]
struct BoundedCommandOutput {
    status_code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
}

#[derive(Debug)]
enum BoundedCommandError {
    NotFound,
    Timeout(Duration),
    Io(std::io::Error),
}

fn run_command_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<BoundedCommandOutput, BoundedCommandError> {
    let mut child = crate::process::silent_command(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                BoundedCommandError::NotFound
            } else {
                BoundedCommandError::Io(err)
            }
        })?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(BoundedCommandError::Timeout(timeout));
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(BoundedCommandError::Io(err));
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    Ok(BoundedCommandOutput {
        status_code: exit_status.code(),
        success: exit_status.success(),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
}

fn probe_nvidia_gpus() -> (GpuProbeStatus, Vec<GpuInformation>) {
    let args = [
        "--query-gpu=index,name,driver_version,memory.total,memory.used,memory.free",
        "--format=csv,noheader,nounits",
    ];

    match run_command_with_timeout("nvidia-smi", &args, EXTERNAL_CMD_TIMEOUT) {
        Ok(out) if out.success => match parse_nvidia_smi_gpu_csv(&out.stdout) {
            Ok(gpus) => (
                GpuProbeStatus::Detected {
                    device_count: gpus.len(),
                },
                gpus,
            ),
            Err(err) => (
                GpuProbeStatus::Failed {
                    reason: format!("failed to parse nvidia-smi output: {err}"),
                },
                Vec::new(),
            ),
        },
        Ok(out) => {
            let stderr = out.stderr.trim();
            let reason = if stderr.is_empty() {
                format!("nvidia-smi exited with status {:?}", out.status_code)
            } else {
                format!("nvidia-smi failed ({stderr})")
            };
            (GpuProbeStatus::Failed { reason }, Vec::new())
        }
        Err(BoundedCommandError::NotFound) => (
            GpuProbeStatus::NotAvailable {
                reason: "nvidia-smi executable not found in PATH".to_owned(),
            },
            Vec::new(),
        ),
        Err(BoundedCommandError::Timeout(dur)) => (
            GpuProbeStatus::Timeout {
                timeout_ms: dur.as_millis() as u64,
            },
            Vec::new(),
        ),
        Err(BoundedCommandError::Io(err)) => (
            GpuProbeStatus::Failed {
                reason: format!("failed to launch nvidia-smi: {err}"),
            },
            Vec::new(),
        ),
    }
}

fn probe_nvidia_smi_driver_cuda_version() -> Option<String> {
    let out = run_command_with_timeout("nvidia-smi", &[], EXTERNAL_CMD_TIMEOUT).ok()?;
    if !out.success {
        return None;
    }
    parse_nvidia_smi_header_cuda_version(&out.stdout)
}

fn probe_nvcc_version() -> Option<String> {
    let out = run_command_with_timeout("nvcc", &["--version"], EXTERNAL_CMD_TIMEOUT).ok()?;
    if !out.success {
        return None;
    }
    parse_nvcc_version_output(&out.stdout)
}

fn probe_os_version_fallback() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        let out = run_command_with_timeout("cmd", &["/C", "ver"], EXTERNAL_CMD_TIMEOUT).ok()?;
        if !out.success {
            return None;
        }
        crate::diagnostics::parse_windows_ver_output(&out.stdout)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let out = run_command_with_timeout("uname", &["-sr"], EXTERNAL_CMD_TIMEOUT).ok()?;
        if !out.success {
            return None;
        }
        let text = out.stdout.trim().to_owned();
        if text.is_empty() { None } else { Some(text) }
    }
}

/// Parses CSV rows from:
/// `nvidia-smi --query-gpu=index,name,driver_version,memory.total,memory.used,memory.free --format=csv,noheader,nounits`
///
/// Memory values reported in MiB are converted to bytes using checked multiplication.
/// Unsupported or missing fields (`N/A`, `[N/A]`, `[Not Supported]`, empty) map to `None`.
pub fn parse_nvidia_smi_gpu_csv(raw: &str) -> CoreResult<Vec<GpuInformation>> {
    let mut devices = Vec::new();

    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if cols.len() < 6 {
            return Err(CoreError::environment_probe(
                "nvidia-smi",
                format!(
                    "line {} expected 6 CSV columns, found {}",
                    line_idx + 1,
                    cols.len()
                ),
            ));
        }

        let index = cols[0].parse::<u32>().map_err(|_| {
            CoreError::environment_probe(
                "nvidia-smi",
                format!("line {} has invalid GPU index `{}`", line_idx + 1, cols[0]),
            )
        })?;

        if cols[1].is_empty() {
            return Err(CoreError::environment_probe(
                "nvidia-smi",
                format!("line {} has an empty GPU model name", line_idx + 1),
            ));
        }

        let driver_version = parse_optional_string(cols[2]);
        let vram_total_bytes = parse_optional_mib_to_bytes(cols[3]);
        let vram_used_bytes = parse_optional_mib_to_bytes(cols[4]);
        let vram_available_bytes = parse_optional_mib_to_bytes(cols[5]);

        devices.push(GpuInformation {
            index,
            vendor: "NVIDIA".to_owned(),
            model: cols[1].to_owned(),
            vram_total_bytes,
            vram_used_bytes,
            vram_available_bytes,
            driver_version,
            driver_reported_cuda_version: None,
        });
    }

    if devices.is_empty() {
        return Err(CoreError::environment_probe(
            "nvidia-smi",
            "command returned no GPU records",
        ));
    }

    Ok(devices)
}

/// Extracts `CUDA Version: X.Y` or `CUDA UMD Version: X.Y` from the `nvidia-smi` banner.
#[must_use]
pub fn parse_nvidia_smi_header_cuda_version(raw: &str) -> Option<String> {
    for marker in ["CUDA UMD Version:", "CUDA Version:"] {
        if let Some(pos) = raw.find(marker) {
            let after = raw[pos + marker.len()..].trim_start();
            let token: String = after
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

/// Extracts the release string from `nvcc --version` output.
#[must_use]
pub fn parse_nvcc_version_output(raw: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(pos) = trimmed.find("release ") {
            let after = &trimmed[pos + "release ".len()..];
            let cleaned = after.trim().to_owned();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

fn parse_optional_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if is_unsupported_nvidia_value(trimmed) {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_optional_mib_to_bytes(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if is_unsupported_nvidia_value(trimmed) {
        return None;
    }
    let mib = trimmed.parse::<u64>().ok()?;
    mib.checked_mul(BYTES_PER_MIB)
}

fn is_unsupported_nvidia_value(value: &str) -> bool {
    value.is_empty()
        || value.eq_ignore_ascii_case("N/A")
        || value.eq_ignore_ascii_case("[N/A]")
        || value.eq_ignore_ascii_case("[Not Supported]")
        || value.eq_ignore_ascii_case("Not Supported")
}

/// Checks if a path points to an existing regular file.
#[must_use]
pub fn is_existing_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_gpu_csv_converting_mib_to_bytes() -> CoreResult<()> {
        let sample = "\
0, NVIDIA GeForce RTX 3060, 621.47, 12288, 1557, 10559
1, NVIDIA Quadro P400, 621.47, [Not Supported], [N/A], N/A
";
        let gpus = parse_nvidia_smi_gpu_csv(sample)?;
        assert_eq!(gpus.len(), 2);

        assert_eq!(gpus[0].index, 0);
        assert_eq!(gpus[0].vendor, "NVIDIA");
        assert_eq!(gpus[0].model, "NVIDIA GeForce RTX 3060");
        assert_eq!(gpus[0].driver_version.as_deref(), Some("621.47"));
        assert_eq!(gpus[0].vram_total_bytes, Some(12288 * 1024 * 1024));
        assert_eq!(gpus[0].vram_used_bytes, Some(1557 * 1024 * 1024));
        assert_eq!(gpus[0].vram_available_bytes, Some(10559 * 1024 * 1024));

        // Unknown / unsupported VRAM values must stay None, never 0.
        assert_eq!(gpus[1].index, 1);
        assert_eq!(gpus[1].vram_total_bytes, None);
        assert_eq!(gpus[1].vram_used_bytes, None);
        assert_eq!(gpus[1].vram_available_bytes, None);
        Ok(())
    }

    #[test]
    fn rejects_malformed_gpu_csv_rows() {
        assert!(parse_nvidia_smi_gpu_csv("").is_err());
        assert!(parse_nvidia_smi_gpu_csv("abc, RTX 3060, 621.47, 12288, 100, 12000").is_err());
        assert!(parse_nvidia_smi_gpu_csv("0, , 621.47, 12288, 100, 12000").is_err());
        assert!(parse_nvidia_smi_gpu_csv("0, RTX 3060, 621.47").is_err());
    }

    #[test]
    fn parses_cuda_version_from_both_nvidia_smi_header_formats() {
        let modern = "| NVIDIA-SMI 621.47   KMD Version: 621.47   CUDA UMD Version: 13.5 |";
        assert_eq!(
            parse_nvidia_smi_header_cuda_version(modern).as_deref(),
            Some("13.5")
        );

        let classic = "| NVIDIA-SMI 551.86   Driver Version: 551.86   CUDA Version: 12.4 |";
        assert_eq!(
            parse_nvidia_smi_header_cuda_version(classic).as_deref(),
            Some("12.4")
        );

        assert_eq!(parse_nvidia_smi_header_cuda_version("no cuda banner"), None);
    }

    #[test]
    fn parses_nvcc_version_output() {
        let sample = "Cuda compilation tools, release 13.0, V13.0.88\nBuild cuda_13.0";
        assert_eq!(
            parse_nvcc_version_output(sample).as_deref(),
            Some("13.0, V13.0.88")
        );
    }

    #[test]
    fn formats_byte_units_human_readably() {
        assert_eq!(format_bytes_mib(1024 * 1024 * 12288), "12288.0 MiB");
        assert_eq!(format_bytes_gib(1024 * 1024 * 1024 * 16), "16.00 GiB");
    }
}
