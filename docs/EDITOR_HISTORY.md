# Bounded Revisioned Undo/Redo History

Implemented in `crates/editor/src/history.rs`.

## 1. Architecture & Memory Bounds

- **Max Entries**: `DEFAULT_MAX_HISTORY_ENTRIES = 100`
- **Memory Budget**: `DEFAULT_HISTORY_MEMORY_BUDGET_BYTES = 32 MiB` (soft budget; oldest undo entries are pruned when exceeded)
- **Content-Addressed Deduplication**: Large pixel payloads (masks, cleaning patches, clone patches, rendered text layers) are stored once as immutable `assets/<sha256>.png` files; history entries store compact serialized document snapshots referencing those hashes.
- **Monotonic Revisions on Undo & Redo**: Every `undo()` and `redo()` assigns a new strictly increasing `document.revision` so pending asynchronous AI operations started before an undo/redo are reliably flagged stale.
- **Redo Branch Invalidation**: Applying any new `EditorCommand` clears the redo stack cleanly.

## 2. Asset Garbage Collection Safety

Assets referenced by the live document OR any retained undo/redo entry are collected via `EditorDocument::referenced_assets()` and preserved during workspace persistence, preventing broken references after undo/redo cycles.
