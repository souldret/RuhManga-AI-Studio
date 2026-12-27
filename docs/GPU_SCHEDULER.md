# GPU & CPU Resource Scheduler — RuhManga AI Studio

`ResourceScheduler` (`crates/resources/src/scheduler.rs`) provides thread-safe admission control, atomic RAM/VRAM reservation accounting, RAII lease cleanup, bounded queue backpressure, adaptive batch planning, and stage-specific adaptive tiling.

## 1. Admission Control & Zero-Leak RAII Leases

Before executing a heavy inference stage, callers submit a `ResourceRequest` declaring `requested_device`, `estimated_ram_bytes`, `estimated_vram_bytes`, `estimated_tensor_bytes`, `batch_size`, `priority`, and `requires_gpu_slot`.

`ResourceScheduler::try_admit` atomically evaluates hard tensor caps, live `MemoryPressureLevel`, concurrency ceilings (`maximum_concurrent_inference_requests = 1` default), RAM reservation ceilings, and GPU VRAM headroom (minus `minimum_free_vram_reserve_bytes`) and returns one of:
- `Admitted { reservation_id, granted_device, granted_batch_size }` + RAII `ResourceLease` (automatically releases reservation on `Drop`, preventing leaked reservations even on early errors!)
- `Queued { queue_position }` (bounded by `maximum_pending_tasks`; FIFO within equal `TaskPriority` to prevent starvation)
- `RequiresModelEviction { needed_vram_bytes, needed_ram_bytes }`
- `RequiresSmallerBatch { recommended_batch_size }`
- `RequiresSmallerTile { reason }`
- `RequiresDeviceFallback { target_device, reason }` (**only** when `requested_device == Auto`; strict `Cuda` requests are explicitly `Rejected` rather than silently falling back!)
- `Rejected { reason }`

## 2. Verified Adaptive Batch Capabilities (`ModelBatchCapabilities`)

Models with fixed batch axis `1` are never batched above `1`:

| Model | Dynamic Batch Axis | Verified Max Batch | Default Safe Policy |
|-------|--------------------|--------------------|---------------------|
| `comic-text-bubble-rtdetr-v2-fp32` | Yes (`[N, 3, 640, 640]`) | `4` | Adaptive `1..=4` (clamped to `1` under `High`/`Critical` pressure) |
| `comic-text-mask-fp32` | **No (Fixed `1`)** | `1` | Always `1` |
| `manga-ocr-base-onnx` | No (Autoregressive) | `1` | Always `1` |
| `paddle-ocr-v5-{ko,zh,en}` | Yes (`[N, 3, 48, W]`) | `4` | Adaptive `1..=4` (clamped under pressure) |
| `lama-manga-dynamic-fp32` | **No (Batch `1`, Dynamic H/W)** | `1` | Always `1` |

## 3. Stage-Specific Adaptive Tiling (`plan_adaptive_tiling`)

Detection tiling and LaMa inpainting tiling are strictly decoupled:
- **Detection**: preserves full page width (`1080 × 2048` with `256 px` overlap under `Normal` pressure; `1080 × 1600` under `High`/`Critical` pressure) to keep speech bubble geometry intact.
- **LaMa Inpainting**: bounds crop tiles to `1024 × 1024` (`Normal`), `768 × 768` (`Moderate`), or `512 × 512` (`High`/`Critical` or `LowMemory`) with `64 px` overlap while preserving global image coordinates.
