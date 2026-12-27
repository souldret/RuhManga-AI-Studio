# Spatial Coordinate System — RuhManga AI Studio

This document defines the canonical coordinate conventions and transform math shared by `ruhmanga-image` and all future detection, segmentation, OCR, inpainting, and typesetting modules.

## 1. Coordinate Conventions

- **Origin**: `(0, 0)` is the **top-left** corner of the post-EXIF-orientation canonical image.
- **X Axis**: Increases left to right (`0 .. width`).
- **Y Axis**: Increases top to bottom (`0 .. height`).
- **Dimensions (`ImageSize`)**: Strictly positive (`width > 0` and `height > 0`).
- **Post-EXIF Canonical Space**: Once EXIF orientation is applied on decode, all spatial coordinates belong to the oriented image. Raw unoriented file dimensions are retained solely for inspection diagnostics.

## 2. Rectangle Semantics (`PixelRect` & `FloatRect`)

- Rectangles use **half-open** intervals: `[x0, x1) × [y0, y1)`.
- Invariants: `x0 < x1`, `y0 < y1`, `width = x1 - x0 > 0`, `height = y1 - y0 > 0`.
- Right (`x1`) and bottom (`y1`) edges are **exclusive**: a full `1080 × 1920` image has bounding rect `[0, 1080) × [0, 1920)` and area `1080 × 1920 = 2,073,600` pixels.
- Adjacent half-open rectangles `[0, 100)` and `[100, 200)` touch cleanly with zero overlap and zero gap.

## 3. Coordinate Spaces

| Space | Origin & Range | Description |
|-------|----------------|-------------|
| **Original Image Space** | `[0, W) × [0, H)` | Canonical full-page coordinates after EXIF normalization. |
| **Tile-Local Space** | `[0, Tw) × [0, Th)` | Coordinates relative to a single tile's `source_rect` top-left `(tx0, ty0)`. |
| **Crop-Local Space** | `[0, Cw) × [0, Ch)` | Coordinates relative to an arbitrary crop rectangle's `(cx0, cy0)`. |
| **Resized Space** | `[0, Rw) × [0, Rh)` | Scaled coordinates after aspect-fit or exact resize. |
| **Letterboxed Model Space** | `[0, Mw) × [0, Mh)` | Padded model input canvas (`pad_left`, `pad_top` applied after scaling). |
| **Normalized Model Space** | `[0.0, 1.0] × [0.0, 1.0]` | Resolution-independent coordinates obtained via `SpatialTransform::normalize(model_size)`. |

## 4. Composable Affine Transforms (`SpatialTransform`)

Every spatial mapping is represented in `f64` as a separable 2D affine transform:

```text
x' = x * scale_x + offset_x
y' = y * scale_y + offset_y
```

### Composition (`a.then(b)`)
Applying `a` followed by `b` yields:

```text
scale_x  = a.scale_x * b.scale_x
scale_y  = a.scale_y * b.scale_y
offset_x = a.offset_x * b.scale_x + b.offset_x
offset_y = a.offset_y * b.scale_y + b.offset_y
```

### Exact Inverse (`t.inverse()`)
For non-zero finite scales:

```text
inv_scale_x  = 1.0 / scale_x
inv_scale_y  = 1.0 / scale_y
inv_offset_x = -offset_x / scale_x
inv_offset_y = -offset_y / scale_y
```

### Precision Policy
- Coordinates remain in `f64` across the entire forward/inverse pipeline (`Original -> Tile -> Resize -> Letterbox -> Model -> Inverse -> Original`) so intermediate integer truncation never accumulates systematic drift.
- Actual per-axis scales (`actual_scale_x = resized_w / orig_w`, `actual_scale_y = resized_h / orig_h`) are computed from the final integer resized dimensions to account for odd-dimension rounding differences between X and Y.

## 5. Rasterization Rounding Policy (`RoundingPolicy`)

When converting a `FloatRect` back to an integer `PixelRect` via `rasterize_float_rect`:

| Policy | `x0, y0` | `x1, y1` | Intended Use |
|--------|----------|----------|--------------|
| `Outward` | `floor` | `ceil` | Default for detection boxes / text crops so boundary glyph pixels are never clipped. |
| `Round` | `round` | `round` | Nearest-pixel alignment. |
| `Floor` | `floor` | `floor` | Conservative lower truncation. |
| `Ceil` | `ceil` | `ceil` | Upper ceiling alignment. |

Bounds checking then applies either `CropBoundsPolicy::Strict` (error if out of bounds) or `CropBoundsPolicy::Clamped` (intersect with `[0, W) × [0, H)`).

## 6. Worked Examples

### Example A — Letterbox (`1080 × 1920` -> `640 × 640`)
- Aspect fit: `scale = min(640/1080, 640/1920) = 1/3` -> `resized = 360 × 640`.
- Padding: `pad_left = 140`, `pad_right = 140`, `pad_top = 0`, `pad_bottom = 0`.
- `actual_scale_x = 360.0 / 1080.0`, `actual_scale_y = 640.0 / 1920.0`.
- Forward: `model_x = orig_x * (1/3) + 140`, `model_y = orig_y * (1/3)`.
- Inverse: `orig_x = (model_x - 140) * 3`, `orig_y = model_y * 3`.
- A model detection `[140, 500) × [0, 640)` maps back to `[0, 1080) × [0, 1920)` with `< 1e-9` error.

### Example B — Vertical Tile + Letterbox Chain
- Tile origin in original webtoon: `(0, 4096)`.
- `orig_to_tile = SpatialTransform::into_crop_local(0, 4096)` (`offset_y = -4096`).
- A local detection at `(120, 240)` maps via `orig_to_tile.inverse()` directly to `(120, 4336)` in original coordinates.
- Composing `orig_to_model = orig_to_tile.then(letterbox.forward_transform)` lets `orig_to_model.inverse()` convert model detections directly back to full-webtoon coordinates in one step.

### Example C — RT-DETR-v2 Direct Stretch + Tile Translation (Task 004)
- `ogkalu/comic-text-and-bubble-detector` uses direct `640 × 640` bilinear stretch (`ResizeMode::Exact`, no letterbox) and receives `orig_target_sizes = [tile_width, tile_height]`.
- Because the ONNX graph already rescales output `boxes` (`xyxy`) to `orig_target_sizes`, `ruhmanga-detection` does **not** double-scale; for tiled webtoons it applies only `SpatialTransform::translation(tile.source_rect.x0, tile.source_rect.y0)` to map tile-local boxes into canonical full-webtoon space.
