# Architecture — RuhManga AI Studio

## 1. Current Architecture (Task 015 — Advanced Multi-Chapter Batch Processing + Native Tauri 2 Desktop Application + 20-Crate Rust Workspace)

RuhManga AI Studio currently consists of a twenty-crate Rust 2024 Cargo workspace (`MSRV 1.92`) plus a React 19 + TypeScript + Konva.js + Vite frontend (`apps/desktop/`) embedded offline into `ruhmanga-desktop.exe`, preserving strictly acyclic dependency boundaries and OS-level native AI worker isolation:

```text
ruhmanga-ai-studio (workspace root)
├── crates/
│   ├── core/            (library crate: ruhmanga-core — zero ML/CUDA/image/HTTP deps)
│   ├── image/           (library crate: ruhmanga-image — pure Rust, zero ONNX/CUDA deps)
│   ├── inference/       (library crate: ruhmanga-inference — ort load-dynamic + tuning & Auto cuDNN fast-path)
│   ├── models/          (library crate: ruhmanga-models — ONNX + GGUF manifests, storage, streaming HTTPS/SHA-256)
│   ├── detection/       (library crate: ruhmanga-detection — RT-DETR-v2 detection, dedup, reading order, overlay)
│   ├── segmentation/    (library crate: ruhmanga-segmentation — Comic Text Mask ONNX, refinement, protection, page masks)
│   ├── ocr/             (library crate: ruhmanga-ocr — Japanese Manga OCR + KO/ZH/EN PP-OCRv5 CTC, lines, routing, QC)
│   ├── translation/     (library crate: ruhmanga-translation — local GGUF / llama-server child-process engine, zero ONNX/image deps)
│   ├── cleaner/         (library crate: ruhmanga-cleaner — translation-aware adaptive classical + LaMa ONNX cleaner, zero LLM runtime deps)
│   ├── typesetting/     (library crate: ruhmanga-typesetting — pure-Rust Cosmic Text + tiny-skia Turkish typesetting, zero AI runtime deps)
│   ├── resources/       (library crate: ruhmanga-resources — telemetry, budgets, scheduler, lifecycle, OOM recovery, audited Win32 Job Objects)
│   ├── worker-protocol/ (library crate: ruhmanga-worker-protocol — versioned bounded length-prefixed JSON IPC v1)
│   ├── vision-worker/   (binary crate: ruhmanga-vision-worker -> standalone isolated ONNX Runtime OS process)
│   ├── pipeline/        (library crate: ruhmanga-pipeline — orchestration, WorkerSupervisor, StudioBackendController, checkpoints, cache)
│   ├── editor/          (library crate: ruhmanga-editor — authoritative non-destructive manga editor, mask painting, clone stamp, tile compositor)
│   ├── storage/         (library crate: ruhmanga-storage — bundled SQLite 3.55.0 WAL/FK/FTS5, migrations v1..v5, Online Backup/Restore)
│   ├── memory/          (library crate: ruhmanga-memory — series/chapter/page hierarchy, characters, locked glossary, TM, story memory, snapshots)
│   ├── batch/           (library crate: ruhmanga-batch — multi-chapter import, archive security, natural sorting, persistent SQLite queue, scheduler, ZIP/CBZ export)
│   └── cli/             (binary crate: ruhmanga-cli -> executable: ruhmanga)
├── assets/
│   └── fonts/           (7 bundled SIL OFL-1.1 Turkish-complete TTF faces + verbatim OFL-*.txt + SHA-256 manifest.json)
├── manifests/
│   └── models/          (14 trusted versioned JSON model manifests: 3 detection + 2 segmentation + 5 OCR + 3 GGUF translation + 1 LaMa inpainting)
├── prompts/
│   └── translation/     (versioned model-specific Hy-MT3 / Qwen templates + 6 Turkish fansub profiles)
└── docs/                (architecture, runtime, image, coordinates, tiling, models, detection, segmentation, ocr, translation, cleaner, typesetting, pipeline, resources, worker, benchmarks, security)
```

### Active Crate Responsibilities & Dependency Graph
- `ruhmanga-core` -> *(no workspace dependencies)*
- `ruhmanga-image` -> `ruhmanga-core` (plus pure-Rust `image` & `imageproc`)
- `ruhmanga-inference` -> `ruhmanga-core` (plus `ort` `load-dynamic`)
- `ruhmanga-models` -> `ruhmanga-core` (plus `ureq` native-tls, `sha2`, `directories`)
- `ruhmanga-detection` -> `ruhmanga-core`, `ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`
- `ruhmanga-segmentation` -> `ruhmanga-core`, `ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`, `ruhmanga-detection`
- `ruhmanga-ocr` -> `ruhmanga-core`, `ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`, `ruhmanga-detection`, `ruhmanga-segmentation` (plus pure-Rust `unicode-normalization`)
- `ruhmanga-translation` -> `ruhmanga-core`, `ruhmanga-models` (zero dependency on `ort` or `ruhmanga-image`!)
- `ruhmanga-cleaner` -> `ruhmanga-core`, `ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`, `ruhmanga-detection`, `ruhmanga-segmentation` (zero dependency on `ruhmanga-translation` / `llama-server`!)
- `ruhmanga-typesetting` -> `ruhmanga-core`, `ruhmanga-image` (plus pure-Rust `cosmic-text 0.19`, `tiny-skia 0.12`, `unicode-segmentation 1.14` — **zero dependency on ONNX Runtime, CUDA, or `llama.cpp`!**)
- `ruhmanga-pipeline` -> composes all ten library crates (`core`, `image`, `inference`, `models`, `detection`, `segmentation`, `ocr`, `translation`, `cleaner`, `typesetting`) with zero CLI/GUI dependencies
- `ruhmanga-cli` -> thin CLI adapter over all eleven library crates

| Crate | Type | Responsibility |
|-------|------|----------------|
| `ruhmanga-core` | Library | Single source of truth for application metadata (`app_info`), extensible error types (`error`), and type-safe host hardware detection (`hardware`). |
| `ruhmanga-image` | Library | Runtime-independent image I/O (PNG/JPEG/WebP), memory limits, canonical spatial coordinates & affine transforms, resize/letterbox (`Center` & `TopLeft`), smart overlapping tiling, deterministic ownership-based stitching, text masks, and AI tensor preprocessing. |
| `ruhmanga-inference` | Library | Centralized once-per-process ONNX Runtime dynamic loader (`ort = "=2.0.0-rc.15"`, `load-dynamic`, `api-31`), execution provider policy (`Auto`, `Cpu`, strict `Cuda`), multi-input/multi-output `run_named` (`Float32`, `Int64`, `UInt8` inputs; `Float32`, `Int64`, `Int32` outputs), model session inspection, and profiling-backed self-tests. |
| `ruhmanga-models` | Library | Trusted versioned JSON manifest registry (detection + segmentation), path-safe local storage & verification receipts, explicit streaming HTTPS downloader (`ureq` + OS TLS), and streaming SHA-256 integrity verifier (`sha2`). |
| `ruhmanga-detection` | Library | Real RT-DETR-v2 manga/webtoon text & speech bubble detection, canonical `source_fingerprint` SHA-256, session reuse, sequential long-strip tiling, class-aware & tile-edge-aware cross-tile deduplication, bubble-text association, geometric reading order, versioned JSON schema (`v1`), and pure-Rust debug overlay renderer. |
| `ruhmanga-segmentation` | Library | Real Comic Text Mask ONNX pixel-level text segmentation (`comic-text-mask-fp32` MIT default + `comic-text-mask-distill-int8` DINOv3 experimental), single-session sequential crop & overlapping sub-crop processing, punctuation-preserving morphological refinement, artwork/bubble protection heuristics, quality control, separated Candidate / Automatic-Cleaning / Review lossless PNG masks, and versioned JSON schema (`v1`). |
| `ruhmanga-ocr` | Library | Offline 5-language OCR (`manga-ocr-base-onnx` + `manga-ocr-2025-onnx` for Japanese; `paddle-ocr-v5-{korean,chinese,english}` for KO/ZH-S/ZH-T/EN), lazy session reuse, exact Task 005 mask projection + bubble-outline suppression, explicit & script-verified `Auto` language routing, blank-crop hallucination & repetition guards, bounded retries, safe `NFC` normalization, and versioned JSON schema (`v1`). |
| `ruhmanga-translation` | Library | Local GGUF / `llama-server` child-process translation engine (Hy-MT3 `1.8B`/`7B` + Qwen3.5 `9B`), loopback-only auth, CPU/CUDA/Auto GPU offloading, versioned model-specific prompts & Turkish fansub profiles, CJK/Latin glossary with Turkish suffix validation, sliding-window context & token budgeting, structured batch validation with single-region fallback, measurable QC & bounded retries, optional source-aware 2nd-pass editor, local cache, and disabled-by-default opt-in OpenAI-compatible API adapter. |
| `ruhmanga-cleaner` | Library | Translation-aware cleaning authorization & protected-mask subtraction, clean-ring heuristic background analysis, model-free SolidFill / planar Gradient / Harmonic Diffusion classical cleaning, lazy reusable `lama-manga-dynamic-fp32` ONNX inpainting (symmetric modulo-8 padding, bounded tiling), bit-exact outside-mask pixel integrity (`0` outside diffs), reversible region-local patches, measurable QC + bounded retries, and versioned JSON schema (`v1`). |
| `ruhmanga-typesetting` | Library | Pure-Rust Turkish typesetting engine (`cosmic-text 0.19`, `tiny-skia 0.12`, `unicode-segmentation 1.14`, zero AI runtime deps): bundled SIL OFL-1.1 Turkish fonts & `skrifa` `cmap` auditing, strict Turkish casing, flood-fill bubble ellipse/rect geometry, 3-point chord shape-aware DP layout, 8 style presets, Euclidean stroke, Gaussian drop shadow, bilinear rotation, Union-Find atomic cleaning rollback, incremental single-layer editing, and bit-exact outside-allowed pixel integrity (`0` outside diffs). |
| `ruhmanga-pipeline` | Library | Central end-to-end Rust pipeline orchestration engine (zero CLI/GUI deps, zero new third-party crates): 9-stage sequential execution with explicit model load/drop lifecycle, `Fast`/`Balanced`/`Accurate` presets, DAG dependency planning & cycle rejection, 14-state `JobStatus` machine, PID `JobLockGuard` with stale-lock recovery, generation-scoped atomic checkpoints + rollback, dependency-scoped SHA-256 `PipelineStageCache`, incremental font/translation/OCR edits preserving `manual_provenance`, cooperative pause/cancel, bounded `EventBus` + `BackgroundJobHandle`, and mandatory 5-invariant `FinalValidationReport`. |
| `ruhmanga-batch` | Library | Persistent multi-chapter batch import (images/folders/ZIP/CBZ), strict archive security & bounded ZIP bomb protection, Unicode NFC natural sorting & non-float chapter chronology, transactional SQLite queue claiming, frozen series-memory snapshots, crash recovery, chapter completeness validation, and verified Folder/ZIP/CBZ export with Task 016 manifests. See [BATCH_PROCESSING.md](BATCH_PROCESSING.md). |
| `ruhmanga-cli` | Binary (`ruhmanga`) | Command-line entrypoint providing `--help`, `--version`, `doctor [--json]`, `run`, `pipeline`, `jobs`, `batch`, `chapter`, `series`, `glossary`, `memory`, `database`, `hardware`, `resources`, `workers`, `inference`, `image`, `models`, `detect`, `detection`, `segment`, `segmentation`, `ocr`, `translate`, `translation`, `clean`, `cleaner`, `fonts`, `typeset`, and `typesetting`. |
| `ruhmanga-desktop` | Binary (`ruhmanga-desktop`) | Native Windows x64 Tauri 2 desktop application (`apps/desktop/src-tauri/`) wrapping `StudioBackendController`, `ModelRegistry`, `ModelStorage`, `FontManager`, `PreviewService` (`ruhmanga-preview://`), versioned `DesktopSettings`, and embedded React 19 + TypeScript Turkish UI — zero ONNX Runtime loaded in main desktop process. See [DESKTOP_ARCHITECTURE.md](DESKTOP_ARCHITECTURE.md). |

### Key Task 002 Architectural Decisions
- **Dynamic Runtime Loading (`load-dynamic`)**: Decouples the compiled binary from link-time `onnxruntime.dll` imports so diagnostic commands (`doctor`, `--help`, `--version`) work even when ONNX Runtime is missing.
- **`nvidia-smi` vs. NVML**: `ruhmanga-core` uses safe, bounded-timeout `nvidia-smi` subprocess invocation (zero shell interpolation, 3s timeout, strict CSV parsing, `Option<u64>` bytes) instead of adding an `unsafe` NVML C-FFI crate, preserving `#![forbid(unsafe_code)]` across the workspace.
- **Native Crash Boundary**: Rust `Result` catches API-level ONNX Runtime errors, invalid models, and missing dependencies, but cannot catch native C++/CUDA segfaults or GPU driver TDR resets. Future tasks will host `ruhmanga-inference` inside isolated worker processes as specified in Section 3.

## 2. Planned Rust Engine Architecture

As development progresses across future tasks, the workspace will expand modularly around strict data boundaries:

```text
+-------------------------------------------------------------------+
|                     Desktop UI (Future: Tauri 2)                  |
|            React + TypeScript + Konva.js Canvas Editor            |
+---------------------------------+---------------------------------+
                                  | IPC Commands / Events
                                  v
+-------------------------------------------------------------------+
|                   Host Coordinator (Rust Core)                    |
|  - Project & Chapter Store (SQLite / rusqlite)                    |
|  - Stage Cache & Artifact Store (Content-Addressed / Immutable)   |
|  - Job Queue, Cancellation Tokens, Retry Policy (Tokio)           |
|  - Series Glossary, Character Profiles & Translation Memory       |
|  - Typesetting & Render Engine (Cosmic Text + tiny-skia + image)  |
+---------------------------------+---------------------------------+
                                  | Local IPC (stdin/stdout JSON-RPC
                                  | or Named Pipes on Windows)
                                  v
+-------------------------------------------------------------------+
|               Isolated AI Worker Process(es) (Rust)               |
|  - Dynamic Model Lifecycle & VRAM Budget Manager                  |
|  - Vision Models via ONNX Runtime (`ort`, CUDA + CPU fallback)    |
|  - Local LLM Translation via `llama.cpp` (GGUF)                   |
|  - Explicit Health / Heartbeat & Crash Recovery Boundary          |
+-------------------------------------------------------------------+
```

## 3. Future Worker Process Isolation (Stability Architecture)

AI inference workloads (ONNX Runtime, CUDA kernels, GGUF LLMs) run native C/C++ libraries and GPU drivers that can fail with unrecoverable driver resets, OOM faults, or native aborts. To guarantee studio-grade reliability, AI inference **must** execute in separate worker processes rather than in-process inside the UI host:

1. **Crash Containment**: If an AI worker aborts due to a driver crash, native segfault, or corrupted model weight, the host coordinator detects process termination, marks only the active task failed, surfaces the exact exit code/log tail, and keeps the main application and editor session alive.
2. **Controlled GPU Memory Management**: Workers load models on demand and release VRAM between heavy stages (e.g., unloading vision/inpainting sessions before loading a local LLM) or cleanly fall back to CPU execution when VRAM allocation fails.
3. **Cooperative & Forced Cancellation**: Every running job carries a cancellation handle. Cooperative cancellation aborts at tile/page boundaries; stuck native calls are terminated via bounded process teardown without corrupting persisted project state.
4. **Stage-Scoped Retries**: Failed operations can be retried at the individual page or stage level without restarting completed chapters.
5. **Immutable Source Assets**: Original source images are stored read-only (referenced by path/hash or copied into an immutable `originals/` store). Every stage writes separate derived artifacts.

## 4. Stage-Isolated Data Flow

Each processing stage produces versioned, independently persisted artifacts so downstream edits never trigger unnecessary upstream recomputation:

```text
[Original Image (Immutable)]
      │
      ▼
1. Ingestion & Strip Slicing (Long Manhwa / Webtoon Tiling)
      │ -> stage artifact: page_manifest + normalized tiles
      ▼
2. Text & Speech Bubble Detection
      │ -> stage artifact: detection_regions.json (bounding boxes, reading order)
      ▼
3. Text Segmentation & Masking
      │ -> stage artifact: text_masks/<page_id>.png
      ▼
4. Multi-Language OCR (JA / KO / ZH / EN)
      │ -> stage artifact: ocr_blocks.json (source text + confidence)
      ▼
5. Smart Inpainting / Cleaning (Artwork-Preserving)
      │ -> stage artifact: cleaned_pages/<page_id>.png
      ▼
6. Contextual AI Translation (Series Glossary + Translation Memory)
      │ -> stage artifact: translations.json (Turkish text + manual overrides)
      ▼
7. Turkish Typesetting & Manual Canvas Adjustments
      │ -> stage artifact: layout_layers.json
      ▼
8. Compositing & Export (PNG / JPG / WebP / ZIP + optional watermark/credits)
```

**Key Invariant**: Editing a translation string in Stage 6 only invalidates Stage 7 (typesetting) and Stage 8 (export) for the affected text block/page. Stages 1–5 (slicing, detection, masking, OCR, and inpainting) are never re-executed unless explicitly requested by the operator.

## 5. Module Boundaries

- **`ruhmanga-core`**: Pure domain models, error hierarchy, version metadata, environment inspection, and shared utilities. Must not depend on GUI frameworks or heavy ML runtimes.
- **`ruhmanga-cli`**: Thin command-line adapter calling core/engine APIs. Contains no business logic that belongs in core.
- **Future `storage` / `project` module**: Owns SQLite schema, migrations, autosave checkpoints, and atomic writes.
- **Future `pipeline` module**: Owns stage orchestration, dependency graph invalidation, and long-strip slicing/stitching.
- **Future `worker` binary/crate**: Owns native ML runtime loading (`ort`, `llama.cpp`) behind an IPC protocol boundary.
- **Future `typeset` module**: Owns Turkish glyph shaping (`cosmic-text`), line wrapping, font fallback, and compositing (`tiny-skia`).
- **Future `desktop` (Tauri 2 + React/Konva)**: Presentation and interactive manual editing only; delegates all durable state and compute to the Rust engine.

## 6. Unverified Technical Decisions

The following candidate technologies and integration choices remain **partially verified or unverified** and must be validated in dedicated future tasks:

1. **ONNX Runtime + cuDNN 9 for CNN Vision Models**: Basic CUDA 13 operator execution (`Add`) passed on RTX 3060 in Task 002, and RT-DETR-v2 (`detector.onnx`) is verified end-to-end on `CPUExecutionProvider` in Task 004. On CUDA, RT-DETR-v2 currently fails strict CUDA initialization on this host because **cuDNN 9 (`cudnn64_9.dll`)** is not installed (and RT-DETR contains auxiliary shape ops assigned to CPU EP when strict CPU fallback disable is enforced). Full CUDA/mixed-EP vision acceleration remains to be verified once cuDNN 9 is provisioned.
2. **`llama.cpp` Rust Integration**: Selection between maintained Rust FFI crates vs. a managed `llama-server` / worker binary for GGUF inference on Windows x64 with CUDA and CPU fallback.
3. **Model I/O Contracts**: Exact tensor layouts, dynamic axes, tokenizers, and preprocessing/postprocessing requirements for every candidate manga model listed in `docs/MODELS.md`.
4. **Long Webtoon Slicing & Seam Blending**: Optimal tile overlap strategy for ultra-tall vertical strips (e.g., `800 x 30,000+ px`) across detection, segmentation, and inpainting without visible seam artifacts.
5. **Tauri 2 + Konva.js Asset Streaming**: Efficient transfer of high-resolution cleaned layers and masks between Rust and the WebView2 canvas on Windows.
6. **Project License Selection**: Workspace currently uses `UNLICENSED` as a temporary placeholder until the project owner finalizes licensing alongside verified third-party dependencies.


## Task 013 — Interactive Non-Destructive Editor Layer (`ruhmanga-editor` + Konva.js)

- Added `crates/editor` (`ruhmanga-editor`) between `ruhmanga-pipeline` and `ruhmanga-desktop` (`unsafe_code = "forbid"`, zero direct ONNX in main desktop process).
- `DesktopAppState` owns `Arc<EditorService>` and exposes 17 typed Tauri IPC commands (`apps/desktop/src-tauri/src/editor_bridge.rs`) streaming bounded PNG previews, `1080×1024` long-webtoon tiles, and RGBA mask overlays exclusively through `ruhmanga-preview://`.
- React frontend (`apps/desktop/src/features/editor/`) integrates **Konva.js 10 + React Konva 19** strictly for interactive display/input while Rust remains the sole authority for document revisions, masks, clone stamp, typesetting, pixel integrity, and final export. See [EDITOR_ARCHITECTURE.md](EDITOR_ARCHITECTURE.md).


## Task 014 — Persistent Series Memory & Embedded SQLite Layer

Two new runtime-independent crates extend the workspace to 19 crates:
- **`ruhmanga-storage` (`crates/storage`)**: Bundled SQLite `3.55.0` (`rusqlite 0.44.0`, `MIT`, `unsafe_code = "forbid"`) located at `<LocalAppData>/RuhManga AI Studio/database/studio.sqlite3` with `WAL`, `PRAGMA foreign_keys = ON`, `synchronous = FULL`, 4 transactional migrations, FTS5 multilingual indexes, and SQLite Online Backup API + verified restore.
- **`ruhmanga-memory` (`crates/memory`)**: Series/Chapter/Page management with explicit integer `chronological_order`, Character DB (aliases, ambiguity detection, chapter-scoped relationships), Multi-scope Glossary (`Locked > Chapter > Series > Global`), Human-Approved Translation Memory (separate from Task 007 cache), Story Memory (summaries, facts, human-gated candidates, conflicts), Spoiler-Aware Token-Budgeted Retrieval, immutable `ContextSnapshotRecord`, and granular entity-level stale invalidation.
- Integrated seamlessly into `ruhmanga-pipeline` (optional `series_id`/`chapter_id`, 100% standalone-compatible), `ruhmanga-cli` (`series`, `glossary`, `memory`, `database`), and `ruhmanga-desktop` (45 typed IPC commands, zero generic SQL, 8-tab Turkish Series UI, Context Inspector, Studio selector, and Editor Memory panel).

## Task 016 — Publication Pipeline Layer (`ruhmanga-publication`)

Added `crates/publication/` (workspace crate #21) and SQLite Migration `0006_publication_pipeline.sql` (`schema v6`):
- **Non-Destructive Layering**: `Original Source -> Translated Master -> Publication Output`, never mutating upstream artifacts and never initializing AI models or vision workers.
- **Reused Engines**: Uses `ruhmanga-image` (decode/resize/limits), `ruhmanga-typesetting` (Turkish text watermarks via `cosmic-text`/`tiny-skia`), `ruhmanga-batch` (chapter/page queries & completeness validation), `ruhmanga-storage` (SQLite persistence), and `webp 0.3.1` (`libwebp-sys 0.9.6`) for real lossy and lossless WebP encoding.
- **Desktop & CLI**: Exposed via `ruhmanga publication ...`, 27 typed Tauri IPC commands in `apps/desktop/src-tauri/src/publication_bridge.rs`, and the 7-tab Turkish `Yayın Merkezi` screen (`apps/desktop/src/features/publication/`).
- **Website Boundary**: `WebsiteAdapter` trait defaults cleanly to `LocalExportOnlyAdapter` until official `ruhmanga.net` API documentation is provided. See `docs/PUBLICATION_ENGINE.md` and `docs/WEBSITE_INTEGRATION.md`.

## Task 017 — Centralized Quality Assurance Layer (`ruhmanga-quality`)

Added `crates/quality/` (workspace crate #22, `#![forbid(unsafe_code)]`, zero direct ONNX Runtime loading, zero frontend dependencies) and SQLite Migration `0007_quality_assurance.sql` (`schema v7`):
- **Cross-Stage Inspection & Epistemic Rigor**: Consumes versioned outputs across `ruhmanga-detection`, `ruhmanga-segmentation`, `ruhmanga-ocr`, `ruhmanga-translation`, `ruhmanga-cleaner`, `ruhmanga-typesetting`, `ruhmanga-editor`, `ruhmanga-memory`, `ruhmanga-batch`, and `ruhmanga-publication`, strictly separating `QualitySeverity`, `EvidenceKind`, and `CheckExecutionStatus` (`Unavailable`/`Skipped` never masquerade as `Passed`).
- **Safe Correction & Editor Coupling**: Operates in `SuggestOnly` mode by default, rejects stale editor revisions, preserves locked/manual edits, caps automatic attempts at `2`, and rolls back automatically via Task 013 Editor Undo if any new Critical issue appears.
- **Publication Quality Gate**: `PublicationQualityGateAdapter` plugs directly into `PublicationService::prepare_publication` so unresolved deterministic Critical issues block publication and cannot be bypassed via `FalsePositive` or `AcceptedWithWarning`.
- **Desktop & CLI**: Exposed via `ruhmanga quality ...`, 23 typed Tauri IPC commands (`apps/desktop/src-tauri/src/quality_bridge.rs`), the Turkish `Kalite Kontrol` desktop center (`apps/desktop/src/features/quality/`), and the embedded Editor Quality bar. See `docs/QUALITY_ENGINE.md`.
