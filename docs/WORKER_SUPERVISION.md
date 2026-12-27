# Worker Supervision & Windows Job Objects — RuhManga AI Studio

`WorkerSupervisor` (`crates/pipeline/src/worker_supervisor.rs`) and `ProcessJobObject` (`crates/resources/src/win32_job.rs`) manage the entire OS process lifecycle of `ruhmanga-vision-worker`.

## 1. Safe Executable Resolution & Process Ownership

- `resolve_vision_worker_executable` resolves `ruhmanga-vision-worker.exe` strictly relative to `std::env::current_exe()` (never searching untrusted `PATH` or arbitrary working directories).
- Only child handles directly spawned and owned by `WorkerSupervisor` are assigned to the Job Object or terminated — RuhManga never kills unrelated user processes or external `llama-server`/Python processes.

## 2. Audited Windows Job Objects (`crates/resources/src/win32_job.rs`)

Using `windows-sys 0.61.2` (`Win32_System_JobObjects`) under localized audited `#[allow(unsafe_code)]`:
- `CreateJobObjectW` creates an anonymous private Job Object owned exclusively by the parent process.
- `SetInformationJobObject` configures `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (and optional `JOB_OBJECT_LIMIT_PROCESS_MEMORY` / `JOB_OBJECT_LIMIT_JOB_MEMORY` committed memory limits).
- `AssignProcessToJobObject` binds the spawned child's owned OS handle (`child.as_raw_handle()`, eliminating PID-reuse races!) immediately after spawn.
- Verified on Windows 11 via `windows_job_object_kills_owned_child_on_drop` and `ruhmanga workers self-test`: dropping the Job Object or exiting the parent automatically terminates owned child workers with `0` orphan processes.
- If a host restricts nested Job Object creation, `WorkerSupervisor` logs a warning, sets `job_object_active = false` honestly, and falls back to explicit `Shutdown` + `child.kill()` + `child.wait()` cleanup.

## 3. Health State Machine, Watchdog & Circuit Breaker

- **10 States (`WorkerHealthState`)**: `Stopped`, `Starting`, `Initializing`, `Ready`, `Busy`, `Unresponsive`, `Stopping`, `Crashed`, `Restarting`, `Failed`.
- **Stage-Specific Timeouts**: `startup = 15s`, `ping = 4s`, `detect = 180s`, `segment = 180s`, `ocr = 240s`, `inpaint = 360s`.
- **Responsive Watchdog & Cancellation**: A dedicated pipe reader thread feeds responses into a bounded `sync_channel`; the supervisor polls in `100 ms` slices so cooperative `CancellationToken` aborts and watchdog timeouts fire promptly without blocking forever.
- **Bounded Restart Circuit Breaker (`max_restarts = 3`)**: Repeated crashes stop cleanly at `WorkerHealthState::Failed` rather than entering an infinite restart loop.
- **Verified Recovery Scenarios** (`crates/pipeline/tests/worker_supervision_tests.rs`):
  - Missing worker executable -> clean error, parent survives.
  - Real `taskkill /F` on live `ruhmanga-vision-worker.exe` PID -> parent survives, increments `crash_count`, spawns fresh `gen-2` PID, succeeds!
  - Protocol mismatch (`v999`), malformed JSON, 64 MiB oversized frame, hung worker timeout (`400 ms`), cooperative cancellation during hang, and repeated `os._exit(134)` circuit breaker (`max_restarts = 2`) — all verified passing.

## Task 012 — Desktop Application Worker Lifecycle

In `ruhmanga-desktop.exe`, `WorkerSupervisor` remains the sole owner of `ruhmanga-vision-worker.exe` (resolved next to the desktop executable in `target/release/`). Main desktop process ONNX isolation (`!onnx_loaded_in_main_process`) is enforced in automated tests and surfaced live on `DiagnosticsPage`. Window close intercepts active jobs (`app://close-requested` -> `ShutdownModal`) and idle/confirmed exits call `DesktopAppState::shutdown_application()`, verified with `ORPHAN_WORKERS = 0` across 12 live Windows 11 desktop runs.
