# Pause, Cancellation, Crash Recovery & Retry Policy

## Cooperative Pause & Cancellation

- **Batch Pause (`pause_batch`)**: Sets `PauseRequested` and signals the active `CancellationToken`; no new pages are claimed, the active page finishes at its safe checkpoint boundary, and the batch transitions to `Paused`.
- **Chapter & Page Controls**: Individual chapters can be paused, resumed, cancelled, or retried without halting unrelated chapters in the same batch.
- **Safe Desktop Shutdown**: Closing the Tauri window while a batch or standalone job is active prompts three explicit Turkish choices:
  1. `Kuyruğu Duraklat ve Kapat` (`pause_and_shutdown_application`)
  2. `İşlemleri İptal Et ve Kapat` (`shutdown_application`)
  3. `Uygulamaya Dön`

## Crash Recovery (`recover_interrupted_on_startup`)

When `BatchService::new` initializes on application restart:
- Any batch left in `running`, `pause_requested`, or `cancel_requested` is transitioned to `interrupted`.
- Any page left in `running` is transitioned to `interrupted` with its stale claim cleared, while all already-`completed` pages and their verified checkpoints/outputs remain untouched.
- Startup diagnostics surface an honest recovery banner (`Yarım kalan işlemler bulundu`) without silently auto-starting heavy inference.
- Calling `resume_batch` reclaims stale leases, re-queues only non-completed pages, and resumes each incomplete page from its valid Task 010 pipeline checkpoint.

## Failure Policies, Circuit Breaker & Bounded Retries

- `ContinueWithReview` (default): Marks the failed page, preserves completed pages, continues independent pages, and computes `PartiallyCompleted` on chapter/batch completion.
- `StopCurrentChapter`: Pauses only the failing chapter.
- `StopEntireBatch`: Stops the batch immediately as `Failed`.
- **Circuit Breaker**: Global blockers (`runtime_or_model_missing`, database errors, missing vision worker) increment `consecutive_global_failures` and transition the batch to `Blocked` after `max_consecutive_global_failures` instead of wasting attempts across hundreds of pages.
- **Bounded Retry Budget**: Total attempts per page are capped by `min(max_page_attempts, total_retry_budget)` to prevent multiplicative nested retries. Retrying a page with approved manual editor edits fails with `ManualEditConflict` unless `allow_overwrite_manual_edits: true` is explicitly passed.
