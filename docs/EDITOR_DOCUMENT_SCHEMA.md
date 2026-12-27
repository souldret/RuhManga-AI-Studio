# Editor Document Schema (`schema_version = 1`)

Editor documents are persisted under `<jobs_dir>/<job_id>/editor/` (or `<jobs_dir>/_standalone_editor/<doc_id>/` for standalone images) without mutating original source images or verified upstream pipeline artifacts.

## 1. Directory Layout

```text
editor/
├── document.json          # Latest atomically committed EditorDocument
├── history.json           # Persisted bounded undo/redo history metadata
├── revisions/
│   ├── rev-000001.json    # Immutable revision snapshots with SHA-256 verification
│   └── rev-000002.json
└── assets/
    └── <sha256>.png       # Content-addressed masks, cleaning patches, clone patches & rendered text layers
```

## 2. Core Data Separation

- **Original Image Immutability**: `source_image_path`, `source_image_sha256`, `source_image_fingerprint`, `image_width`, and `image_height` are locked at open time and re-verified before export.
- **AI vs Manual Provenance (`EditProvenance`)**:
  - `EditableOcrState` keeps `raw_ai_text`, `normalized_ai_text`, and `user_corrected_text` separately.
  - `EditableTranslationState` keeps `ai_translation`, `user_edited_translation`, `locked`, `approved`, and `stale` separately.
  - `EditableMaskState` separates `ai_candidate_asset`, `user_added_asset`, `user_removed_asset`, `protected_asset`, and `effective_asset`.
- **Monotonic Revisions**: Every applied `EditorCommand`, `undo`, and `redo` increments `revision` monotonically so asynchronous AI responses carrying an older `base_revision` are deterministically flagged `stale = true`.
- **Stage Metrics (`EditorStageMetrics`)**: Tracks exact `detection_invocations`, `segmentation_invocations`, `ocr_invocations`, `translation_invocations`, `cleaner_invocations`, `typesetting_renders`, and `composite_builds` to prove incremental edits never trigger upstream AI stages.
