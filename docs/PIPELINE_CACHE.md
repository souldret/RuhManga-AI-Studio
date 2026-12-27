# Pipeline Stage Cache — RuhManga AI Studio

`PipelineStageCache` (`crates/pipeline/src/cache.rs`) stores verified, dependency-scoped stage outputs across jobs under `<jobs_dir>/cache/<stage>/<cache_key>/`, enabling near-instant repeat runs and partial re-runs without risking stale results.

## 1. Dependency-Scoped Cache Key Formula

Each cacheable AI stage (`Detect`, `Segment`, `Recognize`, `Translate`, `Clean`, `Typeset`) computes a deterministic 64-hex SHA-256 `CacheKey` over:
- `PIPELINE_SCHEMA_VERSION` (`1`) and `stage` name
- `source_image_fingerprint` (canonical decoded pixel SHA-256)
- `stage_config_json` (canonical secret-scrubbed JSON of that stage's effective configuration)
- `model_identity` & `model_revision` (pinned manifest revision; `font_identity` for `Typeset`)
- `upstream_keys`: sorted map of `(upstream_stage -> upstream_cache_key)` for every direct dependency in `DependencyGraph`

Because every downstream key incorporates its upstream keys, any change to an upstream model revision, preprocessing threshold, language, glossary, or manual override automatically cascades to a clean cache miss for affected downstream stages while leaving unrelated upstream stages cached.

## 2. Atomic Cache Write & Integrity Verification

- `put_stage_dir` copies the entire committed stage generation directory into a sibling temporary directory (`<key>.tmp.<pid>.<ns>`), generates a SHA-256 manifest (`cache_entry.json` listing every file's relative path, size, and SHA-256), writes it atomically, and renames into `<cache_root>/<stage>/<key>/`.
- `try_restore_into` verifies `cache_entry.json`, checks every relative path with `validate_safe_relative_path`, re-hashes every cached file against its recorded SHA-256 digest, and only restores on 100% integrity match. Any corrupted or truncated cache entry is treated safely as a cache miss and never aborts the job.

## 3. Bypass & Manual Provenance Rules

- `--no-cache` (`PipelineConfig::cache_enabled = false`) bypasses cache lookups completely and executes all stages freshly.
- Stages marked with `manual_provenance = true` (e.g., after `ruhmanga jobs edit-translation` or `apply_manual_ocr_edit`) are **never** overwritten by a cached AI generation during `resume`.
- Note on `--debug` flag: enabling `--debug` sets `generate_debug_artifacts = true` on `Segment`, `Recognize`, `Clean`, and `Typeset`, which is included in their stage configuration hash so debug and non-debug cache entries stay cleanly separated.

## 4. Measured Real-Model Cache Speedups

Measured on Windows 11 x64 (`AMD Ryzen 5 5500`, `RTX 3060 12 GiB`, `--release`):

| Page & Preset | Cold Run (CLI Wall) | Warm 6/6 Cache Hit (CLI Wall / Engine Wall) | Speedup | Validation Passed |
|---------------|---------------------|---------------------------------------------|---------|-------------------|
| English Manga `800×1200` (`Fast`, LaMa AI) | `28,076.79 ms` | **`608 ms`** / `551.65 ms` (`6/6` cache hits) | **`46.2×`** | `true` (`0` outside diffs) |
| Korean Webtoon `1080×6000` (`Balanced`, Hy-MT3-7B CUDA) | `22,414.19 ms` | **`897 ms`** / `813.95 ms` (`6/6` cache hits) | **`25.0×`** | `true` (`0` outside diffs) |
