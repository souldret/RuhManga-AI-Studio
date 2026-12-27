# Typesetting Engine (`ruhmanga-typesetting`)

## 1. Architectural Overview

`ruhmanga-typesetting` is RuhManga AI Studio's pure-Rust Turkish manga, manhwa, and webtoon typesetting engine introduced in **Task 009**.

### Hard Decoupling Invariant
`ruhmanga-typesetting` has **zero dependency** on `ort`, ONNX Runtime, CUDA, or `llama.cpp` (`cargo tree -p ruhmanga-typesetting` contains no AI inference runtimes). Typesetting consumes versioned `schema_version = 1` JSON artifacts produced by upstream stages (`DetectionResult`, `TranslationResult`, `CleanerResult`) plus the immutable original image and reversible cleaning patches. Re-typesetting, changing fonts, or editing text layers never reloads an AI model or re-runs OCR/translation/inpainting.

## 2. Pipeline Architecture

```text
Immutable Original Image + DetectionResult + TranslationResult + CleanerResult
  │
  ├─ 1. Identity & Fingerprint Validation (`compute_image_fingerprint`, dimensions)
  ├─ 2. Authorization Gate (Preserved / MissingTranslation / CleaningNotAuthorized / Eligible)
  ├─ 3. Bubble Geometry & Color/Contrast Analysis (`balloon.rs`)
  ├─ 4. Turkish Typography Transform (`turkish.rs`: NFC + Turkish i/İ/ı/I casing)
  ├─ 5. Whole-Region Font Resolution & Turkish Fallback (`fonts.rs`)
  ├─ 6. Shape-Aware DP Line Wrapping & Pixel Font Fitting (`layout.rs`, `cosmic-text 0.19`)
  │      └─ Bounded Retries (up to 3): Balanced+tight line-height -> Roboto Condensed -> drop stroke/shadow
  ├─ 7. Crisp Anti-Aliased Rasterization (`rendering.rs`: Swash + Euclidean stroke + Gaussian shadow + tiny-skia rotation)
  ├─ 8. Collision Detection & Quality Control
  ├─ 9. Atomic Union-Find Cleaning Transaction Planning & Rollback (`rollback.rs`)
  ├─ 10. Single-Buffer Deterministic Composition from Original Image
  └─ 11. Bit-Exact Pixel Integrity Verification (`outside_allowed_changed_pixels == 0`)
```

## 3. Core Modules

| Module | Responsibility |
|---|---|
| `src/turkish.rs` | Strict Turkish `i↔İ`, `ı↔I` casing, NFD->NFC normalization, grapheme-safe word splitting & completeness checks (`unicode-segmentation 1.14`). |
| `src/fonts.rs` | `FontManager` wrapping one reused `cosmic_text::FontSystem` + `SwashCache`, bundled OFL-1.1 manifest verification, user font import, real `skrifa` `cmap` Turkish glyph auditing, whole-region fallback. |
| `src/balloon.rs` | Clamped BFS bubble interior extraction, tail trimming, untrimmed-bbox ellipse vs rounded-rect classification, shared-bubble vertical partitioning, WCAG 2.1 contrast analysis. |
| `src/layout.rs` | `cosmic-text 0.19` HarfBuzz (`harfrust`) shaping, `Greedy` / `Balanced` DP / `ShapeAware` 3-point chord / `PreserveExplicitBreaks` wrapping, automatic pixel font-size fitting with zero text truncation. |
| `src/rendering.rs` | Swash glyph coverage rasterization, Euclidean circular stroke dilation, separable Gaussian drop shadow, `tiny-skia 0.12` bilinear layer rotation, straight-RGBA8 PNG assets, in-place Porter-Duff `source-over` compositing, pixel-integrity verifier. |
| `src/rollback.rs` | Union-Find atomic transaction grouping over shared/overlapping cleaning patches, rollback on blocking layout/render failures, deterministic recomposition from immutable original image. |
| `src/visualization.rs` | Debug overlays: safe layout areas & cyan ellipses, line layout boxes, rollback/review status frames, 4× amplified absolute difference map. |
| `src/engine.rs` | `TypesettingEngine` orchestrating `plan_page`, `typeset_page`, `update_single_layer`, `compose_from_saved_result`, `render_standalone_text`, and `run_self_test`. |

## 4. CLI Integration

All typesetting and font operations are exposed directly through `ruhmanga`:
- `ruhmanga fonts {list, inspect, check, import}`
- `ruhmanga typeset --input ... --detections ... --translation ... --cleaning ... --output-dir ...`
- `ruhmanga typesetting {plan, render-text, update-layer, compose, inspect, verify, self-test}`
