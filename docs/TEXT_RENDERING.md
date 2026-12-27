# Pure-Rust Text Rendering & Pixel Integrity (`rendering.rs`)

## 1. Anti-Aliased Glyph Rasterization

`render_text_layer` produces a compact, region-local **straight-RGBA8** image (`RenderedTextLayer`) sized strictly to the region's ink bounds plus stroke/shadow/rotation padding (never allocating a full-page RGBA canvas per layer):

1. **Glyph Rasterization**: `cosmic_text::SwashCache::get_image` rasterizes each shaped glyph with subpixel-aligned placement (`SwashContent::Mask` / `SubpixelMask` / `Color`) into a local anti-aliased coverage buffer `[0..=255]`.
2. **Circular Euclidean Stroke**: When `style.stroke.enabled` and `width_px > 0`, `dilate_coverage_euclidean` computes a smooth isotropic circular distance-field stroke mask (eliminating stair-stepping / square corners on Turkish diacritics `İ`, `Ö`, `Ü`, `Ş`, `Ç`, `Ğ`).
3. **Separable Gaussian Drop Shadow**: When `style.shadow.enabled`, computes an offset shadow mask from `max(fill, stroke)` and applies horizontal + vertical Gaussian blur (`blur_radius_px`).
4. **Premultiplied Porter-Duff Layer Composition**: Composites `shadow -> stroke -> fill` in premultiplied RGBA space (`porter_duff_over_premul`) so semi-transparent anti-aliased edges never develop dark or white halo fringes.
5. **High-Quality Layer Rotation (`tiny-skia 0.12`)**: When `|rotation_degrees| > 0.05`, wraps the premultiplied buffer in `tiny_skia::Pixmap` and draws onto an expanded target `Pixmap` using `Transform::from_rotate_at` with `FilterQuality::Bilinear`.
6. **Unpremultiply & Tight Crop**: Converts premultiplied pixels cleanly to straight-RGBA8 and trims empty transparent border rows/columns before recording `page_rect` in full-page coordinates.

## 2. Single-Buffer Page Compositing

During final page assembly (`rollback.rs::compose_final_from_original`), the engine allocates ONE mutable pixel buffer cloned from the immutable original image:
1. Applies ONLY committed cleaning patches strictly inside each patch's binary mask (`apply_patch_strictly_into_slice`).
2. Composites visible committed text layers in deterministic `layer_order` via `composite_text_layer_into_slice` (exact Porter-Duff `source-over` onto `Rgb8`, `Rgba8`, or `Grayscale8`).
3. Marks every pixel modified by a committed cleaning patch OR a non-transparent text pixel (`alpha > 0`) in `allowed_mask`.

Eliminating per-layer full-canvas copies reduced `1080×50000` (65-layer) composition time from `6,857 ms` down to `263.86 ms` (**26× faster**).

## 3. Mandatory Bit-Exact Pixel Integrity Verification

`verify_typesetting_pixel_integrity(original, final_image, allowed_mask, protected_mask)` scans every pixel of the page:
- `outside_allowed_changed_pixels` **MUST equal `0`** (`integrity_passed == true`).
- `protected_pixels_changed` **MUST equal `0`** whenever a cleaner `protected_mask` is supplied.
- CLI command `ruhmanga typesetting verify --original ... --final ... --typesetting ...` reconstructs the exact allowed mask and verifies any saved `final.png` independently.
