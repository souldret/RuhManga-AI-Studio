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
