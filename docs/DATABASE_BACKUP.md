# Database Backup, Integrity & Restore — RuhManga AI Studio

## Why SQLite Online Backup API?

Copying a live SQLite database file while WAL mode (`studio.sqlite3` + `-wal` + `-shm`) is active can capture a torn or inconsistent snapshot. `ruhmanga-storage` (`crates/storage/src/backup.rs`) exclusively uses SQLite's **Online Backup API** (`rusqlite::backup::Backup`) to produce consistent, self-contained single-file backups even while the desktop app or CLI is active.

## Backup Scope Disclosure

A database backup preserves:
- Series metadata, settings, chapters, pages, job/editor links
- Characters, aliases, relationships, speaking styles
- Global/series/chapter glossary entries and revision histories
- Approved translation memory
- Chapter summaries, story facts, pending candidates, conflicts
- Context snapshots and dependency graphs

A database backup does **not** copy:
- Original manga/manhwa source images
- Editor masks/patches or rendered output PNGs in `jobs/`
- AI model weights (`*.onnx`, `*.gguf`)

On restore, `verify_integrity(Some(jobs_dir))` reconciles `project_job_links` and `editor_document_links` against the local filesystem and reports any missing external artifacts cleanly without failing the restore.

## Backup Format & Companion Metadata

Each backup creates two files in `<LocalAppData>/RuhManga AI Studio/database/backups/`:
1. `bak-<unix_ms>-<label>.sqlite3` — verified SQLite database image.
2. `bak-<unix_ms>-<label>.sqlite3.backup.json` — companion metadata containing:
   - `backup_id`, `label`, `app_version`, `schema_version`
   - `created_unix_ms`, `byte_size`
   - `sha256` (exact hex digest of the `.sqlite3` backup file)
   - `integrity_ok` (verified via `PRAGMA integrity_check` + `PRAGMA foreign_key_check`)
   - `scope_note`

Old backups are pruned according to `DEFAULT_BACKUP_RETENTION` (default: 10 newest backups kept).

## Safe Restore Procedure (Including Corrupted-DB Offline Recovery)

When `restore_from_backup()` executes (via CLI `ruhmanga database restore --backup <path>` or Desktop UI):
1. **Verify candidate backup first**: validates SHA-256 (if companion metadata exists), `schema_version <= LATEST_SCHEMA_VERSION`, `PRAGMA integrity_check == ok`, and zero foreign-key violations.
2. **Pre-restore safety backup**: if the live database is readable, automatically takes a `pre_restore` online backup before modifying anything. If the live database file is corrupted on disk (e.g., header corruption), records an offline recovery marker and proceeds safely.
3. **Atomic staged restore**: streams the verified backup into a temporary staging file (`studio.sqlite3.restore_tmp`), verifies its integrity, closes the staging handle, removes stale `-wal`/`-shm` sidecars, and atomically replaces `studio.sqlite3`.
4. **Post-restore verification**: re-opens the live connection with full pragmas (`foreign_keys = ON`, `WAL`, `synchronous = FULL`), runs `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, FTS5 row-count parity checks, and external job/editor artifact link auditing.

## CLI & Desktop Access

- CLI:
  - `ruhmanga database status [--json]`
  - `ruhmanga database verify [--json]`
  - `ruhmanga database backup [--label <label>] [--json]`
  - `ruhmanga database restore --backup <path> [--json]`
- Desktop UI:
  - Accessible in both **Seri Kütüphanesi** and **Ayarlar** via `DatabaseBackupPanel` (`Çevrimiçi Yedek Al`, `Bütünlüğü Doğrula`, `Doğrula`, `Geri Yükle`).
