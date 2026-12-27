# Pipeline Result & Manifest Schemas — RuhManga AI Studio

All persistent pipeline files carry `schema_version = 1` (`PIPELINE_SCHEMA_VERSION`) and serialize deterministically as UTF-8 JSON.

## 1. Job Manifest (`jobs/<job_id>/manifest.json`)

```json
{
  "schema_version": 1,
  "job_id": "job-1798312669650-a9395e69-001",
  "created_unix_ms": 1798312669650,
  "input_path": "outputs/task006_review/e2e_webtoon_korean/webtoon_1080x6000.png",
  "output_path": "outputs/task010_review/e2e_korean_webtoon/final.png",
  "source_file_sha256": "<64-hex SHA-256 of immutable source file>",
  "source_image_fingerprint": "<64-hex canonical decoded RGB/RGBA pixel SHA-256>",
  "image_width": 1080,
  "image_height": 6000,
  "effective_configuration_hash": "<64-hex SHA-256 of scrubbed PipelineConfig>"
}
```

## 2. Live Job State (`jobs/<job_id>/state.json`)

Tracks:
- `status`: one of 14 `JobStatus` states (`created`, `validating`, `planned`, `running`, `pause_requested`, `paused`, `cancel_requested`, `cancelled`, `completed`, `completed_with_review`, `partially_completed`, `failed`, `blocked`, `corrupted`)
- `stages`: map of `PipelineStage -> StageExecutionRecord` containing `status`, `invocation_count`, `cache_hit`, `cache_key`, `active_generation`, `checkpoint_id`, `model_identity`, `model_revision`, `runtime_identity`, `requested_device`, `effective_provider`, `fallback_reason`, `duration_ms`, `model_load_ms`, `checkpoint_write_ms`, `retry_count`, `output_verified`, `output_artifacts[]`, `manual_provenance`, and `last_error`
- `final_output_path` and `final_output_sha256` (populated only after `Finalize` commits atomically)
- `warnings[]` and structured `errors[]` (`PipelineErrorRecord`: `code`, `severity`, `retryable`, `stage`, `job_id`, `region_id`, `message`, `root_cause`, `suggested_recovery`)

## 3. Atomic Stage Checkpoint (`artifacts/<stage>/gen-XXXX/commit.json`)

```json
{
  "schema_version": 1,
  "checkpoint_id": "ckpt-detect-gen-0001",
  "stage": "detect",
  "generation": 1,
  "cache_key": "<64-hex dependency-scoped cache key>",
  "created_unix_ms": 1798312675905,
  "manual_provenance": false,
  "artifacts": [
    {
      "name": "result.json",
      "relative_path": "artifacts/detect/gen-0001/result.json",
      "sha256": "<64-hex SHA-256>",
      "size_bytes": 4812
    }
  ]
}
```

## 4. Final Technical Validation (`validation.json`)

```json
{
  "schema_version": 1,
  "passed": true,
  "source_image_fingerprint_verified": true,
  "original_source_file_unchanged": true,
  "final_dimensions_match": true,
  "final_format_valid": true,
  "region_id_consistency_ok": true,
  "invalid_region_mappings": 0,
  "missing_translation_content_in_committed_layers": 0,
  "unrendered_cleaned_regions": 0,
  "outside_allowed_changed_pixels": 0,
  "protected_pixels_changed": 0,
  "lossless_pixel_integrity_checked": true,
  "final_output_sha256": "<64-hex SHA-256>",
  "issues": []
}
```

## 5. Unified `PipelineResult` (Returned by `ruhmanga run --json` & `jobs resume --json`)

Combines `job_id`, `status`, `source_file_sha256`, `source_image_fingerprint`, `final_output_path`, `final_output_sha256`, `statistics` (`PipelineStatistics`, including `detected_text_coverage_percent` — explicitly measuring coverage over **detected** text regions, never claiming 100% over undetected artwork text), `validation`, `stages`, `regions` (unified cross-stage lineage per text region), `warnings`, and `errors`.
