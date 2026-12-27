# Database Migrations — RuhManga AI Studio

## Migration Engine Design

Schema evolution is handled deterministically by `crates/storage/src/migrations.rs`.

- All migrations are compiled directly into the binary via `include_str!("../migrations/000X_*.sql")`.
- Each migration has a monotonically increasing integer `version`, stable `name`, and deterministic SHA-256 `checksum`.
- On `StorageDatabase::open()`:
  1. Ensures `schema_migrations` exists.
  2. Reads `current_schema_version` (`MAX(version)`).
  3. **Future schema protection**: If `current_schema_version > LATEST_SCHEMA_VERSION`, `open()` refuses to touch the database and returns `StorageError::UnsupportedSchemaVersion` — preventing silent data corruption when an older binary opens a newer database.
  4. **Checksum integrity check**: Existing applied migrations are verified against compiled checksums.
  5. **Pre-migration safety backup**: If an existing non-empty database (`current_version > 0`) has pending migrations, `StorageDatabase` automatically executes a verified SQLite Online Backup (`pre-migration-vN`) before modifying any schema objects.
  6. **Transactional application**: Each pending migration executes inside an `IMMEDIATE` transaction via `execute_batch` and records its version + checksum in `schema_migrations`. Any SQL failure rolls back cleanly without leaving partial DDL state.

## Current Migration Sequence

| Version | Name | Scope |
|---|---|---|
| `1` | `0001_initial` | `schema_migrations`, `app_metadata` |
| `2` | `0002_series_management` | `series`, `series_settings`, `chapters`, `pages`, `project_job_links`, `editor_document_links` |
| `3` | `0003_memory_management` | `characters`, `character_aliases`, `character_relationships`, `glossary_entries`, `glossary_revisions`, `translation_memory`, `chapter_summaries`, `story_facts`, `memory_candidates`, `memory_conflicts`, `context_snapshots`, `context_snapshot_dependencies` |
| `4` | `0004_search_indexes` | Composite B-Tree indexes, FTS5 virtual tables (`glossary_fts`, `translation_memory_fts`, `character_aliases_fts`, `story_memory_fts`), sync triggers |

## Adding Future Migrations

1. Never edit an already-shipped SQL migration file (its checksum is checked at startup).
2. Add a new numbered file `crates/storage/migrations/0005_<name>.sql` and register it in `MIGRATIONS` with `LATEST_SCHEMA_VERSION = 5`.
3. Add a migration upgrade test in `crates/storage/tests/storage_tests.rs` verifying zero data loss across upgrade and pre-migration backup creation.
