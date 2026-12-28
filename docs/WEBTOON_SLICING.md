# Long Webtoon Slicing & Optional Vertical Merging

## 1. Slicing Modes

- **`EncoderAware` (default)**: Enforces real target encoder dimension limits (`16,383 px` for WebP per WebP bitstream specification, `65,500 px` for JPEG, `100,000 px` for PNG) combined with smart boundary search.
- **`SmartBoundary`**: Searches within `boundary_search_radius_px` around the target cut height to avoid intersecting protected `TextLayer`, `DetectionText`, `Bubble`, `DetectionBubble`, `ManualProtection`, and `Watermark` rectangles, while preferring low-gradient gutter rows (`row_cut_energy`).
- **`FixedHeight`**: Deterministic cuts at `max_height_px` (with sliver-avoidance balancing on the final slice).

## 2. Coverage & Coordinate Invariants

- `verify_slice_coverage` strictly asserts contiguous, non-overlapping slices covering `[0, page_height)` across the full `page_width` (zero dropped rows, zero duplicated rows).
- Each `SlicePlan` records both `transform_from_processed` and `transform_from_master` (`CoordinateTransform`).
- `extract_slice_buffer` + `reassemble_slices` is verified byte-exact in automated tests.
- Memory stays bounded during preparation by evicting each decoded processed master buffer from `processed_cache` immediately after its final slice is extracted.

## 3. Optional Vertical Merging

`PageMergeConfig` is **disabled by default** (`enabled = false`). When explicitly enabled, `merge_vertical_images` enforces matching page widths, `max_merged_height_px`, and `max_merged_pixels`.
