# Cleaner Result Schema (`schema_version = 1`) — RuhManga AI Studio

`CleanerResult` (`crates/cleaner/src/types.rs`) is the versioned JSON contract emitted by `ruhmanga clean` (`result.json`) and consumed by future Task 009+ typesetting and visual editor stages.

---

## 1. Top-Level Structure

| Field | Type | Description |
| :--- | :--- | :--- |
| `schema_version` | `u32` | Currently `1`. Rejects unknown versions on parse. |
| `manual_mode` | `bool` | `false` for translation-aware automatic cleaning; `true` for explicit manual mask cleanup. |
| `image` | `CleanerImageSummary` | Page dimensions, pixel format, canonical `source_image_fingerprint`, source file SHA-256, and upstream stage identities. |
| `config` | `CleanerConfig` | Exact cleaner mode, FreeText policy, LaMa parameters, and retry limits used. |
| `model` | `Option<CleanerModelSummary>` | Present **only** when LaMa ONNX was loaded (id, revision, SHA-256, license, requested device, effective provider, fallback reason). `null` on model-free classical pages. |
| `statistics` | `CleaningStatistics` | Counts of total, authorized, cleaned, review-required, preserved, skipped, failed, per-strategy regions, tiles, and retries. |
| `timing_ms` | `CleaningTimingMs` | Stage-level durations (authorization, background analysis, classical, model load, LaMa inference, composition, QC, I/O, total). |
| `pixel_integrity` | `PixelIntegrityReport` | Page-wide bit-exact check (`outside_mask_changed_pixels`, `protected_pixels_changed`, `alpha_pixels_changed_outside_mask`, `integrity_passed`). |
| `assets` | `CleanerOutputAssets` | Relative paths to `cleaned.png`, `effective-mask.png`, `authorized-mask.png`, `protected-mask.png`, and optional debug overlays. |
| `regions` | `Vec<CleaningRegionRecord>` | Complete list of all evaluated regions (failed and preserved regions are **never** silently dropped). |

---

## 2. Per-Region Record & Typesetting Safety

Each `CleaningRegionRecord` preserves the full upstream ID chain:
- `cleaning_id` (e.g. `cleaning-0001`)
- `source_detection_id`, `source_segmentation_id`, `source_ocr_id`, `source_translation_id`, `parent_bubble_id`
- `authorization` & `authorization_reason`
- `selected_strategy` & `strategy_reason`
- `status`: `cleaned`, `cleaned_review_required`, `preserved`, `skipped`, or `failed`
- `outside_mask_changed_pixels`: must be `0`
- `patch`: optional `CleaningPatchMetadata` (`origin_x`, `origin_y`, `width`, `height`, relative `cleaned_pixel_asset` & `mask_asset`)
- `quality.ready_for_typesetting`: **enforced safety gate consumed by Task 009 `ruhmanga-typesetting`** (`true` ONLY when status is cleaned without blocking QC flags and `outside_mask_changed_pixels == 0`), preventing translated Turkish text from ever being painted on top of uncleaned original text.
- **Task 009 Integration**: `ruhmanga-typesetting` deserializes `CleanerResult` via its decoupled `CleanerTsInput` view (`schema_version = 1`), verifying `image.source_image_fingerprint` and exact dimensions without linking `ruhmanga-cleaner` or ONNX Runtime. See [TYPESETTING_SCHEMA.md](TYPESETTING_SCHEMA.md) and [TYPESETTING_ROLLBACK.md](TYPESETTING_ROLLBACK.md).
