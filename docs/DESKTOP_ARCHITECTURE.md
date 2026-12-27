# RuhManga AI Studio — Desktop Architecture

## Process & Isolation Topology

```mermaid
flowchart LR
    UI["WebView2 (React 19 + TS + Zustand)"] -->|"Typed Tauri IPC"| Host["ruhmanga-desktop.exe (Tauri 2 Rust Host)"]
    UI -->|"ruhmanga-preview://localhost/<id>"| Prev["PreviewService (Bounded PNG Cache)"]
    Host --> State["DesktopAppState"]
    State --> Ctrl["StudioBackendController (ruhmanga-pipeline)"]
    State --> Models["ModelRegistry + ModelStorage (ruhmanga-models)"]
    State --> Fonts["FontManager + TypesettingEngine (ruhmanga-typesetting)"]
    Ctrl -->|"Framed IPC + Win32 Job Object"| Vision["ruhmanga-vision-worker.exe (Isolated ONNX Runtime)"]
    Ctrl -->|"Loopback HTTP + Job Object"| Llama["llama-server.exe (Local GGUF LLM)"]
```

## Key Architectural Invariants

1. **Zero ONNX Runtime in Main Desktop Process**: `ruhmanga-desktop` uses `ruhmanga-inference` with `default-features = false` strictly for filesystem library path inspection (`resolve_runtime_library_path`) and config types. Actual ONNX sessions run exclusively inside `ruhmanga-vision-worker.exe` supervised by `WorkerSupervisor` + Win32 Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`). Verified in automated tests (`!rt.onnx_loaded_in_main_process`) and live diagnostics.
2. **Single Source of Truth**: No duplicate scheduler, pipeline, or model downloader exists in the desktop layer. `DesktopAppState` delegates directly to `StudioBackendController`, `PipelineEngine`, `ModelRegistry`, `ModelStorage`, and `FontManager`.
3. **Non-Blocking Background Execution**: Jobs (`start_job`, `resume_or_retry_job`) and model downloads (`start_model_download`) execute on dedicated worker threads and push structured events (`pipeline://event`, `job://finished`, `model://download-progress`, `model://download-finished`, `telemetry://update`, `worker://status`) to React.
4. **Custom URI Preview Protocol (`ruhmanga-preview://`)**: Instead of inflating full-resolution images as Base64 strings in IPC JSON or React state, `PreviewService` validates images with `ruhmanga-image::inspect_image_file`, downscales large/long webtoons to a bounded `max_edge = 2048 px` PNG cache, and serves raw bytes strictly by opaque `preview_id`.
5. **Single Instance & Safe Shutdown**: `tauri-plugin-single-instance` brings the existing window into focus on duplicate launch. `WindowEvent::CloseRequested` intercepts window close when `has_active_job()` is true and emits `app://close-requested` so the user confirms safe cancellation via `ShutdownModal`; idle closes tear down workers cleanly in ~55 ms with `0` orphan processes.
