# Persistent Batch Queue & State Machine (`crates/batch/src/queue.rs`, `state.rs`)

## SQLite Storage & Transactions

Batch state lives in the same local WAL-mode SQLite database introduced in Task 014 (`crates/storage/migrations/0005_batch_processing.sql`). Write transactions are kept short (`BEGIN IMMEDIATE ... COMMIT`) and are **never** held open during AI inference.

## Transactional Task Claiming

`claim_next_eligible_task` selects the next runnable page atomically:
1. Respects chapter priority (`high` before `normal`), explicit chapter order, and page reading order.
2. Skips paused/cancelled chapters and any `task_id` present in `editor_locked_tasks` (pages actively open in Task 013 Editor).
3. Enforces `ContextDependencyPolicy`: when `WaitForRequiredContext` is active, a promoted later chapter cannot overtake an incomplete earlier chapter in the same batch unless the user chose `UseApprovedSnapshot` or `ReducedContext`.
4. Records a unique `claim_token`, `claim_owner`, and `claim_expires_unix_ms` lease, plus a `batch_task_attempts` audit row.

Concurrent 4-thread claiming tests verify **zero duplicate active page claims**.

## State Machines

- **BatchStatus**: `Draft`, `Ready`, `Queued`, `Running`, `PauseRequested`, `Paused`, `CancelRequested`, `Cancelled`, `Interrupted`, `Completed`, `CompletedWithReview`, `PartiallyCompleted`, `Failed`, `Blocked`.
- **ChapterStatus**: `Pending`, `Queued`, `Running`, `Paused`, `Cancelled`, `Interrupted`, `Completed`, `CompletedWithReview`, `PartiallyCompleted`, `Failed`, `Blocked` — recomputed directly from child `batch_page_tasks` rows.
- **QueueStatus** (per page): `Pending`, `Queued`, `Running`, `Paused`, `Cancelled`, `Interrupted`, `Completed`, `CompletedWithReview`, `Failed`, `Blocked`.
- Invalid state transitions are rejected at the backend boundary (`BatchError::InvalidStateTransition`).
