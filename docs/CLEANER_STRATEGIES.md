# Adaptive Background Analysis & Cleaning Strategies — RuhManga AI Studio

`ruhmanga-cleaner` selects the lightest reliable cleaning method per region rather than blindly running a 206 MB neural network on solid white speech bubbles.

---

## 1. Clean-Ring Background Analysis (`background_analysis.rs`)

For each authorized region:
1. **Exclusion Zone**: Dilates the union of **all** page text masks by `2 px` (`all_text_mask_crop.dilate(2)`) so anti-aliasing halos, drop shadows, and neighboring text regions are never sampled as background.
2. **Sampling Ring**: Samples pixels inside a `16 px` ring outside the active mask minus the exclusion zone. When `parent_bubble_bbox` exists, sampling is first constrained inside the bubble (`inset 2 px`) so character artwork outside the bubble does not contaminate speech-bubble color estimation.
3. **Computed Statistics**: Sample count, robust per-channel median RGB, MAD + p85 `color_std_dev`, `luminance_std_dev`, 2D planar linear fit `gradient_fit_rmse` & `gradient_span`, Sobel-style `edge_density` & `mean_gradient_magnitude`, 2-px alternating `screentone_score`, and `transparent_ratio`.
4. **Heuristic Classes (`BackgroundClass`)**: `WhiteSolid`, `BlackSolid`, `ColoredSolid`, `SmoothGradient`, `SimpleTexture`, `LineArt`, `Screentone`, `ComplexArtwork`, `Transparent`, `Unknown`.

> **Disclaimer**: Background classification is explicitly heuristic, not an AI-verified ground-truth label.

---

## 2. Cleaning Strategies & Selection Rules

| Strategy | Target Backgrounds | Implementation | Model Required? | Verified Ground-Truth Quality |
| :--- | :--- | :--- | :---: | :--- |
| `SolidFill` | `WhiteSolid`, `BlackSolid`, `ColoredSolid` (`color_std <= 6.5`, `edge_density <= 0.04`) | Fills `effective_mask == 255` with exact sampled `median_rgb` (e.g. off-white `RGB(248,246,241)`, never hardcoded pure white). | **No** | `MAE = 0.00`, `PSNR = 99.99 dB` (`~0.04–1.5 ms`) |
| `GradientReconstruction` | `SmoothGradient` (`span >= 12.0`, `fit_rmse <= 7.5`, `edge_density <= 0.06`) | Per-channel 2D ordinary least-squares planar fit `c(u, v) = a + bu + cv` over normalized coordinates; aborts if residual RMSE > `11.0`. | **No** | `MAE = 0.001–1.33`, `PSNR = 39.58–77.70 dB` (`~1.7–2.4 ms`) |
| `ClassicalInpainting` | `SimpleTexture` with small mask (`<= 4096 px`) | Deterministic **Boundary-Seeded Iterative Harmonic Diffusion** (IDW boundary seed + bounded Gauss-Seidel 4-neighbor relaxation, max `60` iters). Explicitly named; refuses full-mask crops with zero boundary pixels. | **No** | `MAE = 1.18`, `PSNR = 40.85 dB` on smooth/simple 256×256 (`~1.7 ms`) |
| `LaMaAi` | `LineArt`, `Screentone`, `ComplexArtwork`, `Transparent`, `Unknown`, or large textured masks | Verified `lama-manga-dynamic-fp32` ONNX model with symmetric modulo-8 padding and bounded tiling. | **Yes** | `MAE = 3.69–12.69`, `PSNR = 23.57–35.49 dB` on gradients/art/screentone; `MAE = 27.76` on crisp periodic crosshatch |
| `Preserve` / `ManualReview` | Unauthorized regions, protected conflicts, or complex regions under `ClassicalOnly` | Original pixels left 100% untouched. | **No** | Zero artwork damage (`0` changed pixels) |

---

## 3. Mode Overrides & Retry Escalation

- `Auto`: Uses the table above; escalates classical failures/QC warnings to `LaMaAi`, and escalates `LaMaAi` QC warnings by expanding context crop padding (`+32 px` up to `128 px`).
- `ClassicalOnly`: Never loads LaMa; routes complex backgrounds cleanly to `ManualReview` instead of smudging artwork.
- `AiOnly`: Routes all authorized regions to `LaMaAi` while preserving all authorization & pixel-integrity rules; never silently falls back to `SolidFill` if the model is missing.
- `PreserveFreeText`: Equivalent to `Auto` for bubble text while preserving all `FreeText` regions untouched.
