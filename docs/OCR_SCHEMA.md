# OCR Output Schema (`schema_version = 1`) — RuhManga AI Studio

This document defines the versioned JSON contract (`OcrResult`, `schema_version = 1`) emitted by `ruhmanga-ocr` and `ruhmanga ocr`. Downstream stages (inpainting coordination, contextual Turkish translation, typesetting, and the visual editor) consume this file as an immutable stage artifact.

## 1. Core Guarantees

- **Verbatim Preservation**: Every recognized region stores both `raw_text` (exact model-decoded string) and `normalized_text` (safe `NFC`-normalized string without rewriting, paraphrasing, or Traditional-to-Simplified Chinese conversion). Downstream Task 007 translation ([TRANSLATION_SCHEMA.md](TRANSLATION_SCHEMA.md)) consumes this schema via decoupled `OcrInputDocument` structs without reloading vision/OCR runtimes and preserves `ocr_region_id` and `raw_text` immutably.
- **Upstream Traceability**: Every region preserves `source_detection_id`, optional `source_segmentation_id`, `parent_bubble_id`, `original_bbox`, and `reading_order_index`.
- **Honest Confidence Semantics**: `confidence` is paired with `confidence_kind` (`ctc_non_blank_mean_probability`, `autoregressive_token_mean_probability`, or `unavailable`) because CTC and autoregressive softmax probabilities are **not directly comparable** across model families.
- **Honest Line Boxes**: `has_line_boxes` is `true` for line-segmented PaddleOCR regions and `false` for whole-block Manga OCR outputs (so downstream consumers never confuse a full-crop fallback box with measured line boxes).
- **Privacy**: No user-personal absolute file paths are written into `OcrResult`; source images are identified by dimensions, pixel format, and canonical SHA-256 pixel fingerprint.

## 2. Top-Level Fields

| Field | Type | Description |
|-------|------|-------------|
| `schema_version` | `u32` | Must equal `1`; unsupported versions return `OcrError::UnsupportedSchemaVersion`. |
| `image` | `OcrImageIdentity` | `{ width, height, pixel_format, image_fingerprint_sha256, detection_fingerprint_verified }`. |
| `upstream` | `OcrUpstreamRef` | `{ detection_schema_version, detector_model_id, detector_model_revision, segmentation_used, segmentation_model_id }`. |
| `language` | `OcrLanguageSummary` | `{ requested, effective, series_hint, page_hint }`. |
| `preset` | `OcrPreset` | `"fast"`, `"balanced"`, or `"accurate"`. |
| `models_used[]` | `LoadedOcrModelSummary[]` | Each loaded model's `model_id`, `revision`, `sha256`, `vocabulary_sha256`, `architecture`, `license`, `effective_provider`, `fallback_reason`, `kv_cache_used`. |
| `statistics` | `OcrStatistics` | `total_input_regions`, `recognized_regions`, `total_lines_recognized`, `total_tokens_generated`, `review_required_regions`, `skipped_regions`, `failed_regions`, `empty_recognitions`, `retries_executed`. |
| `timing_ms` | `OcrTimingMs` | Stage timings in ms: `model_load_ms`, `crop_extraction_ms`, `line_extraction_ms`, `preprocessing_ms`, `encoder_ms`, `decoder_ms`, `ctc_recognition_ms`, `decoding_ms`, `quality_ms`, `retry_ms`, `total_ms`. |
| `regions[]` | `OcrRegionRecord[]` | Ordered list of region records (including `skipped` and `failed` regions so no upstream detection is silently dropped). |

## 3. Region Record (`regions[]`)

| Field | Description |
|-------|-------------|
| `ocr_region_id` | Deterministic sequential ID (`ocr-0001`, `ocr-0002`, ...; `skipped` containers use `skip-<det_id>`). |
| `source_detection_id` | Exact `id` from Task 004 `DetectionResult`. |
| `source_segmentation_id` | Matching Task 005 `region_id` when segmentation was supplied. |
| `parent_bubble_id` | Associated speech-bubble container ID from Task 004. |
| `source_class` | `bubble`, `text_in_bubble`, `free_text`, or `orphan_text`. |
| `status` | `recognized`, `skipped`, or `failed`. |
| `original_bbox` / `crop_rect` | Original detection `DetectionBBox` (`f64`) and actual integer `crop_rect` (`x0, y0, x1, y1`) extracted from the source image. |
| `requested_language` / `effective_language` / `detected_script` | Requested routing policy, effective recognition model language, and observed Unicode script (`japanese_kana_han`, `hangul`, `han_only`, `latin`, `mixed`, `numeric_punctuation_only`, `unknown`). |
| `orientation` | Effective orientation (`horizontal`, `vertical`, `unknown`). |
| `raw_text` / `normalized_text` | Verbatim decoded text and safely normalized text. |
| `has_line_boxes` / `lines[]` | Per-line `line_index`, `bbox_image`, `bbox_region_local`, `orientation`, `rotation_degrees`, `raw_text`, `normalized_text`, `confidence`, `confidence_kind`, `token_count`. |
| `model_id` / `model_revision` / `model_sha256` / `vocabulary_sha256` | Exact verified model and vocabulary provenance for the region. |
| `confidence` / `confidence_kind` | Model-native probability summary and its exact statistical definition. |
| `candidates[]` | Alternate candidates evaluated during retries or `Auto` language routing. |
| `quality` | `OcrQualityReport` (`detected_script`, `char_count`, `unknown_token_count`, `replacement_char_count`, `truncated`, `repetition_detected`, `potential_hallucination`, `retry_attempts`, `requires_review`, `review_reasons[]`). |
| `reading_order_index` | Upstream reading order preserved from Task 004. |
| `processing_ms` | Measured per-region wall-clock duration in milliseconds. |
| `error` / `skip_reason` | Optional structured explanation when `status` is `failed` or `skipped`. |

## 4. Minimal Example Excerpt

```json
{
  "schema_version": 1,
  "language": {
    "requested": "english",
    "effective": "english",
    "series_hint": null,
    "page_hint": null
  },
  "regions": [
    {
      "ocr_region_id": "ocr-0001",
      "source_detection_id": "region-0003",
      "source_segmentation_id": "region-0003",
      "parent_bubble_id": "region-0001",
      "source_class": "text_in_bubble",
      "status": "recognized",
      "raw_text": "WATCH OUT!\nHE IS COMING!",
      "normalized_text": "WATCH OUT!\nHE IS COMING!",
      "has_line_boxes": true,
      "confidence": 0.996,
      "confidence_kind": "ctc_non_blank_mean_probability",
      "quality": {
        "detected_script": "latin",
        "requires_review": false,
        "review_reasons": []
      }
    }
  ]
}
```
