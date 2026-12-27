# Resource Manager & Hardware Telemetry — RuhManga AI Studio

`ruhmanga-resources` (`crates/resources/`) provides centralized hardware detection, live rate-limited hardware telemetry, dynamic resource budgets, CPU thread coordination, GPU/CPU scheduling, model lifecycle tracking, OOM recovery policy, and audited Windows Job Objects.

## 1. Extended Hardware Detection & 5-Stage CUDA Readiness Ladder

Extending `ruhmanga-core::hardware`, `collect_extended_hardware_info` collects:
- **CPU**: model, architecture, physical cores, logical processors, `std::thread::available_parallelism`, AVX/AVX2/AVX-512F.
- **RAM & Process Memory**: total/available physical RAM plus Windows `K32GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX`) separating physical **Working Set** (`working_set_bytes`, `peak_working_set_bytes`) from **Private Commit Bytes** (`private_commit_bytes`, `peak_commit_bytes`).
- **GPU**: NVIDIA `nvidia-smi` extended CSV probing (3s bounded timeout, float-safe parsing for decimal temperatures like `40.53°C`, `[N/A]`/`[Not Supported]` handling, PCI bus ID, driver version, VRAM total/used/free, GPU/memory utilization).
- **Explicit 5-Stage CUDA Readiness Ladder (`CudaReadinessLadder`)**:
  1. `gpu_detected`
  2. `cuda_backend_available` (plus separate `cudnn9_available` check)
  3. `cuda_provider_registered`
  4. `cuda_session_created`
  5. `cuda_execution_verified`
  - Separates `onnx_vision_cuda_ready` (requires `cudnn64_9.dll`) from `llama_cpp_cuda_ready` (`ggml-cuda.dll` + `cudart64_13.dll`, does **not** require cuDNN 9).

## 2. Live Telemetry & Honest Measurement Semantics

Every telemetry metric carries an explicit `MeasurementState`:
- `Measured`: directly observed from OS / `nvidia-smi` within freshness window.
- `Estimated`: modeled footprint (e.g., estimated resident model bytes).
- `Unavailable`: genuinely unavailable on host (never fabricated as `0 MiB`).
- `Stale`: cached sample older than `stale_after_ms` (`15,000 ms`).

### Windows WDDM Limitation Disclosure
On Windows WDDM display drivers, NVML / `nvidia-smi` typically cannot report reliable per-process GPU VRAM usage. `GpuTelemetrySample` sets `per_process_vram_bytes = None` and `per_process_vram_state = MeasurementState::Unavailable`, and explicitly discloses that device-wide VRAM includes external applications (Windows DWM, browsers, etc.).

### Rate-Limited Sampling Overhead
`TelemetryCollector` caches GPU probes (`active_interval_ms = 1500 ms`, `idle_interval_ms = 8000 ms`) so `nvidia-smi` is never spawned per region or per tile. Measured single fresh sample overhead on the Windows 11 test host: **`43.0–64.1 ms`**; cached reads complete in `< 1 ms`.

## 3. Hard vs. Advisory Resource Budget Semantics

`ResourceBudget` explicitly distinguishes OS-enforced hard limits from advisory budgets:

| Field | Semantics |
|-------|-----------|
| `maximum_worker_committed_memory_bytes` | **Hard OS limit** on Windows (`JOB_OBJECT_LIMIT_PROCESS_MEMORY`) — bounds committed virtual bytes, NOT physical working set or GPU VRAM. |
| `maximum_tensor_bytes`, `maximum_inference_pixels`, `maximum_ipc_message_bytes` | **Hard runtime checks** enforced before allocation. |
| `onnx_cuda_arena_limit_bytes` | **Advisory arena cap** (`gpu_mem_limit`) — bounds only ONNX CUDA EP memory arena; weights, CUDA context, and cuDNN workspace still allocate outside it. |
| `maximum_gpu_memory_budget_bytes`, `minimum_free_vram_reserve_bytes`, `minimum_available_system_memory_bytes` | **Advisory scheduler budgets** reserving headroom (`1.5 GiB` VRAM / `2 GiB` RAM on 12 GB GPU / 16 GB RAM hosts) so Windows desktop remains responsive. |

## 4. Coordinated CPU Thread Budgeting (`CpuThreadBudget`)

Prevents thread oversubscription across Rayon, ONNX Runtime, and `llama.cpp`:
- On the 6-core / 12-thread AMD Ryzen 5 5500 host: `onnx_intra_op_threads = 6` (physical cores), `onnx_inter_op_threads = 1`, `llama_cpp_threads = 5`, `rayon_worker_threads = 6`, `background_io_threads = 1`.

## Task 012 — Desktop Live Telemetry Integration

`DesktopAppState` (`apps/desktop/src-tauri/src/state.rs`) warms `TelemetryCollector` once at startup and streams bounded `PerformanceDiagnosticsSnapshot` samples to the React `PerformancePage` (60-sample SVG sparklines) and global `StatusBar`, preserving honest Windows WDDM `unavailable` per-process VRAM reporting and dynamically applying user RAM/VRAM/CPU thread budget updates via `StudioBackendController::update_resource_budget`.
