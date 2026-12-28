# Branding Asset Management

## 1. Supported Categories

`AssetType` supports: `watermark`, `chapter_end`, `chapter_start`, `logo`, `credit_page`, `seasonal_asset`, `translator_credits`, `editor_credits`, `announcement`.

## 2. Import & Validation Rules

- **Magic-Byte Verification**: Every imported file is decoded through `ruhmanga-image` regardless of file extension (max 64 MiB). Invalid or truncated files are rejected.
- **Alpha Transparency**: RGBA images with any pixel `alpha < 255` are recorded with `has_alpha = true` and stored losslessly as original bytes under `<workspace>/publication/assets/<asset_id>/r<rev>.<ext>`.
- **SHA-256 Deduplication & Revisioning**: Re-importing identical bytes under the same `AssetType` returns `duplicate = true` referencing the existing asset. Supplying an `existing_asset_id` creates an immutable next revision (`r2`, `r3`, ...) so older publications remain reproducible.
- **Path Traversal Guard**: `resolve_safe_storage_path` rejects absolute paths, `..`, and non-normal components.
- **In-Use Deletion Protection**: `remove_branding_asset` checks `publication_profiles`, `publication_templates`, and `publication_asset_refs`. Referenced assets return `PublicationError::AssetInUse` and cannot be deleted while referenced.
- **Integrity Reload**: Loading an asset during preview or preparation re-computes SHA-256 and fails fast on disk corruption.
