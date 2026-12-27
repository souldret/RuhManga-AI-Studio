# Cleaner Quality Control & Pixel Integrity — RuhManga AI Studio

---

## 1. Mandatory Pixel-Integrity Invariant

For every binary cleaning operation (classical or LaMa ONNX, automatic or manual):

```text
If effective_mask(x, y) == 0:
    output(x, y) == original(x, y)    (bit-exact across ALL channels, including RGBA alpha)

If effective_mask(x, y) == 255:
    output(x, y) == reconstructed(x, y)   (RGBA alpha preserved from original)
```

`verify_pixel_integrity` scans the complete decoded canvas after composition and aborts with `CleanerError::PixelIntegrityViolation` if any of the following is non-zero:
- `outside_mask_changed_pixels`
- `protected_pixels_changed`
- `alpha_pixels_changed_outside_mask`

Default output format is **lossless PNG** so decoded pixel equality survives disk round-trips. Original source files are never overwritten (`source_file_sha256` before == after verified across all E2E tests).

---

## 2. Measurable Quality Checks (`quality.rs`)

Per-region `CleaningQualityReport` measures:
- `authorized_mask_pixels`, `effective_mask_pixels`, `protected_subtracted_pixels`, `changed_pixels`, `outside_mask_changed_pixels`
- `boundary_discontinuity`: mean absolute RGB jump across 4-connected mask/non-mask boundary pairs
- `color_shift_from_ring`: mean RGB delta between cleaned mask interior and clean background ring
- `residual_text_evidence`: strong internal edge/outlier ratio (evaluated only on low-edge solid/gradient backgrounds so genuine line art is never flagged as residual text)
- `gradient_residual_rmse`: planar fit RMSE when `GradientReconstruction` was used
- Structured `CleaningReviewReason` flags (`ResidualText`, `ColorMismatch`, `BoundaryArtefact`, `ProtectedRegionConflict`, `UnexpectedOutput`, `InferenceFailed`, `ManualModeUnverified`, `FreeTextPolicyReview`, `UpstreamReviewRequired`, `ClassicalOnlyComplexBackground`, etc.).

---

## 3. Bounded Retry Policy

- Default limit: `max_retries = 2` additional attempts per region (configurable up to `5`).
- In `Auto`: classical QC warning escalates to `LaMaAi`; `LaMaAi` QC warning expands context padding (`+32 px`, up to `128 px`).
- Retries **never** expand outside the authorized `effective_mask`.
- The engine keeps the best-scoring candidate; if all attempts fail, the original region is preserved untouched, marked `Failed`, and flagged `requires_review = true`.

---

## 4. Ground-Truth Metrics & Limitations

`evaluate_ground_truth_metrics` computes `MAE`, `MSE`, `PSNR`, `SSIM`, and `boundary_mae` **strictly over masked pixels (`mask == 255`)** so large unchanged areas never inflate numbers. Automated metrics do not replace human visual inspection for real manga artwork; synthetic fixture scores are reported separately from real-page results.
