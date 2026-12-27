# Text Segmentation Benchmarks & Model Comparison — RuhManga AI Studio

All numbers below were measured directly on real verified ONNX models in `--release` mode on this host. Published upstream model-card metrics are never presented as local measured accuracy.

## 1. Tested Hardware & Runtime Baseline

| Component | Observed Value |
|-----------|----------------|
| Operating System | Windows 11 Pro (`10.0.26300`) x64 |
| CPU | AMD Ryzen 5 5500 (6 physical cores / 12 logical threads, AVX, AVX2, no AVX-512) |
| System RAM | `15.87 GiB` |
| GPU | NVIDIA GeForce RTX 3060 (`12.00 GiB` VRAM, Driver `621.47`) |
| CUDA / cuDNN | CUDA Toolkit `13.0` (`nvcc 13.0.88`); **cuDNN 9 (`cudnn64_9.dll`) NOT INSTALLED** |
| Rust Toolchain | `rustc 1.99.0` (Edition `2024`, workspace MSRV `1.92`), `--release` profile |
| ONNX Runtime | Microsoft ONNX Runtime `v1.31.0` (`ort = "=2.0.0-rc.15"`, `load-dynamic`) |
| Measured Execution Provider | **`CPUExecutionProvider`** (strict CUDA fails cleanly at `/core/encoder/conv1/Conv` due to missing `cudnn64_9.dll`; `--device auto` detects missing cuDNN 9 upfront and falls back cleanly to CPU) |

## 2. Upstream Python Reference Parity (`300 × 100` Non-Square Crop, FP32)

Comparing Python 3.11 ONNX Runtime (`PIL` bilinear + top-left zero-pad `384 × 384` `UInt8` + `prob > 0.5` + padding strip + nearest restore) vs. Rust `ruhmanga segment --preset raw`:

- **Input tensor**: `[1, 3, 384, 384]`, `uint8`, content `384 × 128`, padding `left=0, top=0, right=0, bottom=256`.
- **Raw output probability range**: `[0.000000, 0.999999]` (confirms sigmoid is baked into the graph).
- **Python vs. Rust Binary Mask Parity**: **`IoU = 0.99964`**, **`Dice = 0.99982`**, **`3` differing pixels out of `30,000` (`0.010%`)** (minor PIL vs. `image-rs` bilinear rounding along 3 stroke-boundary pixels).
- **Top-Left vs. Wrong Center Padding on FP32**: IoU drops to `0.9588` (`8,313 px` vs. `8,611 px`), confirming top-left letterbox is mandatory for `comic-text-mask-fp32`.
- **`UpstreamMaskFirst` vs. `ProbResizeFirst` (Rust)**: `IoU = 0.95440` (`388` differing pixels on `300 × 100`).

## 3. Release Benchmarks (`--release`, `CPUExecutionProvider`)

### 3.1 Primary Default — `comic-text-mask-fp32` (`54.7 MiB`, `MIT`, rev `5ca918781da8`)

- **Model Verification (cached receipt)**: `1.03 ms` | **Session Init**: `163.63 ms` | **Baseline Load RSS**: `87.2 MiB`

| Scenario | Regions | Cold / Total | Avg / Median per Region | p95 | Throughput | Measured RSS |
|----------|---------|--------------|-------------------------|-----|------------|--------------|
| Single Region (`1080×1920`, 25 warm iters) | 1 | Cold `103.23 ms` (`inf=89.12 ms`) | Warm Med `92.96 ms` (`inf=79.13 ms`) | `94.94 ms` (`inf=80.64 ms`) | `10.76 reg/s` | `95.0 MiB` |
| 10 Text Regions (`1080×1920`) | 10 | `905.60 ms` (`inf=795.02 ms`) | `90.56 ms/reg` | — | `11.04 reg/s` | `101.0 MiB` |
| 25 Text Regions (`1080×3600`) | 25 | `2289.59 ms` (`inf=2012.19 ms`) | `91.58 ms/reg` | — | `10.92 reg/s` | `106.2 MiB` |
| 50 Text Regions (`1080×7200`) | 50 | `4554.48 ms` (`inf=4007.64 ms`) | `91.09 ms/reg` | — | `10.98 reg/s` | `117.3 MiB` |
| 100 Text Regions (`1080×14400`) | 100 | `9054.92 ms` (`inf=7945.65 ms`) | `90.55 ms/reg` | — | `11.04 reg/s` | `139.3 MiB` |
| Long Webtoon + Full Disk I/O (`1080×20000`) | 30 | `3932.43 ms` (`inf=2363.93 ms`, `io=1213.90 ms`) | `131.08 ms/reg` | — | `7.63 reg/s` | `157.3 MiB` |

### 3.2 Experimental Variant — `comic-text-mask-distill-int8` (`13.8 MiB`, `DINOv3 License`, rev `4211fd234d45`)

- **Model Verification (cached receipt)**: `0.74 ms` | **Session Init**: `67.18 ms` | **Baseline Load RSS**: `47.7 MiB`

| Scenario | Regions | Cold / Total | Avg / Median per Region | p95 | Throughput | Measured RSS | Speedup vs. FP32 |
|----------|---------|--------------|-------------------------|-----|------------|--------------|------------------|
| Single Region (`1080×1920`, 25 warm iters) | 1 | Cold `39.37 ms` (`inf=30.61 ms`) | Warm Med `38.86 ms` (`inf=29.90 ms`) | `40.07 ms` (`inf=30.79 ms`) | `25.73 reg/s` | `53.2 MiB` | `2.39×` |
| 10 Text Regions (`1080×1920`) | 10 | `365.19 ms` (`inf=301.78 ms`) | `36.52 ms/reg` | — | `27.38 reg/s` | `59.2 MiB` | `2.48×` |
| 25 Text Regions (`1080×3600`) | 25 | `939.14 ms` (`inf=780.42 ms`) | `37.57 ms/reg` | — | `26.62 reg/s` | `64.4 MiB` | `2.44×` |
| 50 Text Regions (`1080×7200`) | 50 | `1780.51 ms` (`inf=1470.93 ms`) | `35.61 ms/reg` | — | `28.08 reg/s` | `75.6 MiB` | `2.56×` |
| 100 Text Regions (`1080×14400`) | 100 | `3641.93 ms` (`inf=3022.59 ms`) | `36.42 ms/reg` | — | `27.46 reg/s` | `97.9 MiB` | `2.49×` |
| Long Webtoon + Full Disk I/O (`1080×20000`) | 30 | `2075.51 ms` (`inf=900.52 ms`, `io=951.14 ms`) | `69.18 ms/reg` | — | `14.45 reg/s` | `117.1 MiB` | `1.89×` |

## 4. Synthetic Multi-Category Ground-Truth Variant Comparison (`1000 × 1600`, 13 Categories)

> **Honesty Note**: These ground-truth metrics were measured against a **synthetic labeled multi-script/multi-style test sheet** (white/black/colored/gradient bubbles, JP horizontal/vertical, KO manhwa, ZH manhua, EN punctuation/thin/outlined/shadowed, patterned SFX, long horizontal sub-cropped `> 15:1`, and blank textless). They do **not** replace evaluation on real copyrighted manga scans.

| Metric (Pixel-Exact Glyph Ground Truth) | `comic-text-mask-fp32` (`MIT`, Default) | `comic-text-mask-distill-int8` (`DINOv3 License`, Experimental) |
|-----------------------------------------|------------------------------------------|-----------------------------------------------------------------|
| Model Size / Precision | `54.7 MiB` / `FP32` | `13.8 MiB` / `QDQ INT8` |
| Total Inference (14 sub-crops, CPU) | `1127.4 ms` | `408.9 ms` (`2.76×` faster) |
| Overall IoU / Dice | `0.4068` / `0.5783` *(filled text regions)* | `0.5645` / `0.7216` *(tight glyph strokes)* |
| Overall Precision / Recall | `0.4072` / **`0.9978`** | **`0.6987`** / `0.7461` |
| False-Positive / False-Negative Ratio | `0.03236` / **`0.00005`** | **`0.00717`** / `0.00566` |
| Blank Textless Region False Positives | `0 px` (`IoU = 1.000`) | `0 px` (`IoU = 1.000`) |
| Outlined/SFX Precision & Recall | `Prec 0.846 / Rec 0.990` | `Prec 1.000 / Rec 0.690` |
| Recommendation Status | **Recommended (Default)** — `MIT` license, `99.8%` stroke recall, safe with `FreeTextPolicy::SegmentForReview` | **Experimental** — fast tight glyph masks (`4.5×` lower over-erasure), but custom `DINOv3 License` and lower recall (`74.6%`) on thin synthetic strokes |
