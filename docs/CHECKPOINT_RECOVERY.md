# Checkpoint Recovery — RuhManga AI Studio

`ruhmanga-pipeline` implements crash-safe, generation-scoped atomic checkpointing (`crates/pipeline/src/checkpoint.rs`) so crashes, power loss, pauses, cancellations, or disk corruption in a downstream stage never discard valid upstream AI work.

## 1. Generation-Scoped Atomic Commit Protocol

Each execution of a stage `S` allocates the next monotonic generation directory (`gen-0001`, `gen-0002`, ...) under `jobs/<job_id>/artifacts/<stage>/`:

1. Stage outputs (`result.json`, masks, patches, text layers, preview PNGs) are written exclusively inside the new `gen-XXXX/` directory without mutating any prior generation.
2. Every file inside `gen-XXXX/` is hashed with streaming SHA-256 (`collect_directory_artifacts`) into a `StageCheckpoint` manifest (`schema_version = 1`, `checkpoint_id`, `stage`, `generation`, `cache_key`, `created_unix_ms`, `artifacts[]`, `manual_provenance`).
3. `commit.json` is written atomically via `write_bytes_atomically` (write sibling `.tmp.<pid>.<ns>` -> `sync_all()` -> rename/replace into `commit.json`).
4. `state.json` is updated atomically to record `active_generation = Some(gen_num)` and `checkpoint_id`.

A generation is considered **committed** if and only if:
- `commit.json` exists and parses cleanly as a valid `StageCheckpoint`, AND
- Every file listed in `commit.json.artifacts` exists inside `gen-XXXX/`, passes `validate_safe_relative_path`, and matches its recorded `size_bytes` and `sha256` digest.

## 2. Automatic Rollback to Previous Valid Generation

When resuming a job, `load_latest_valid_checkpoint(job_dir, stage, preferred_generation)`:
1. First checks `preferred_generation` recorded in `state.json`.
2. If the newest generation is incomplete (e.g., process killed mid-write before `commit.json` was written) or its artifact SHA-256 verification fails, it scans all existing `gen-*` directories in descending numeric order and selects the highest intact committed generation.
3. If no valid committed generation exists for stage `S`, stage `S` and all downstream stages in `DependencyGraph::downstream_invalidation_set(S)` are scheduled for clean re-execution while all verified upstream stages remain untouched.

## 3. Verified Recovery Scenarios (Automated Tests + Real E2E)

All of the following failure and recovery paths are verified by automated integration tests in `crates/pipeline/tests/pipeline_tests.rs` and real-model CLI tests:

| Scenario | Verified Behavior |
|----------|-------------------|
| Interrupted `Translate` stage | `Detect`, `Segment`, and `Recognize` remain at `invocation_count = 1`; `resume_job` resumes directly at `Translate -> Clean -> Typeset -> ValidateOutput -> Finalize`. |
| Interrupted `Clean` stage | Final output file is **not** created on disk; `resume_job` completes cleanly from `Clean`. |
| Crashed partial write (`gen-0002` missing `commit.json`) | `load_latest_valid_checkpoint` automatically rolls back to committed `gen-0001` without re-running `Detect`. |
| Corrupted artifact bytes (`result.json` tampered on disk) | SHA-256 mismatch invalidates ONLY the corrupted stage (`Recognize`) and its downstream (`Translate -> Clean -> Typeset`); `Detect` and `Segment` remain preserved (`invocation_count = 1`). |
| Source image modified after job creation | `resume_job` compares current source file SHA-256 against `manifest.json.source_file_sha256`, transitions the job to `JobStatus::Blocked`, and returns `PipelineErrorCode::SourceMismatch`. |
| Cooperative pause after `Detect` | Job halts at `JobStatus::Paused` cleanly; `resume_job` reuses `Detect` (`invocation_count = 1`) and finishes all remaining stages. |
| Stale `job.lock` left by dead process | Reclaimed cleanly once `age > stale_after_ms` and re-acquired under the active PID. |

## 4. Transactional Final Publication

`Finalize` never writes directly over the destination path. It copies the validated final image to a sibling temporary file (`<output>.ruhmanga.tmp.<pid>.<ns>`), calls `sync_all()`, verifies exact output SHA-256, and atomically replaces the destination file only after `ValidateOutput` passes all 5 invariants.
