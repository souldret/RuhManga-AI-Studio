# Cleaner Engine — RuhManga AI Studio

`ruhmanga-cleaner` implements RuhManga AI Studio's local, artwork-preserving manga/manhwa/manhua cleaning engine. Its objective is strictly to remove authorized text pixels and reconstruct the immediate local background without mutating original source files or altering pixels outside the effective cleaning mask.

---

## 1. Architecture & Decoupling

- **Crate**: `crates/cleaner/` (`ruhmanga-cleaner`).
- **Dependencies**: `ruhmanga-core`, `ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`, `ruhmanga-detection`, `ruhmanga-segmentation`, plus existing workspace utilities (`serde`, `serde_json`, `sha2`, `thiserror`, `tracing`).
- **Zero LLM / OCR runtime coupling**: `ruhmanga-cleaner` consumes Task 006 `OcrResult` and Task 007 `TranslationResult` via lightweight serde views (`OcrCleanerInput`, `TranslationCleanerInput`) so cleaning never spawns `llama-server` or loads OCR ONNX models.
- **Zero new third-party dependencies**: Pure Rust classical methods + existing ONNX Runtime (`ort = "=2.0.0-rc.15"`, `load-dynamic`, `api-31`).

```text
Original Image (Immutable)
  + DetectionResult (Task 004)
  + SegmentationResult & Masks (Task 005)
  + OcrResult (Task 006)
  + TranslationResult (Task 007)
        ↓
Translation-Aware Authorization & Protected Mask Subtraction
        ↓
Clean-Ring Background Analysis (excludes all text halos & neighboring text)
        ↓
Adaptive Strategy Selection
  ├─ SolidFill (model-free, 0 LaMa load)
  ├─ GradientReconstruction (2D planar OLS, model-free)
  ├─ ClassicalInpainting (boundary-seeded iterative harmonic diffusion, model-free)
  ├─ LaMaAI (lazy-loaded reusable ONNX session, dynamic shapes, bounded tiling)
  └─ Preserve / ManualReview
        ↓
Strict Mask-Restricted Composition (outside_mask_changed_pixels == 0)
        ↓
Reversible Region Patches + Lossless PNG + CleanerResult JSON (schema v1)
```

---

## 2. Verified LaMa Model Contract

| Property | Empirically Verified Value |
| :--- | :--- |
| Model ID | `lama-manga-dynamic-fp32` |
| Source Repository | `https://huggingface.co/ogkalu/lama-manga-onnx-dynamic` (fine-tuned from `dreMaz/AnimeMangaInpainting`) |
| Immutable Revision | `ee4ed4a8447b6730fc41d34f90876b6c48af925a` |
| Exact File Size | `206,291,843` bytes (`196.74 MiB`) |
| SHA-256 | `de31ffa5ba26916b8ea35319f6c12151ff9654d4261bccf0583a69bb095315f9` |
| License | `Apache-2.0` |
| ONNX Format | `ir_version = 8`, `opset_import = 18`, `producer = pytorch 2.8.0`, FP32, single `.onnx` file (no external data) |
| Input `image` | `Float32`, `NCHW`, `[batch, 3, h, w]`, RGB normalized `[0.0, 1.0]` |
| Input `mask` | `Float32`, `NCHW`, `[batch, 1, h, w]`, exact binary (`0.0 = preserve`, `1.0 = inpaint`) |
| Output `inpainted` | `Float32`, `NCHW`, `[batch, 3, h, w]`, RGB in `[0.0, 1.0]` |
| Padding Requirement | Bottom & right **symmetric** padding to multiple of `8` (minimum `8×8`); non-multiples of 8 fail in ONNX `Mul` broadcast (`30×30` tested and confirmed failing) |
| Upstream Parity | Bit-exact `max_abs_diff = 0`, `mean_abs_diff = 0.0`, `outside_diff = 0` vs independent Python ONNX Runtime on `226×161` → `232×168` odd crop |

---

## 3. Preprocessing, Postprocessing, Tiling & Session Lifecycle

- **Preprocessing (`lama.rs`)**: Converts crop RGB to `Float32 / 255.0` NCHW and binary mask (`0 -> 0.0`, `255 -> 1.0`) NCHW, applying bottom/right `LamaPaddingMode::Symmetric` (matching `ogkalu2/comic-translate`'s `np.pad(..., mode="symmetric")`) to `ceil_to_multiple(dim, 8, 8)`.
- **Postprocessing (`lama.rs`)**: Verifies exact output shape `[1, 3, H_pad, W_pad]`, rejects any `NaN` or `Infinity` (never clamps corrupted floats to `0`), converts `[0.0, 1.0]` to `[0..=255]`, strips bottom/right padding, and composites strictly where `effective_mask == 255` while preserving outside pixels and RGBA alpha channels bit-for-bit.
- **Lazy Session Reuse**: `CleanerEngine` never loads `lama-manga-dynamic.onnx` until a region genuinely requires `LaMaAi`. A solid-bubble webtoon cleans with `model_load_ms = 0.0`. Once loaded, one `InferenceSession` is reused across all AI regions and tiles.
- **Bounded Tiling**: Crops exceeding `max_tile_size` (`768×768` default, configurable) or `max_tile_pixels` are processed one overlapping tile at a time (`overlap = 64 px`), skipping empty-mask tiles completely and blending overlap ramps strictly inside `effective_mask == 255`.
- **CPU / CUDA Behavior**:
  - `Cpu`: Runs reliably offline on `CPUExecutionProvider`.
  - `Cuda`: Strict mode requires `CUDAExecutionProvider` + `cuDNN 9` (`cudnn64_9.dll`); never falls back silently to CPU.
  - `Auto`: Probes CUDA EP cleanly and records explicit `fallback_reason` when falling back to CPU (e.g. missing host `cudnn64_9.dll` or Fourier op CPU fallback).

---

## 4. CLI Usage

```bash
# Install and verify the LaMa Manga Dynamic ONNX model
ruhmanga models info --id lama-manga-dynamic-fp32
ruhmanga models download --id lama-manga-dynamic-fp32
ruhmanga models verify --id lama-manga-dynamic-fp32

# Dry-run authorization & strategy plan (no image mutation, no LaMa load)
ruhmanga cleaner plan --input page.png --detections detections.json \
  --segmentation segmentation/result.json --ocr ocr.json --translation translation.json --json

# Full translation-aware adaptive cleaning (with optional --debug overlays)
ruhmanga clean --input page.png --detections detections.json \
  --segmentation segmentation/result.json --ocr ocr.json --translation translation.json \
  --output-dir cleaning --mode auto --device auto --debug

# Explicit manual mask cleanup (bypasses translation gate; flagged manual_mode=true)
ruhmanga cleaner manual --input page.png --mask custom-mask.png --output cleaned.png --method lama

# Inspect result JSON & independently verify bit-exact pixel integrity
ruhmanga cleaner inspect --result cleaning/result.json
ruhmanga cleaner verify --original page.png --cleaned cleaning/cleaned.png --mask cleaning/effective-mask.png

# Real cleaner self-test (SolidFill + LaMa ONNX + JSON round-trip)
ruhmanga cleaner self-test --device cpu
```

---

## 5. Known Limitations

1. **Synthesized pixels are not original line work**: LaMa plausibly synthesizes obscured strokes; dense periodic manga crosshatching (`MAE 27.76`, `PSNR 14.84 dB` on synthetic crisp crosshatch) remains harder than smooth artwork or screentones.
2. **Host ONNX Runtime CUDA**: Requires `cuDNN 9` (`cudnn64_9.dll`) for Conv/vision CUDA EP; LaMa's Fourier FFT blocks also trigger ONNX Runtime Memcpy nodes on CUDA EP.
3. **Worker Process Isolation**: ONNX Runtime currently executes in-process; native driver/OOM crashes cannot all be intercepted by Rust `Result` until the future worker-process supervisor phase.
