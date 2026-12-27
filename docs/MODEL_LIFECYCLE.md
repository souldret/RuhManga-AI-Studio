# Model Lifecycle Management — RuhManga AI Studio

`ModelLifecycleManager` (`crates/resources/src/lifecycle.rs`) and `WorkerSessionStore` (`crates/vision-worker/src/sessions.rs`) separate verified model file storage (`ruhmanga-models`) from live loaded inference session management.

## 1. Lifecycle State Machine

Each tracked model session transitions cleanly through:
`NotLoaded -> Loading -> Ready -> InUse -> Idle -> EvictionRequested -> Unloading` (or `Failed` on load error).

## 2. Full Session Identity (`ModelSessionKey`)

Session compatibility is keyed on `(model_id, model_revision, model_hash, runtime_version, execution_provider, gpu_identity, options_fingerprint)` so changing model revisions, execution providers, or tuning options never reuses an incompatible session.

## 3. Reuse, Eviction Protection & Worker Recycling

- **Active Request Protection**: `mark_evicted` refuses to unload any model with `active_requests > 0`.
- **Stage-Aware Eviction**: `select_eviction_candidates(bytes_needed, next_stage)` avoids evicting a model needed by `next_stage` first, then prioritizes older `last_used_unix_ms` and larger memory footprints.
- **Native Allocator Reclaim**: Dropping an ONNX session frees Rust handles immediately, while native CUDA/CPU allocator arenas may retain cached pages; `WorkerSupervisor::recycle()` provides clean worker recycling on high pressure or after OOM without recycling on every region.
- **Measured Verification**:
  - `ruhmanga workers self-test --real-models --device cpu`: Cold RT-DETR detect `2,080.28 ms` -> Warm reused session **`529.65 ms`** (`warm_session_reused = true`, **`3.93×` faster**), followed by verified `UnloadModel` eviction (`eviction_verified = true`).
  - 3 consecutive Korean manhwa pages (`--no-cache`): model loads dropped from **`12` -> `4`** (`-66.67%`); model load time dropped from **`17,457.96 ms` -> `3,663.12 ms`** (`-79.02%`).
  - 10 consecutive Korean manhwa pages (`--no-cache`): **`4`** total loads instead of **`40`** (`-90.0%`).
