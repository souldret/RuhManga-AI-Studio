# Shape-Aware Text Layout & Auto-Fitting (`balloon.rs` & `layout.rs`)

## 1. Real Shaping — Zero Character-Count Estimation

Every word width, space advance, and wrapped line advance is measured directly through `cosmic_text::Buffer` (`Shaping::Advanced`, powered by `harfrust`) using the resolved font family, weight, slant, pixel size, and letter-spacing. Character-count heuristics are never used for line breaking or fitting.

## 2. Bubble Geometry & Safe Text Area (`balloon.rs`)

When a text region has a `parent_bubble_id`, `estimate_safe_text_area`:
1. Runs a **clamped BFS flood-fill** strictly inside the parent bubble bounding box on the cleaned image, stopping at strong color/border edges (`tol = 38`).
2. Computes the untrimmed flood-fill bounding box to classify curvature accurately (`filled / untrimmed_bbox_area < 0.88` -> `LayoutShape::Ellipse`, otherwise `LayoutShape::RoundedRectangle`).
3. Trims speech-bubble tail rows whose span is `< 35%` of the peak interior row width so text is never pushed into a narrow tail.
4. Applies safe interior padding (`safe_padding_ratio = 0.11`, `min_safe_padding_px = 10`).
5. When multiple `text_bubble` regions share one `parent_bubble_id`, `partition_shared_bubble_area` splits the vertical bounds cleanly while preserving the parent ellipse equation for curvature narrowing.

## 3. Layout Modes (`LayoutMode`)

| Mode | Behavior |
|---|---|
| `Greedy` | Packs words left-to-right until `wrap_budget` is reached. Fast, may leave short orphan last lines. |
| `Balanced` | Knuth-Plass-style dynamic programming minimizing squared slack variance (`slack^2`) + orphan single-word penalty across all lines. |
| `ShapeAware` (Default) | Combines balanced DP line breaking with **3-point vertical ellipse chord verification**: each line checks `horizontal_interval_at_y` at `line_top + 1`, `line_center_y`, and `line_bottom - 1`, intersecting all three so ascender/descender corners never touch curved oval walls. |
| `PreserveExplicitBreaks` | Honors every explicit `\n` line break verbatim (ideal for System stat windows). |

## 4. Automatic Pixel Font-Size Fitting & Bounded Retries

`fit_text_layout` searches candidate pixel sizes in `[min_font_size_px, max_font_size_px]` (default `[11.0, 64.0]`, step `1.0 px`) accounting for stroke width, shadow offset, and rotation bounding expansion:
- Prefers the largest non-overflowing, non-shape-violating size closest to `target_occupancy = 0.72`.
- Never accepts a size below `min_font_size_px` as clean.
- When attempt 0 fails (`overflow_detected` or `shape_violation_detected`), `TypesettingEngine` executes at most `max_layout_retries` (default `3`) distinct adjustments:
  1. Attempt 1: `LayoutMode::Balanced` + `min_line_spacing` (`1.06`).
  2. Attempt 2: Switch to condensed Turkish-complete fallback (`Roboto Condensed`, `letter_spacing = 0.0`).
  3. Attempt 3: Disable decorative stroke/shadow + `LayoutMode::Greedy`.
- If all attempts still fail, the region status becomes `Failed` and triggers **atomic cleaning rollback** (`docs/TYPESETTING_ROLLBACK.md`).
