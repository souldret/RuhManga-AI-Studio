# Chapter-Wide Context & Memory Snapshot Consistency

## Chronological Reading Order

Pages are processed and indexed according to their persisted, user-confirmed `page_order` and chapter `chronological_order`. Parallel completion order is never used as story order.

## Frozen Series Memory Snapshots

When `config.context.use_series_memory == true` and the batch is linked to a `series_id`:
1. At batch start (`ensure_frozen_memory_snapshot`), `BatchService` creates a consistent SQLite online backup of the Task 014 database at `batch/snapshots/<batch_id>/frozen_memory.sqlite3`.
2. Every page's `PipelineConfig` receives `series_id`, `chapter_id`, `memory_page_id`, `memory_db_path = Some(frozen_memory_db)`, and `memory_reduced_context`.
3. Mid-batch edits to live series glossary or characters cannot corrupt in-flight translation requests (`MemorySnapshotPolicy::FrozenChapterSnapshot`).
4. Each translated page records its immutable `context_snapshot_id` in `batch_context_snapshots` for auditability.

## Cross-Series & Spoiler Isolation

- All retrieval delegates to Task 014 `MemoryService`, preserving strict `series_id` isolation and spoiler guards (`chronological_order <= current_chapter_order`).
- Model-generated translations and candidate terms are never auto-promoted into approved series memory.
- When a user raises a later chapter's priority, `ContextDependencyPolicy::WaitForRequiredContext` prevents it from overtaking an incomplete earlier chapter unless the user explicitly selects `UseApprovedSnapshot` or `ReducedContext`.
