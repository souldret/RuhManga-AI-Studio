# Atomic Autosave & Crash Recovery

Implemented in `crates/editor/src/storage.rs` and `apps/desktop/src/features/editor/stores/useEditorStore.ts`.

## 1. Atomic Persistence Protocol

Every explicit save (`Ctrl+S` / `Kaydet`) and debounced autosave (4 seconds after edits when `document.dirty == true`) executes:

1. Writes an immutable revision snapshot `revisions/rev-XXXXXX.json` via temp file + atomic rename (`write_bytes_atomically`).
2. Writes `document.json` and `history.json` atomically.
3. Marks `saved_revision = revision` and `dirty = false`.

## 2. Corrupted Revision Recovery

On `open_from_job` / `open_from_image`, `EditorWorkspace::load_with_recovery`:
- Attempts to load and validate `document.json` (JSON integrity + source SHA-256 verification).
- If `document.json` is truncated or corrupted (e.g., sudden power loss or crash), it walks `revisions/rev-*.json` in reverse order, verifies each snapshot's structural integrity, restores the newest valid revision, and returns a `RecoveryReport` (`recovered_from_corruption = true`, `skipped_corrupted_revisions`, warning toast in UI).
- Upstream pipeline artifacts and original source images remain completely untouched throughout.
