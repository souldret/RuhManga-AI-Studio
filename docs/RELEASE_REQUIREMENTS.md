# Windows x64 Release Packaging Requirements — RuhManga AI Studio (Task 019 Handoff)

This document lists the verified binaries, native runtime DLLs, assets, manifests, licenses, and storage requirements needed for **Task 019** (Windows x64 installer and portable release packaging).

## 1. Verified Rust Executables (`target/release/`, `lto = "thin"`, `strip = "symbols"`)

| Executable | Verified Size | Purpose |
| :--- | :---: | :--- |
| `ruhmanga-desktop.exe` | `35,999,232 B` (`34.33 MiB`) | Standalone Tauri 2 desktop app with embedded `apps/desktop/dist` (`custom-protocol`) |
| `ruhmanga-vision-worker.exe` | `5,687,808 B` (`5.42 MiB`) | Isolated ONNX Runtime worker process (must be co-located as sibling of desktop/CLI exe) |
| `ruhmanga.exe` | `29,190,144 B` (`27.84 MiB`) | Full CLI binary (`doctor`, `run`, `pipeline`, `batch`, `publication`, `quality`, etc.) |

## 2. Native Runtime Components (`runtime/`)

### 2.1 ONNX Runtime (`v1.31.0`, `load-dynamic`, `api-31`)
- **CPU-Only Package**:
  - `onnxruntime.dll`
  - `onnxruntime_providers_shared.dll`
- **CUDA-Enabled Package (Optional GPU Acceleration)**:
  - Above CPU DLLs + `onnxruntime_providers_cuda.dll`
  - Host requires NVIDIA driver supporting CUDA 13 + **cuDNN 9 (`cudnn64_9.dll`)** for CNN/Conv vision models (RT-DETR, Comic Text Mask, OCR, LaMa). Without `cudnn64_9.dll`, `ComputeDevice::Auto` cleanly runs vision models on CPU EP.

### 2.2 Local LLM Runtime (`llama.cpp b13721`, `win-cuda-13.5-x64`)
- **Executable**: `llama-server.exe` (bound strictly to `127.0.0.1` with ephemeral Bearer auth)
- **Core DLLs**: `ggml.dll`, `ggml-base.dll`, `ggml-cpu-*.dll`, `llama-common.dll`, `libomp.dll`
- **CUDA Offload DLLs** (does **not** require cuDNN 9): `ggml-cuda.dll`, `cudart64_13.dll`, `cublas64_13.dll`, `cublasLt64_13.dll`

## 3. System Prerequisites (Windows 10/11 x64)

- **Microsoft Edge WebView2 Runtime**: Pre-installed on Windows 11; installer should include WebView2 bootstrapper check for Windows 10.
- **Visual C++ Redistributable (x64, 2015–2022)**: Required by native `onnxruntime.dll` and `llama-server.exe` / CUDA runtime DLLs.
- **Python**: **NOT REQUIRED** (zero runtime Python/PyTorch dependency).

## 4. Bundled Assets & Metadata (Include in Release Package)

- **Bundled Turkish-Complete Fonts (`assets/fonts/`)**:
  - `BalsamiqSans-{Regular,Bold,Italic,BoldItalic}.ttf`
  - `PatrickHand-Regular.ttf`, `Bangers-Regular.ttf`, `RobotoCondensed[wght].ttf`
  - `assets/fonts/manifest.json` (SHA-256) + verbatim `OFL-*.txt` license texts
- **Trusted Model Manifests (`manifests/models/*.json`)**: 14 pinned SHA-256 JSON manifests (weights are **not** bundled in the installer; downloaded on demand via `Model Merkezi` or `ruhmanga models download`).
- **Translation Prompt Templates (`prompts/translation/`)**: Versioned Hy-MT3 / Qwen templates and Turkish fansub profiles.
- **SQLite Migrations**: Embedded directly inside `ruhmanga-storage` binary (`0001`..`0007`, schema `v7`).

## 5. User Data & Portable Storage Layout

- **Standard Install (`%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\`)**:
  - `database/studio.sqlite3` (SQLite `3.55.0` WAL + `backups/`)
  - `models/` (shared with CLI; `~7.28 GiB` when all 10 verified models are installed)
  - `jobs/`, `cache/pipeline/` (bounded retention), `previews/` (bounded `256` files), `settings/desktop-settings.json`, `fonts/`
- **Environment Overrides**: `ORT_DYLIB_PATH`, `RUST_LOG` (default `info` desktop / `warn` CLI; diagnostic mode opt-in).

## 6. Licensing & Attribution Checklist

- Rust & npm dependencies: MIT / Apache-2.0 / BSD-3-Clause (`webp` / `libwebp-sys`) / Zlib / Unicode-3.0 (zero GPL/AGPL runtime dependencies).
- Bundled fonts: **SIL OFL-1.1** (`OFL-*.txt` must ship alongside font binaries).
- AI model weights: Downloaded separately with per-manifest license display (`Apache-2.0`, `MIT`, and explicit `DINOv3 License` disclosure on optional experimental segmentation model).
