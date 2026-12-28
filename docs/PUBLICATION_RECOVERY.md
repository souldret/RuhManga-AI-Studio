# Publication Cache, Atomic Export & Recovery

## 1. Cache Identity & Selective Invalidation

Each `PublicationPlan` computes a deterministic SHA-256 `plan_fingerprint` over:
- `PUBLICATION_ENGINE_VERSION`
- Canonical resolved `PublicationProfileConfig` hash
- `masters_fingerprint` (all `task_id`, `page_order`, live disk `master_sha256`, and `editor_revision`)
- Pinned `branding_assets` (`asset_id`, `revision`, `sha256`)
- `EncoderIdentity`

Rules:
- Changing watermark, branding asset revision, format, quality, or slicing changes `plan_fingerprint` and rebuilds from clean Translated Masters without re-running AI stages.
- Updating a page in Task 013 Editor bumps `editor_revision` and `master_sha256`; `mark_stale_publications_for_chapter` marks prior publications `stale` so stale exports are clearly flagged.
- Re-running with `reuse_existing = true` and an identical verified `plan_fingerprint` reuses the verified generation directly (`reused_existing = true`).

## 2. Per-Page Checkpointing & Interrupted Recovery

During `prepare_publication`:
1. Each output image is encoded, decode-verified, written atomically into `<staging_dir>/images/<filename>`, and recorded in `publication_checkpoints` with its exact SHA-256.
2. Cooperative cancellation (`cancel_publication`) or controlled interruption transitions the record to `cancelled` or `interrupted` while preserving completed checkpoints.
3. `resume_publication(publication_id)` reloads the persisted plan, verifies each checkpointed staging file's SHA-256 on disk, skips already-valid outputs, processes remaining outputs, and atomically commits `<staging_dir>` -> `<generations_dir>/<publication_id>`.

## 3. Atomic Export & Post-Write Verification

- **Folder Export**: Writes all verified images to a sibling staging directory, swaps atomically into destination, and writes `<folder>.publication-manifest.json` outside the image directory.
- **ZIP Export**: Writes image files ONLY into a temporary `.tmp` archive (`Stored` default / `Deflate` optional), reopens it via `verify_zip_against_manifest` (checking entry count, exact filename order, SHA-256, decoded image format, and dimensions), then renames atomically into the final `.zip` and writes `<zip>.publication-manifest.json` outside the ZIP.
