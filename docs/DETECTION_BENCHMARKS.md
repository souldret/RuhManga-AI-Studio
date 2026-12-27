# Detection Benchmarks & Variant Comparison — RuhManga AI Studio

All measurements below were collected on real verified ONNX models (`ogkalu/comic-text-and-bubble-detector`) in `--release` mode with zero synthetic/fabricated timings.

## 1. Test Hardware & Runtime Baseline

| Component | Observed Value |
|-----------|----------------|
| Operating System | Windows 11 Pro (`10.0.26300`) x64 |
| CPU | AMD Ryzen 5 5500 (6 physical cores / 12 logical threads, AVX, AVX2, no AVX-512) |
| System RAM | `15.87 GiB` |
| GPU | NVIDIA GeForce RTX 3060 (`12.00 GiB` VRAM, Driver `621.47`) |
| CUDA / cuDNN | CUDA Toolkit `13.0` (`nvcc 13.0.88`); **cuDNN 9 (`cudnn64_9.dll`) NOT INSTALLED** |
| Rust Toolchain | `rustc 1.99.0` (Edition `2024`, workspace MSRV `1.92`), `--release` profile |
| ONNX Runtime | Microsoft ONNX Runtime `v1.31.0` (`onnxruntime-win-x64-gpu_cuda13-1.31.0`, `ort = "=2.0.0-rc.15"`) |
| Execution Provider Measured | **`CPUExecutionProvider`** (strict CUDA rejected cleanly due to missing `cudnn64_9.dll` + CPU-assigned shape ops) |

> **Scope Caveat**: These timings measure **real RT-DETR detection + preprocessing + postprocessing + deduplication + reading order + overlay rendering on CPU only**. They do not predict CUDA speed (once cuDNN 9 is installed) or downstream OCR/inpainting/translation latency.

## 2. Primary Model Release Benchmarks — `comic-text-bubble-rtdetr-v2-fp32` (`160.7 MiB`, CPU)

Command: `cargo run --release --locked -p ruhmanga-detection --example detection_bench -- --model-id comic-text-bubble-rtdetr-v2-fp32`

- **Model Verification (cached receipt)**: `0.73 ms`
- **ONNX Session Creation (cold)**: `1483.80 ms`
- **Process RSS After Model Load**: `209.2 MiB`

| Resolution | Tiles | Calc RGB8 | Cold Total | Warm Median Total | Warm Inference | Warm Preprocess | Post / Dedup / Assoc / Order | JSON / Overlay | Accepted Regions (Dups Removed) | Measured Proc RSS |
|------------|-------|-----------|------------|-------------------|----------------|-----------------|------------------------------|----------------|----------------------------------|-------------------|
| `800 × 1200` | 1 | `2.7 MiB` | `662.94 ms` | `529.37 ms` | `509.45 ms` | `19.81 ms` | `0.008 ms` | `0.055 ms` / `0.88 ms` | `2` (`0`) | `217.7 MiB` |
| `1080 × 1920` | 1 | `5.9 MiB` | `539.09 ms` | `523.52 ms` | `495.35 ms` | `21.53 ms` | `0.010 ms` | `0.021 ms` / `1.84 ms` | `4` (`0`) | `224.1 MiB` |
| `1080 × 10000` | 6 | `30.9 MiB` | `3298.50 ms` | `3400.75 ms` | `3215.15 ms` | `182.35 ms` | `0.059 ms` | `0.045 ms` / `11.77 ms` | `21` (`1`) | `274.0 MiB` |
| `1080 × 30000` | 17 | `92.7 MiB` | `9866.03 ms` | `9252.92 ms` | `8746.90 ms` | `497.81 ms` | `0.172 ms` | `0.101 ms` / `32.72 ms` | `68` (`13`) | `397.7 MiB` |
| `1080 × 50000` | 28 | `154.5 MiB` | `14771.72 ms` | `15090.51 ms` | `14289.00 ms` | `787.62 ms` | `0.321 ms` | `0.174 ms` / `57.25 ms` | `113` (`25`) | `521.2 MiB` |

**Memory Discipline Observation**: Across a `1080 × 50,000` strip (28 tiles, `154.5 MiB` source RGB8), peak process RSS rose smoothly to `521.2 MiB` (model weights + decoded source + one active tile + overlay buffer), confirming sequential one-tile-at-a-time processing prevents unbounded RAM spikes.

## 3. Experimental Variant Release Benchmarks — `comic-text-bubble-v4-small-int8` (`10.6 MiB`, CPU)

Command: `cargo run --release --locked -p ruhmanga-detection --example detection_bench -- --model-id comic-text-bubble-v4-small-int8`

- **Model Verification (cached receipt)**: `0.83 ms`
- **ONNX Session Creation (cold)**: `474.95 ms` (`3.1×` faster startup than FP32)
- **Process RSS After Model Load**: `52.8 MiB` (`4.0×` lower baseline RAM than FP32)

| Resolution | Tiles | Cold Total | Warm Median Total | Warm Inference | Warm Preprocess | Accepted Regions (Dups Removed) | Measured Proc RSS | Speedup vs. FP32 |
|------------|-------|------------|-------------------|----------------|-----------------|----------------------------------|-------------------|------------------|
| `800 × 1200` | 1 | `271.40 ms` | `207.10 ms` | `187.49 ms` | `19.73 ms` | `2` (`0`) | `60.7 MiB` | `2.56×` |
| `1080 × 1920` | 1 | `212.84 ms` | `234.07 ms` | `205.73 ms` | `24.17 ms` | `4` (`0`) | `67.1 MiB` | `2.24×` |
| `1080 × 10000` | 6 | `1341.08 ms` | `1373.93 ms` | `1197.23 ms` | `173.65 ms` | `24` (`1`) | `117.1 MiB` | `2.48×` |
| `1080 × 30000` | 17 | `4323.96 ms` | `4286.51 ms` | `3734.01 ms` | `543.66 ms` | `65` (`13`) | `240.7 MiB` | `2.16×` |
| `1080 × 50000` | 28 | `6628.92 ms` | `6564.29 ms` | `5689.45 ms` | `860.85 ms` | `107` (`25`) | `364.3 MiB` | `2.30×` |

## 4. Three-Way Model Variant Comparison (Real CLI Evaluation)

Evaluated via `ruhmanga detect --device cpu` on the exact same `800 × 1200` B&W manga page (3 speech bubbles + 3 text blocks + 1 free SFX) and `1080 × 6000` 4-tile color webtoon strip (5 bubbles including 2 seam-crossing bubbles):

| Model ID | Disk Size | Manga `800×1200` Infer | Webtoon `1080×6000` (4t) Infer | Manga Regions (B / TB / FT / Rev) | Webtoon Regions (B / TB / FT / Rev) | Recommendation Status |
|----------|-----------|------------------------|--------------------------------|-----------------------------------|-------------------------------------|-----------------------|
| `comic-text-bubble-rtdetr-v2-fp32` | `160.7 MiB` | `633.32 ms` | `2251.02 ms` | `9` (`4 / 4 / 1 / 2`) | `11` (`5 / 6 / 0 / 1`) | **Recommended (Default)** — Reference fidelity, exact upstream parity |
| `comic-text-bubble-rtdetr-int8` | `41.8 MiB` | `961.94 ms` | `3005.44 ms` | `8` (`3 / 4 / 1 / 1`) | `13` (`5 / 8 / 0 / 3`) | **Not Recommended** on Zen 3 AVX2 CPUs — slower than FP32 due to INT8 dequantize overhead without AVX-512 VNNI |
| `comic-text-bubble-v4-small-int8` | `10.6 MiB` | `215.49 ms` | `777.34 ms` | `7` (`3 / 3 / 1 / 0`) | `10` (`5 / 5 / 0 / 0`) | **Experimental** — ~2.9× faster on CPU and 93% smaller; pending diverse real-manga recall benchmark before replacing default |

## 5. Upstream Python ONNX Runtime Reference Parity (`800 × 1200`, FP32)

Comparing `PIL.Image.resize((640, 640), BILINEAR)` + `onnxruntime` (Python 3.11) vs. `ruhmanga detect --device cpu` (Rust) on `comic_bw_manga_800x1200.png` across all 7 regions `>= 0.30`:

- **Region count (`>= 0.30`)**: `7` Python vs. `7` Rust (`+ 2` flagged `review_required` in `0.20..0.30`).
- **Maximum bounding-box coordinate delta**: **`0.01 px`** across all 28 coordinates (`x1, y1, x2, y2` × 7).
- **Maximum confidence score delta**: **`0.00004`** (`4e-5`).
- **`orig_target_sizes` order**: Confirmed **`[width, height]`** for all three models (`detector.onnx`, `detector_int8.onnx`, `detector-v4-s_int8.onnx`); passing `[height, width]` produced visibly distorted boxes exceeding image width (`x2 > 800`).

## 6. CUDA Execution Status (Honest Report)

- `ruhmanga detection self-test --device cuda`: **Failed cleanly (`EXIT=1`, no silent CPU fallback)** because `cudnn64_9.dll` is not installed on this host and strict CUDA mode rejects CPU-assigned graph nodes.
- `ruhmanga detection self-test --device auto`: **Passed (`EXIT=0`)**, recording the exact CUDA failure in `execution.fallback_reason` and executing cleanly on `CPUExecutionProvider`.
- **CUDA Detection Readiness**: **BLOCKED / NOT VERIFIED** on this host until NVIDIA cuDNN 9 (`cudnn64_9.dll`) is provisioned and mixed-EP vs. strict-CUDA graph placement for RT-DETR shape ops is benchmarked.
