# Interactive Manga Editor Architecture

## 1. Design Principles

RuhManga AI Studio's interactive manga editor follows a strict **Rust-authoritative, non-destructive architecture**:

- **Authoritative Backend (`crates/editor` — `ruhmanga-editor`)**: Owns document revisions, canonical coordinates, original-resolution binary masks, clone-stamp patches, bounded undo/redo history, atomic autosave, crash recovery, region-level AI reprocessing, transactional cleaning rollback, pixel-integrity verification, and final lossless composition.
- **Interactive Canvas (`apps/desktop/src/features/editor/`)**: Powered by **Konva.js (`10.14.0`) + React Konva (`19.3.2`)**. Konva handles smooth pan/zoom, bounding-box selection, `<Transformer>` dragging/resizing/rotation, freehand brush/eraser/polygon/clone input, and long-webtoon viewport culling. Konva is strictly a presentation and interaction layer — it NEVER produces the final exported image (`stage.toDataURL()` is never used for export).
- **Worker Isolation Preserved**: Main desktop process never loads `onnxruntime.dll`. Regional OCR and LaMa AI cleaning dispatch exclusively through `WorkerSupervisor` into the isolated `ruhmanga-vision-worker.exe` OS process; regional Turkish retranslation runs through local `llama-server.exe`.

## 2. Crate & Module Layout

```text
crates/editor/src/
├── coordinates.rs   # Canonical Original/Local/Preview/Tile/Viewport coordinate math
├── document.rs      # Revisioned EditorDocument, regions, masks, patches, text layers, candidates
├── masks.rs         # Interpolated Round/Square brush, eraser, protection, scanline polygon & RGBA overlay
├── clone_stamp.rs   # Non-destructive source-snapshot clone stamp respecting protected pixels
├── history.rs       # Bounded revisioned undo/redo stacks (100 entries / 32 MiB) + asset GC safety
├── storage.rs       # Content-addressed assets/<sha256>.png + atomic saves + corruption rollback
├── reprocessing.rs  # Isolated worker Region OCR, local llama-server Retranslation, Classical/LaMa Cleaning
├── compositor.rs    # Authoritative Rust compositor, transactional cleaning rollback & pixel integrity
└── service.rs       # Thread-safe EditorService + atomic revision-checked EditorCommand engine
```

## 3. Data & Preview Streaming Boundary

All base composites, long-webtoon viewport tiles (`1080×1024`), and colored mask overlays stream from Rust to WebView2 as raw PNG bytes over the opaque `ruhmanga-preview://localhost/<preview_id>` custom protocol. Zero Base64 blobs enter React/Zustand state and zero raw filesystem paths are accepted by the protocol handler.


## Task 014 — Interactive Editor Series Memory Integration

The Task 013 `OcrTranslationPanel` (`apps/desktop/src/features/editor/panels/OcrTranslationPanel.tsx`) integrates directly with `ruhmanga-memory` via typed Tauri IPC commands:
- Operators can link an editor session to a target series and promote curated OCR/Turkish pairs directly into persistent memory (`Terim Sözlüğüne Ekle`, `Terimi Kilitle`, `Karakter Olarak Kaydet`, `Çeviri Hafızasına Kaydet`, `Seri Notuna Ekle`).
- Live locked-terminology consistency validation (`validate_series_consistency`) surfaces Turkish suffix-aware warnings immediately when a region draft diverges from a locked character or glossary entry, without overwriting manual edits.

## Task 017 — Interactive Editor Quality Assurance & Safe Correction Integration

`EditorService` integrates directly with `QualityService` (`crates/quality/`) and the embedded Editor Quality bar (`apps/desktop/src/features/editor/EditorPage.tsx`):
- Operators can run on-demand page quality checks (`Sayfayı Denetle`), step through open issues (`Önceki Sorun` / `Sonraki Sorun`), jump directly to the failing region on the Konva canvas, and trigger scoped single-issue rechecks (`Yeniden Kontrol Et`).
- Approved correction candidates apply strictly through revision-checked `EditorCommand` transactions (`expected_revision`) so stale edits are rejected, manual/locked text is protected, and any correction introducing a new Critical issue is automatically rolled back through `EditorHistory` Undo. See [AUTO_CORRECTION.md](AUTO_CORRECTION.md) and [QUALITY_REVIEW.md](QUALITY_REVIEW.md).
