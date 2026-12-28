# Intelligent Watermark Placement & Distribution

## 1. Protected Regions & Collision Avoidance

`PublicationService` loads persisted detection boxes (`bubble`, `text_bubble`, `text_free`) and typesetting `TextLayer` bounding rectangles from the page's pipeline job directory (without running AI inference) and transforms them into processed (post-resize) coordinates.

In `WatermarkPosition::Automatic` mode:
- All 9 standard page anchors are evaluated against protected regions and local visual complexity (edge-density + luminance standard deviation).
- **Text Protection Default**: If every candidate position collides with a protected speech text or bubble region, automatic placement **skips** watermarking that page with an explicit warning (`no_safe_automatic_placement_available`) rather than obscuring dialogue.
- Automatic placement is explicitly tagged `heuristic_only = true` in plans and manifests so it is never misrepresented as semantic artwork understanding.

## 2. Distribution Policies

Distribution is always evaluated on **translated source pages before webtoon slicing** (`watermark_distribution_basis = "translated_source_pages_before_slicing"`):

- `Disabled`, `EveryPage`, `FirstPageOnly`, `LastPageOnly`, `FirstAndLast`, `EveryNthPage { every, offset }`, `SelectedPages { pages }`, and `DeterministicRandom { seed, count }` (SplitMix64 Fisher-Yates subset selection).
- Tall webtoons optionally support `repeated_vertical_interval_px` in processed image-space coordinates, skipping any repeated interval that collides with protected text.

## 3. Manual Image-Space Placement

Manual watermark edits (`PublicationPlanEdit::SetManualWatermark`) persist real image-space coordinates `(x_px, y_px, width_px, rotation_degrees, opacity)` in translated-master coordinates and map cleanly through `CoordinateTransform` across resize/slicing changes.
