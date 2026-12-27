# Isolated Vision Worker Architecture — RuhManga AI Studio

`ruhmanga-vision-worker` (`crates/vision-worker/`) is a real standalone Rust OS executable (`ruhmanga-vision-worker.exe`) that executes all native ONNX Runtime vision inference (`Detect`, `Segment`, `Recognize`, `Inpaint`) outside the parent application process.

## 1. Process Boundary & Responsibilities

```text
Parent Application / PipelineEngine / Future Tauri Desktop Host (~35 MiB RSS)
  │  Owns: job state, checkpoints, SHA-256 verification, resource scheduler,
  │        final pixel validation, atomic output publish, pure-Rust typesetting
  ▼
WorkerSupervisor (Windows Job Object: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
  │  Private stdin/stdout binary length-prefixed JSON IPC (v1, max 4 MiB)
  ▼
ruhmanga-vision-worker.exe (Separate OS PID)
  │  Owns: ONNX Runtime dynamic library, warm WorkerSessionStore,
  │        real ruhmanga-{detection,segmentation,ocr,cleaner} crates
  ▼
Staging Directory ONLY (`jobs/<job_id>/artifacts/<stage>/gen-XXXX/`)
```

- **Zero Algorithm Duplication**: `ruhmanga-vision-worker` invokes the exact existing `RtdetrDetector`, `TextMaskSegmenter`, `OcrEngine`, and `CleanerEngine` Rust APIs.
- **Clean Stdout Isolation**: All worker `tracing` logs are routed strictly to `stderr` (captured into a 64-line ring buffer by the supervisor) so `stdout` carries exclusively binary-framed IPC messages.
- **Parent Remains Feather-Light**: On the `800×1200` English manga run (including 206 MB LaMa AI), parent peak Working Set dropped from **`772.53 MiB`** (in-process) to **`35.66 MiB`** (**`-95.38%`**) and Private Commit dropped from **`929.75 MiB`** to **`21.25 MiB`** (**`-97.71%`**).
- **Zero Direct Final Commits**: The worker writes outputs only to its assigned staging directory; the parent validates relative paths, JSON schemas, and SHA-256 digests before committing checkpoints or publishing final images.

## 2. Explicit Security & Crash Boundary Limitations

- **Crash Containment**: Native C++/ONNX access violations, `abort()`, OOM process kills, or unexpected exits inside `ruhmanga-vision-worker` do **not** crash the parent application (verified via live `taskkill /F` and `os._exit(134)` integration tests).
- **Not a Full OS Sandbox**: Process isolation provides stability and allocator cleanup boundaries, not a kernel security sandbox against malicious binaries. It also cannot prevent host-wide GPU driver TDR resets or OS BSODs.
