# Visual Quality Verification (Cleaner, Typesetting & Compression)

## Exact Pixel Integrity (`cleaner.pixel_integrity`)
- Hard law: `outside_mask_changed == 0` and `protected_pixels_changed == 0`.
- Evaluated via exact byte-level comparison on lossless aligned crops — NEVER approximated by global PSNR or SSIM.
- Violations automatically emit a color-coded **Pixel Difference Heatmap PNG** (`diff_heatmap_<region_id>.png`) highlighting unauthorized/protected pixel modifications in bright red (`#FF1C1C`) and authorized inside-mask changes in cyan/blue.

## Residual Source Text & Seam Risk
- Residual source text analysis (`cleaner.residual_source_text`) runs strictly on the **cleaned image BEFORE Turkish text rendering** so Turkish glyphs are never confused with leftover source strokes.
- Seam discontinuity and color-shift checks (`cleaner.artwork_seam_risk`) reuse Task 008's `evaluate_region_cleaning_quality` and are tagged `HeuristicSuspicion` (never claiming guaranteed aesthetic restoration on complex screentone/line art).

## Authoritative Rust Typesetting & Contrast (`typesetting.*`)
- Uses real Rust `cosmic-text` layout shaping and `FontManager` `cmap` queries (`ruhmanga-typesetting`) — NEVER relies on browser JavaScript canvas metrics.
- Catches missing text layers on cleaned regions (enforcing Task 009's transactional rollback rule: erased source text + unrendered Turkish text = `Critical` `DeterministicViolation`).
- Detects overflow/clipping, missing Turkish glyphs, font fallback, tiny unreadable font sizes (`< 11 px`), excessive letter spacing, invalid rotation, and pairwise layer collisions **including stroke width and drop-shadow bounds**.
- Evaluates local ink-surround WCAG luminance contrast around the text bounding ring (`6 px` margin), never averaging the whole page. Explicitly labeled as an engineering heuristic, not a guarantee of human perceived legibility.

## Compression Quality (`publication.compression_quality`)
- Reuses Task 016's `ruhmanga_publication::quality::evaluate_quality`:
  - **Lossless** (PNG / Lossless WebP): requires exact pixel equality and alpha preservation.
  - **Lossy** (Lossy WebP / JPEG): evaluates full-page, protected text-region, and high-edge-density `8x8` windowed SSIM & PSNR separately.
