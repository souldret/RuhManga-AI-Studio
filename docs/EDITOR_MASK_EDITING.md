# Pixel-Level Mask Editing, Protection & Clone Stamp

## 1. Effective Mask Algebra

Every editable region maintains four independent full-resolution binary planes (`Grayscale8`, `0`/`255`) clipped strictly to the region's local rectangle:

$$\text{effective} = ((\text{ai\_candidate} \cup \text{user\_added}) \setminus \text{user\_removed}) \setminus \text{protected}$$

- `protected` pixels ALWAYS win over removal pixels, preventing accidental erasure of line art, screentones, or speech-bubble borders.
- Any manual mask edit sets `cleaning_stale = true` on the region and marks existing cleaning patches for that region stale without silently deleting them.

## 2. Stroke & Selection Rasterization

- **Continuous Interpolation**: Freehand brush/eraser/protection strokes interpolate every segment at `<= max(0.5, radius * 0.35)` pixel spacing to prevent dotted gaps during fast pointer motion. Both `Round` and `Square` brush shapes are supported (`2–256 px`).
- **Deterministic Scanline Polygon**: Polygons are validated (`>= 3` finite vertices inside image bounds, non-degenerate area) and rasterized with an even-odd pixel-center (`x + 0.5, y + 0.5`) scanline algorithm.
- **Region-Bounded Inversion**: `InvertWithinRegion` operates strictly inside the region rectangle, never inverting an entire `50,000 px` webtoon.
- **Color-Coded RGBA Overlays**: Rendered by Rust (`render_editor_mask_overlay`): Red `(228, 76, 94)` = removal, Orange `(235, 162, 54)` = review-required removal, Green `(56, 189, 120)` = protected artwork.

## 3. Non-Destructive Clone Stamp (`crates/editor/src/clone_stamp.rs`)

- Samples strictly from an immutable source snapshot (`ImmutableOriginal` or pre-stroke `CommittedSnapshot`) — never feedback-sampling pixels painted during the same stroke.
- Writes a compact region-local RGBA8 artwork patch (`EditableArtworkPatch`) stored as a content-addressed PNG layer that can be toggled, locked, undone, or deleted independently.
- Protected pixels are strictly skipped unless `allow_protected_override = true` is explicitly passed.
