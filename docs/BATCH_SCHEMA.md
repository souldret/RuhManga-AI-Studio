# Batch Processing SQLite Schema (`crates/storage/migrations/0005_batch_processing.sql`)

Migration `0005_batch_processing.sql` advances the shared RuhManga SQLite database from schema version `4` (Task 014) to schema version `5` inside an atomic transaction without duplicating existing `series`, `chapters`, or `pages` tables.

## Tables Added

1. **`import_manifests`**: Persists versioned import preview plans (`plan_id`, `revision`, `status`, `series_id`, `plan_json`, `committed_batch_id`, `staging_dir`) for optimistic edit concurrency and idempotent commits.
2. **`batch_jobs`**: Top-level persistent batch queues (`batch_id`, `name`, `series_id`, `source_import_id`, `status`, `config_json`, `pipeline_config_json`, `hardware_profile`, `quality_preset`, `context_policy_json`, `memory_snapshot_ref`, `memory_snapshot_policy`, `glossary_revision`, `series_memory_revision`, `priority`, `explicit_order`, `pause_requested`, `cancel_requested`, `last_error`, timestamps).
3. **`batch_chapters`**: Per-chapter batch units referencing optional canonical `chapters(chapter_id)` (`batch_chapter_id`, `batch_id`, `chapter_id`, `chapter_label`, `group_label`, `grouping_source`, `grouping_ambiguous`, `chronological_order`, `explicit_order`, `priority`, `status`, `readiness`, `paused`, `cancelled`, page counters, `elapsed_ms`).
4. **`batch_page_tasks`**: Individual page work items with lease-based transactional claiming (`task_id`, `batch_id`, `batch_chapter_id`, `chapter_id`, `page_id`, `page_order`, `explicit_order`, `priority`, `status`, `current_stage`, immutable `source_staged_path`, `source_sha256`, `claim_owner`, `claim_token`, `claim_expires_unix_ms`, `attempt_count`, `max_attempts`, `pipeline_job_id`, `last_checkpoint_ref`, `context_snapshot_id`, `editor_document_id`, `editor_revision`, `output_path`, `output_sha256`, `output_revision`, `review_required`, `review_acknowledged`, `review_reasons_json`, `last_error`, `retry_from_stage`, telemetry/model-load counters).
5. **`batch_task_attempts`**: Immutable attempt audit log (`attempt_id`, `task_id`, `batch_id`, `attempt_number`, `claim_owner`, `status`, `pipeline_job_id`, timings, error code/message).
6. **`batch_checkpoints`**: Verified per-page stage checkpoint ledger (`checkpoint_id`, `batch_id`, `task_id`, `stage`, `pipeline_job_id`, `source_sha256`, `output_sha256`, `artifact_path`).
7. **`batch_context_snapshots`**: Links batch pages to Task 014 immutable `context_snapshot_id` values and glossary revisions.
8. **`batch_events`**: Monotonically sequenced audit & UI event log (`event_seq` AUTOINCREMENT, `batch_id`, `chapter_id`, `page_id`, `pipeline_job_id`, `attempt_id`, `event_kind`, `message`, `payload_json`, `timestamp_unix_ms`).
9. **`export_manifests`**: Persists verified Folder/ZIP/CBZ export manifests (`export_id`, `batch_id`, `batch_chapter_id`, `chapter_id`, `format`, `status`, `output_path`, `manifest_path`, `archive_sha256`, page counts, `publication_ready`, `partial`, `manifest_json`).
