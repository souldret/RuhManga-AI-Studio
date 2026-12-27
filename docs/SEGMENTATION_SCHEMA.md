# Segmentation Output Schema (`schema_version = 1`) — RuhManga AI Studio

This document defines the versioned JSON schema (`SegmentationResult`, `schema_version = 1`) produced by `ruhmanga-segmentation` and `ruhmanga segment`, saved as `<output_dir>/result.json`.

## 1. Core Contracts & Invariants

- **Region Identity Continuity**: Each `regions[].region_id` and `regions[].source_detection_id` preserves the exact region ID from Task 004 `DetectionResult`, enabling downstream OCR, cleaning, and manual canvas editing to correlate regions deterministically.
- **Mask File Format**: All persisted binary masks are **lossless 8-bit grayscale PNG** files (never JPEG) with values strictly verified to be **`0`** (`preserve original pixel`) or **`255`** (`pixel eligible for future cleaning`).
- **Path Safety**: Every asset path inside `result.json` is a relative POSIX path validated by `validate_relative_asset_path` (rejects `..`, absolute paths, Windows drive letters, backslashes, and NUL bytes).
- **Source Verification**: `image.image_fingerprint_sha256` records the canonical decoded pixel SHA-256; `image.detection_fingerprint_verified` is `true` only when `DetectionResult.image.source_fingerprint` matched verbatim.
- **No Unimplemented Fields**: OCR text lives in its own stage schema ([OCR_SCHEMA.md](OCR_SCHEMA.md), which optionally consumes `SegmentationResult` masks via exact pixel-coordinate projection); translations and cleaned artwork paths remain out of scope until later tasks.

## 2. Top-Level Fields

| Field | Description |
|-------|-------------|
| `schema_version` | Integer `1`. Unsupported versions are rejected on load. |
| `image` | `{ width, height, pixel_format, image_fingerprint_sha256, detection_fingerprint_verified }`. |
| `detection_source` | `{ detection_schema_version, detector_model_id, detector_model_revision, total_detection_regions }`. |
| `model` | `{ id, revision, sha256, architecture, license, input_size }`. |
| `execution` | `{ requested_device, effective_provider, fallback_reason, threshold, threshold_comparison, postprocess_order, preset, free_text_policy }`. |
| `statistics` | Aggregate counts: `total_detection_regions`, `segmented_regions`, `automatic_cleaning_eligible_regions`, `review_required_regions`, `preserved_regions`, `skipped_regions`, `failed_regions`, `empty_masks`, `total_sub_crops`. |
| `timing_ms` | Per-stage wall-clock breakdown: `model_verify_ms`, `session_load_ms`, `region_planning_ms`, `crop_extraction_ms`, `preprocessing_ms`, `inference_ms`, `postprocessing_ms`, `refinement_ms`, `quality_analysis_ms`, `composition_ms`, `io_ms`, `total_ms`. |
| `page_masks` | References to `candidate_mask`, `automatic_cleaning_mask`, `review_mask`, `mask_overlay_path`, and optional `review_overlay_path`. |
| `regions[]` | Per-region status, coordinates, mask asset refs, optional debug artifact paths, quality report, and failure/skip notes. |

## 3. Page-Level Mask Separation (`page_masks`)

| Mask Asset | Contents | Downstream Cleaner Usage |
|------------|----------|--------------------------|
| `page_candidate_mask.png` | Union of all successfully segmented regions. | Diagnostic / full coverage view. |
| `page_automatic_cleaning_mask.png` | Union **strictly** of regions with `automatic_cleaning_eligible == true` and `requires_review == false`. | Default future automatic cleaner input (note: means passed automated policy gates, NOT manual human approval). |
| `page_review_mask.png` | Union of all regions with `requires_review == true` (including `FreeText` under `SegmentForReview`, empty/extreme/uncertain/artwork-risk regions). | Highlighted for human review in editor before any cleaning. |

## 4. Per-Region Quality Report (`regions[].quality`)

- `mask_pixel_count`, `raw_pixel_count`, `refined_pixel_count`, `crop_total_pixels`, `mask_coverage_ratio`, `raw_vs_refined_expansion_ratio`
- `mask_bbox_local`: tight foreground bounding box inside `expanded_crop_rect`
- `connected_component_count`, `small_component_count` (`area <= 24 px`)
- `boundary_contact_pixels`, `boundary_contact_ratio`
- `mean_foreground_probability`, `uncertain_pixel_ratio` (fraction of crop pixels in `[0.30, 0.70]`)
- `outside_allowed_clipped_pixels`, `protected_excluded_pixels`, `high_gradient_overlap_ratio`, `bubble_contour_verified`
- `heuristic_quality_score`: heuristic `[0.0, 1.0]` warning summary (**NOT** measured ground-truth segmentation accuracy)
- `requires_review` (`bool`) and `review_reasons` (`MaskReviewReason[]`)

## Downstream Task 008 Cleaner Compatibility

- `MaskAssetRef.sha256` hashes the canonical decoded binary mask bytes (`Sha256::digest(mask.as_bytes())`), which `ruhmanga-cleaner` verifies before loading any region mask.
- `ruhmanga-cleaner` consumes per-region `automatic_cleaning_eligible` and local `MaskAssetRef` entries rather than applying `page_masks.automatic_cleaning_mask` blindly, ensuring translation-aware authorization and protected-mask subtraction remain strictly enforced.
