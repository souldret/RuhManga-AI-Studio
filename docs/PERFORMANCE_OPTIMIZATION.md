# Performance Engineering & Measured Optimizations — RuhManga AI Studio

Every optimization applied in Task 011 was derived directly from the Phase C pre-optimization baseline (`outputs/task011_review/baseline_report.json`) and verified for **zero quality regression** (bit-exact `final_output_sha256` match!).

## 1. Optimization Ledger

### Optimization 1 — Auto-Mode cuDNN 9 Fast-Path for ONNX Vision Models
- **Bottleneck Identified**: In Phase C baseline, `Auto` mode on `sample_page.png` (`35.40 s`, `929.75 MiB` private RAM) was `8.67 s` slower and `+444 MiB` heavier than `CPU` (`26.73 s`, `485.15 MiB`) because every large ONNX Conv vision model attempted `build_strict_cuda_session`, initialized CUDA context + copied weights, failed on missing `cudnn64_9.dll`, and rebuilt on CPU.
- **Implemented Change**: Cached `cudnn9_detected` once inside `InitializedRuntime` (`crates/inference/src/runtime.rs`). In `ComputeDevice::Auto`, vision models `>= 1 MiB` skip doomed CUDA upload when `cudnn64_9.dll` is absent (while preserving strict `ComputeDevice::Cuda` failure semantics and allowing small non-Conv models like `add_self_f32.onnx` to run on CUDA).
- **Measured Impact**: Single-page B&W Manga (`Fast`, `Auto`, `--no-cache`) dropped from **`35.40 s` -> `24.98 s`** (**`-29.42%`**, **`1.42×`** speedup); `Detect` dropped **`4.80 s` -> `2.36 s`** (**`-50.81%`**); `Clean` (LaMa) dropped **`21.87 s` -> `15.38 s`** (**`-29.66%`**).
- **Output Parity**: **Bit-exact** (`SHA-256 = bad4e66708c9af30ba7aba9a73c34ca054f4f3a5adcc2b2ccbeeea7e0173a5b3`).
- **Decision**: **ENABLED BY DEFAULT**.

### Optimization 2 — Persistent Warm Vision Worker Session Store + Warm `llama-server` Reuse
- **Bottleneck Identified**: In Phase C baseline, 3 consecutive Korean manhwa pages (`--no-cache`) performed **`12`** cold model loads taking **`17.46 s`** (`66.2%` of total `26.38 s` wall time).
- **Implemented Change**: Persistent `WorkerSessionStore` inside `ruhmanga-vision-worker` (reusing RT-DETR, Comic Text Mask, `OcrEngine`, `CleanerEngine`) + coordinated warm `TranslationEngine` (`llama-server`) in `StudioBackendController::run_consecutive_pages` (`ruhmanga pipeline run-batch`).
- **Measured Impact**: 3 consecutive pages dropped from **`26.38 s` -> `10.95 s`** (**`-58.49%`**, **`2.41×`** speedup); model loads dropped **`12` -> `4`** (**`-66.67%`**); warm pages 2 & 3 completed end-to-end in **`1.84 s / page`**! Over 10 consecutive pages: `4` loads instead of `40` (**`-90.0%`**), mean **`2.35 s / page`**.
- **Output Parity**: **Bit-exact** (`outside_allowed_changed_pixels == 0`, 10/10 validations passed).
- **Decision**: **ENABLED BY DEFAULT** (disabled under `LowMemory` profile to free memory immediately).

### Optimization 3 — ONNX Runtime Session Tuning & Coordinated CPU Thread Budget
- **Implemented Change**: Configured `GraphOptimizationLevel::Level3`, `enable_memory_pattern = true`, `enable_cpu_mem_arena = true`, `CudaArenaStrategy::SameAsRequested`, `CudnnAlgoSearch::Heuristic` (avoiding `Exhaustive` init spikes), and `CpuThreadBudget` (`onnx_intra_op_threads = 6`, `onnx_inter_op_threads = 1`, `llama_cpp_threads = 5` on 6C/12T Ryzen 5 5500) passed into `InitializedRuntime::default_tuning()`.
- **Output Parity**: **Bit-exact** (`0` pixel diffs).
- **Decision**: **ENABLED BY DEFAULT**.

### Optimization 4 — Native Process Isolation (`ruhmanga-vision-worker`)
- **Trade-Off Analysis**: Adds **`+1,650.19 ms`** cold single-page IPC/staging overhead (`24.98 s` isolated worker vs `23.33 s` optimized in-process) in exchange for **95.4%–97.7% lower parent process RAM** (`35.66 MiB` WS / `21.25 MiB` private vs `506.05 MiB` / `559.48 MiB`), zero-crash parent survival on native faults, Windows Job Object orphan prevention, and `2.41×` multi-page warm reuse!
- **Decision**: **ENABLED BY DEFAULT** (`--execution-mode in-process` retained for debugging/benchmarking).

### Evaluated & Not Enabled by Default
- **ONNX CUDA Graphs & I/O Binding GPU-resident tensors**: Not enabled by default because ONNX vision models currently execute on CPU EP on this host (missing `cudnn64_9.dll`) and `LaMa`/`PP-OCRv5` use dynamic spatial shapes where static CUDA Graph capture is incompatible; `ort::value::TensorRef` zero-copy input views remain active on all models.
- **TensorFloat-32 (TF32)**: Not enabled without CUDA cuDNN 9 parity verification.
