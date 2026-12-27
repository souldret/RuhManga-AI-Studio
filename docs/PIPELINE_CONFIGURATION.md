# Pipeline Configuration — RuhManga AI Studio

`PipelineConfig` (`crates/pipeline/src/config.rs`, `schema_version = 1`) provides a single, serializable, versioned configuration object driving all nine pipeline stages.

## 1. Presets (`PipelinePreset`)

| Setting | `Fast` | `Balanced` (Default) | `Accurate` |
|---------|--------|----------------------|------------|
| Detection model | `comic-text-bubble-rtdetr-v2-fp32` | `comic-text-bubble-rtdetr-v2-fp32` | `comic-text-bubble-rtdetr-v2-fp32` |
| Segmentation model | `comic-text-mask-fp32` | `comic-text-mask-fp32` | `comic-text-mask-fp32` |
| Segmentation refinement | `MaskPreset::Conservative` | `MaskPreset::Balanced` | `MaskPreset::Balanced` |
| OCR preset & max retries | `OcrPreset::Fast` (`0` retries) | `OcrPreset::Balanced` (`1` retry) | `OcrPreset::Accurate` (`2` retries) |
| Translation model | `hy-mt3-1.8b-q4-k-m` (`1.26 GiB`) | `hy-mt3-7b-q4-k-m` (`4.79 GiB`) | `hy-mt3-7b-q4-k-m` (`4.79 GiB`) |
| Translation preset & max retries | `TranslationPreset::Fast` (`1` retry) | `TranslationPreset::Balanced` (`2` retries) | `TranslationPreset::Accurate` (`3` retries) |
| Cleaner strategy & max retries | `CleaningMode::Auto` (`0` retries) | `CleaningMode::Auto` (`1` retry) | `CleaningMode::Auto` (`2` retries) |
| Typesetting layout retries | `1` | `2` | `3` |
| External cloud translation API | Disabled | Disabled | Disabled |

## 2. Configuration Precedence

Overrides apply deterministically in strict order:
1. Built-in preset defaults (`PipelineConfig::for_preset(preset)`)
2. Optional user JSON config file (`--config <path>`)
3. Explicit CLI/request overrides (`PipelineOverrides`: `--preset`, `--language`, `--profile`, `--glossary`, `--device`, `--font`, `--output-format`, `--no-cache`, `--debug`, `--overwrite`, `--failure-policy`)
4. `sync_downstream_engine_configs()` propagates top-level device, language, profile, cache, and debug flags cleanly into downstream stage configs before validation and hashing.

## 3. Failure Policies (`FailurePolicy`)

| Policy | Behavior |
|--------|----------|
| `PreserveAndReview` (Default) | Preserves original artwork for any region that fails OCR, translation, cleaning, or typesetting (rolling back its cleaning patch atomically), marks the job `CompletedWithReview` or `PartiallyCompleted`, and emits a valid non-corrupt final image. |
| `FailFast` | Aborts the pipeline immediately on the first fatal or non-recoverable stage failure without publishing a partial final image. |
| `BestEffortWithRollback` | Attempts all independent regions, rolls back failed layers atomically, and publishes only if all 5 technical validation invariants pass. |

## 4. Resource Budgets & Limits (`ResourceBudget`)

- `maximum_image_pixels`: defaults to `100,000,000` (supports `1080 × 50,000` long webtoons cleanly).
- `maximum_decoded_bytes`: defaults to `512 MiB`.
- `maximum_stage_retries`: bounded per-stage retry ceiling (`1` by default for transient/interrupted stage errors).
- `stale_lock_timeout_ms`: defaults to `1,800,000 ms` (30 minutes) for safe stale-lock recovery.

## 5. Output Formats & Safety

- `PipelineOutputFormat::{Png, Jpeg, WebpLossless}` (default: `Png`).
- `overwrite_output`: defaults to `false`. Refuses to overwrite an existing output file unless `--overwrite` is explicitly passed.
- **Hard Rule**: Output path may **never** resolve to the same file as `input_path`, even when `--overwrite` is enabled.

## 6. Secret Scrubbing Before Persistence

`PipelineConfig::scrubbed_for_persistence()` clears `translation.external_api.api_key_env_var` (and never stores raw API keys) before writing `jobs/<job_id>/config.json` or computing the canonical configuration hash (`effective_configuration_hash()`).
