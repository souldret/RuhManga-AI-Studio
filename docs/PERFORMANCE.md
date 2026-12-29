# Performance Methodology — RuhManga AI Studio

> **Policy**: No performance claims, speedup numbers, or throughput guarantees may be stated in documentation, release notes, or CLI output without reproducible measurements collected on documented hardware.

As of **Task 002**, a deterministic smoke-test measurement harness exists in `ruhmanga-inference` (`ruhmanga inference self-test`) covering runtime initialization, session creation, cold first inference, repeated warm inference statistics (mean, median, min, max in microseconds), process RAM (`sysinfo`), and host GPU VRAM snapshots (`nvidia-smi`).

> **Important Scope Caveat**: The Task 002 smoke-test model (`Y = X + X`, 4-element `float32` `Add`, 194 bytes) validates runtime execution and timing infrastructure only. **It does not represent real manga detection, segmentation, OCR, inpainting, or LLM translation performance.** Full-model benchmarks will be recorded only after real vision/language models are integrated in future phases.

This document defines the measurement methodology required across all phases.

## 1. Resource Measurement Methods

All benchmarks must record the exact hardware and software baseline (OS build, CPU, system RAM, GPU model, VRAM, NVIDIA driver version, Rust version, build profile `--release`, and model quantization/opset).

### 1.1 System RAM
- Measure per-process working set and private bytes separately for:
  - Main host / UI process.
  - AI worker process(es).
- Capture both **steady-state idle RAM** and **peak RAM** during high-resolution page and long webtoon strip processing (using Windows `GetProcessMemoryInfo` / Performance Counters or dedicated benchmark harness sampling at fixed intervals).

### 1.2 GPU VRAM
- Measure dedicated GPU memory usage via `nvidia-smi` / NVML before model load, immediately after model load, during peak batch/tile inference, and after model unload.
- Specifically verify VRAM return-to-baseline after unloading models or cancelling an active worker job to catch native allocator leaks.

### 1.3 CPU Utilization
- Measure wall-clock time, user/kernel CPU time, and thread utilization across Rayon CPU pools and ONNX/llama.cpp CPU fallback threads.
- Verify that UI responsiveness remains smooth while background worker threads saturate compute.

## 2. Cold Start vs. Warm Inference

Every AI stage benchmark must explicitly separate two distinct measurements:

| Metric | Definition | What It Captures |
|--------|------------|------------------|
| **Cold Start** | Time from worker process spawn (or model load request) to completion of the first inference output. | Disk I/O, SHA-256 verification (if cold), ONNX graph optimization / CUDA kernel JIT compilation, weight upload to VRAM, first forward pass. |
| **Warm Inference** | Median (`p50`) and tail (`p95`) latency across subsequent runs (minimum 10–20 iterations after warmup) with the model already resident in memory. | Steady-state throughput for multi-page and batch chapter translation. |

Mixing cold-start latency into warm averages—or reporting warm latency as end-to-end startup time—is prohibited.

## 3. Per-Image & Per-Chapter Processing Time

When full pipeline stages become operational, benchmarks must track:

- **Stage Breakdown per Page**: Detection, segmentation, OCR (scaled by detected text block count), inpainting, translation (scaled by token count), typesetting, and image encoding.
- **Standard Manga Page Profile**: e.g., `1200 x 1800 px` grayscale/RGB page with realistic bubble density.
- **Long Webtoon / Manhwa Strip Profile**: e.g., `800 x 25,000 px` vertical strip measuring slicing overhead, tile count, and stitching time.
- **Chapter Batch Profile**: Total wall-clock time for a multi-page chapter (e.g., 20–40 pages), including model swap overhead on a 12 GB VRAM target (such as NVIDIA GeForce RTX 3060) and CPU-only fallback mode.

## 4. Benchmark Reporting Requirements

Every future performance report must include:
1. Git commit SHA and exact Cargo build profile (`release`).
2. Model identifier, format, quantization, and input resolution.
3. Hardware & driver environment snapshot (matching `ruhmanga doctor`).
4. Raw sample count, `p50`, `p95`, peak RAM, and peak VRAM.
5. Confirmation of whether execution ran on CUDA or CPU fallback.

## 5. Task 003 Measured Image Engine Baselines (`--release`)

Hardware baseline: Windows 11 Pro (`10.0.26300`), AMD Ryzen 5 5500 (6C/12T), 15.87 GiB RAM, Rust `1.99.0`, `cargo run --release -p ruhmanga-image --example image_bench`.

| Resolution | Iters | Calc RGB8 | Metadata Inspect | PNG Decode | PNG Encode (Fast) | WebP Lossless | Resize (`->640x640`) | Letterbox (`->640`) | Tensor NCHW 640 | Tile Extract (All) | Stitch Full | Measured Proc Mem |
|------------|-------|-----------|------------------|------------|-------------------|---------------|----------------------|---------------------|-----------------|--------------------|-------------|-------------------|
| `1080 × 1920` | 5 | `5.9 MiB` | `0.012 ms` | `16.13 ms` | `14.54 ms` | `16.39 ms` | `18.51 ms` | `16.90 ms` | `2.07 ms` | `1.56 ms` (1 t) | `1.10 ms` | `20.8 MiB` |
| `2048 × 4096` | 3 | `24.0 MiB` | `0.049 ms` | `65.50 ms` | `58.74 ms` | `68.18 ms` | `34.11 ms` (tile) | `32.81 ms` | `1.82 ms` | `7.17 ms` (3 t) | `4.31 ms` | `45.4 MiB` |
| `1080 × 10000` | 3 | `30.9 MiB` | `0.026 ms` | `83.97 ms` | `75.90 ms` | `107.46 ms` | `19.43 ms` (tile) | `17.32 ms` | `1.65 ms` | `9.88 ms` (6 t) | `6.40 ms` | `47.3 MiB` |
| `1080 × 30000` | 2 | `92.7 MiB` | `0.032 ms` | `283.51 ms` | `227.28 ms` | N/A (>16383px spec) | `24.75 ms` (tile) | `21.30 ms` | `2.21 ms` | `35.88 ms` (17 t) | `23.25 ms` | `109.1 MiB` |
| `1080 × 50000` | 2 | `154.5 MiB` | `0.063 ms` | `407.22 ms` | `353.85 ms` | N/A (>16383px spec) | `18.52 ms` (tile) | `17.68 ms` | `1.54 ms` | `54.01 ms` (28 t) | `35.81 ms` | `170.9 MiB` |

- These measurements cover pure-Rust CPU image processing only and do **not** represent AI model inference latency.
- `fast_image_resize` was not added in Task 003 because per-tile bilinear letterbox (`~17–19 ms` per `1080×2048` tile) is well within interactive and batch budgets; SIMD resize optimization remains a clean future option if profiling later shows resize as a bottleneck.

## 6. Task 004 Measured RT-DETR Detection Baselines (`--release`, CPU)

Hardware baseline: same host (`AMD Ryzen 5 5500`, `15.87 GiB RAM`, ONNX Runtime `v1.31.0`, `CPUExecutionProvider`; CUDA detection blocked on host due to missing `cudnn64_9.dll`). Full variant tables, Python parity, and cold/warm breakdown live in [docs/DETECTION_BENCHMARKS.md](DETECTION_BENCHMARKS.md).

| Model | Resolution | Tiles | Warm Median Total | Warm Inference | Warm Preprocess | Measured Proc RSS |
|-------|------------|-------|-------------------|----------------|-----------------|-------------------|
| `comic-text-bubble-rtdetr-v2-fp32` (`160.7 MiB`) | `800 × 1200` | 1 | `529.37 ms` | `509.45 ms` | `19.81 ms` | `217.7 MiB` |
| `comic-text-bubble-rtdetr-v2-fp32` (`160.7 MiB`) | `1080 × 1920` | 1 | `523.52 ms` | `495.35 ms` | `21.53 ms` | `224.1 MiB` |
| `comic-text-bubble-rtdetr-v2-fp32` (`160.7 MiB`) | `1080 × 10000` | 6 | `3400.75 ms` | `3215.15 ms` | `182.35 ms` | `274.0 MiB` |
| `comic-text-bubble-rtdetr-v2-fp32` (`160.7 MiB`) | `1080 × 30000` | 17 | `9252.92 ms` | `8746.90 ms` | `497.81 ms` | `397.7 MiB` |
| `comic-text-bubble-rtdetr-v2-fp32` (`160.7 MiB`) | `1080 × 50000` | 28 | `15090.51 ms` | `14289.00 ms` | `787.62 ms` | `521.2 MiB` |
| `comic-text-bubble-v4-small-int8` (`10.6 MiB`, Experimental) | `800 × 1200` | 1 | `207.10 ms` | `187.49 ms` | `19.73 ms` | `60.7 MiB` |
| `comic-text-bubble-v4-small-int8` (`10.6 MiB`, Experimental) | `1080 × 50000` | 28 | `6564.29 ms` | `5689.45 ms` | `860.85 ms` | `364.3 MiB` |

## 7. Task 005 Measured Text Segmentation Baselines (`--release`, CPU)

Hardware baseline: same host (`CPUExecutionProvider`; CUDA blocked by missing host `cudnn64_9.dll`). Full tables, p95 latencies, Python parity, and synthetic ground-truth comparisons live in [docs/SEGMENTATION_BENCHMARKS.md](SEGMENTATION_BENCHMARKS.md).

| Model | Scenario | Regions | Total / Median | Throughput | Measured Proc RSS |
|-------|----------|---------|----------------|------------|-------------------|
| `comic-text-mask-fp32` (`54.7 MiB`, MIT) | Single Region (25 warm iters) | 1 | `92.96 ms` (`p95 94.94 ms`) | `10.76 reg/s` | `95.0 MiB` |
| `comic-text-mask-fp32` (`54.7 MiB`, MIT) | 100 Regions (`1080 × 14400`) | 100 | `9054.92 ms` (`90.55 ms/reg`) | `11.04 reg/s` | `139.3 MiB` |
| `comic-text-mask-fp32` (`54.7 MiB`, MIT) | Webtoon + Full Disk I/O (`1080 × 20000`) | 30 | `3932.43 ms` | `7.63 reg/s` | `157.3 MiB` |
| `comic-text-mask-distill-int8` (`13.8 MiB`, DINOv3) | Single Region (25 warm iters) | 1 | `38.86 ms` (`p95 40.07 ms`) | `25.73 reg/s` | `53.2 MiB` |
| `comic-text-mask-distill-int8` (`13.8 MiB`, DINOv3) | 100 Regions (`1080 × 14400`) | 100 | `3641.93 ms` (`36.42 ms/reg`) | `27.46 reg/s` | `97.9 MiB` |

## 8. Task 006 Measured Multilingual OCR Baselines (`--release`, CPU)

Hardware baseline: same host (`CPUExecutionProvider`; CUDA OCR blocked by missing host `cudnn64_9.dll`). Full Python parity (7/7), 5-language accuracy evaluation, Manga OCR Base vs. 2025 comparison, and E2E pipeline timings live in [docs/OCR_BENCHMARKS.md](OCR_BENCHMARKS.md).

| Model | Scenario | Load Time | Warm Median | Warm p95 | Throughput | Measured Proc RSS |
|-------|----------|-----------|-------------|----------|------------|-------------------|
| `manga-ocr-base-onnx` (`439.5 MiB`, `Apache-2.0`) | Single JP crop (8 warm runs) | `1069.03 ms` | `224.13 ms` (`enc=150.62`, `dec=63.28`) | `352.41 ms` | `83.9 tok/s` | `479.1 MiB` |
| `paddle-ocr-v5-english` (`7.5 MiB`, `Apache-2.0`) | Single EN line (15 warm runs) | `315.10 ms` | `10.98 ms` | `13.72 ms` | `91.1 lines/s` | `46.5 MiB` |
| `paddle-ocr-v5-korean` (`12.8 MiB`, `Apache-2.0`) | Single KO line (15 warm runs) | `326.04 ms` | `10.49 ms` | `13.69 ms` | `95.3 lines/s` | `54.5 MiB` |
| `paddle-ocr-v5-chinese` (`80.6 MiB`, `Apache-2.0`) | Single ZH line (15 warm runs) | `427.61 ms` | `33.08 ms` | `34.43 ms` | `30.2 lines/s` | `122.7 MiB` |
| `paddle-ocr-v5-english` (Session Reused) | 100 Regions (`1080 × 2856`) | `0.00 ms` | `684.31 ms` (`6.84 ms/reg`) | N/A | `146.1 reg/s` | `57.5 MiB` |
| `paddle-ocr-v5-korean` (Long Webtoon) | 30 Regions (`1080 × 6000`) | `325.31 ms` | `272.83 ms` (`9.09 ms/reg`) | N/A | `110.0 reg/s` | `84.8 MiB` |
| All 4 Primary OCR Models Resident | Mixed-Language Switching | `0.00 ms` on reuse | `7.88–195.98 ms/step` | N/A | N/A | `616.1 MiB` peak |

---

## 9. Task 007 Local AI Translation Baselines (`--release`, CPU & NVIDIA RTX 3060 CUDA)

Measured on the Windows 11 x64 host (AMD Ryzen 5 5500, `15.87 GiB` RAM, NVIDIA GeForce RTX 3060 `12288 MiB` VRAM, official `ggml-org/llama.cpp b13721` CUDA 13.5 + CPU runtime) via `target\release\examples\translation_bench.exe` and the 100-unit 5-language evaluation suite. Full tables and linguistic failure notes are recorded in [TRANSLATION_BENCHMARKS.md](TRANSLATION_BENCHMARKS.md).

| Model | Device | GPU Layers | Cold Startup | Warm 10-Unit Mean | Generation Throughput | 25-Unit 100% Cache Hit | VRAM Delta (`nvidia-smi`) | Host Rust RSS |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `hy-mt3-1.8b-q4-k-m` | CPU | `0` | `1.52–1.93 s` | `1167.3 ms/unit` (`51.4 tr/min`) | `8.8–11.5 tok/s` | `0.27 ms` | `+32 MiB` (system noise) | `16.6 MiB` |
| `hy-mt3-1.8b-q4-k-m` | CUDA | `33/33` | `1.53 s` | `103.6 ms/unit` (`578.9 tr/min`) | `93.9–120.1 tok/s` | `0.17 ms` | `+1709 MiB` (`1490 -> 3199 MiB`) | `17.0 MiB` |
| `hy-mt3-7b-q4-k-m` | CUDA | `33/33` | `3.33–3.75 s` | `291.9 ms/unit` (`205.6 tr/min`) | `37.9–43.8 tok/s` | `0.23 ms` | `+5628 MiB` (`1479 -> 7107 MiB`) | `17.0 MiB` |
| `hy-mt3-7b-q4-k-m` (100-unit 5-lang eval) | CUDA | `33/33` | `3.33–3.75 s` | `442.6 ms/unit` (`44.26 s` / 100 units) | — | — | Released to `1490 MiB` on exit | — |

Key verified engineering takeaways:
- Unlike ONNX Runtime vision models (which currently lack `cudnn64_9.dll` on this host), `llama.cpp b13721` CUDA offload uses `ggml-cuda.dll` + `cudart64_13.dll` + `cublas64_13.dll` and achieves **11.3×–13.6× speedup** on `Hy-MT3-1.8B` while running `Hy-MT3-7B` at `38–44 tok/s` entirely inside the RTX 3060's `12 GiB` VRAM.
- Process isolation keeps the Rust host binary at `~17 MiB` RSS and guarantees zero leaked VRAM or orphan `llama-server` child processes on shutdown.

---

## 10. Task 008 Adaptive AI Cleaner & LaMa Inpainting Baselines (`--release`, CPU EP)

Measured on the Windows 11 x64 host (AMD Ryzen 5 5500, `15.87 GiB` RAM, ONNX Runtime `1.31.0` `CPUExecutionProvider`; CUDA EP blocked by missing host `cudnn64_9.dll`) via `target\release\examples\cleaner_bench.exe` and the Task 008 evaluation suite. Full tables live in [CLEANER_BENCHMARKS.md](CLEANER_BENCHMARKS.md).

| Scenario | Strategy / Mode | Model Load | Warm Latency | Throughput | Outside-Mask Diff | Peak RSS |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| Off-White / Black / Colored Bubble (`256×192`) | `SolidFill` (Auto) | `0.0 ms` | `0.04–1.52 ms` | — | `0` | `~10 MiB` |
| Smooth Linear Gradient (`256×192`) | `GradientReconstruction` (Auto) | `0.0 ms` | `1.66–2.39 ms` | — | `0` | `~10 MiB` |
| LaMa Dynamic Crop (`128×128` → `1024×1024`) | `LaMaAi` (CPU EP) | `10.90 s` (once) | `187.4 ms` (`128²`) / `575.9 ms` (`256²`) / `2.61 s` (`512²`) / `5.76 s` (`768²`) / `10.57 s` (`1024²`) | — | `0` | `278–293 MiB` |
| 10-Region Mixed Bubble Page (`1080×1920`) | `Auto` vs `AI_ONLY` | `0.0 ms` vs `10.78 s` | **`107.3 ms`** vs `12.85 s` (**`119.7×`** speedup) | — | `0` | `~291 MiB` |
| 25-Region Mixed Page (`1080×1920`) | `Auto` vs `AI_ONLY` | `10.52 s` vs `10.72 s` | `1.82 s` vs `4.83 s` LaMa infer (**`2.65×`** less AI work) | — | `0` | `~621 MiB` |
| Korean Webtoon E2E (`1080×6000`, 6 bubbles) | `Auto` (SolidFill) | `0.0 ms` | **`782.7 ms`** total (incl. PNG + debug) | `7.7 reg/s` | `0` | — |
| Webtoon Stress (`1080×50000`, 100 regions, 30 AI) | `Auto` (Bounded Crops) | `~10.5 s` | `42.58 s` total | `2.3 reg/s` | `0` | `996.4 MiB` |

---

## 11. Task 009 Pure-Rust Turkish Typesetting Baselines (`--release`, CPU-Only, Zero AI Runtime)

Measured via `target\release\examples\typesetting_bench.exe` and `target\release\ruhmanga.exe` (`outputs/task009_review/eval_summary.json`). Full breakdown in [TYPESETTING_BENCHMARKS.md](TYPESETTING_BENCHMARKS.md).

| Scenario | Resolution | Layers | Layout (ms) | Render (ms) | Compose (ms) | Total (ms) | Outside-Allowed Diff |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| Cold Font Init (7 OFL-1.1 faces + Turkish `cmap`) | — | — | — | — | — | **`7.39 ms`** | — |
| Standard Manga Page (1 / 10 / 25 / 50 / 100 layers) | `1600×2400` | `1` / `50` / `100` | `9.25` / `142.87` / `287.22` | `2.83` / `47.40` / `66.01` | `15.77` / `25.85` / `12.01` | **`53.20`** / **`277.57`** / **`448.67`** | `0` |
| Long Vertical Webtoon (15 / 40 / 65 layers) | `1080×10k` / `30k` / `50k` | `15` / `40` / `65` | `39.60` / `103.83` / `245.99` | `31.42` / `58.94` / `127.44` | `44.50` / `128.72` / `263.86` | **`199.84`** / **`525.99`** / **`1,124.01`** | `0` |
| Effect Style (Bangers, stroke + shadow + `-6°` rot) | `440×180` | `1` (10-iter avg) | — | — | — | **`9.27 ms`** | `0` |
| Incremental 1-Layer Edit vs Full 50-Layer Render | `1600×2400` | `1` of `50` | — | — | — | **`477.56 ms`** vs `1,011.47 ms` (**`2.12×`**) | `0` |
| Real 8-Stage E2E Manga / Webtoon (incl. PNG I/O) | `800×1200` / `1080×6000` | `5` / `6` | `17.30` / `31.90` | `8.17` / `16.14` | `10.43` / `28.14` | **`219.74`** / **`626.16`** | `0` |

---

## 12. Task 010 Single-Command End-to-End Pipeline Baselines (`--release`, Real Local Models)

Measured via `target\release\ruhmanga.exe` (`outputs/task010_review/eval_summary.json` + warm 6/6 cache checks). Full per-stage breakdown lives in [PIPELINE_BENCHMARKS.md](PIPELINE_BENCHMARKS.md).

| Scenario | Dimensions | Preset / Device | CLI Wall | Translation Provider | Cleaner | Coverage | Outside Diff |
| :--- | :--- | :--- | :---: | :--- | :--- | :---: | :---: |
| English Manga Cold (`sample_page.png`) | `800×1200` | `Fast` / `Auto` | **`28.08 s`** | `Hy-MT3-1.8B` **CUDA** (`3.39 s`) | LaMa CPU (`18.77 s`) | `5/5 (100%)` | `0` |
| English Manga Cold (Pure CPU) | `800×1200` | `Fast` / `CPU` | **`27.89 s`** | `Hy-MT3-1.8B` **CPU** (`3.70 s`) | LaMa CPU (`19.36 s`) | `5/5 (100%)` | `0` |
| Korean Long Webtoon Cold | `1080×6000` | `Balanced` / `Auto` | **`22.41 s`** | `Hy-MT3-7B` **CUDA** (`11.86 s`) | Classical `SolidFill` (`0.95 s`, `0 ms` LaMa) | `6/6 (100%)` | `0` |
| Japanese / ZH-S / ZH-T Manga Cold | `800×1000` | `Fast` / `Auto` | **`11.61 s`** / **`10.36 s`** / **`10.04 s`** | `Hy-MT3-1.8B` **CUDA** | Classical `SolidFill` (`0 ms` LaMa) | `3/3 (100%)` | `0` |
| Warm **6/6 Full Stage Cache Hit** (EN Fast / KO Balanced) | `800×1200` / `1080×6000` | Same | **`608 ms`** / **`897 ms`** | Cached (`46.2×` / `25.0×` speedup) | Cached | `100%` | `0` |
| Incremental Font Edit (`jobs edit-font --resume`) | `800×1200` | `Balanced` | **`797.7 ms`** | Preserved (`111.3×` vs cold) | Preserved | `5/5 (100%)` | `0` |
| Checkpoint Write Overhead (all 9 stages combined) | All | All | **`85–154 ms`** (`< 0.6%` of cold run) | — | — | — | — |

---

## 13. Task 011 Before-and-After Performance & Native Worker Isolation (`--release`, `--no-cache`)

Measured via `target\release\ruhmanga.exe` + `target\release\ruhmanga-vision-worker.exe` (`outputs/task011_review/before_after_comparison.json` & `memory_stability_report.json`). Full tables live in [PERFORMANCE_BASELINE.md](PERFORMANCE_BASELINE.md) and [PERFORMANCE_COMPARISON.md](PERFORMANCE_COMPARISON.md).

| Scenario (`--no-cache`, Bit-Exact Parity) | Baseline (Task 010) | Optimized (Task 011 Isolated Worker) | Speedup / Reduction | Parent Peak WS / Private |
| :--- | :---: | :---: | :---: | :---: |
| Single B&W Manga (`800×1200`, `Fast`, `Auto`, LaMa) | `35.40 s` | **`24.98 s`** (`+1.65 s` IPC vs opt. in-proc) | **`1.42×`** (`-29.42%`) | `772.5 / 929.8 MiB` -> **`35.7 / 21.3 MiB`** (`-95.4%`) |
| Long Korean Webtoon (`1080×6000`, `Fast`, `Auto`) | `11.71 s` | **`9.82 s`** | **`1.19×`** (`-16.12%`) | `629.6 / 791.8 MiB` -> **`93.8 / 79.9 MiB`** (`-85.1%`) |
| 3 Consecutive Manhwa Pages (`Fast`, `Auto`) | `26.38 s` (`12` loads) | **`10.95 s`** (`4` loads; warm **`1.84 s/page`**) | **`2.41×`** (`-58.49%`) | `614.1 / 776.4 MiB` -> **`36.3 / 21.8 MiB`** (`-94.1%`) |
| 10-Page Long-Run Stability (`Fast`, `Auto`) | `~88 s` (`40` loads) | **`23.47 s`** (`4` loads; `2.35 s/page` mean) | **`-90.0%` loads** | Flat **`37.1 / 22.4 MiB`**; VRAM `0 MiB` leak; `0` orphans |



## Task 012 — Desktop Application Performance Summary

Measured against standalone `target/release/ruhmanga-desktop.exe` (`20.08 MiB`, embedded Vite dist via `custom-protocol`) on Windows 11 x64 / Ryzen 5 5500 / 15.87 GiB RAM / RTX 3060 12 GiB:
- **Window Ready**: `3,235.1 ms` cold / `2,986.0–3,076.8 ms` warm (includes `StudioBackendController` init + initial GPU telemetry probe).
- **Idle Memory**: Rust host `36.6–38.3 MiB` Working Set (`12.6–14.0 MiB` Private Commit); WebView2 helper subprocesses `325.1–354.4 MiB` across 6–8 `msedgewebview2.exe` processes.
- **Desktop E2E Translation (`türkçe_örnek_ğüşöçİ_800x1200.png`)**: `25,220.4 ms` wall time vs `25,174.5 ms` pipeline time (`~45.9 ms` / `0.18%` desktop orchestration overhead, `0` outside-allowed pixel diffs).
- **Clean Shutdown**: `52.7–71.2 ms` typical idle `WM_CLOSE`, `0` orphan worker processes. Full breakdown in [DESKTOP_BENCHMARKS.md](DESKTOP_BENCHMARKS.md).


## Task 013 — Interactive Editor Benchmarks

Real release-mode benchmarks measured on Windows x64 (`outputs/task013_review/editor_benchmarks.json`):
- Document open (real job): `201.9 ms`; mask brush stroke: `11.5 ms`; polygon rasterization: `13.2 ms`; clone stamp: `18.1 ms`.
- Undo/Redo (`50` ops): `0.18 ms/op` undo, `0.11 ms/op` redo.
- Authoritative Rust composition scaling: `10` layers `38.4 ms`, `50` layers `125.3 ms`, `100` layers `206.6 ms`.
- Long webtoon bounded `1080×1024` viewport tiles (`3.32 MiB`): `1080×5000` (`99.5 ms`), `1080×10000` (`179.2 ms`), `1080×30000` (`578.2 ms`).
- Isolated regional AI reprocessing: OCR `349.7 ms` (CPU EP), `hy-mt3-7b-q4-k-m` retranslation `15,889 ms` (cold load), LaMa AI cleaning `25,030 ms` (CPU EP cold load). Full breakdown in [EDITOR_BENCHMARKS.md](EDITOR_BENCHMARKS.md).


## Task 014 — SQLite Scale & Memory Retrieval Performance

Measured on release build (`outputs/task014_review/memory_benchmarks.json`, SQLite `3.55.0`, `WAL`, `100` series, `10,000` glossary, `100,000` TM rows, `53.2 MiB` DB):
- **Glossary lookup (10k rows)**: `0.46 ms` median (`0.97 ms` p95) using `idx_glossary_series_scope`.
- **Exact TM lookup (100k rows)**: `7.75 ms` median (`10.10 ms` p95) using `idx_tm_series_lang_norm`.
- **Fuzzy TM lookup (100k rows, FTS5 + Dice)**: `8.21 ms` median (`10.44 ms` p95).
- **Full Context Retrieval + Immutable Snapshot (100k rows)**: `12.94 ms` median (`15.71 ms` p95).
- **Real LLM retrieval overhead (`hy-mt3-7b-q4-k-m`)**: `4.11 – 6.58 ms` (< `0.6%` of `933 – 1,767 ms` inference time).
- **Online Backup / Verified Restore (53.2 MiB DB)**: `1,695.21 ms` / `4,090.42 ms`.
See [MEMORY_BENCHMARKS.md](MEMORY_BENCHMARKS.md) for full tables.


## Task 015 — Multi-Chapter Batch Processing & Synthetic 300-Page Benchmarks

- **Real 2-Chapter / 4-Page Multilingual Offline AI Benchmark (`--no-cache`, `Fast`, `Auto`)**:
  - Standalone (4 cold jobs): `54.61 s` total (`13.65 s/page`, `4.39 pages/min`, `4` model loads).
  - Batch (`ruhmanga-batch`, warm worker + frozen SQLite snapshot): **`46.33 s`** total (`11.58 s/page`, `5.18 pages/min`, **`1`** model load = **`-75%` loads**, `3` session reuses, **`-15.17%`** wall time, `0` failed pages, `0` worker restarts, verified ZIP + CBZ exports).
- **Synthetic 300-Page / 10-Chapter SQLite Queue & Export Stress (`real_ai_inference = false`)**:
  - Scan & natural sort: `257.25 ms`; idempotent commit: `1,755.78 ms`; 300-page transactional claim/checkpoint/complete loop: `14,287.89 ms`; 10 verified ZIP archives (`Stored` vs `Deflate`): `1,084.50 ms` vs `1,101.56 ms`; SQLite DB `2.12 MiB` (`WAL` `3.97 MiB`).
See [BATCH_BENCHMARKS.md](BATCH_BENCHMARKS.md) for full tables.

## Task 016 — Publication Pipeline Release Benchmarks (`libwebp` + Verified ZIP)

Measured on Windows 11 Pro x64 (Ryzen 5 5500, 15.87 GiB RAM, `cargo run --release -p ruhmanga-publication --example task016_benchmark`):
- **Real Translated Chapters (`Chapter_101` & `Chapter_102` with Turkish `ruhmanga.net` watermark + chapter-end page + verified ZIP)**: `183 ms` (`60,607 B -> 47,782 B`, `-21.16%`) and `175 ms` (`69,435 B -> 51,422 B`, `-25.94%`), `0` AI models initialized.
- **300-Page Chapter Stress (`800×1200` WebP q85 + decode/SSIM verify)**: `24.43 s` (`81.45 ms/page`, flat linear scaling from `10 -> 300` pages).
- **Long Webtoon `1080×50,000` (`54M px`) Encoder-Aware Slicing + 5 WebP q85 Slices**: `5.01 s`, `~349 MiB` Working Set, `0` dropped/duplicated pixels.
- Full format comparison matrices (`PNG`, `Optimized PNG`, `Lossless WebP`, `WebP q75..95`, `JPEG q85`) are recorded in `docs/PUBLICATION_BENCHMARKS.md`.

## Task 017 — Quality Assurance Engine Release Benchmarks (`ruhmanga-quality`)

Measured on Windows 11 Pro x64 (Ryzen 5 5500, 15.87 GiB RAM, `cargo run --release -p ruhmanga-quality --example task017_benchmark`):
- **Deterministic Rule Evaluation (`Fast` / `Balanced` / `Deep`, `0` AI model loads)**: `1` region `0.012–0.035 ms`, `10` regions `0.054–0.064 ms`, `50` regions `0.219–0.276 ms`, `100` regions **`0.399–0.531 ms`**.
- **Incremental `ChangeScope::FontChanged` Recheck**: **`26.20 ms`** (including SQLite persistence + live Rust typesetting check) with **`3` cache hits** (upstream Detection/Segmentation/OCR/Translation skipped).
- **Controlled Correction A/B/C/D Modes**: Mode A `26.68 ms`, Mode B (`SuggestOnly`) `24.66 ms`, Mode C (candidate proposal) `2.46 ms`, Mode D (approved correction + recheck) `81.23 ms`, `100%` manual edit preservation, `0` unauthorized pixel changes.
- **Controlled 8-Category Defect Precision / Recall / F1**: Detection `0.923 / 1.000 / 0.960`, OCR `1.000 / 0.900 / 0.947`, Translation `1.000 / 0.917 / 0.957`, Segmentation / Terminology / Cleaner / Typesetting / Publication `1.000 / 1.000 / 1.000`.
- Full tables, real FP/FN examples, CER fixtures, and real `Chapter_101`/`Chapter_102` QA results are recorded in [QUALITY_BENCHMARKS.md](QUALITY_BENCHMARKS.md).

## Task 018 — Production Hardening, Bounded Cache & Frontend Bundle Benchmarks (`--release`)

Measured via `task018_cache_bench`, `task018_preview_bench`, Vite production build, and live `ruhmanga-desktop.exe` (`outputs/task018_review/*.json`):
- **Frontend Initial JS Chunk (`React.lazy` code-splitting)**: `599.17 kB` (`157.52 kB` gzip) -> **`329.11 kB`** (`96.66 kB` gzip, **`-45.07%`** raw); Vite `>500 kB` chunk warning eliminated.
- **LTO-thin + Symbol-Stripped Release Executables**: `ruhmanga.exe` `28.48 -> 27.84 MiB`, `ruhmanga-desktop.exe` `34.56 -> 34.33 MiB`, `ruhmanga-vision-worker.exe` `5.42 MiB`.
- **Bounded Stage Cache (`40` iters, `1 MiB` budget)**: store+prune median `20.66 ms` (`p95 25.46 ms`), verified hit lookup median **`0.542 ms`** (`p95 0.731 ms`), `988,140 B` (`within_budget = true`).
- **Bounded Quality SQLite Cache (`4,096 -> 3,072` rows)**: prune write `9.19 ms`, lookup **`0.029 ms`**.
- **50-Cycle Memory Stability**: Private Commit delta **`0 bytes`** (`3,317,760 -> 3,317,760 B`), Working Set delta `+118.8 KiB`.
- **`1080×5000` Webtoon Preview Cache**: Uncached resize+PNG `53.57 ms` vs warm buffer hit **`0.040 ms`** (**`1,330.9×`**), warm file hit `0.194 ms` (`p95 0.323 ms`), `get_storage_report` `5.75 ms`, `DesktopAppState` init `914.93 ms`.
- **Clean Desktop Shutdown (Warm)**: `59.6–89.5 ms` (`EXITED_CLEAN=True`), idle `40.4 MiB` WS / `13.8 MiB` Private, `0` orphan processes. See [PRODUCTION_READINESS.md](PRODUCTION_READINESS.md).
