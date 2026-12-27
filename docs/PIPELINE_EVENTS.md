# Pipeline Events, Progress & Cooperative Cancellation — RuhManga AI Studio

`crates/pipeline/src/progress.rs` and `crates/pipeline/src/cancellation.rs` provide GUI-ready observability and cooperative control without coupling `ruhmanga-pipeline` to any terminal or desktop UI framework.

## 1. Event Stream (`PipelineEvent` & `EventBus`)

Every job appends structured JSON lines to `jobs/<job_id>/events.jsonl` and optionally fans them out through an in-memory bounded `EventBus` (ring-buffer cap prevents unbounded RAM growth on large jobs, with optional synchronous callback for Tauri IPC bridging).

Event kinds (`PipelineEventKind`):
- `JobCreated`, `JobStarted`, `JobCompleted`, `JobFailed`, `JobPaused`, `JobCancelled`
- `StageStarted`, `StageCacheHit`, `StageCompleted`, `StageFailed`, `StageRetryScheduled`, `StageInvalidated`
- `ProgressUpdate` (weighted overall percentage `0.0–100.0`, current stage, completed/total units, optional honest ETA)
- `Warning`

## 2. Honest ETA Estimation (`EtaEstimator`)

`EtaEstimator` enforces a strict anti-fabrication rule:
- Cold model-loading latency is never extrapolated into per-unit ETA.
- At least **2 warm completed unit samples** (`record_warm_unit_ms`) are required before `EtaEstimate.available` becomes `true`.
- Until enough warm samples exist, `remaining_seconds` is `None` (`available = false`) rather than emitting fabricated countdowns.

## 3. Cooperative Pause & Cancellation (`CancellationToken`)

`CancellationToken` wraps two lock-free `AtomicBool` flags (`cancelled`, `paused`) shared across `PipelineEngine`, `BackgroundJobHandle`, and stage boundaries:

- **Cancel (`request_cancel()`)**:
  - Checked before and after every stage (and inside `Translate` / long-running stage boundaries).
  - Transitions job safely through `CancelRequested -> Cancelled`.
  - Preserves all previously committed upstream checkpoints on disk and **never** publishes a partial final image.
- **Pause (`request_pause()`)**:
  - Completes the active stage cleanly, commits its atomic checkpoint, transitions through `PauseRequested -> Paused`, and exits cleanly so the operator can resume later with `ruhmanga jobs resume --id <job_id>` (or `clear_pause()` + `resume_job()`).

## 4. Non-Blocking Background Execution for Future Tauri UI

`PipelineEngine::run_job_in_background(request, event_bus)` spawns an isolated OS thread running the job against a shared `CancellationToken` and returns `BackgroundJobHandle`:
- `handle.job_id()` -> immediate job identifier for UI binding
- `handle.cancellation_token()` -> pause or cancel from UI button clicks
- `handle.is_finished()` -> non-blocking poll
- `handle.join()` -> awaits typed `PipelineResult`
