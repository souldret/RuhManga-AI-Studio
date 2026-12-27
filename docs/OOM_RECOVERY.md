# CUDA & Memory Out-of-Memory Recovery — RuhManga AI Studio

`OomRecoveryPolicy` (`crates/resources/src/recovery.rs`) distinguishes genuine memory exhaustion from operator, shape, dependency, or driver errors and executes an ordered, deterministic recovery ladder.

## 1. Error Classification (`classify_native_error`)

Native runtime errors are strictly classified before triggering OOM recovery:
- `OutOfMemory`: `out of memory`, `cudaErrorMemoryAllocation`, `CUDA_ERROR_OUT_OF_MEMORY`, `BFCArena`, `failed to allocate memory`, `oom`.
- `MissingCudaDependency`: `cudnn64_9`, `cublas`, `cudart`, `missing dependencies` (NOT treated as OOM!).
- `UnsupportedOperator`: `unsupported operator`, `assigned to the default cpu ep`.
- `InvalidInputShape`, `CorruptedModel`, `DriverError`, `WorkerCrash`, `Timeout`, `Other`.

## 2. Ordered Recovery Ladder (`OomRecoveryPolicy::next_action`)

When `failure_class == NativeFailureClass::OutOfMemory`:
1. **Release reservation & reject partial artifacts** (no incomplete output is ever committed as a checkpoint).
2. **`EvictIdleModelsAndRetry`**: Unload idle models inside `ruhmanga-vision-worker` (`UnloadModel "*"`).
3. **`RestartWorkerAndRetry`**: Recycle `ruhmanga-vision-worker` to release native ONNX/CUDA allocator arenas.
4. **`ReduceBatchSizeAndRetry`**: Halve batch size down to `1`.
5. **`ReduceTileSizeAndRetry`**: Shrink tile cap to `75%` down to `min_tile_px` (`512 px`), preserving global coordinates and updating cache identity.
6. **`FallbackToCpu`** *(ONLY when `requested_device == Auto`)*: Fall back to CPU EP with explicit `DeviceFallback` event and provenance recording.
7. **`FailControlled`**: Return structured `PipelineErrorCode::OutOfMemory` cleanly.

## 3. Strict CUDA Policy & Real Host Verification Status

- **Strict CUDA (`--device cuda`)**: NEVER silently falls back to CPU — if GPU mitigations exhaust, step 6 is skipped and `FailControlled` is returned cleanly (`model_lifecycle_protects_active_sessions_and_oom_recovery_respects_strict_cuda` verified).
- **Honest Real-Hardware Status**: On this Windows 11 host, ONNX Conv CUDA EP is currently blocked by missing `cudnn64_9.dll`, so CUDA OOM recovery was verified via deterministic fault-injection unit tests and live VRAM reserve checks (without intentionally exhausting host GPU memory). `llama.cpp` CUDA VRAM availability checks were verified live against the RTX 3060 `12 GiB` GPU.
