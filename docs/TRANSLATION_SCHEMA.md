# Translation Output Schema (`schema_version = 1`) — RuhManga AI Studio

This document defines the versioned JSON schema (`TranslationResult`, `schema_version = 1`) emitted by `ruhmanga-translation` and `ruhmanga translate`.

## 1. Core Guarantees

- **Immutable Source Text**: Every `TranslationUnit` preserves `raw_source_text` and `effective_source_text` separately from `raw_translation`, `edited_translation`, and final `translated_text`. Source text is **never** overwritten.
- **Full Upstream Lineage**: Preserves `source.image_fingerprint_sha256`, `source_ocr_id`, `source_detection_id`, `source_segmentation_id`, `parent_bubble_id`, and `reading_order`.
- **Zero Silent Region Drops**: Skipped (`status = "skipped"`) and failed (`status = "failed"`) OCR regions remain explicitly represented in `regions[]`.
- **Downstream Safety Signal**: Each region's `quality.ready_for_downstream_typesetting` flag gives future Task 008+ cleaner/typesetter stages an advisory readiness indicator without overriding Task 008's final cleaning authorization policy.

## 2. Top-Level Structure

| Field | Description |
|-------|-------------|
| `schema_version` | Integer `1`; unsupported versions return `UnsupportedSchemaVersion`. |
| `source` | Optional `{ image_width, image_height, image_fingerprint_sha256, ocr_schema_version }` (present for OCR-derived translations, `null` for standalone `translate text`). |
| `source_language` / `target_language` | Resolved source language and target language (`turkish`). |
| `preset` / `profile` | `TranslationPreset` and `TranslationProfile` used. |
| `prompt_version` | Deterministic `v1-<12-hex-sha256>` hash of active prompt templates & profile text. |
| `glossary_identity` | Optional 64-hex SHA-256 hash of active glossary entries. |
| `generation_settings` | Exact `temperature`, `top_p`, `top_k`, `repetition_penalty`, `max_output_tokens`, `seed`. |
| `model` / `editor_model` | `TranslationModelSummary` (`id`, `revision`, `sha256`, `architecture`, `quantization`, `license`, `backend_kind`, `runtime_version`, `requested_device`, `effective_device`, `gpu_layers_offloaded`, `fallback_reason`, `capabilities`). |
| `statistics` | `total_input_regions`, `translated_regions`, `review_required_regions`, `skipped_regions`, `failed_regions`, `cache_hits`, `cache_misses`, `retries_executed`, `editor_passes_executed`, `missing_region_errors`, `duplicate_region_errors`, `number_mismatches`, `glossary_mismatches`, `total_tokens`. |
| `timing_ms` | `runtime_startup_ms`, `model_load_ms`, `context_and_glossary_ms`, `inference_ms`, `editing_ms`, `validation_ms`, `cache_lookup_ms`, `total_ms`. |
| `regions[]` | Ordered array of `TranslationUnit` records. |

## 3. Per-Region Record (`regions[]`)

- Identity: `translation_id` (`translation-0001`, ...), `source_ocr_id`, `source_detection_id`, `source_segmentation_id`, `parent_bubble_id`, `reading_order`.
- Text: `raw_source_text`, `effective_source_text`, `raw_translation`, `edited_translation`, `translated_text`, optional `compact_candidate`.
- Provenance: `model_id`, `model_revision`, `prompt_version`, `profile`, `context_region_ids[]`, `matched_glossary_terms[]`.
- Status & Quality: `status` (`success`, `review_required`, `skipped`, `failed`), `requires_review`, `quality` (`TranslationQualityReport`), `cache_hit`, `retry_history[]`, `token_usage`, `processing_ms`, optional `skip_reason`, optional `error`.

## Downstream Task 008 Cleaner Compatibility

- `ruhmanga-cleaner` reads `schema_version`, `source.{image_width, image_height, image_fingerprint_sha256}`, and `regions[]` (`translation_id`, `source_ocr_id`, `source_detection_id`, `source_segmentation_id`, `status`, `requires_review`, `translated_text`) without linking `ruhmanga-translation` or spawning `llama-server`.
- Regions with `status != "success"`, empty `translated_text`, or `requires_review == true` are automatically protected and preserved untouched by `ruhmanga-cleaner`.

## Downstream Task 009 Typesetting Compatibility

- `ruhmanga-typesetting` reads `TranslationResult` via its decoupled `TranslationTsInput` view (`schema_version = 1`, `source`, `regions[]`) without linking `ruhmanga-translation` or spawning `llama-server`.
- Each `TextLayer` preserves `translation_text` unmodified alongside cased `display_text` and full `source_translation_id` / `source_ocr_id` / `source_detection_id` lineage (see [TYPESETTING_SCHEMA.md](TYPESETTING_SCHEMA.md)).
