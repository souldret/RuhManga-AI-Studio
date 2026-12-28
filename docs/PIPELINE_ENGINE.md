# Pipeline Engine — RuhManga AI Studio

`ruhmanga-pipeline` (`crates/pipeline/`) is the central end-to-end Rust orchestration engine that unifies all nine independent domain engines of **RuhManga AI Studio** into a deterministic, recoverable, artwork-preserving, single-command manga/manhwa/manhua translation workflow.

## 1. End-to-End Execution Architecture

The pipeline invokes every upstream crate directly through typed Rust APIs (`ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`, `ruhmanga-detection`, `ruhmanga-segmentation`, `ruhmanga-ocr`, `ruhmanga-translation`, `ruhmanga-cleaner`, `ruhmanga-typesetting`) — never shelling out to CLI subcommands and never duplicating downstream algorithms.

```text
PipelineRequest (input, output, PipelineConfig)
  │
  ├─► 1. ValidateInput      (content-based decode, ImageLimits, SHA-256 source fingerprint)
  ├─► 2. Detect             (RT-DETR-v2 ONNX -> DetectionResult v1; drop session)
  ├─► 3. Segment            (Comic Text Mask ONNX -> SegmentationResult v1 + masks; drop session)
  ├─► 4. Recognize          (Manga OCR / PP-OCRv5 ONNX -> OcrResult v1; drop session)
  ├─► 5. Translate          (Hy-MT3 / Qwen GGUF via isolated llama-server -> TranslationResult v1; stop server)
  ├─► 6. Clean              (Adaptive SolidFill/Gradient/Harmonic + lazy LaMa ONNX -> CleanerResult v1; drop session)
  ├─► 7. Typeset            (Pure-Rust Cosmic Text + tiny-skia + transactional rollback -> TypesettingResult v1)
  ├─► 8. ValidateOutput     (Enforces all 5 mandatory technical invariants before publication)
  └─► 9. Finalize           (Atomic temp-file publish to requested output path; never mutates source)
```

## 2. Sequential Model Lifecycle Management

Each heavy AI stage executes behind the `StageExecutor` boundary (`DefaultStageExecutor` in production) with explicit **load → execute → drop/release** lifecycle discipline:
- ONNX sessions (`Detect`, `Segment`, `Recognize`, `Clean`) are created inside the stage scope and dropped immediately upon stage completion so RAM and GPU memory are released before launching `llama-server`.
- `Translate` spawns a loopback-only `llama-server` child process (`127.0.0.1`, ephemeral Bearer token), translates all page regions in reading order, and terminates/reaps the child process via `Drop` before `Clean` starts.
- `Clean` loads `lama-manga-dynamic-fp32` **lazily** — pages whose authorized bubbles classify as `SolidFill`, `GradientReconstruction`, or `ClassicalInpainting` incur `0.0 ms` LaMa load overhead.
- `Typeset` has **zero dependency** on ONNX Runtime, CUDA, or `llama.cpp`.

## 3. Dependency Graph & DAG Invariants

`DependencyGraph` (`crates/pipeline/src/stage.rs`) models exact inter-stage dependencies and validates acyclicity via Kahn's topological sort (`topological_order()`):

| Stage | Direct Dependencies |
|-------|---------------------|
| `ValidateInput` | *(none)* |
| `Detect` | `ValidateInput` |
| `Segment` | `ValidateInput`, `Detect` |
| `Recognize` | `ValidateInput`, `Detect`, `Segment` *(only when `ocr_uses_segmentation_masks == true`)* |
| `Translate` | `Recognize` |
| `Clean` | `ValidateInput`, `Detect`, `Segment`, `Recognize`, `Translate` |
| `Typeset` | `ValidateInput`, `Detect`, `Translate`, `Clean` |
| `ValidateOutput` | `ValidateInput`, `Detect`, `Recognize`, `Translate`, `Clean`, `Typeset` |
| `Finalize` | `ValidateOutput` |

When `ocr_uses_segmentation_masks == false`, invalidating `Segment` invalidates `Clean -> Typeset -> ValidateOutput -> Finalize` without unnecessarily re-running `Recognize` or `Translate`.

## 4. Preflight & Honest Readiness

`PipelineEngine::preflight` verifies all required local components **offline** without initiating any network traffic or implicit model downloads:
- ONNX Runtime dynamic library (`version`, `CPUExecutionProvider`, `CUDAExecutionProvider` / `cudnn64_9.dll` status)
- Pinned SHA-256 verified Detection, Segmentation, and language-selected OCR models
- Local `llama.cpp` runtime (`llama-server.exe`) and selected GGUF translation model
- Optional `lama-manga-dynamic-fp32` model (reported honestly as `required: false` due to lazy classical cleaning)
- Bundled SIL OFL-1.1 Turkish-complete font pack (`7` verified faces)
- Host RAM and NVIDIA GPU VRAM availability snapshot (bytes)

## 5. Five Mandatory Technical Validation Invariants

Before `Finalize` publishes the final output file, `validate_final_output` (`crates/pipeline/src/validation.rs`) verifies:
1. **Source Immutability**: `original_source_file_unchanged == true` (source file SHA-256 before == after) and `source_image_fingerprint` matches across all stages.
2. **Bit-Exact Outside-Allowed Pixel Integrity**: `outside_allowed_changed_pixels == 0` and `protected_pixels_changed == 0` verified against reconstructed allowed masks for lossless `PNG` / `WebP Lossless`.
3. **Cross-Stage Region ID Consistency**: `invalid_region_mappings == 0` across `Detection -> OCR -> Translation -> Cleaning -> Typesetting` (allowing `Skipped` audit records for `Bubble` regions while requiring active records to reference text detections).
4. **Complete Committed Text Layers**: `missing_translation_content_in_committed_layers == 0` (`text_complete == true`, non-empty `display_text`, `missing_glyph_count == 0`).
5. **Zero Unrendered Auto-Cleaned Bubbles**: `unrendered_cleaned_regions == 0` (every committed cleaning patch belongs to a rendered Turkish text layer; failed/overflowing layers roll back their cleaning patch atomically).

## 6. CLI Entrypoints

```powershell
# Preflight & plan
ruhmanga pipeline preflight --language korean --preset balanced
ruhmanga pipeline plan --input page.png --language korean --preset balanced

# Single-command end-to-end manga translation
ruhmanga run --input page.png --language korean --preset balanced --output final.png

# Verify final output & cross-stage integrity
ruhmanga pipeline verify --job-id <job_id>

# Orchestration self-test vs real end-to-end AI self-test
ruhmanga pipeline self-test
ruhmanga pipeline self-test --real-models --device auto
```

## 7. Future GUI Compatibility & Native Worker Isolation (Task 011)

`ruhmanga-pipeline` has zero dependency on `clap`, terminal I/O, or Tauri. As of Task 011:
- Vision stages (`Detect`, `Segment`, `Recognize`, `Clean`) default to `ExecutionMode::IsolatedWorker`, executing inside the standalone `ruhmanga-vision-worker.exe` OS process supervised by `WorkerSupervisor` (Windows Job Objects + watchdog + circuit breaker) so native ONNX/CUDA crashes cannot crash the parent host and parent RSS stays at `~36 MiB`.
- `StudioBackendController` (`crates/pipeline/src/backend.rs`) exposes a complete frontend-agnostic backend API for Task 012 Tauri integration: `start_background_job`, `run_consecutive_pages` (warm worker + warm LLM reuse), `telemetry_sample`, `worker_status`, `loaded_models`, `memory_pressure`, `update_resource_budget`, `diagnostics_snapshot`, and safe `shutdown`.

## Task 012 — Desktop GUI Integration

`PipelineEngine` and `StudioBackendController` now power the native Tauri 2 desktop application (`apps/desktop/src-tauri/`) directly via `start_background_job` and the newly added `resume_background_job` / `resume_job_in_background` non-blocking APIs. Live `PipelineEvent` updates stream through `EventBus` callbacks to Tauri's `pipeline://event` channel while `ruhmanga-pipeline` remains 100% free of Tauri/React/CLI dependencies. See [DESKTOP_ARCHITECTURE.md](DESKTOP_ARCHITECTURE.md).

## Task 017 — Centralized Quality Assurance Integration

`ruhmanga-quality` (`crates/quality/`) inspects all pipeline stage artifacts (`DetectionResult`, `SegmentationResult`, `OcrResult`, `TranslationResult`, `CleanerResult`, `TypesettingResult`, and `FinalValidationReport`) read-only without mutating upstream checkpoints or source images. Incremental quality recheck caching tracks `ChangeScope` (e.g. `FontChanged`, `TranslationChanged`, `MaskChanged`) so downstream visual edits re-verify only affected checks while reusing validated upstream OCR and Translation results. See [QUALITY_ENGINE.md](QUALITY_ENGINE.md).
