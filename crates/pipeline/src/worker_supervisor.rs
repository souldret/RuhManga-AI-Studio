//! Native vision worker process supervisor with Windows Job Objects, bounded IPC framing,
//! watchdog timeouts, crash detection, circuit-breaker restarts, and zero-orphan cleanup.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ruhmanga_resources::{
    JobObjectConfig, ProcessJobObject, ResourceEventKind, ResourceEventQueue, classify_native_error,
};
use ruhmanga_worker_protocol::{
    DEFAULT_MAX_MESSAGE_BYTES, FramingError, PROTOCOL_VERSION, WorkerHandshakeResponse,
    WorkerOperation, WorkerRequestEnvelope, WorkerResponseEnvelope, WorkerResponsePayload,
    read_framed_message, write_framed_message,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::cancellation::CancellationToken;
use crate::error::{ErrorSeverity, PipelineError, PipelineErrorCode, PipelineResultError};

static REQ_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Worker health state machine (Phase O).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerHealthState {
    Stopped,
    Starting,
    Initializing,
    Ready,
    Busy,
    Unresponsive,
    Stopping,
    Crashed,
    Restarting,
    Failed,
}

/// Configuration for supervising `ruhmanga-vision-worker`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerSupervisorConfig {
    pub explicit_worker_executable: Option<PathBuf>,
    pub runtime_library_path: Option<PathBuf>,
    pub models_root: PathBuf,
    pub intra_threads: Option<usize>,
    pub inter_threads: Option<usize>,
    pub cuda_memory_limit_bytes: Option<usize>,
    pub startup_timeout_ms: u64,
    pub ping_timeout_ms: u64,
    pub detect_timeout_ms: u64,
    pub segment_timeout_ms: u64,
    pub ocr_timeout_ms: u64,
    pub inpaint_timeout_ms: u64,
    pub max_restarts: u32,
    pub max_message_bytes: usize,
    pub job_object: JobObjectConfig,
}

impl WorkerSupervisorConfig {
    #[must_use]
    pub fn for_models_root(models_root: PathBuf) -> Self {
        Self {
            explicit_worker_executable: None,
            runtime_library_path: None,
            models_root,
            intra_threads: None,
            inter_threads: Some(1),
            cuda_memory_limit_bytes: None,
            startup_timeout_ms: 15_000,
            ping_timeout_ms: 4_000,
            detect_timeout_ms: 180_000,
            segment_timeout_ms: 180_000,
            ocr_timeout_ms: 240_000,
            inpaint_timeout_ms: 360_000,
            max_restarts: 3,
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
            job_object: JobObjectConfig::default(),
        }
    }
}

/// Diagnostic snapshot of the supervised worker process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerSupervisorSnapshot {
    pub state: WorkerHealthState,
    pub worker_executable: Option<PathBuf>,
    pub active_pid: Option<u32>,
    pub worker_generation: u64,
    pub job_object_active: bool,
    pub restart_count: u32,
    pub crash_count: u32,
    pub timeout_count: u32,
    pub requests_completed: u64,
    pub handshake: Option<WorkerHandshakeResponse>,
    pub recent_stderr: Vec<String>,
}

struct LiveWorker {
    child: Child,
    pid: u32,
    generation: u64,
    stdin: BufWriter<ChildStdin>,
    rx: Receiver<Result<WorkerResponseEnvelope, FramingError>>,
    _reader_thread: JoinHandle<()>,
    _stderr_thread: JoinHandle<()>,
    stderr_ring: Arc<Mutex<VecDeque<String>>>,
    _job_object: Option<ProcessJobObject>,
    job_object_active: bool,
    handshake: WorkerHandshakeResponse,
}

struct SupervisorInner {
    config: WorkerSupervisorConfig,
    state: WorkerHealthState,
    live: Option<LiveWorker>,
    next_generation: u64,
    restart_count: u32,
    crash_count: u32,
    timeout_count: u32,
    requests_completed: u64,
    last_stderr: Vec<String>,
    events: ResourceEventQueue,
}

impl std::fmt::Debug for SupervisorInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupervisorInner")
            .field("state", &self.state)
            .field("pid", &self.live.as_ref().map(|l| l.pid))
            .field("restart_count", &self.restart_count)
            .field("crash_count", &self.crash_count)
            .finish()
    }
}

/// Resolves the `ruhmanga-vision-worker` binary safely relative to the current executable
/// (never searching untrusted `PATH` or arbitrary working directory binaries).
#[must_use]
pub fn resolve_vision_worker_executable(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return if p.is_file() {
            Some(p.to_path_buf())
        } else {
            None
        };
    }

    let bin_name = if cfg!(windows) {
        "ruhmanga-vision-worker.exe"
    } else {
        "ruhmanga-vision-worker"
    };

    if let Ok(cur_exe) = std::env::current_exe()
        && let Some(dir) = cur_exe.parent()
    {
        // Direct sibling (normal CLI / desktop layout).
        let direct = dir.join(bin_name);
        if direct.is_file() {
            return Some(direct);
        }
        // Cargo integration test binaries live in `target/{debug,release}/deps/`.
        if let Some(parent) = dir.parent() {
            let parent_bin = parent.join(bin_name);
            if parent_bin.is_file() {
                return Some(parent_bin);
            }
        }
    }
    None
}

/// Thread-safe supervisor owning the isolated `ruhmanga-vision-worker` child process.
#[derive(Debug, Clone)]
pub struct WorkerSupervisor {
    inner: Arc<Mutex<SupervisorInner>>,
}

impl WorkerSupervisor {
    #[must_use]
    pub fn new(config: WorkerSupervisorConfig, events: ResourceEventQueue) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SupervisorInner {
                config,
                state: WorkerHealthState::Stopped,
                live: None,
                next_generation: 1,
                restart_count: 0,
                crash_count: 0,
                timeout_count: 0,
                requests_completed: 0,
                last_stderr: Vec::new(),
                events,
            })),
        }
    }

    /// Ensures a healthy worker process is running and handshake-verified.
    pub fn ensure_started(&self) -> PipelineResultError<WorkerHandshakeResponse> {
        let mut guard = self.lock_inner()?;
        if let Some(ref mut live) = guard.live {
            if let Ok(None) = live.child.try_wait() {
                return Ok(live.handshake.clone());
            }
            // Worker died while idle -> record crash and tear down before spawning replacement.
            Self::teardown_live_locked(&mut guard, WorkerHealthState::Crashed, false);
            guard.crash_count += 1;
            guard.events.push(
                ResourceEventKind::WorkerCrashed,
                None,
                None,
                "vision worker exited unexpectedly while idle",
            );
        }
        Self::spawn_and_handshake_locked(&mut guard)
    }

    /// Sends a typed operation to the isolated worker with watchdog timeout, cooperative
    /// cancellation, and bounded crash-restart recovery (circuit breaker on repeated crashes).
    pub fn send_request(
        &self,
        job_id: Option<&str>,
        operation: WorkerOperation,
        timeout: Duration,
        cancel: &CancellationToken,
        allow_restart_retry: bool,
    ) -> PipelineResultError<WorkerResponseEnvelope> {
        let mut attempts = 0u32;
        loop {
            if cancel.is_cancel_requested() {
                return Err(PipelineError::cancelled(None));
            }
            let mut guard = self.lock_inner()?;
            if guard.live.is_none() {
                if guard.state == WorkerHealthState::Failed {
                    return Err(PipelineError::new(
                        PipelineErrorCode::InferenceFailed,
                        ErrorSeverity::Fatal,
                        false,
                        format!(
                            "vision worker circuit breaker open after {} crash(es)/restart(s)",
                            guard.restart_count
                        ),
                        "Inspect worker stderr diagnostics and verify model/runtime integrity.",
                    ));
                }
                Self::spawn_and_handshake_locked(&mut guard)?;
            }

            let req_id = format!("wreq-{:06}", REQ_COUNTER.fetch_add(1, Ordering::Relaxed));
            let worker_gen = guard.live.as_ref().map(|l| l.generation).unwrap_or(1);
            let max_bytes = guard.config.max_message_bytes;
            let env = WorkerRequestEnvelope {
                protocol_version: PROTOCOL_VERSION,
                request_id: req_id.clone(),
                worker_generation: worker_gen,
                job_id: job_id.map(ToOwned::to_owned),
                operation: operation.clone(),
            };

            guard.state = WorkerHealthState::Busy;
            let write_res = if let Some(ref mut live) = guard.live {
                write_framed_message(&mut live.stdin, &env, max_bytes)
            } else {
                Err(FramingError::CleanEof)
            };

            if let Err(err) = write_res {
                let tail = Self::capture_stderr(&guard);
                Self::teardown_live_locked(&mut guard, WorkerHealthState::Crashed, true);
                guard.crash_count += 1;
                guard.events.push(
                    ResourceEventKind::WorkerCrashed,
                    job_id.map(ToOwned::to_owned),
                    None,
                    format!("worker IPC write failed ({err}); worker crashed"),
                );
                if allow_restart_retry && Self::try_schedule_restart_locked(&mut guard) {
                    attempts += 1;
                    drop(guard);
                    continue;
                }
                return Err(PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Recoverable,
                    true,
                    format!("vision worker crashed during request dispatch: {err}"),
                    "Resume job from last valid checkpoint.",
                )
                .with_root_cause(tail));
            }

            // Wait for correlated response in bounded slices so cancellation & watchdog fire promptly.
            let deadline = Instant::now() + timeout;
            let recv_outcome = loop {
                if cancel.is_cancel_requested() {
                    break Err(WaitAbort::Cancelled);
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break Err(WaitAbort::TimedOut);
                }
                let slice = remaining.min(Duration::from_millis(100));
                let recv_res = if let Some(ref live) = guard.live {
                    live.rx.recv_timeout(slice)
                } else {
                    Err(RecvTimeoutError::Disconnected)
                };
                match recv_res {
                    Ok(Ok(resp)) => break Ok(resp),
                    Ok(Err(frame_err)) => break Err(WaitAbort::Framing(frame_err)),
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        break Err(WaitAbort::Framing(FramingError::CleanEof));
                    }
                }
            };

            match recv_outcome {
                Ok(resp) => {
                    guard.state = WorkerHealthState::Ready;
                    // Strict correlation validation: version, request_id, generation!
                    if resp.protocol_version != PROTOCOL_VERSION {
                        Self::teardown_live_locked(&mut guard, WorkerHealthState::Failed, true);
                        return Err(PipelineError::new(
                            PipelineErrorCode::InferenceFailed,
                            ErrorSeverity::Fatal,
                            false,
                            format!(
                                "worker protocol version mismatch: expected v{PROTOCOL_VERSION}, got v{}",
                                resp.protocol_version
                            ),
                            "Rebuild matching ruhmanga and ruhmanga-vision-worker binaries.",
                        ));
                    }
                    if resp.request_id != req_id || resp.worker_generation != worker_gen {
                        Self::teardown_live_locked(&mut guard, WorkerHealthState::Crashed, true);
                        return Err(PipelineError::new(
                            PipelineErrorCode::InferenceFailed,
                            ErrorSeverity::Recoverable,
                            true,
                            format!(
                                "worker response correlation mismatch (expected req={req_id}/gen={worker_gen}, got req={}/gen={})",
                                resp.request_id, resp.worker_generation
                            ),
                            "Worker was reset cleanly; retry the stage.",
                        ));
                    }
                    guard.requests_completed += 1;
                    return Ok(resp);
                }
                Err(WaitAbort::Cancelled) => {
                    Self::teardown_live_locked(&mut guard, WorkerHealthState::Stopping, true);
                    guard.state = WorkerHealthState::Stopped;
                    guard.events.push(
                        ResourceEventKind::WorkerStopped,
                        job_id.map(ToOwned::to_owned),
                        None,
                        "worker forcefully terminated due to cancellation",
                    );
                    return Err(PipelineError::cancelled(None));
                }
                Err(WaitAbort::TimedOut) => {
                    let tail = Self::capture_stderr(&guard);
                    Self::teardown_live_locked(&mut guard, WorkerHealthState::Unresponsive, true);
                    guard.timeout_count += 1;
                    guard.events.push(
                        ResourceEventKind::WorkerCrashed,
                        job_id.map(ToOwned::to_owned),
                        None,
                        format!(
                            "worker watchdog timeout after {} ms; terminated unresponsive worker",
                            timeout.as_millis()
                        ),
                    );
                    if allow_restart_retry
                        && attempts == 0
                        && Self::try_schedule_restart_locked(&mut guard)
                    {
                        attempts += 1;
                        drop(guard);
                        continue;
                    }
                    return Err(PipelineError::new(
                        PipelineErrorCode::InferenceFailed,
                        ErrorSeverity::Recoverable,
                        true,
                        format!(
                            "vision worker timed out after {} ms and was terminated safely",
                            timeout.as_millis()
                        ),
                        "Retry stage or increase stage timeout budget.",
                    )
                    .with_root_cause(tail));
                }
                Err(WaitAbort::Framing(frame_err)) => {
                    let tail = Self::capture_stderr(&guard);
                    let is_oversized = matches!(frame_err, FramingError::MessageTooLarge { .. });
                    Self::teardown_live_locked(&mut guard, WorkerHealthState::Crashed, true);
                    guard.crash_count += 1;
                    guard.events.push(
                        ResourceEventKind::WorkerCrashed,
                        job_id.map(ToOwned::to_owned),
                        None,
                        format!("vision worker crashed or returned invalid frame: {frame_err}"),
                    );
                    if !is_oversized
                        && allow_restart_retry
                        && Self::try_schedule_restart_locked(&mut guard)
                    {
                        attempts += 1;
                        drop(guard);
                        continue;
                    }
                    return Err(PipelineError::new(
                        PipelineErrorCode::InferenceFailed,
                        ErrorSeverity::Recoverable,
                        !is_oversized,
                        format!("vision worker exited or framing failed: {frame_err}"),
                        "Parent application survived cleanly; resume from last valid checkpoint.",
                    )
                    .with_root_cause(tail));
                }
            }
        }
    }

    /// Requests idle model eviction inside the live worker (`model_id = "*"` evicts all).
    pub fn unload_model(&self, model_id: &str) -> PipelineResultError<bool> {
        let timeout = Duration::from_millis(
            self.lock_inner()
                .map(|g| g.config.ping_timeout_ms)
                .unwrap_or(4_000),
        );
        let has_live = self.lock_inner()?.live.is_some();
        if !has_live {
            return Ok(false);
        }
        let resp = self.send_request(
            None,
            WorkerOperation::UnloadModel {
                model_id: model_id.to_owned(),
            },
            timeout,
            &CancellationToken::new(),
            false,
        )?;
        Ok(matches!(
            resp.payload,
            Some(WorkerResponsePayload::ModelUnloaded {
                was_loaded: true,
                ..
            })
        ))
    }

    /// Sends a lightweight health Ping to the active worker.
    pub fn ping(&self) -> PipelineResultError<(u64, usize)> {
        let timeout = Duration::from_millis(self.lock_inner()?.config.ping_timeout_ms);
        let resp = self.send_request(
            None,
            WorkerOperation::Ping,
            timeout,
            &CancellationToken::new(),
            false,
        )?;
        match resp.payload {
            Some(WorkerResponsePayload::Pong {
                uptime_ms,
                loaded_model_count,
            }) => Ok((uptime_ms, loaded_model_count)),
            _ => Err(PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Recoverable,
                true,
                "unexpected response payload to worker Ping",
                "Restart worker.",
            )),
        }
    }

    /// Recycles the worker cleanly (graceful shutdown + fresh spawn on next use) to release
    /// native ONNX/CUDA allocator arenas.
    pub fn recycle(&self) -> PipelineResultError<()> {
        self.shutdown()?;
        let mut guard = self.lock_inner()?;
        guard.restart_count = guard.restart_count.saturating_add(1);
        guard.events.push(
            ResourceEventKind::WorkerRestarted,
            None,
            None,
            "vision worker recycled cleanly to reclaim native allocator memory",
        );
        Ok(())
    }

    /// Gracefully shuts down the owned vision worker (falling back to forced kill + wait)
    /// ensuring ZERO orphan child processes remain.
    pub fn shutdown(&self) -> PipelineResultError<()> {
        let mut guard = self.lock_inner()?;
        if guard.live.is_none() {
            guard.state = WorkerHealthState::Stopped;
            return Ok(());
        }
        guard.state = WorkerHealthState::Stopping;
        let max_bytes = guard.config.max_message_bytes;
        if let Some(ref mut live) = guard.live {
            let env = WorkerRequestEnvelope {
                protocol_version: PROTOCOL_VERSION,
                request_id: format!("wreq-shutdown-{}", live.generation),
                worker_generation: live.generation,
                job_id: None,
                operation: WorkerOperation::Shutdown,
            };
            let _ = write_framed_message(&mut live.stdin, &env, max_bytes);
            let _ = live.rx.recv_timeout(Duration::from_millis(1_500));
        }
        Self::teardown_live_locked(&mut guard, WorkerHealthState::Stopped, true);
        guard.events.push(
            ResourceEventKind::WorkerStopped,
            None,
            None,
            "vision worker shut down cleanly",
        );
        Ok(())
    }

    /// Returns a snapshot of current worker health, PID, generation, and stderr tail.
    #[must_use]
    pub fn snapshot(&self) -> WorkerSupervisorSnapshot {
        match self.inner.lock() {
            Ok(guard) => WorkerSupervisorSnapshot {
                state: guard.state,
                worker_executable: resolve_vision_worker_executable(
                    guard.config.explicit_worker_executable.as_deref(),
                ),
                active_pid: guard.live.as_ref().map(|l| l.pid),
                worker_generation: guard
                    .live
                    .as_ref()
                    .map(|l| l.generation)
                    .unwrap_or(guard.next_generation.saturating_sub(1)),
                job_object_active: guard.live.as_ref().is_some_and(|l| l.job_object_active),
                restart_count: guard.restart_count,
                crash_count: guard.crash_count,
                timeout_count: guard.timeout_count,
                requests_completed: guard.requests_completed,
                handshake: guard.live.as_ref().map(|l| l.handshake.clone()),
                recent_stderr: Self::stderr_lines(&guard),
            },
            Err(_) => WorkerSupervisorSnapshot {
                state: WorkerHealthState::Failed,
                worker_executable: None,
                active_pid: None,
                worker_generation: 0,
                job_object_active: false,
                restart_count: 0,
                crash_count: 0,
                timeout_count: 0,
                requests_completed: 0,
                handshake: None,
                recent_stderr: Vec::new(),
            },
        }
    }

    /// Returns stage-specific configured timeout.
    #[must_use]
    pub fn stage_timeout(&self, stage: &str) -> Duration {
        let ms = self
            .inner
            .lock()
            .map(|g| match stage {
                "detect" => g.config.detect_timeout_ms,
                "segment" => g.config.segment_timeout_ms,
                "recognize" => g.config.ocr_timeout_ms,
                "clean" | "inpaint" => g.config.inpaint_timeout_ms,
                _ => g.config.ping_timeout_ms,
            })
            .unwrap_or(180_000);
        Duration::from_millis(ms)
    }

    fn lock_inner(&self) -> PipelineResultError<std::sync::MutexGuard<'_, SupervisorInner>> {
        self.inner.lock().map_err(|_| {
            PipelineError::new(
                PipelineErrorCode::InternalError,
                ErrorSeverity::Fatal,
                false,
                "worker supervisor mutex poisoned",
                "Restart application.",
            )
        })
    }

    fn try_schedule_restart_locked(guard: &mut SupervisorInner) -> bool {
        if guard.restart_count >= guard.config.max_restarts {
            guard.state = WorkerHealthState::Failed;
            return false;
        }
        guard.restart_count += 1;
        guard.state = WorkerHealthState::Restarting;
        guard.events.push(
            ResourceEventKind::WorkerRestarted,
            None,
            None,
            format!(
                "restarting vision worker (attempt {}/{})",
                guard.restart_count, guard.config.max_restarts
            ),
        );
        true
    }

    fn spawn_and_handshake_locked(
        guard: &mut SupervisorInner,
    ) -> PipelineResultError<WorkerHandshakeResponse> {
        let exe = resolve_vision_worker_executable(
            guard.config.explicit_worker_executable.as_deref(),
        )
        .ok_or_else(|| {
            guard.state = WorkerHealthState::Failed;
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                "could not locate `ruhmanga-vision-worker` executable next to `ruhmanga` binary",
                "Build workspace with `cargo build --workspace` so both `ruhmanga` and `ruhmanga-vision-worker` exist in the same target directory.",
            )
        })?;

        guard.state = WorkerHealthState::Starting;
        let gen_num = guard.next_generation;
        guard.next_generation += 1;

        let mut cmd = ruhmanga_core::silent_command(&exe);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|err| {
            guard.state = WorkerHealthState::Failed;
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("failed to spawn vision worker `{}`: {err}", exe.display()),
                "Verify executable permissions and antivirus exclusions.",
            )
        })?;
        let pid = child.id();

        // Attach immediately to Windows Job Object (KILL_ON_JOB_CLOSE + optional commit cap).
        let (job_object, job_object_active) = match ProcessJobObject::create(
            guard.config.job_object,
        ) {
            Ok(job) => match job.assign_child(&child) {
                Ok(()) => (Some(job), true),
                Err(err) => {
                    warn!(error = %err, pid, "failed to assign vision worker to Windows Job Object; falling back to explicit child cleanup");
                    (None, false)
                }
            },
            Err(err) => {
                warn!(error = %err, "Windows Job Object creation unavailable; falling back to explicit child cleanup");
                (None, false)
            }
        };

        guard.events.push(
            ResourceEventKind::WorkerStarted,
            None,
            None,
            format!("spawned ruhmanga-vision-worker pid={pid} gen={gen_num} job_object={job_object_active}"),
        );

        let child_stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            PipelineError::new(
                PipelineErrorCode::InternalError,
                ErrorSeverity::Fatal,
                false,
                "worker stdin pipe missing",
                "Retry spawn.",
            )
        })?;
        let child_stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            PipelineError::new(
                PipelineErrorCode::InternalError,
                ErrorSeverity::Fatal,
                false,
                "worker stdout pipe missing",
                "Retry spawn.",
            )
        })?;
        let child_stderr = child.stderr.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            PipelineError::new(
                PipelineErrorCode::InternalError,
                ErrorSeverity::Fatal,
                false,
                "worker stderr pipe missing",
                "Retry spawn.",
            )
        })?;

        let max_bytes = guard.config.max_message_bytes;
        let (tx, rx) = mpsc::sync_channel::<Result<WorkerResponseEnvelope, FramingError>>(8);
        let reader_thread = thread::spawn(move || {
            let mut reader = BufReader::new(child_stdout);
            loop {
                let res = read_framed_message::<_, WorkerResponseEnvelope>(&mut reader, max_bytes);
                let stop = res.is_err();
                if tx.send(res).is_err() || stop {
                    break;
                }
            }
        });

        let stderr_ring = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(64)));
        let stderr_ring_bg = Arc::clone(&stderr_ring);
        let stderr_thread = thread::spawn(move || {
            let reader = BufReader::new(child_stderr);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(mut q) = stderr_ring_bg.lock() {
                    if q.len() >= 64 {
                        q.pop_front();
                    }
                    q.push_back(line);
                }
            }
        });

        guard.state = WorkerHealthState::Initializing;
        let mut stdin = BufWriter::new(child_stdin);
        let hs_req = WorkerRequestEnvelope {
            protocol_version: PROTOCOL_VERSION,
            request_id: format!("wreq-hs-{gen_num}"),
            worker_generation: gen_num,
            job_id: None,
            operation: WorkerOperation::Handshake {
                parent_pid: std::process::id(),
                runtime_library_path: guard
                    .config
                    .runtime_library_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
                models_root: guard.config.models_root.to_string_lossy().into_owned(),
                intra_threads: guard.config.intra_threads,
                inter_threads: guard.config.inter_threads,
                cuda_memory_limit_bytes: guard.config.cuda_memory_limit_bytes,
            },
        };

        if let Err(err) = write_framed_message(&mut stdin, &hs_req, max_bytes) {
            let _ = child.kill();
            let _ = child.wait();
            guard.state = WorkerHealthState::Failed;
            return Err(PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                true,
                format!("failed to send worker handshake: {err}"),
                "Verify vision worker binary.",
            ));
        }

        let hs_timeout = Duration::from_millis(guard.config.startup_timeout_ms);
        let hs_resp = match rx.recv_timeout(hs_timeout) {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                let _ = child.kill();
                let _ = child.wait();
                guard.state = WorkerHealthState::Failed;
                return Err(PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Fatal,
                    true,
                    format!("worker handshake framing/protocol failed: {e}"),
                    "Verify matching worker protocol version.",
                ));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                guard.state = WorkerHealthState::Unresponsive;
                return Err(PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Recoverable,
                    true,
                    format!(
                        "vision worker handshake timed out after {} ms",
                        guard.config.startup_timeout_ms
                    ),
                    "Retry worker startup.",
                ));
            }
        };

        if !hs_resp.ok || hs_resp.protocol_version != PROTOCOL_VERSION {
            let _ = child.kill();
            let _ = child.wait();
            guard.state = WorkerHealthState::Failed;
            let detail = hs_resp
                .error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(|| "handshake rejected".to_owned());
            return Err(PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("vision worker handshake rejected: {detail}"),
                "Verify protocol version and ONNX Runtime installation.",
            ));
        }

        let handshake = match hs_resp.payload {
            Some(WorkerResponsePayload::Handshake(h)) => h,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                guard.state = WorkerHealthState::Failed;
                return Err(PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Fatal,
                    false,
                    "vision worker returned non-Handshake payload to Handshake",
                    "Verify matching worker binary.",
                ));
            }
        };

        info!(
            pid,
            generation = gen_num,
            ort_version = handshake.onnxruntime_version.as_deref().unwrap_or("none"),
            cudnn9 = handshake.cudnn9_detected,
            job_object_active,
            "isolated vision worker ready"
        );
        guard.events.push(
            ResourceEventKind::WorkerReady,
            None,
            None,
            format!(
                "vision worker ready (pid={pid}, ort={}, cudnn9={})",
                handshake
                    .onnxruntime_version
                    .as_deref()
                    .unwrap_or("unavailable"),
                handshake.cudnn9_detected
            ),
        );

        guard.state = WorkerHealthState::Ready;
        guard.live = Some(LiveWorker {
            child,
            pid,
            generation: gen_num,
            stdin,
            rx,
            _reader_thread: reader_thread,
            _stderr_thread: stderr_thread,
            stderr_ring,
            _job_object: job_object,
            job_object_active,
            handshake: handshake.clone(),
        });
        Ok(handshake)
    }

    fn teardown_live_locked(
        guard: &mut SupervisorInner,
        new_state: WorkerHealthState,
        force_kill: bool,
    ) {
        if let Some(mut live) = guard.live.take() {
            guard.last_stderr = live
                .stderr_ring
                .lock()
                .map(|q| q.iter().cloned().collect())
                .unwrap_or_default();
            if force_kill {
                let _ = live.child.kill();
            }
            let _ = live.child.wait();
            // `_job_object` drops here too, guaranteeing no sub-children survive.
            drop(live);
        }
        guard.state = new_state;
    }

    fn stderr_lines(guard: &SupervisorInner) -> Vec<String> {
        if let Some(ref live) = guard.live
            && let Ok(q) = live.stderr_ring.lock()
        {
            return q.iter().cloned().collect();
        }
        guard.last_stderr.clone()
    }

    fn capture_stderr(guard: &SupervisorInner) -> String {
        let lines = Self::stderr_lines(guard);
        if lines.is_empty() {
            "no worker stderr output captured".to_owned()
        } else {
            let start = lines.len().saturating_sub(10);
            lines[start..].join(" | ")
        }
    }
}

impl Drop for WorkerSupervisor {
    fn drop(&mut self) {
        // Only terminate the child when the last Arc reference to SupervisorInner is dropping.
        if Arc::strong_count(&self.inner) == 1 {
            let _ = self.shutdown();
        }
    }
}

enum WaitAbort {
    Cancelled,
    TimedOut,
    Framing(FramingError),
}

/// Helper mapping worker error payloads to classified `PipelineError` preserving OOM flags.
pub(crate) fn map_worker_error(
    stage: crate::stage::PipelineStage,
    err: Option<ruhmanga_worker_protocol::WorkerErrorPayload>,
) -> PipelineError {
    let e = err.unwrap_or(ruhmanga_worker_protocol::WorkerErrorPayload {
        code: "worker_error".to_owned(),
        message: "vision worker returned error without details".to_owned(),
        retryable: true,
        is_oom: false,
        detail: None,
    });
    let class = classify_native_error(&e.message);
    PipelineError::new(
        if e.is_oom {
            PipelineErrorCode::OutOfMemory
        } else {
            PipelineErrorCode::InferenceFailed
        },
        if e.retryable {
            ErrorSeverity::Recoverable
        } else {
            ErrorSeverity::Fatal
        },
        e.retryable,
        format!(
            "isolated vision worker `{}` error (class={class:?}, oom={}): {}",
            e.code, e.is_oom, e.message
        ),
        if e.is_oom {
            "Retry with lower memory profile, smaller tile/batch, or CPU fallback."
        } else {
            "Inspect worker diagnostics or resume job from last valid checkpoint."
        },
    )
    .with_stage(stage)
}
