# Non-Destructive Layer System & Final Compositor

## 1. Canonical Layer Stack Order

Composition in `crates/editor/src/compositor.rs` always starts from the immutable original source image on disk and applies enabled layers bottom-to-top:

1. **`OriginalImage`** (Bottom, permanently visible & locked, read-only).
2. **`CleaningPatch`** (Region-local cleaned pixels composited strictly where the patch mask is non-zero and not protected).
3. **`ManualArtworkPatch`** (Non-destructive clone-stamp RGBA patches with opacity & protected-pixel enforcement).
4. **`TranslationText` & `ManualText`** (Authoritative `ruhmanga-typesetting` Cosmic Text + Swash + tiny-skia RGBA layers supporting full Turkish typography `ç, ğ, ı, İ, ö, ş, ü`, rotation, stroke, shadow, and opacity).

## 2. Transactional Cleaning Rollback & Pixel Integrity

Before final preview/export commits:
- Every auto-cleaning patch linked to a translation region is checked against its corresponding text layer; if text rendering failed or is missing while a cleaning patch would otherwise leave a blank hole, the cleaning patch is automatically rolled back (`rolled_back_cleaning_patches`) so original artwork/text is preserved.
- Bit-exact pixel integrity verification proves:
  - `source_file_unchanged == true` (SHA-256 re-check on original source image)
  - `outside_allowed_changed_pixels == 0`
  - `protected_pixels_changed == 0`
- Export refuses overwriting the original source file and writes atomically in lossless PNG (default), lossless WebP, or configured JPEG.
