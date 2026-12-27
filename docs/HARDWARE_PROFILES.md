# Hardware-Aware Performance Profiles — RuhManga AI Studio

`HardwareProfile` (`crates/resources/src/profiles.rs`) is strictly decoupled from Task 010's quality presets (`Fast`, `Balanced`, `Accurate`):
- **Quality preset** decides *what* translation/segmentation/layout quality to target.
- **Hardware profile** decides *how* that workload runs on the host (device routing, CPU thread budgets, warm worker retention, and conservative memory reserves).

## 1. Available Hardware Profiles

| Profile | Behavior |
|---------|----------|
| `Auto` (Default) | Evaluates **actual live available** RAM and VRAM (never blind total VRAM!). Routes ONNX vision directly to CPU EP when `cudnn64_9.dll` is absent (eliminating futile CUDA context upload), selects `LowMemory` if live available RAM `< 4 GiB` or free VRAM `< 3 GiB`, or `Balanced` with warm session reuse when headroom is sufficient. |
| `CpuOnly` | Disables GPU budgets (`maximum_gpu_memory_budget_bytes = 0`), forces CPU execution across both ONNX vision and `llama.cpp`. |
| `LowMemory` | Tightens model memory cap (`<= 2 GiB`), forces `batch = 1`, bounds pending queue to `4`, caps translation context to `2048`, sets `maximum_cpu_threads <= 4`, and unloads idle worker sessions after each stage (`keep_vision_worker_warm = false`). |
| `Balanced` | Leaves `1.5 GiB` VRAM / `2 GiB` RAM desktop reserve, runs physical-core thread budgets, keeps isolated vision worker warm across consecutive pages, stops `llama-server` before LaMa when memory is tight. |
| `HighPerformance` | Raises queue/batch ceilings (`batch <= 8` where models support dynamic batching) and expands CPU thread caps while still preserving desktop reserves. |
| `Custom` | Uses caller-supplied `ResourceBudget` overrides. |

## 2. Non-Silent Quality Preservation Rule

Hardware profiling **never** silently swaps a user's selected `Hy-MT3-7B` model for `Hy-MT3-1.8B`. When live available VRAM is below `6 GiB`, `resolve_hardware_profile` emits an explicit advisory warning in `HardwareRecommendation::advisories` and lets `Auto` device placement fall back cleanly to CPU rather than silently degrading translation quality.

## 3. CLI Usage

```powershell
ruhmanga resources recommend
ruhmanga resources plan --image-width 1080 --image-height 6000
ruhmanga run --input page.png --language korean --hardware-profile low-memory --output final.png
ruhmanga run --input page.png --language korean --hardware-profile auto --output final.png
```
