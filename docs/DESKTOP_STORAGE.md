# RuhManga AI Studio — Desktop Storage & CLI Interoperability

## Shared Directory Layout

The desktop application resolves storage paths through `AppPathsInfo::discover_default()`, sharing model weights and job workspaces directly with the CLI so multi-gigabyte models are never duplicated:

| Directory / File | Default Location (Windows) | Shared with CLI |
| --- | --- | --- |
| Models | `<workspace>/models` or `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\models` | Yes (`ModelStorage::resolve(None)`) |
| Jobs & Checkpoints | `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\jobs` | Yes (`PipelineWorkspacePaths::discover_default()`) |
| Pipeline Stage Cache | `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\cache\pipeline` | Yes |
| Bounded Preview Cache | `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\previews` | Desktop-only |
| Desktop Settings | `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\settings\desktop-settings.json` | Desktop-only |
| User Imported Fonts | `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\fonts` | Yes (`resolve_user_fonts_dir()`) |

## Atomic Persistence & Corruption Recovery

- `DesktopSettings` (`schema_version = 1`) is validated in Rust before writing via `write_bytes_atomically` (`temp -> sync_all -> rename`).
- On startup, if `desktop-settings.json` is malformed JSON or fails validation, the corrupted file is backed up to `desktop-settings.json.corrupted.bak`, clean defaults are restored and persisted, and the user is notified via `StartupStatus` and a toast alert.
- Original user source images are strictly read-only: `validate_safe_export_path` refuses any export destination that resolves to the source image, and `remove_job` deletes only `jobs/<job-id>/`.

## Retention & Disk-Safety Defaults (Maintenance Task 017.5)

Audited storage-growth controls (2026-12-28):

| Area | Current Behavior | Safe Default / Policy |
| --- | --- | --- |
| Model downloads | `download_model` stages to `.ruhmanga_download_part_*`, verifies size + SHA-256 before atomic publish, and removes staged temp files on failure/cancel; existing verified files are never overwritten by failed downloads | Keep staged-temp cleanup and verified-file preservation; no automatic model deletion |
| Model storage | 10 locally installed `VERIFIED` models are pinned by manifest revision + SHA-256 receipt (`.verified.json`); registry also lists 4 manifest-only, not-installed alternatives | Never delete installed models without manifest/registry audit; no automatic eviction of fallback profiles |
| SQLite backups | `DEFAULT_BACKUP_RETENTION = 10` newest backups kept, pruned on open/after backup | Keep `10` backups; database, WAL/SHM, and recovery files are user data and are never auto-deleted |
| Editor revisions | `prune_old_revision_files(20)` keeps the latest 20 revision files per document | Keep `20` revisions; undo/redo and active checkpoints are preserved |
| Preview cache | `PreviewService::clear_cached_previews()` clears session-tracked previews; PNG files under `data/previews/` are regenerable | Operational cap for maintenance: prune oldest `prv-*.png` files when the folder exceeds `256 MiB` or `256` files; safe to clear while the desktop app is closed |
| Pipeline stage cache | Content-addressed verified entries under `data/cache/pipeline/`; corrupted/incomplete entries are treated as cache misses; user jobs and artifacts are never pruned automatically | Manual/offline maintenance may delete cache entries when disk is tight (recommended soft cap `2 GiB` or `30 days`); never delete `jobs/`, `outputs/`, or database data |
| Debug / benchmark artifacts | Debug overlays and benchmark review outputs live inside explicitly requested job artifacts or `outputs/task*_review/` evidence folders referenced by docs | Never auto-delete user jobs/outputs; clean only regenerable build outputs (`target/debug/incremental`, `*.pdb`, `target/*/examples`) during maintenance |
| Logs / crash dumps | Desktop and CLI tracing logs to console only (no persistent rotating log files); per-job `events.jsonl` is part of job recovery data | No file-log rotation needed; keep job event logs with job data; crash dumps are never generated into the workspace by the application |

Maintenance cleanup rule: verify no `cargo`, `rustc`, `ruhmanga`, or worker process is active, delete only regenerable build/test artifacts with explicit absolute paths, and never touch `models/`, `runtime/`, `assets/`, `outputs/` evidence, SQLite/database backups, or user jobs without confirmation.
