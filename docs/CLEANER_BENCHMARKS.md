# Cleaner Benchmarks & Empirical Evaluation — RuhManga AI Studio

All measurements below were collected on real host hardware using `--release` builds, SHA-256-verified `lama-manga-dynamic-fp32` (`ee4ed4a8447b6730fc41d34f90876b6c48af925a`, `206,291,843` B, ONNX opset 18), and ONNX Runtime `1.31.0` (`CPUExecutionProvider`).

> **Honest Hardware & Quality Notes**:
> - ONNX Runtime CUDA EP on this host is **Not Verified** because `cudnn64_9.dll` (cuDNN 9) is not installed; strict `--device cuda` fails cleanly with an explicit diagnostic, and `--device auto` logs fallback to `CPUExecutionProvider`.
> - Ground-truth MAE/MSE/PSNR/SSIM metrics below were measured on clean synthetic ground-truth canvases and computed **strictly inside `mask == 255`**. They are not claimed as human-verified real manga visual ratings.

---

## 1. Test Hardware & Build Configuration

| Component | Verified Value |
| :--- | :--- |
| OS | Windows 11 Pro (`10.0.26300`, `x86_64`) |
| CPU | AMD Ryzen 5 5500 (6 physical / 12 logical cores, AVX2) |
| RAM | `15.87 GiB` |
| GPU | NVIDIA GeForce RTX 3060 (`12288 MiB` VRAM, Driver `621.47`, cuDNN 9 absent -> CPU EP) |
| ONNX Runtime | `1.31.0` (`ort = "=2.0.0-rc.15"`, `load-dynamic`, `api-31`) |
| Build Profile | `cargo build --release --locked` |

---

## 2. Independent Upstream Parity (Phase AD)

Compared Rust `ruhmanga cleaner manual --method lama --device cpu` against an independent Python `onnxruntime` script using identical `lama-manga-dynamic.onnx` and symmetric modulo-8 padding:

| Metric | Measured Result |
| :--- | :--- |
| Source / Context Crop | `317×205` source → `226×161` context crop |
| Padded Tensor Size | `232×168` (`[1, 3, 168, 232]` + `[1, 1, 168, 232]`) |
| Raw Output Range | `[0.4078, 0.8980]` (`Float32`, `[0, 1]`) |
| Max Abs Pixel Diff (Rust vs Python ORT) | **`0`** (`100%` bit-exact pixel match!) |
| Mean Abs Pixel Diff | **`0.0`** |
| Rust Outside-Mask Changed Pixels | **`0`** |

---

## 3. LaMa Dynamic Crop Size Scaling (`cleaner_bench.exe`, CPU EP)

LaMa cold session load: `10,897.35 ms` (`host RSS: 7.9 MiB -> 272.2 MiB`).

| Crop Size | Iterations | Median Inference | Masked MAE | Masked PSNR | Masked SSIM | Outside-Mask Diff | Host RSS |
| :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `128×128` | 3 | `187.39 ms` | `3.69` | `35.49 dB` | `0.9736` | **`0`** | `278.4 MiB` |
| `256×256` | 3 | `575.86 ms` | `4.64` | `33.83 dB` | `0.9680` | **`0`** | `282.7 MiB` |
| `512×512` | 3 | `2610.09 ms` | `5.56` | `32.33 dB` | `0.9640` | **`0`** | `282.8 MiB` |
| `768×768` | 1 | `5759.56 ms` | `5.88` | `31.88 dB` | `0.9682` | **`0`** | `287.9 MiB` |
| `1024×1024` | 1 | `10574.97 ms` | `5.90` | `31.85 dB` | `0.9689` | **`0`** | `292.9 MiB` |

---

## 4. Multi-Category Ground-Truth & Strategy Comparison (Phases AE–AG)

### A. 8-Category Adaptive Evaluation (`256×192`, `4,530` masked pixels per category)

| Category | Detected Background | Selected Strategy | LaMa Loaded? | Total Time | Masked MAE | Masked PSNR | Outside Diff | Alpha Preserved |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| Off-White Bubble (`248,246,241`) | `white_solid` | `solid_fill` | No | `1.49 ms` | **`0.00`** | **`99.99 dB`** | `0` | N/A |
| Black Bubble (`16,16,18`) | `black_solid` | `solid_fill` | No | `1.49 ms` | **`0.00`** | **`99.99 dB`** | `0` | N/A |
| Colored Bubble (`225,238,250`) | `colored_solid` | `solid_fill` | No | `1.52 ms` | **`0.00`** | **`99.99 dB`** | `0` | N/A |
| Smooth Linear Gradient | `smooth_gradient` | `gradient_reconstruction` | No | `2.39 ms` | **`0.001`** | **`77.70 dB`** | `0` | N/A |
| Manga B&W Crosshatching | `complex_artwork` | `la_ma_ai` | Yes | `10424.8 ms`* | `27.76` | `14.84 dB` | `0` | N/A |
| Screentone Halftone | `complex_artwork` | `la_ma_ai` | Yes | `10500.6 ms`* | `12.69` | `23.57 dB` | `0` | N/A |
| Complex Manhwa Artwork | `complex_artwork` | `la_ma_ai` | Yes | `10302.0 ms`* | `8.91` | `27.38 dB` | `0` | N/A |
| RGBA Transparent Overlay (`α=185`) | `transparent` | `la_ma_ai` | Yes | `10330.3 ms`* | `5.05` | `32.78 dB` | `0` | **YES (`100%`)** |

*\*Single-shot CLI runs include `~10.0 s` one-time cold LaMa ONNX session load; warm `256×256` inference is `575.9 ms`.*

### B. Direct Strategy Comparison on Identical `256×256` Textured Gradient

| Method | Warm Time | Masked MAE | Masked PSNR | Masked SSIM | Boundary MAE | Outside Diff |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `SolidFill (median)` | `0.04 ms` | `5.54` | `31.28 dB` | `0.7849` | `5.62` | `0` |
| `GradientReconstruction` | `1.66 ms` | `1.33` | `39.58 dB` | `0.9969` | `1.33` | `0` |
| `ClassicalInpainting` (Harmonic) | `1.71 ms` | `1.18` | `40.85 dB` | `0.9971` | `1.06` | `0` |
| `LaMaAI (FP32)` | `622.19 ms` | `4.64` | `33.83 dB` | `0.9680` | `4.45` | `0` |

---

## 5. Auto Strategy vs AI-Only & Long Webtoon Scaling (`cleaner_bench.exe`)

### A. Auto vs AI-Only (`1080×1920` Mixed Manga Page)

| Regions | Mode | Total Time | Model Load | LaMa Inference | Classical Time | Strategy Mix (`solid / grad / lama`) | Outside Diff |
| :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| 10 | **`AUTO`** | **`107.3 ms`** | **`0.0 ms`** | **`0.0 ms`** | `0.1 ms` | `10 / 0 / 0` | `0` |
| 10 | `AI_ONLY` | `12847.8 ms` | `10777.1 ms` | `1959.6 ms` | `0.0 ms` | `0 / 0 / 10` | `0` |
| 25 | **`AUTO`** | **`12592.1 ms`** | `10519.1 ms` | `1822.5 ms` | `0.3 ms` | `19 / 0 / 6` | `0` |
| 25 | `AI_ONLY` | `15813.4 ms` | `10721.6 ms` | `4834.2 ms` | `0.0 ms` | `0 / 0 / 25` | `0` |

*Takeaway*: On solid-bubble pages, `Auto` is **`119.7×` faster** than `AI_ONLY` by skipping LaMa initialization completely. Even when complex regions require loading LaMa (`25`-region mixed page), `Auto` reduces LaMa inference time by **`2.65×`** (`1.82 s` vs `4.83 s`).

### B. Long Webtoon Canvas Scaling (`Auto`, Bounded Region Crops)

| Canvas | Regions | Total Time | Throughput | Strategy Mix (`solid / lama`) | Outside Diff | Peak RSS |
| :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `800×1200` | 10 | `32.2 ms` | `310.7 reg/s` | `10 / 0` | `0` | `291.2 MiB` |
| `1080×1920` | 15 | `10794.6 ms` | `1.4 reg/s` | `14 / 1` | `0` | `541.6 MiB` |
| `1080×10000` | 25 | `13254.7 ms` | `1.9 reg/s` | `19 / 6` | `0` | `620.7 MiB` |
| `1080×30000` | 50 | `20137.0 ms` | `2.5 reg/s` | `38 / 12` | `0` | `802.9 MiB` |
| `1080×50000` | 100 | `42583.6 ms` | `2.3 reg/s` | `70 / 30` | `0` | `996.4 MiB` |

---

## 6. Full 7-Stage End-to-End Pipeline Results (Phase AL)

| Fixture | Mode | Regions Cleaned / Preserved | Strategy Mix | Total Time | Outside Diff | Protected Changed | Source SHA-256 Unchanged |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| English Manga Page (`800×1200`) | `Auto` | `5 / 0` | `solid=3, lama=2` | `11549.3 ms` | **`0`** | `0` | **YES** |
| English Manga Page (`800×1200`) | `AI_ONLY` | `5 / 0` | `lama=5` | `13682.0 ms` | **`0`** | `0` | **YES** |
| English Page (Partial Auth Gate) | `Auto` | `3 / 2` | `solid=3` (no LaMa load) | — | **`0`** | **`0`** (`21,298` protected px) | **YES** |
| Korean Webtoon (`1080×6000`) | `Auto` | `6 / 0` | `solid=6` (no LaMa load) | **`782.7 ms`** | **`0`** | `0` | **YES** |
