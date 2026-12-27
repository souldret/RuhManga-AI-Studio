# Local LLM Runtime (`llama.cpp` / `llama-server`) — RuhManga AI Studio

This document specifies the managed local `llama.cpp` child-process runtime used by `ruhmanga-translation` in **Task 007** (zero Python, Docker, or Ollama dependencies).

## 1. Pinned Official Runtime Release

- **Upstream Repository**: `https://github.com/ggml-org/llama.cpp` (`MIT` license)
- **Pinned Release Tag**: `b13721` (commit `9835ebd03ce75497e8c6ab04397d1ef4a5c47ebe`)
- **Verified Official Windows x64 Assets (Installed Locally in Gitignored `runtime/llama-b13721-win-cuda-13.5-x64/`)**:
  - `llama-b13721-bin-win-cuda-13.5-x64.zip` (`229,816,666` bytes, SHA-256 `1ab73f4919e2be50c0320828f8dac306c2c67a162072c9e6bbbc8a147ff14050`)
  - `cudart-llama-bin-win-cuda-13.5-x64.zip` (`426,314,199` bytes, SHA-256 `c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba`)
- **Why `llama.cpp` CUDA Works Without cuDNN 9**: Unlike ONNX Runtime CNN/vision models (which require `cudnn64_9.dll`), `llama.cpp`'s `ggml-cuda.dll` backend relies strictly on CUDA Runtime (`cudart64_13.dll`) and cuBLAS (`cublas64_13.dll` / `cublasLt64_13.dll`).

## 2. Discovery Order

`discover_llama_server_executable` checks strictly in order:
1. Explicit CLI `--llama-runtime-path <PATH>` / `LocalRuntimeConfig::executable_path`.
2. Environment variable `RUHMANGA_LLAMA_SERVER_PATH`.
3. Sibling `llama-server.exe` next to `ruhmanga.exe`.
4. Workspace `runtime/llama*/llama-server.exe` (preferring CUDA-enabled directories when multiple builds exist).

## 3. Process Lifecycle & Security Controls

`LocalLlamaCppBackend` manages `LocalRuntimeState::{NotInstalled, Stopped, Starting, LoadingModel, Ready, Busy, Stopping, Failed}`:

- **No Shell Concatenation**: Spawns `Command::new(&exe).arg(...)` with discrete argv entries.
- **Loopback Only**: Always passes `--host 127.0.0.1 --port <ephemeral_port> --no-webui`. Never binds `0.0.0.0`.
- **Ephemeral Authentication Token**: Generates a per-instance 64-hex SHA-256 loopback token passed via `--api-key` and `Authorization: Bearer <token>`; redacted from `Debug` output and stderr capture.
- **Proxy Disabled**: The local `ureq::Agent` sets `.proxy(None)` so OS/environment HTTP proxies can never route local loopback requests off-host.
- **Pipe Deadlock Prevention**: Dedicated background reader threads continuously drain both `stdout` and `stderr` into a bounded 200-line diagnostic ring buffer.
- **Readiness Verification**: Polls `GET http://127.0.0.1:<port>/health` until HTTP `200 OK` while checking `child.try_wait()` for immediate crash detection and enforcing `startup_timeout_secs`.
- **Bounded Crash Recovery**: If `llama-server` exits unexpectedly between requests, performs at most `max_crash_restarts` (default `1`, hard cap `3`) clean restarts.
- **Zero Orphan Guarantee**: `Drop` invokes `shutdown()` (`child.kill()` + `child.wait()`), ensuring no background `llama-server.exe` lingers after CLI completion or error exit.

## 4. CPU, CUDA & Auto Device Behavior

| Mode | Layer Placement | Verification & Fallback |
|------|-----------------|-------------------------|
| `--device cpu` | `--n-gpu-layers 0` | Runs strictly on CPU; validates host RAM against GGUF size + 512 MiB overhead; requires no NVIDIA GPU. |
| `--device cuda` | `--n-gpu-layers <N>` (default `99`) | Requires NVIDIA GPU, `ggml-cuda.dll`, `cudart64_*.dll`, and sufficient free VRAM (`~1.25× weights + 512 MiB`). Inspects startup logs for real `offloaded X/Y layers to GPU`; **never silently falls back to CPU**. |
| `--device auto` | CUDA when VRAM + DLLs available, else CPU | Estimates memory need (`weights + 25% KV/compute + 512 MiB`). Falls back cleanly to `--n-gpu-layers 0` with an explicit logged `fallback_reason` if VRAM or CUDA DLLs are insufficient. |

## 5. Memory Management & Troubleshooting

- **Single Active Session**: One `llama-server` process is reused across every region on a page (and across pages in a session) with `parallel_slots = 1` and bounded `ctx_size` (default `4096`, capped at native context `8192` for Hy-MT3).
- **Controlled Model Switching**: When `--editor --editor-model-id <other>` is enabled, the secondary editor server starts only after primary translation finishes and shuts down immediately afterward so two large LLMs never need to occupy VRAM simultaneously.
- **Troubleshooting**:
  - `RuntimeNotFound`: Extract official `ggml-org/llama.cpp` Windows x64 archive into `runtime/llama-b13721-win-cuda-13.5-x64/` or pass `--llama-runtime-path`.
  - `MemoryInsufficient`: Switch to `--model-id hy-mt3-1.8b-q4-k-m`, lower `--ctx-size 2048`, or use `--device auto`.
