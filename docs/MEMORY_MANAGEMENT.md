# Memory Management, Pressure Policy & Leak Investigation — RuhManga AI Studio

## 1. Windows Memory Measurement Methodology

`ruhmanga-resources` uses Win32 `K32GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX`) to separate two distinct OS metrics that are never mixed:
- **Working Set (`WorkingSetSize` / `PeakWorkingSetSize`)**: Physical RAM pages currently resident in the process's working set (shared DLL pages may appear in multiple processes).
- **Private Commit (`PrivateUsage` / `PeakPagefileUsage`)**: Process-exclusive private committed virtual memory.
- **Device-Wide GPU VRAM (`nvidia-smi`)**: Total/used/free VRAM across the entire GPU (reflects external apps on Windows WDDM; per-process VRAM is honestly marked `Unavailable`).

## 2. Memory Pressure Policy (`MemoryPressureLevel`)

| Level | Trigger (RAM or VRAM) | Scheduler & Pipeline Response |
|-------|-----------------------|-------------------------------|
| `Normal` | Free >= `2×` reserve | Full configured batch/tile sizes and warm worker session reuse. |
| `Moderate` | `1×`..`2×` reserve | Clamps adaptive batch <= `2`, caps LaMa tile at `768 px`. |
| `High` | `< 1×` reserve | Clamps batch = `1`, caps LaMa tile at `512 px`, evicts idle sessions, stops cached `llama-server` before LaMa. |
| `Critical` | `< 0.5×` reserve | Rejects new non-interactive heavy inference tasks to keep the desktop responsive. |
| `Unknown` | Telemetry unavailable | Falls back to conservative budget without fabricating `0 MiB`. |

RuhManga never closes user applications, never alters Windows pagefile settings, and never modifies NVIDIA driver settings.

## 3. 10-Iteration Long-Run Stability & Memory Leak Investigation

Measured via `ruhmanga pipeline run-batch` running **10 consecutive full Korean manhwa pages** (`--no-cache`, real RT-DETR + Comic Text Mask + PP-OCRv5 Korean + Hy-MT3-1.8B CUDA + Classical Cleaner + Turkish Typesetting):
- **Total Wall Time**: `23,467.23 ms` (`2.35 s/page` mean; Page 1 cold `5.48 s`; Pages 2–10 steady warm `1.75 s – 1.96 s` with zero latency drift).
- **Total Model Loads**: **`4`** (vs. `40` without session reuse — **`-90.0%`**).
- **Parent Peak Working Set**: **`37.12 MiB`** across all 10 iterations (vs. `35.41 MiB` on 1 page — flat, zero parent leak!).
- **Parent Peak Private Commit**: **`22.35 MiB`** across all 10 iterations (vs. `21.41 MiB` on 1 page — flat!).
- **Device-Wide VRAM**: `1,430 MiB` before -> `3,124 MiB` peak (`+1,694 MiB` Hy-MT3-1.8B CUDA) -> **`1,427 MiB`** after shutdown (**`0 MiB` leaked**).
- **Crashes / Restarts / Orphans / Outside Pixel Diffs**: `0` / `0` / `0` / `0`.
