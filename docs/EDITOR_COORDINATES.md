# Editor Coordinate System & Long-Webtoon Viewport Culling

## 1. Canonical Coordinate Spaces

Implemented identically in `crates/editor/src/coordinates.rs` and `apps/desktop/src/features/editor/utils/coordinates.ts`:

1. **`OriginalImage` (Canonical Authority)**: `0..image_width`, `0..image_height` in original full-resolution pixels. Every persisted bbox, mask rect, polygon vertex, clone source/target, cleaning patch, and text layer uses `OriginalImage` coordinates.
2. **`RegionLocal` / `MaskLocal`**: Offset by `(rect.x0, rect.y0)` relative to `OriginalImage`.
3. **`Preview`**: Bounded downscaled PNG (`scale_factor = preview_width / source_width`), mapped transparently onto `OriginalImage` dimensions inside Konva `<Stage>`.
4. **`Viewport` / `Screen`**: CSS pixels relative to the Konva `<Stage>` container (`screen = original * scale + offset`). `window.devicePixelRatio` is handled internally by Konva backing canvas and is NEVER double-applied to coordinate transforms.

## 2. Zoom, Pan & Transformer Normalization

- **Cursor-Centered Zoom**: `zoomAroundScreenPoint` anchors the exact `OriginalImage` pixel under the cursor across `8%–800%` zoom.
- **Konva `<Transformer>` Scale Reset**: On `onTransformEnd`, `node.scaleX(1)` and `node.scaleY(1)` are reset immediately and the scaled width/height/rotation are committed as canonical `TsRect` bounds + `rotation_degrees` to Rust (`UpdateTextLayer`), triggering crisp Cosmic Text re-rasterization rather than stretching a bitmap.

## 3. Long-Webtoon Viewport Tile Culling

For tall webtoons (`height >= 3200 px`), `computeVisibleTiles` computes only the `1080×1024` horizontal strips intersecting the active viewport (typically `1–4` tiles even on a `1080×30,000` webtoon) and requests only those bounded tiles from Rust `compose_editor_tile`.
