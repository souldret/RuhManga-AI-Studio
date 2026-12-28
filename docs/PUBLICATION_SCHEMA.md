# Publication Schema & SQLite Storage (`Migration 0006`)

## 1. SQLite Migration `0006_publication_pipeline.sql`

Schema version is incremented from **5** to **6** (`LATEST_SCHEMA_VERSION = 6`) via transactional migration with automatic pre-migration online backup:

| Table | Purpose |
|---|---|
| `publication_profiles` | Built-in and custom profiles (`revision`, `config_json`) |
| `publication_templates` | Seasonal branding templates (`category`, `revision`, `config_json`) |
| `publication_series_settings` | Series-specific default profile, template, and override patch (`FK -> series`) |
| `branding_assets` | Immutable revisioned branding assets (`asset_id`, `revision`, `asset_type`, `sha256`, `has_alpha`) |
| `publication_plans` | Versioned publication plans (`plan_id`, `revision`, `plan_fingerprint`, `masters_fingerprint`) |
| `publication_records` | Persistent publication history, statuses, checksums, output paths, and manifests |
| `publication_history_events` | Append-only milestone event log (`FK -> publication_records`) |
| `publication_checkpoints` | Per-output verified file checkpoints (`output_filename`, `sha256`, `size_bytes`) |
| `publication_asset_refs` | Referential tracking for in-use branding asset deletion protection |
| `publication_upload_attempts` | Idempotency keys, package checksums, and remote draft receipts (zero secrets stored) |

## 2. `PublicationManifest` (`schema_version = 1`)

Written alongside (never inside) clean site ZIP archives and folders as `<output>.publication-manifest.json`:

- Identity & linkage: `publication_id`, `plan_id`, `plan_revision`, `plan_fingerprint`, `series_id`, `chapter_id`, `batch_chapter_id`, `target = "ruhmanga.net"`.
- Readiness & review: `status`, `readiness`, `review_status`, `publication_ready`.
- Counts (strictly separated): `source_page_count`, `output_image_count`, `branding_image_count`.
- Full reproducibility: `encoder`, `optimization`, `resize`, `slicing`, `chapter_assets`, `watermark_summary`, `masters[]`, `pages[]`, `branding_assets[]`, `archive`, `folder`, `integrity` (`masters_verified_unchanged`, `originals_verified_unchanged`, `ai_pipeline_stages_executed = 0`).
