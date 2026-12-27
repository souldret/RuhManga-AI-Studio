# Job Management — RuhManga AI Studio

Every `ruhmanga run` creates a durable, uniquely identified job workspace under `<jobs_dir>/jobs/<job_id>/` managed by `PipelineEngine` (`crates/pipeline/src/engine.rs`).

## 1. Job Directory Layout

```text
<jobs_dir>/
├── cache/                       # Cross-job persistent stage cache (dependency-scoped)
│   ├── detect/<cache_key>/
│   ├── segment/<cache_key>/
│   ├── recognize/<cache_key>/
│   ├── translate/<cache_key>/
│   ├── clean/<cache_key>/
│   └── typeset/<cache_key>/
└── jobs/
    └── <job_id>/
        ├── job.lock             # Exclusive PID + timestamp lock file
        ├── manifest.json        # Immutable job identity, source SHA-256, output target
        ├── config.json          # Secret-scrubbed PipelineConfig v1 snapshot
        ├── state.json           # Live 14-state JobStatus + per-stage active generations & stats
        ├── events.jsonl         # Append-only structured PipelineEvent log
        ├── validation.json      # FinalValidationReport v1
        └── artifacts/
            ├── validate_input/gen-0001/{manifest.json, commit.json}
            ├── detect/gen-0001/{result.json, overlay.png?, commit.json}
            ├── segment/gen-0001/{result.json, masks..., commit.json}
            ├── recognize/gen-0001/{result.json, commit.json}
            ├── translate/gen-0001/{result.json, commit.json}
            ├── clean/gen-0001/{result.json, cleaned.png, patches/..., commit.json}
            ├── typeset/gen-0001/{result.json, final.png, layers/..., commit.json}
            ├── validate_output/gen-0001/{validation.json, commit.json}
            └── finalize/gen-0001/{publish.json, commit.json}
```

## 2. Job Identifier & Path Security

- `JobId` enforces `[A-Za-z0-9_-]{1,64}` and rejects path separators, `..`, NUL bytes, and Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`).
- Every relative artifact path stored in checkpoints or manifests is validated via `validate_safe_relative_path` (no absolute paths, drive prefixes, backslashes, or `..` traversal) and canonicalized inside the job directory.

## 3. 14-State Job Lifecycle (`JobStatus`)

| State | Meaning |
|-------|---------|
| `Created` | Job manifest and scrubbed config persisted; execution has not started. |
| `Validating` | Running `ValidateInput` and preflight checks. |
| `Planned` | Dependency graph built and execution plan computed. |
| `Running` | Actively executing stages sequentially. |
| `PauseRequested` | Cooperative pause requested via `CancellationToken`. |
| `Paused` | Safely paused at a clean stage boundary with valid checkpoints on disk. |
| `CancelRequested` | Cooperative cancellation requested. |
| `Cancelled` | Halted cleanly before publishing final output; completed upstream artifacts preserved. |
| `Completed` | All stages succeeded, `FinalValidationReport::passed == true`, zero review flags, final output published. |
| `CompletedWithReview` | Final output published and technically valid, but one or more regions require human review (e.g., preserved `FreeText`). |
| `PartiallyCompleted` | Final output published with valid rendered layers while at least one region rolled back cleanly to original pixels. |
| `Failed` | Non-recoverable stage failure halted execution before publication. |
| `Blocked` | Source file modified after job creation (`SourceMismatch`) or hard preflight block. |
| `Corrupted` | Unrecoverable job manifest/state corruption detected. |

All state transitions are guarded by `JobStatus::can_transition_to(next)` to prevent illegal jumps (e.g., `Created -> Completed` or `Paused -> Completed` are rejected).

## 4. Exclusive Locking & Stale-Lock Recovery

`JobLockGuard` (`crates/pipeline/src/checkpoint.rs`) uses `OpenOptions::create_new(true)` on `job.lock` containing `{ job_id, pid, acquired_unix_ms, stale_after_ms }`:
- Concurrent active runs on the same job return `PipelineErrorCode::JobConflict`.
- If a prior process crashed leaving an old `job.lock` whose age exceeds `stale_after_ms`, `JobLockGuard::acquire` safely reclaims the stale lock and writes the current PID.
- `Drop` removes `job.lock` cleanly on normal return, error, pause, or cancellation.

## 5. CLI Job Commands

```powershell
ruhmanga jobs list [--jobs-dir <dir>] [--json]
ruhmanga jobs inspect --id <job_id> [--jobs-dir <dir>] [--json]
ruhmanga jobs resume --id <job_id> [--jobs-dir <dir>] [--json]
ruhmanga jobs retry --id <job_id> [--stage <stage>] [--jobs-dir <dir>] [--json]
ruhmanga jobs invalidate --id <job_id> --stage <stage> [--jobs-dir <dir>] [--json]
ruhmanga jobs edit-font --id <job_id> --font "Patrick Hand" [--resume] [--jobs-dir <dir>]
ruhmanga jobs edit-translation --id <job_id> --region-id <det_id> --text "Yeni çeviri" [--resume]
ruhmanga jobs remove --id <job_id> --confirm [--jobs-dir <dir>]
```

**Source Preservation Guarantee**: `ruhmanga jobs remove --id <job_id> --confirm` requires explicit `--confirm` and deletes only `<jobs_dir>/jobs/<job_id>/` — it **never** modifies or deletes the original input image.
