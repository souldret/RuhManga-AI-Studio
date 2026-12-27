# Database Schema — RuhManga AI Studio

Schema version: **5** (managed by `crates/storage/migrations/`).

## Entity Relationship Summary

All series-scoped tables carry an explicit `series_id` foreign key referencing `series(series_id)` with `ON DELETE CASCADE` (or nullable `series_id` strictly for `scope = 'global'` glossary entries). Cross-series joins or references are rejected both at the SQL constraint layer and in `ruhmanga-memory` domain validation.

## Core Tables

### Migration `0001_initial.sql` — Schema Metadata
- `schema_migrations(version PRIMARY KEY, name, checksum, applied_unix_ms)` — immutable audit log of applied migrations and SHA-256 SQL checksums.
- `app_metadata(key PRIMARY KEY, value, updated_unix_ms)` — internal key-value metadata.

### Migration `0002_series_management.sql` — Series, Chapters, Pages & Artifact Links
- `series` — `series_id`, `turkish_title`, `original_title`, `alternative_titles_json`, `source_language`, `target_language`, `genre`, `translation_profile`, `description`, `cover_image_path`, `status` (`active` | `archived`), `memory_revision`, timestamps.
- `series_settings` — per-series context token budget (`context_token_budget`, default `1536`), category inclusion toggles (`include_glossary`, `include_characters`, `include_translation_memory`, `include_chapter_summaries`, `include_story_facts`), spoiler guard (`allow_future_chapter_context` default `0`), `enforce_locked_terminology` (default `1`), default model/language/font overrides, and `series_notes`.
- `chapters` — `chapter_id`, `series_id`, `chapter_label` (e.g. `"10.5"`, `"10.10"`, `"Prologue"`, `"Extra 1"`), `chapter_title`, explicit integer `chronological_order` (never float-derived), `source_language`, `translation_status`, `review_status`, `summary_status`. Unique constraint on `(series_id, chapter_label)`.
- `pages` — `page_id`, `series_id`, `chapter_id`, `page_order`, `source_fingerprint`, `source_image_path`, `translation_status`, `review_status`.
- `project_job_links` — idempotent linkage between `page_id`, `series_id`, `chapter_id`, and Task 010/012 filesystem `job_id`.
- `editor_document_links` — idempotent linkage between `page_id`, `series_id`, `chapter_id`, and Task 013 `document_id`.

### Migration `0003_memory_management.sql` — Characters, Glossary, TM, Story, Snapshots
- `characters` — `character_id`, `series_id`, `original_name`, `approved_turkish_name`, `description`, `speaking_style`, `preferred_forms_of_address`, `confirmed_gender`, `first_chapter_order`, `last_chapter_order`, `approval_status`, `locked`, `provenance`, `revision`.
- `character_aliases` — `alias_id`, `series_id`, `character_id`, `alias_text`, `normalized_key`, `alias_kind`, `source_language`, `case_sensitive`, `notes`.
- `character_relationships` — directed/undirected chapter-scoped relations between `source_character_id` and `target_character_id` within the same `series_id`, with `first_chapter_order` and `last_confirmed_chapter_order`.
- `glossary_entries` — `entry_id`, `scope` (`global` | `series` | `chapter` | `context_specific`), `series_id`, `chapter_id`, `source_term`, `normalized_source_key`, `source_language`, `approved_turkish_term`, `alternative_translations_json`, `category`, `notes`, `case_sensitive`, `locked`, `approval_status`, `priority`, `effective_from_chapter_order`, `effective_to_chapter_order`, `provenance`, `revision`.
- `glossary_revisions` — append-only history of term value changes (`previous_turkish_term` -> `new_turkish_term`, `reason`, timestamp).
- `translation_memory` — strictly human-approved source->Turkish pairs isolated by `series_id`, carrying `normalized_source_text`, `context_signature`, `related_character_ids_json`, `glossary_revision`, `chapter_id`, `chapter_order`, `page_id`, `region_id`, `editor_document_revision`, `approval_status`, `provenance`, `revision`. Completely separate from Task 007 inference cache.
- `chapter_summaries` — `summary_id`, `series_id`, `chapter_id`, `chapter_order`, `summary_text`, structured JSON lists (`key_events_json`, `mentioned_characters_json`, `new_terminology_json`, `confirmed_relationships_json`, `unresolved_questions_json`), `approval_status`, `model_provenance`, `revision`.
- `story_facts` — confirmed canonical facts scoped by `first_confirmed_chapter_order` and optional `effective_to_chapter_order`.
- `memory_candidates` — staging table for heuristic/AI-suggested characters, terms, summaries, and facts (`pending_review` | `approved` | `rejected`); never injected into translation prompts while unapproved.
- `memory_conflicts` — explicit conflict records when incoming suggestions or imports disagree with existing approved/locked records (`open` | `resolved_keep_existing` | `resolved_accept_proposed` | `resolved_custom`).
- `context_snapshots` — immutable records capturing exact `retrieved_entries_json`, component revisions, `context_payload_hash` (SHA-256), `dependency_fingerprint`, `prompt_version`, `token_budget`, `estimated_tokens_used`, `stale`, and `stale_reason`.
- `context_snapshot_dependencies` — granular entity-level dependency rows `(snapshot_id, entity_kind, entity_id, entity_revision)` enabling targeted stale marking without invalidating unrelated chapters or series.

### Migration `0004_search_indexes.sql` — B-Tree & FTS5 Indexes
- Composite B-Tree indexes on `(series_id, chronological_order)`, `(series_id, normalized_source_key, scope, locked)`, `(series_id, normalized_source_text, approval_status)`, `(series_id, normalized_key)`, `(entity_kind, entity_id)`, and `(series_id, created_unix_ms)`.
- FTS5 virtual tables (`glossary_fts`, `translation_memory_fts`, `character_aliases_fts`, `story_memory_fts`) with `unicode61` tokenizer and automatic `AFTER INSERT / UPDATE / DELETE` synchronization triggers plus programmatic `rebuild_fts_indexes()`.

### Migration `0005_batch_processing.sql` — Persistent Multi-Chapter Batch Queue, Import & Export (Task 015)
- `import_manifests` — versioned import preview plans (`plan_id`, `revision`, `status`, `committed_batch_id`, `staging_dir`) for optimistic concurrency and idempotent commits.
- `batch_jobs`, `batch_chapters`, `batch_page_tasks` — persistent multi-chapter queue linking directly to canonical `series`, `chapters`, and `pages` with transactional `BEGIN IMMEDIATE` lease-based claiming (`claim_owner`, `claim_token`, `claim_expires_unix_ms`), editor revision tracking, and model-load/cache counters.
- `batch_task_attempts`, `batch_checkpoints`, `batch_context_snapshots`, `batch_events`, `export_manifests` — immutable attempt audit log, verified checkpoints, frozen memory snapshot references, monotonic event sequence, and Task 016-ready export manifests. See [BATCH_SCHEMA.md](BATCH_SCHEMA.md).
