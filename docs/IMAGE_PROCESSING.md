# Image Processing Engine — RuhManga AI Studio

This document specifies the runtime-independent image processing engine (`ruhmanga-image`) implemented in **Task 003**. `ruhmanga-image` has **zero** dependency on ONNX Runtime (`ort`), CUDA, Python, or OpenCV.

## 1. Supported Formats & Container Policies

| Format | Decode | Encode | Alpha Support | Notes |
|--------|--------|--------|---------------|-------|
| **PNG** | Supported (pure Rust `png`) | Lossless (`Fast` / `Default` / `Best`) | Yes (`Rgba8`) | Bit-exact pixel round-trip verified for `Rgb8`, `Rgba8`, `Grayscale8`. |
| **JPEG** | Supported (pure Rust `zune-jpeg`) | Lossy (configurable quality `1..=100`) | No (flattened over configurable RGB background, default white `[255, 255, 255]`) | Lossy format; pixel equality after encode is not expected. |
| **WebP** | Supported (pure Rust `image-webp`) | **Lossless only** (`WebPEncoder::new_lossless`) | Yes (`Rgba8`) | Bit-exact pixel round-trip verified for `Rgb8` and `Rgba8`. Lossy WebP encoding is **not** implemented. WebP specification caps dimensions at `16,383 × 16,383`. |

### Format Detection & Multi-Frame Rejection
- Input format is detected from **leading magic bytes**, never trusted solely from file extensions.
- **Animated PNG (APNG)** (`acTL` chunk) and **Animated WebP** (`VP8X` animation bit `0x02` / `ANIM` chunk) are explicitly rejected with `ImageError::UnsupportedAnimatedImage` rather than silently decoding only the first frame.
- **EXIF Orientation**: Read before decoding via `ImageDecoder::orientation()`, reported in `ImageMetadata`, and applied via `DynamicImage::apply_orientation()`. All post-decode coordinates are canonical post-orientation coordinates.
- **High Bit-Depth Sources (16-bit / 32F)**: Downconverted to canonical 8-bit formats (`Rgb8`, `Rgba8`, `Grayscale8`), explicitly flagged via `ImageMetadata::will_downconvert_to_8bit` / `DecodedImage::was_downconverted_to_8bit`, and logged via `tracing::warn!`.
- **Metadata Preservation Policy**: Lossless output preserves the decoded pixel buffer bit-for-bit, but does **not** guarantee verbatim preservation of original ICC profiles, EXIF tags, or ancillary chunks.

## 2. Canonical Image Buffer Structure

`ImageBuffer` stores tightly packed, row-major 8-bit pixels:

| `PixelFormat` | Channels | Order | Row Stride | Alpha Semantics |
|---------------|----------|-------|------------|-----------------|
| `Rgb8` | 3 | `R, G, B` | `width * 3` | None |
| `Rgba8` | 4 | `R, G, B, A` | `width * 4` | Straight (non-premultiplied) |
| `Grayscale8` | 1 | `L` | `width` | None |

- Zero-copy rectangular sub-regions are accessed via `ImageView<'a>` without copying the full source image.
- Owned crops (`ImageBuffer::crop`) copy only the requested region and support both `CropBoundsPolicy::Strict` and `CropBoundsPolicy::Clamped`.

## 3. Safe File Persistence Policy

- Original source files are never overwritten (`source_path == output_path` is always rejected).
- Existing output paths are protected by default (`SaveOptions::overwrite = false`).
- Writes go to a sibling temporary file, flush and `sync_all()`, and atomically rename/swap (using a rollback-safe backup swap on Windows when `overwrite = true`). Failed writes automatically clean up temporary files.
- Full Unicode and Turkish paths (`ç, ğ, ı, İ, ö, ş, ü`) are supported via `Path` / `PathBuf`.

## 4. Memory & Safety Limits (`ImageLimits`)

All size, stride, offset, tile, and tensor byte calculations use checked arithmetic (`checked_mul` / `checked_add`).

| Limit | Default Value | Rationale |
|-------|---------------|-----------|
| `max_input_file_bytes` | `256 MiB` | Prevents reading extreme archives/blobs into memory. |
| `max_width` | `16,384 px` | Covers wide high-res spreads while bounding row allocations. |
| `max_height` | `100,000 px` | Supports long vertical webtoons (e.g., `1080 × 50,000`). |
| `max_total_pixels` | `100,000,000` (100 MP) | Accommodates `1080 × 50,000` (54 MP) while blocking decompression bombs. |
| `max_decoded_bytes` | `512 MiB` | Bounds decoded pixel buffer size on 16 GiB hosts. |
| `max_temporary_bytes` | `512 MiB` | Bounds tile/tensor working allocations. |
| `max_tile_count` | `512` | Prevents runaway tile generation from degenerate configs. |

> **Honesty Note**: `image::Limits` (`max_alloc`) is a best-effort decoder guard, and `MemoryEstimate` calculates logical buffer bytes—neither is a hard OS process-RSS limit. Full process memory isolation belongs to future worker processes. Also, `image-rs` decodes the full source image into RAM (true streaming partial decoding is not provided).

## 5. Resize, Letterbox & Interpolation

- Supported modes: `ResizeMode::Exact`, `ResizeMode::FitAspect`, `ResizeMode::Letterbox`.
- Supported interpolation kernels: `Nearest`, `Bilinear` (`Triangle`), `Bicubic` (`CatmullRom`), `Lanczos3`.
- `letterbox_resize` returns `ResizeResult` with `original_size`, `resized_size`, `target_size`, exact `actual_scale_x`, `actual_scale_y`, `Padding { left, right, top, bottom }`, and invertible `forward_transform` / `inverse_transform`.

## 6. Text Mask Operations (`MaskBuffer`)

- Convention: **`0` = preserve original pixel**, **`255` = replace/process pixel**.
- `MaskKind::Binary` strictly enforces `{0, 255}` values and rejects non-`Nearest` interpolation during resize.
- `MaskKind::Soft` supports `0..=255` linear alpha compositing (`((processed * m + original * (255 - m) + 127) / 255)`).
- Operations: `threshold`, `invert`, `crop`, `union`, `intersection`, `dilate` / `erode` (via `imageproc::morphology` with `Norm::LInf`), `coverage_ratio`, strict `validate_alignment` (never silently resizes mismatched masks), and `composite_with_mask` (bit-exact outside preservation for binary masks).

## 7. AI Tensor Preprocessing (`tensor.rs`)

- Runtime-independent `TensorBufferF32` and `TensorBufferU8` carrying `shape`, `data`, `layout`, `channel_order`, `image_size`, and optional `SpatialTransform`.
- Layouts: `TensorLayout::Nchw` (`[1, C, H, W]` / `[C, H, W]`) and `TensorLayout::Nhwc` (`[1, H, W, C]` / `[H, W, C]`).
- Channel orders: `Rgb`, `Bgr`, `Grayscale`.
- Alpha policies: `AlphaPolicy::Reject`, `Drop`, `CompositeOver { background }`.
- Normalization modes: `None`, `Scale01` (`0..1`), `ScaleNeg1Pos1` (`-1..1`), `MeanStd { mean, std }`, and `ScaleOffset { scale, offset }`.
- Validates channel-count matching, rejects `std <= 0.0`, rejects `NaN`/`Infinity`, and checks shape/byte overflows.
- Consumed directly by `ruhmanga-detection` (Task 004) with `ResizeMode::Exact` (`640 × 640`, `Interpolation::Bilinear`), `AlphaPolicy::CompositeOver { background: [255, 255, 255] }`, `ChannelOrder::Rgb`, `TensorLayout::Nchw`, and `Normalization::Scale01`.

## 8. CLI Usage Examples

```powershell
# Header inspection (without full decode)
ruhmanga image info --input sample.png
ruhmanga image info --input sample.png --json

# Letterbox resize to 640x640
ruhmanga image resize --input sample.png --output resized.png --width 640 --height 640 --mode letterbox

# Strict crop
ruhmanga image crop --input sample.png --output cropped.png --x 100 --y 200 --width 400 --height 300

# Lightweight tile plan (metadata only)
ruhmanga image tile-plan --input webtoon.png --tile-width 1080 --tile-height 2048 --overlap-y 256 --json

# Sequential tile extraction + manifest
ruhmanga image tile --input webtoon.png --output-dir tiles --tile-width 1080 --tile-height 2048 --overlap-y 256

# Deterministic stitching from validated manifest
ruhmanga image stitch --manifest tiles/manifest.json --output restored.png

# End-to-end runtime-independent self-test
ruhmanga image self-test
```
