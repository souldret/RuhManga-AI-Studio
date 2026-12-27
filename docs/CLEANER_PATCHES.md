# Non-Destructive Cleaning Patches — RuhManga AI Studio

`crates/cleaner/src/patches.rs` provides the core reversible patch layer that future visual editors (Task 009+) will build upon without ever mutating original source images or storing full-page copies per region.

---

## 1. Storage Layout

When `save_patches = true` (default), each cleaned region writes only its bounded crop and matching binary mask inside `--output-dir`:

```text
cleaning/
├── cleaned.png                  # Lossless composite page
├── effective-mask.png           # Final page-level effective cleaning mask
├── authorized-mask.png          # Raw authorized union before protection subtraction
├── protected-mask.png           # Union of protected/unauthorized regions
├── result.json                  # Versioned CleanerResult schema v1
├── patches/
│   └── cleaning-0001.png        # Region-local cleaned crop PNG (only crop_w x crop_h)
└── masks/
    └── cleaning-0001.png        # Region-local binary mask PNG (0=preserve, 255=replace)
```

---

## 2. Metadata & Path Security

Each `CleaningPatchMetadata` records:
- `patch_id`, `source_image_fingerprint`, `source_region_ids`
- `origin_x`, `origin_y`, `width`, `height`
- Relative `cleaned_pixel_asset` and `mask_asset` (validated against absolute paths, drive prefixes, `..` traversal, and symlink escape via `std::fs::canonicalize`)
- `selected_strategy`, optional `model_id` / `model_revision`, `configuration_hash`, and `quality_status`.

---

## 3. Deterministic Composition, Exclusion & Original Restoration

`recompose_from_saved_patches(original, base_dir, patches, excluded_patch_ids)`:
1. Verifies `patch.source_image_fingerprint == compute_image_fingerprint(original)` before applying any patch.
2. Applies remaining patches in deterministic order strictly where `patch_mask == 255`, preserving outside pixels and RGBA alpha bit-for-bit.
3. Excluding a single `patch_id` restores the exact original source pixels under that region without disturbing unrelated patches; excluding all patches reproduces `original.as_bytes()` byte-for-byte.
4. Verified automatically in `non_destructive_patches_support_exclusion_original_restoration_and_path_traversal_rejection`.
5. **Task 009 Transactional Rollback Consumer**: `ruhmanga-typesetting` consumes these exact region-local patches (`patches/*.png` + `masks/*.png`) inside `rollback.rs::plan_cleaning_transactions` and `compose_final_from_original`. Any overlapping or shared patch group whose text layer fails layout/rendering is atomically excluded during composition from the immutable original image, guaranteeing zero empty auto-cleaned bubbles (see [TYPESETTING_ROLLBACK.md](TYPESETTING_ROLLBACK.md)).
