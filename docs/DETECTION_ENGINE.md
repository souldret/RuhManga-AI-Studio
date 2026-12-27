# RT-DETR Detection Engine — RuhManga AI Studio

This document describes the manga, manhwa, and manhua text & speech bubble detection engine (`ruhmanga-detection`) implemented in **Task 004**.

## 1. Upstream Model & Verified Contract

Primary reference model: **`comic-text-bubble-rtdetr-v2-fp32`** (`ogkalu/comic-text-and-bubble-detector`, revision `4269a0e53d40419f4746e8b3e30ae7faef3a26c6`, `Apache-2.0`).

- **Architecture**: RT-DETR-v2 (`r50vd` backbone, ~42.9M params, ONNX IR 8, opset 18)
- **Inputs** (empirically verified via `ruhmanga inference inspect` and Python ONNX Runtime reference):
  - `images`: `Float32`, `[N, 3, 640, 640]`, `RGB`, `NCHW`, pixel values scaled to `[0.0, 1.0]` (`x / 255.0`), **no** ImageNet mean/std normalization.
  - `orig_target_sizes`: `Int64`, `[N, 2]`, verified **`[width, height]`** axis order (verified empirically on non-square `800 × 1200` comic pages; passing `[height, width]` distorts boxes past image width).
- **Outputs**:
  - `labels`: `Int64`, `[N, 300]` (`0 = bubble`, `1 = text_bubble`, `2 = text_free`).
  - `boxes`: `Float32`, `[N, 300, 4]` in **`xyxy` pixel coordinates already scaled to `orig_target_sizes`** (no double scaling; no `cxcywh` conversion).
  - `scores`: `Float32`, `[N, 300]` confidence scores already in `[0.0, 1.0]` (no extra sigmoid/softmax).

## 2. Preprocessing Rules

1. **Direct Exact Resize (No Letterbox)**: Upstream `preprocessor_config.json` sets `do_resize = true` (`640 × 640`), `do_pad = false`, `resample = 2` (Bilinear), `do_rescale = true` (`1/255.0`), `do_normalize = false`. Applying letterbox padding would diverge from training preprocessing and is intentionally **not** used for RT-DETR-v2.
2. **Color & Alpha Policy**:
   - `Rgb8`: used directly.
   - `Grayscale8`: expanded to 3-channel RGB (`L -> [L, L, L]`).
   - `Rgba8`: composited deterministically over an opaque white `[255, 255, 255]` background (matching comic/manga paper) rather than silently dropping alpha.
3. **Tile vs. Full-Image Target Sizes**: During tiled inference, `orig_target_sizes` receives the **tile's** `[tile_width, tile_height]`, never the full webtoon dimensions. Decoded boxes are then translated into full-image coordinates via `SpatialTransform::translation(tile.source_rect.x0, tile.source_rect.y0)` from `ruhmanga-image`.

## 3. Session Reuse & Execution Provider Policy

- `RtdetrDetector::load` verifies the model via `ModelStorage::resolve_verified_primary_path`, initializes ONNX Runtime once, and builds a single reusable `InferenceSession`.
- Every `DetectionResult` produced in Task 005+ includes `image.source_fingerprint` (`SHA-256` of canonical decoded geometry + pixels via `compute_image_fingerprint`), allowing downstream `ruhmanga-segmentation` to prevent image/JSON mismatches even when two images share identical dimensions.
- Repeated images and all tiles within a long webtoon reuse the **same** `InferenceSession` (zero per-tile reloads).
- **CPU (`--device cpu`)**: Uses `CPUExecutionProvider`; verified end-to-end across standard pages and `1080 × 50,000` webtoons.
- **Strict CUDA (`--device cuda`)**: Enforces `session.disable_cpu_ep_fallback = "1"`. On hosts lacking **cuDNN 9 (`cudnn64_9.dll`)**—or when RT-DETR shape ops assign nodes to CPU EP—strict CUDA returns an explicit non-zero error and **never** silently falls back to CPU.
- **Auto (`--device auto`)**: Attempts strict CUDA first; if unavailable or rejected, logs a `WARN`, records `fallback_reason` in `DetectionResult.execution.fallback_reason`, and executes cleanly on `CPUExecutionProvider`.

## 4. Postprocessing & Query Saturation

For each of the 300 RT-DETR queries:
- Validates output tensor ranks and batch alignment (`labels [1, Q]`, `boxes [1, Q, 4]`, `scores [1, Q]`).
- Rejects `NaN`/`Infinity` coordinates or scores, inverted/zero-area boxes, unknown class IDs (counted in `unknown_class_rejected`), and regions smaller than `min_region_width_px` / `min_region_height_px` (default `4.0 × 4.0 px`).
- Clips surviving coordinates cleanly to `[0, W] × [0, H]`.
- Applies per-class thresholds (`bubble = 0.30`, `text_in_bubble = 0.30`, `free_text = 0.30` by default) and optional `review_floor` (`0.20`) so borderline detections (`0.20..0.30`) are preserved with `review_required = true` instead of silently vanishing.
- Tracks `max_queries_hit_tiles`: warns when a tile reaches near-saturation (`>= 90%` of `300` queries) so dense pages can be tiled more finely.

## 5. Long Webtoon Tiling & Cross-Tile Deduplication

### Adaptive `DetectionTileMode::Auto`
Auto mode never relies on pixel count alone. It selects:
- **`FullImage`**: standard manga/comic pages where `height / width <= 2.5` and `max(width, height) <= 2560`.
- **`VerticalTiles`**: tall manhwa/webtoon strips where `height > tile_height` or aspect ratio `height / width > 2.5` (e.g., `1080 × 6000` -> 4 tiles with `tile_height = 2048`, `overlap_y = 256`, stride `1792`; `1080 × 50000` -> 28 tiles).
- **`GridTiles`**: wide oversized spreads exceeding both `tile_width` and `tile_height`.

Tiles are extracted **one at a time** using `ImageBuffer::crop` from `ruhmanga-image`, keeping peak memory bounded even on `1080 × 50,000` strips.

### Tile-Edge-Aware Cross-Tile Deduplication
Naive global NMS fails on comic detection because:
1. A `TextInBubble` box naturally sits **inside** a `Bubble` box — deduplication is strictly **class-aware** (never suppresses `TextInBubble` against `Bubble` or `FreeText`).
2. A bubble near an internal tile boundary is truncated in tile `i` (higher confidence on the half-cut fragment is possible) while fully intact in tile `i+1`.
   - `deduplicate_cross_tile` checks internal tile edges (`tile_edge_margin_px = 6.0`).
   - When an interior (non-clipped) box overlaps a tile-edge-clipped partial from another tile (`IoU >= 0.50` or `IoS >= 0.75`), the complete interior box wins regardless of small score differences.
   - When *both* boxes touch complementary internal seams of adjacent tiles (a tall bubble spanning the seam), their boxes are merged deterministically into their enclosing union (`merged_partial_detections` incremented).
   - Same-tile distinct neighbors are preserved unless nearly identical (`IoU >= 0.85`).

## 6. Bubble-Text Association & Reading Order

### Bubble-Text Association (`association.rs`)
- Associates `DetectionClass::TextInBubble` regions to their enclosing `DetectionClass::Bubble` via containment ratio (`intersection_area / text_area`), center-inside tie-breaking, and tightest-bubble area preference for nested/adjacent bubbles.
- `DetectionClass::FreeText` regions are intentionally never forced into bubbles (`parent_bubble_id = None`).
- Unmatched `TextInBubble` regions are kept as orphans with `review_required = true` and `review_reasons = ["orphan_text_in_bubble"]`.
- Near-tied competing parent bubbles flag `review_required = true` (`"ambiguous_bubble_association"`).

### Geometric Reading Order (`reading_order.rs`)
Assigns deterministic `reading_order_index` (`0, 1, 2, ...`) to all text regions (`TextInBubble` and `FreeText`, using parent bubble geometry for stability when present):
- `Webtoon` (vertical top-to-bottom bands, left-to-right within band)
- `MangaRtl` (top-to-bottom bands, right-to-left within band)
- `ComicLtr` (top-to-bottom bands, left-to-right within band)
- `TopToBottom`, `LeftToRight`, `RightToLeft`

> **Limitation**: Reading order in Task 004 is purely geometric. Complex multi-column manga panel layouts without explicit panel segmentation may require manual reordering or panel-aware ordering in a future phase.

## 7. Pure-Rust Debug Overlay Rendering

`render_detection_overlay` draws non-destructive visual previews without modifying the source image:
- **Bubble**: Blue (`[30, 144, 255]`)
- **TextInBubble**: Green (`[34, 197, 94]`)
- **FreeText**: Orange (`[249, 115, 22]`)
- **Review Required**: Magenta (`[217, 70, 239]`)
- Optional `--draw-tiles` dashed cyan tile seams and `--draw-links` yellow parent-bubble center links.
- Compact built-in 5×7 bitmap labels draw class prefix, reading order index, and confidence percentage with zero external font dependencies.

## 8. CLI Usage Examples

```powershell
# Run detection on a standard manga page (RTL reading order + overlay preview)
ruhmanga detect --input page.png --output page.det.json --overlay page.overlay.png --reading-order manga-rtl --device cpu

# Run detection on a long webtoon strip with tile seams drawn
ruhmanga detect --input webtoon.png --output webtoon.det.json --overlay webtoon.overlay.png --draw-tiles --draw-links --reading-order webtoon --device auto

# Run built-in detection self-test (blank page + synthetic comic + JSON round-trip + overlay)
ruhmanga detection self-test --device cpu
ruhmanga detection self-test --device auto
ruhmanga detection self-test --device cuda
```
