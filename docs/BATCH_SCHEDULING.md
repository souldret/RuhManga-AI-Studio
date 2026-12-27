# Resource-Aware Batch Scheduling & Model Reuse (`crates/batch/src/scheduler.rs`)

## Zero-Duplication Resource Integration

`BatchService` delegates all vision/translation execution through `RealPipelinePageBackend`, holding a lock-free `Arc<PipelineEngine>` and cloned `ModelLifecycleManager` from Task 011's `StudioBackendController`.

- **No second worker pool**: Vision inference continues to run inside the single supervised `ruhmanga-vision-worker.exe` (Windows Job Object attached), and local GGUF translation shares the coordinated `llama-server.exe` process.
- **No telemetry mutex contention**: Grabbing `Arc<PipelineEngine>` and `ModelLifecycleManager` releases the `DesktopAppState::controller` mutex immediately so live hardware telemetry and UI interactions never block while a multi-chapter batch runs.

## Supported Processing Modes

- `Auto` (default): resolves to `Hybrid` bounded windows (`page_window_size = 2`, configurable `1..=64`).
- `Hybrid`: processes bounded windows of pages in reading order while keeping compatible ONNX sessions warm in `ruhmanga-vision-worker` and retaining `llama-server` across consecutive pages.
- `PageByPage`: strictly completes one page end-to-end before starting the next; minimal intermediate disk footprint and lowest first-page latency.
- `StageByStage` (explicitly NOT enabled in current engine): `BatchConfig::validate()` rejects `StageByStage` with a clear error rather than pretending to implement cross-page stage pipelining on top of the per-page pipeline engine.

## Model Session Reuse Measurement

`RealPipelinePageBackend::execute_page` snapshots `ModelLifecycleManager::statistics().total_loads` before and after each page execution. Genuine reloads increment `model_load_count`; warm session reuses across pages in a batch record `0` reloads and increment `ModelLifecycleManager::total_reuses`.

## Concurrency & Backpressure

- Conservative GPU admission (`max_gpu_tasks = 1` default) governed by Task 011 `ResourceScheduler`.
- Pre-claim disk space reserve guard (`min_free_disk_reserve_bytes`, default `512 MiB`) transitions the batch cleanly to `Blocked` before claiming new work when disk space drops below threshold.
