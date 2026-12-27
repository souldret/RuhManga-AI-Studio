# ONNX Runtime & Inference Foundation — RuhManga AI Studio

This document specifies the ONNX Runtime integration, dependency pinning, dynamic loading strategy, execution provider semantics, and Windows x64 runtime requirements implemented in **Task 002**.

## 1. Selected Versions & Dependency Rationale

| Component | Selected Version | Notes |
|-----------|------------------|-------|
| Rust Crate `ort` | `=2.0.0-rc.15` (exact pin) | Safe Rust wrapper for ONNX Runtime (`MIT OR Apache-2.0`). No stable `2.0.0` release exists yet on crates.io; pinned to exact RC for reproducibility. |
| Rust Crate `ort-sys` | `=2.0.0-rc.15` (locked via `Cargo.lock`) | Unsafe C-ABI bindings (`MIT OR Apache-2.0`) targeting `ORT_API_VERSION = 31` (`api-31`). |
| Native ONNX Runtime | `v1.31.0` (`onnxruntime-win-x64-gpu_cuda13-1.31.0.zip`) | Official Microsoft GitHub release matching `ort` `api-31` and host CUDA 13.0 toolchain. |
| Workspace Rust MSRV | `1.92` (Edition `2024`) | Bumped from `1.85` to `1.92` because `ort = "=2.0.0-rc.15"` requires `rustc >= 1.92`. Verified on `rustc 1.99.0`. |

### Why `ort = "=2.0.0-rc.15"` with `load-dynamic`?
1. **Zero load-time DLL lock-in**: Using `default-features = false` with `["std", "load-dynamic", "tracing", "api-31"]` eliminates compile-time import-table coupling to `onnxruntime.dll`. Commands like `ruhmanga --help`, `ruhmanga --version`, and `ruhmanga doctor` execute cleanly even when `onnxruntime.dll` is absent.
2. **CUDA 13 + Strict Fallback Control**: `ort 2.0.0-rc.15` supports ONNX Runtime 1.31 (`api-31`), official Windows x64 CUDA 13 builds, `SessionBuilder::with_disable_cpu_fallback()` (`session.disable_cpu_ep_fallback = "1"`), and `Session::end_profiling()` for node-level execution provider verification.
3. **Avoids System32 WinML Conflict**: Windows 11 ships an inbox `C:\Windows\System32\onnxruntime.dll` (observed version `1.17.x`), which is ABI-incompatible with `api-31`. Explicit dynamic discovery avoids silently loading the inbox WinML DLL.

## 2. Runtime Loading Strategy

`ruhmanga-inference` initializes ONNX Runtime **at most once per process** via `OnceLock<Arc<InitializedRuntime>>` using `ort::init_from(path)`:

1. Explicit CLI `--runtime-path <PATH>` or `RuntimeConfig::with_library_path(path)` (fails immediately if missing or not a file).
2. Environment variable `ORT_DYLIB_PATH` (fails immediately if set to an invalid path).
3. Sibling file next to the executable (`<exe_dir>/onnxruntime.dll`).
4. Local project runtime directory (`runtime/onnxruntime*/lib/onnxruntime.dll`, preferring GPU bundles when multiple directories exist; `/runtime/` is excluded in `.gitignore`).

**Process Limitation**: ONNX Runtime's C API supports a single process-wide environment and dynamic library instance. Attempting to reload a different `onnxruntime.dll` inside the same process returns `InferenceError::RuntimeAlreadyInitialized`.

## 3. Execution Modes & Provider Semantics

`ruhmanga-inference` exposes `ComputeDevice`:

- **`ComputeDevice::Cpu` (`--device cpu`)**:
  - Registers only `CPUExecutionProvider`.
  - Never attempts to load or register CUDA; requires no NVIDIA GPU.
- **`ComputeDevice::Cuda` (`--device cuda [--cuda-device <INDEX>]`)**:
  - Requires compile-time Cargo feature `cuda` (`default` enabled; disabled in `--no-default-features` CPU-only builds).
  - Registers `CUDAExecutionProvider` with `.error_on_failure()` **and** enables `session.disable_cpu_ep_fallback = "1"`.
  - **Never silently falls back to CPU**. If registration, device selection, or graph placement fails, returns an explicit error and non-zero CLI exit code.
- **`ComputeDevice::Auto` (`--device auto`)**:
  - Attempts strict CUDA session creation first (using `--cuda-device`, default `0`).
  - If CUDA is not compiled, unavailable, or fails initialization, logs a `WARN` event, records the exact `fallback_reason`, and creates a `CPUExecutionProvider` session.
  - Always reports `requested_device` and `effective_provider` separately.

### Provider Lifecycle States
`ExecutionProviderState` distinguishes:
- `NotCompiled`
- `RuntimeUnavailable`
- `HardwareUnavailable`
- `DependenciesMissing`
- `RegistrationFailed`
- `Registered`
- `InferenceVerified`
- `NotVerified`

Listing `CUDAExecutionProvider` inside ONNX Runtime never triggers `InferenceVerified`. Only executing a real graph and confirming operator placement via ONNX Runtime profiling marks GPU execution as verified.

## 4. Windows x64 Native DLL Requirements & Compatibility

### Verified Local Runtime Package (Task 002)
- **Official Release**: Microsoft ONNX Runtime `v1.31.0`
- **Archive**: `onnxruntime-win-x64-gpu_cuda13-1.31.0.zip`
- **Official URL**: https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-win-x64-gpu_cuda13-1.31.0.zip
- **Verified SHA-256**: `d332ccf84acb769a11364cddd4e8d2992a168d16be472d5ba70b279b644552f5`
- **Local Path (Gitignored)**: `runtime/onnxruntime-win-x64-gpu_cuda13-1.31.0/lib/`

### Required DLLs on Windows x64

| Mode | Required DLLs | Host Verification Status (Task 002) |
|------|---------------|-------------------------------------|
| CPU-only | `onnxruntime.dll`, Visual C++ 2019+ Runtime (`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`) | **Verified** (`CPUExecutionProvider` smoke test passed) |
| CUDA 13 (Basic / Elementwise Ops) | Above + `onnxruntime_providers_shared.dll`, `onnxruntime_providers_cuda.dll`, `cudart64_13.dll`, `cublas64_13.dll`, `cublasLt64_13.dll`, `cufft64_12.dll` | **Verified** (`Add` operator executed on RTX 3060 via `CUDAExecutionProvider` with CPU fallback disabled) |
| CUDA 13 (CNN / Vision `Conv` Models) | Above + **NVIDIA cuDNN 9.x** (`cudnn64_9.dll`, `cudnn_cnn64_9.dll`, `cudnn_ops64_9.dll`, `cudnn_adv64_9.dll`) | **Blocked / Not Verified on Host (Tasks 004–006)** — `cudnn64_9.dll` is not installed; strict `--device cuda` for detection, segmentation, and OCR cleanly rejects with explicit cuDNN 9 diagnostic and never silently falls back to CPU (`--device auto` falls back cleanly with `fallback_reason`). |

### Task 004–006 Multi-Input / Multi-Output Extension
`InferenceSession::run_named` accepts named `Float32`, `Int64`, `Int32`, and `UInt8` input tensors (supporting RT-DETR-v2 `images` + `orig_target_sizes`, Comic Text Mask `UInt8` inputs, Manga OCR `pixel_values` + autoregressive `input_ids` / `encoder_hidden_states`, and PP-OCRv5 dynamic-width `Float32` inputs) and returns named `OwnedTensorOutput` tensors while preserving all Task 002 single-input smoke-test APIs.

> **Important Distinction**: `nvidia-smi` reports the maximum CUDA Driver API version supported by the display driver (e.g., `CUDA UMD Version: 13.5` on driver `621.47`). That value is **not** the installed CUDA Toolkit or cuDNN version.

## 5. Build Instructions (Windows x64)

### Default Build (CPU + CUDA EP support compiled, dynamic runtime loading)
```powershell
cargo build --workspace --locked
cargo build --workspace --release --locked
```

### Strict CPU-Only Build (CUDA EP excluded at compile time)
```powershell
cargo build -p ruhmanga-inference --no-default-features --locked
cargo build -p ruhmanga-cli --no-default-features --locked
```

## 6. CLI Usage Examples

```powershell
# Hardware, native DLL, and runtime readiness report
cargo run -p ruhmanga-cli -- doctor
cargo run -p ruhmanga-cli -- doctor --json

# ONNX Runtime build info and execution provider probe
cargo run -p ruhmanga-cli -- inference info

# Real deterministic smoke-test (Y = X + X, float32[N])
cargo run -p ruhmanga-cli -- inference self-test --device cpu
cargo run -p ruhmanga-cli -- inference self-test --device auto
cargo run -p ruhmanga-cli -- inference self-test --device cuda --cuda-device 0

# Override ONNX Runtime DLL path explicitly
cargo run -p ruhmanga-cli -- --runtime-path C:\path\to\onnxruntime.dll inference self-test --device cpu

# Inspect a local ONNX model's metadata, inputs, outputs, and dynamic shapes
cargo run -p ruhmanga-cli -- inference inspect --model crates/inference/tests/fixtures/add_self_f32.onnx
```

## 7. Smoke-Test Fixture & Self-Test Explanation

The deterministic smoke-test model `crates/inference/tests/fixtures/add_self_f32.onnx` (194 bytes, SHA-256 `9b68865157194b057af426113be5b59635991ea84fd9181af8805b048d253df6`) is generated in pure Rust (`cargo run -p ruhmanga-inference --example generate_smoke_fixture`) with zero Python or ML framework dependencies:

- **ONNX Spec**: IR version `9`, default domain opset `17`
- **Graph**: `add_self_graph` with a single `Add(X, X) -> Y` node
- **Input / Output**: `X: float32[dynamic(N)]` -> `Y: float32[dynamic(N)]`
- **Test Vector**: `[1.0, 2.0, 3.0, 4.0]` -> `[2.0, 4.0, 6.0, 8.0]`
- **GPU Verification**: Enables ONNX Runtime per-node JSON profiling (`SessionBuilder::with_profiling` + `Session::end_profiling`) alongside `session.disable_cpu_ep_fallback = "1"`, then verifies every profiled `Node` event reports `"provider": "CUDAExecutionProvider"`.

## 8. Known Limitations & Troubleshooting

1. **Missing `onnxruntime.dll`**: Download an official Microsoft ONNX Runtime `v1.31.0+` Windows x64 archive, verify its SHA-256 digest, extract it to `runtime/`, or set `ORT_DYLIB_PATH` / `--runtime-path`. Do **not** point `ORT_DYLIB_PATH` at `C:\Windows\System32\onnxruntime.dll` (inbox WinML v1.17).
2. **Missing `cudnn64_9.dll` for Vision Models**: Elementwise CUDA ops (`Add`) run with CUDA 13 Toolkit DLLs alone, but convolutional vision models (`Conv`, `BatchNorm`) require cuDNN 9 DLLs on `PATH` or alongside `onnxruntime_providers_cuda.dll`.
3. **Native Crashes & Process Isolation**: Rust `Result` cannot catch native C++/CUDA segfaults, driver TDR resets, or `abort()` calls inside native DLLs. Future tasks will isolate `ruhmanga-inference` inside dedicated worker processes per `docs/ARCHITECTURE.md`.

## 9. Official Reference Sources

- `ort` Crate Repository: https://github.com/pykeio/ort
- `ort` Documentation: https://ort.pyke.io/
- Microsoft ONNX Runtime Repository: https://github.com/microsoft/onnxruntime
- Microsoft ONNX Runtime Releases: https://github.com/microsoft/onnxruntime/releases
- ONNX Runtime CUDA Execution Provider Docs: https://onnxruntime.ai/docs/execution-providers/CUDA-ExecutionProvider.html
- ONNX Runtime Installation Matrix: https://onnxruntime.ai/docs/install/
