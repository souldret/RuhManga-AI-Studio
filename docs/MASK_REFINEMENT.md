# Intelligent Mask Refinement, Artwork Protection & Quality Control — RuhManga AI Studio

This document describes the post-inference refinement, artwork/bubble protection, FreeText handling, and quality control rules implemented in `ruhmanga-segmentation` (**Task 005**).

## 1. Threshold Policies

- Each model manifest specifies both its default probability threshold (`0.50`) and its exact comparison operator:
  - `comic-text-mask-fp32`: strict **`prob > threshold`** (`ThresholdComparison::GreaterThan`).
  - `comic-text-mask-distill-int8`: inclusive **`prob >= threshold`** (`ThresholdComparison::GreaterOrEqual`).
- Threshold overrides are configurable via `--threshold <0.0..1.0>` (common evaluation points: `0.35`, `0.45`, `0.50`, `0.60`, `0.70`).

## 2. Refinement Presets (`MaskPreset`)

| Preset | Dilation | Protection & Clipping | Intended Use |
|--------|----------|-----------------------|--------------|
| `Raw` | `0 px` (exact no-op) | None | Upstream parity checks, baseline comparison, rollback reference. |
| `Conservative` | `0 px` | Strict allowed-region clipping + artwork protection | Complex artwork, `FreeText`, tight cleaning safety. |
| `Balanced` *(Default)* | Adaptive: `1 px` for `TextInBubble` when `short_side >= 32 px`; `0 px` for tiny regions or `FreeText` | Allowed-region clipping + artwork protection | General manga/manhwa bubble lettering to cover anti-aliased edge fringes. |

### Morphological Safeguards
- Uses pure-Rust `ruhmanga-image::MaskBuffer` (`imageproc` morphology) with zero OpenCV dependency.
- **Punctuation & Dakuten Preservation**: Small 8-connected components (`area <= 24 px`, such as periods `.`, commas `,`, `!`, `?`, and Japanese dakuten `゛`/`゜`) are **never** auto-deleted by size. When optional `erosion_px` or `opening_px` is configured, small components from the raw mask are snapshotted and unioned back.
- **No Aggressive Hole Filling**: Letter counters (`o`, `a`, `日`, `口`) and inter-line gaps are not blindly filled.
- **Expansion Ratio Guard**: If `refined_pixels / raw_pixels > max_expansion_ratio` (default `2.0`), `MaskReviewReason::ExcessiveRefinementExpansion` flags the region for review.

## 3. Artwork & Speech Bubble Protection (`protection.rs`)

- **No White-Only Assumption**: Local background uniformity is measured by luminance standard deviation of non-mask crop pixels (`bg_std <= 18.0`), treating flat white, flat black, and flat colored bubbles uniformly.
- **Bubble Bounding Box Honesty**: A parent bubble's rectangular bounding box is **never** assumed to equal its true curved outline. `bubble_contour_verified` is only `true` when a `TextInBubble` region has an associated parent bubble **and** uniform flat local background; outside that, dilated fringes over high-gradient edges are suppressed and tracked in `protected_excluded_pixels`.
- **High-Gradient Distinction**: Inside a verified flat bubble interior, high gradients immediately bordering tight glyph strokes belong to the letters themselves and do not trigger false `PotentialArtworkOverlap` warnings. Over textured/non-uniform backgrounds or `FreeText`, high-gradient overlap (`>= 0.35`) triggers `PotentialArtworkOverlap` and blocks automatic cleaning.

## 4. FreeText & SFX Policy (`FreeTextPolicy`)

| Policy | Behavior | Automatic-Cleaning Mask |
|--------|----------|-------------------------|
| `Preserve` | Keeps detection metadata; skips segmentation. | Excluded (`Preserved`). |
| `SegmentForReview` *(Default)* | Runs AI segmentation with `Conservative` refinement and flags `FreeTextReviewRequired`. | **Always Excluded** (routed to `page_review_mask.png`). |
| `Conservative` | Runs AI segmentation with `Conservative` refinement; still subject to `UnverifiedBubbleContour`, `PotentialArtworkOverlap`, and coverage checks. | Eligible only if zero review reasons trigger. |

## 5. Quality Control & Review Flags (`MaskReviewReason`)

Any region with one or more `MaskReviewReason` entries has `requires_review = true` and `automatic_cleaning_eligible = false`:

- `EmptyMask` — `0` foreground pixels or coverage `< 0.002`
- `NearFullRegionMask` — coverage `>= 0.95`
- `ExcessiveCoverage` — exceeds class-specific cap (`0.90` for `TextInBubble`, `0.80` for `FreeText`)
- `ExcessiveRefinementExpansion` — refined/raw ratio `> 2.0`
- `BoundaryContact` — mask touches `> 15%` of crop outer perimeter
- `ExtremeAspectRatio` — crop aspect ratio `>= 8.0`
- `SmallTextRegion` — detection short side `< 18 px`
- `LowDetectionConfidence` — detector score `< 0.45`
- `UncertainSegmentation` — `> 25%` of crop pixels fall in `[0.30, 0.70]` probability band
- `PotentialArtworkOverlap` — high-gradient overlap on non-uniform background
- `UnverifiedBubbleContour` — no verified uniform bubble enclosure for `FreeText`
- `OrphanTextInBubble` / `AmbiguousBubbleAssociation` / `UpstreamDetectionReviewRequired`
- `FreeTextReviewRequired` / `InvalidModelOutput`

## 6. Known Artwork Preservation Limitations

- Heuristic protection cannot guarantee zero artwork damage on heavily stylized comics without pixel-level bubble segmentation and human review.
- No pixels are erased from original images in Task 005; all masks are non-destructive stage artifacts.
