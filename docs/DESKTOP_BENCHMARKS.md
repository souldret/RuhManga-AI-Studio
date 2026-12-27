# RuhManga AI Studio — Desktop Benchmarks (Task 012)

All measurements were collected on the target host (**AMD Ryzen 5 5500 6C/12T, 15.87 GiB RAM, NVIDIA GeForce RTX 3060 12 GiB WDDM, Windows 11 x64, WebView2 159.0.4402.78**) against the standalone release build `target/release/ruhmanga-desktop.exe` (`21,059,072` bytes / `20.08 MiB`). Raw data is recorded in `outputs/task012_review/desktop_benchmarks.json` and `outputs/task012_review/desktop_e2e_report.json`.

## Startup, Memory & Shutdown Metrics

| Metric | Measured Value | Notes |
| --- | --- | --- |
| Release Executable Size | **20.08 MiB** (`21,059,072 B`) | Includes embedded Vite dist + Tauri 2 + full Rust workspace |
| Cold Window Ready (`01-overview`) | **3,235.1 ms** | Includes `StudioBackendController` init + initial GPU telemetry probe |
| Warm Window Ready (`06`/`08`) | **2,986.0 – 3,076.8 ms** | Standalone offline launch without dev server |
| Idle Rust Host Working Set | **36.6 – 38.3 MiB** | Private Commit: **12.6 – 14.0 MiB** (zero ONNX loaded in main process) |
| Idle WebView2 Subprocesses RAM | **325.1 – 354.4 MiB** | Measured across 6–8 `msedgewebview2.exe` processes (honestly separated) |
| Total Idle Desktop Footprint | **362.3 – 392.3 MiB** | Rust Host + WebView2 combined |
| Clean Idle Shutdown (`WM_CLOSE`) | **52.7 – 71.2 ms** typical | Up to `2.75 – 2.90 s` if an `nvidia-smi` poll was mid-flight |
| Orphan Processes After Exit | **0** | Verified `ruhmanga-vision-worker`, `llama-server`, `ruhmanga-desktop` |

## Real End-to-End Desktop Translation (`türkçe_örnek_ğüşöçİ_800x1200.png`)

| Metric | Desktop Backend (`DesktopAppState`) | Notes |
| --- | --- | --- |
| Total Wall Time | **25,220.4 ms** (`25.22 s`) | Cold worker + cold `llama-server` model load (`15.03 s` model load) |
| Live Pipeline Events Emitted | **30 events** | Streamed non-blockingly off UI thread |
| Detected / Translated / Rendered | **4 / 4 / 3** (`1` free SFX `BOOM!!` preserved) | `detected_text_coverage_percent = 75.0%` |
| Pixel Integrity (`outside_allowed_changed_pixels`) | **0** | `validation.passed = true`, `protected_pixels_changed = 0` |
| Source Image SHA-256 Unchanged | **Yes** | Bit-for-bit identical before and after export |
| Desktop Orchestration Overhead vs Pipeline | **~45.9 ms** (`0.18%`) | `wall_ms (25220.4 ms) - pipeline_wall_ms (25174.5 ms)` |
