# Image Optimization & Manga Quality Validation

## 1. Real Encoders Used

No lossy quality modes are ever faked on lossless-only encoders:

| Format | Encoder Backend | Lossless | Lossy | Alpha Support | Max Dimension |
|---|---|---|---|---|---|
| **WebP** | `webp 0.3.1` (`libwebp-sys 0.9.6`, BSD-3-Clause) | Yes (`encode_lossless()`) | Yes (`encode(quality)` 1..=100) | Yes (RGBA8) | `16,383 × 16,383` |
| **PNG** | `image 0.25.10` / `png 0.18.1` (`Adaptive` filter, `Fast`/`Default`/`Best`) | Yes | Rejected (`InvalidConfig`) | Yes (RGBA8) | `100,000 × 100,000` |
| **JPEG** | `image 0.25.10` (`JpegEncoder`, quality 1..=100) | Rejected (`InvalidConfig`) | Yes | Flattened onto `jpeg_background_rgb` | `65,500 × 65,500` |

Note: `image 0.25.10` `JpegEncoder` does not expose configurable chroma subsampling; this is recorded honestly in `EncoderIdentity::jpeg_chroma_subsampling_configurable = false`.

## 2. Adaptive Compression & Size Search

`optimize_image` supports `FixedQuality`, `TargetFileSize`, `MaximumFileSize`, `QualityFirst`, and `AdaptiveByContent`:
- Bounded binary search between `min_quality` and `quality`, capped at `max_encode_attempts` (`1..=10`).
- **Strict Size Limit**: When `strict_max_file_size = true` and `MaximumFileSize` cannot be met above `min_quality`, encoding fails cleanly with `PublicationError::SizeLimitUnsatisfied`.
- **Adaptive Quality-Risk Fallback**: In `Adaptive` WebP mode, if the chosen lossy candidate triggers quality review warnings, a true **lossless WebP** candidate (`force_lossless = true`) is evaluated and selected if within the size limit.

## 3. Manga-Specific Quality Validation

Every encoded output is decoded back via `ruhmanga_image::decode_image_bytes` and evaluated by `quality::evaluate_quality`:
- Container format matches requested format (`format_matches`).
- Dimensions match pre-encode dimensions (`dimensions_preserved`).
- Lossless outputs undergo exact pixel equality verification (`lossless_exact == Some(true)`).
- Lossy outputs compute full-page PSNR & windowed 8×8 SSIM, separate **text-region** PSNR/SSIM across protected text rectangles, and **high-edge-density** PSNR/SSIM.
- Metric limitations are stated explicitly: PSNR and SSIM are engineering metrics and do not guarantee perceived Turkish text legibility on their own.
