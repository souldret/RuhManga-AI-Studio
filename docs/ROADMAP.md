# Roadmap — RuhManga AI Studio

This roadmap outlines the planned incremental phases of RuhManga AI Studio. Development strictly follows task-by-task approval from the project manager.

## Phase Overview

| Phase / Task | Focus | Status |
|--------------|-------|--------|
| **Task 001** | Environment verification, minimal Rust workspace, `ruhmanga` CLI bootstrap, and engineering documentation | **Completed** |
| **Task 002** | Hardware detection, ONNX Runtime dynamic integration (`ruhmanga-inference`), CPU/Auto/CUDA provider system, deterministic smoke-test fixture, and CLI inference diagnostics | **Completed** |
| **Task 003** | Runtime-independent image processing engine (`ruhmanga-image`), spatial coordinate transforms, memory limits, smart overlapping tiling, ownership stitching, text masks, AI tensor preprocessing, and release benchmarks | **Completed** |
| **Task 004** | Model management (`ruhmanga-models`), streaming HTTPS/SHA-256 verification, RT-DETR-v2 detection engine (`ruhmanga-detection`), long-webtoon tiled detection & cross-tile deduplication, bubble-text association, reading order, debug overlays, and CPU release benchmarks (CUDA blocked by missing host cuDNN 9) | **Completed** |
| **Task 005** | AI pixel-level text segmentation (`ruhmanga-segmentation`, Comic Text Mask ONNX FP32 + Distill INT8 evaluation), intelligent mask refinement, artwork protection, quality control, Candidate/Auto-Clean/Review page masks, and CPU release benchmarks (CUDA blocked by missing host cuDNN 9) | **Completed** |
| **Task 006** | Multilingual local OCR engine (`ruhmanga-ocr`: Japanese Manga OCR Base + 2025 variant, Korean/Simplified-Traditional Chinese/English PP-OCRv5 CTC), line extraction & Task 005 mask projection, language routing, hallucination/quality guards, Python parity (7/7), 5-language evaluation & CPU release benchmarks (CUDA blocked by missing host cuDNN 9) | **Completed** |
| **Task 007** | Local GGUF / `llama.cpp` AI translation engine (`ruhmanga-translation`: Hy-MT3 `1.8B` & `7B` + Qwen3.5 `9B` manifest), managed loopback `llama-server`, CPU & NVIDIA CUDA offloading, Turkish fansub profiles, glossary with Turkish suffix handling, sliding-window context & token budgeting, structured output validation, quality control & retries, local cache, optional external API adapter | **Completed** |
| **Task 008** | Intelligent AI cleaning engine (`ruhmanga-cleaner`: `lama-manga-dynamic-fp32` ONNX opset 18, bit-exact Python parity, translation-aware authorization, clean-ring adaptive SolidFill/Gradient/Harmonic Diffusion/LaMaAI, reversible patches, `outside_mask_changed == 0`) | **Completed** |
| **Task 009** | Professional pure-Rust Turkish typesetting engine (`ruhmanga-typesetting`: `cosmic-text 0.19`, `tiny-skia 0.12`, bundled SIL OFL-1.1 Turkish fonts, strict Turkish casing, flood-fill bubble ellipse/rect layout, 8 styles, stroke/shadow/rotation, Union-Find transactional cleaning rollback, incremental single-layer editing, 8-stage E2E verified) | **Completed** |
| **Task 010** | End-to-end pipeline orchestration (`ruhmanga-pipeline`), single-command `ruhmanga run`, DAG planning, 14-state job lifecycle & PID lock, generation-scoped atomic checkpoints & crash recovery, dependency-scoped stage cache, incremental font/translation/OCR edits, cooperative pause/cancel, GUI-ready `EventBus` & `BackgroundJobHandle`, 5-invariant `FinalValidationReport`, and 5-language real-model E2E verification | **Completed** |
| **Task 011** | Advanced GPU/memory optimization, hardware telemetry, dynamic resource budgets, GPU/CPU scheduler, model lifecycle, OOM recovery, standalone isolated `ruhmanga-vision-worker` OS process with audited Windows Job Objects, GUI-ready `StudioBackendController`, and verified before/after + 10-page stability benchmarks | **Completed** |
| **Task 012** | Professional native Windows x64 desktop application (`ruhmanga-desktop`: Tauri 2 + React 19 + TypeScript + Vite + Zustand), 8 real Turkish studio screens, 4-mode comparison viewport, custom `ruhmanga-preview://` protocol, Model Center, Font Library with real Rust Turkish preview, live telemetry, safe shutdown, real E2E translation, and 12 live screenshots | **Completed** |
| **Task 013** | Professional interactive manga editor (`ruhmanga-editor` + Konva.js + React Konva): non-destructive revisioned documents, pixel mask painting & protection, clone stamp, isolated region OCR/retranslation/LaMa cleaning, bounded undo/redo, autosave crash recovery, long-webtoon viewport tiling, authoritative Rust compositor & lossless export | **Completed** |
| **Task 014** | Persistent series memory & SQLite storage (`ruhmanga-storage` + `ruhmanga-memory`): bundled SQLite `3.55.0` WAL/FK/FTS5/Online Backup, series/chapter/page hierarchy, character/alias/relationship DB, multi-scope locked glossary, human-approved TM, story summaries/facts, human-gated AI suggestions & conflict resolution, spoiler-aware retrieval, immutable context snapshots, granular cache invalidation, CLI + 45 Tauri commands + 8-tab Turkish UI + 100k benchmarks & real LLM A/B/C/D proof | **Completed** |
| **Task 015** | Advanced chapter batch processing (`ruhmanga-batch`): multi-image/folder/ZIP/CBZ import, strict archive security & ZIP bomb caps, natural sorting & non-float chapter chronology, SQLite migration `0005` persistent queue & lease claiming, frozen memory snapshots, crash recovery, chapter completeness validation, verified Folder/ZIP/CBZ export & Task 016 manifests, CLI `batch`/`chapter`, 39 Tauri IPC commands, Turkish `Toplu İşlemler` UI & Editor page navigation, real 2-chapter AI benchmark & 300-page stress test | **Completed** |
| **Task 016** | Professional publication pipeline (`ruhmanga-publication`): SQLite migration `0006`, 5 built-in profiles & seasonal templates, Branding Asset Library, PNG & Turkish Cosmic Text watermarks (`ruhmanga.net`), collision-aware placement, chapter-start/end assets, Lanczos3 resize & Encoder-Aware webtoon slicing, real `libwebp` lossy/lossless WebP + PNG + JPEG adaptive optimization, verified image-only ZIP/Folder export, interrupted checkpoint recovery, CLI `publication`, 27 Tauri IPC commands, Turkish `Yayın Merkezi` UI, and honest `LocalExportOnly` website integration | **Completed** |
| **Task 017** | Advanced quality assurance engine (`ruhmanga-quality`): SQLite migration `0007` (9 tables), 8-stage deterministic & measured defect detection, strict `EvidenceKind` & `CheckExecutionStatus` honesty, non-bypassable deterministic Critical rules, independent local semantic evaluator guard (`Unavailable` when absent), controlled `SuggestOnly` auto-correction with Task 013 Undo rollback, incremental recheck cache, `PublicationQualityGateAdapter`, CLI `quality`, 23 Tauri IPC commands, Turkish `Kalite Kontrol` desktop center & Editor Quality bar, and controlled + real chapter benchmarks | **Completed** |
| **Task 018** | Comprehensive performance optimization, production hardening, stability testing, bounded cache & disk management (`StageCacheRetentionPolicy`, `QUALITY_CHECK_CACHE_MAX_ROWS`, `PREVIEW_CACHE_MAX_FILES`, Turkish `Depolama Yönetimi`), `React.lazy` `-45.1%` bundle split, `[profile.release]` optimization, `ruhmanga doctor` capability fix, security audit, and Task 019 release handoff | **Completed** |
| **Task 019** | Windows x64 NSIS installer (`10.67 MiB`, Turkish/English, currentUser), Portable ZIP (`24.96 MiB`, `portable.toml` isolation & existing model reuse), reproducible `scripts/` release pipeline, manifests/SHA-256, licenses, Turkish user guides, and verified install/relocate/uninstall (`v1.0.0-rc.1`) | **Completed (Final)** |

---

## Detailed Phase Acceptance Criteria

### Task 001 — Bootstrap & Standards (Current)
- **Scope**: Environment audit, Rust 2024 workspace (`ruhmanga-core`, `ruhmanga-cli`), `ruhmanga --help/--version/doctor`, complete baseline documentation, local Git initialization.
- **Acceptance Criteria**:
  - `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo build --workspace` all succeed cleanly.
  - `ruhmanga doctor` reports only genuinely detected environment facts and marks CUDA inference as `NOT VERIFIED`.
  - No unimplemented features (OCR, translation, GUI) are stubbed as working commands.
  - Zero AI models downloaded; no Tauri/React/ONNX/CUDA added prematurely.

### Task 002 — Core Persistence & Asset Ingestion
- **Acceptance Criteria**:
  - SQLite schema with deterministic migrations for projects, chapters, pages, and stage artifacts.
  - Original images are hashed (SHA-256) and never modified in place.
  - Full Unicode / Turkish path support verified by integration tests.
  - Structured logging (`tracing`) configured without leaking sensitive paths or secrets.

### Task 003 — Image Processing & Long-Strip Slicing
- **Acceptance Criteria**:
  - Deterministic slicing and seam-preserving reassembly for tall webtoon strips (`> 20,000 px` height).
  - Memory-bounded decoding preventing decompression bombs.
  - Unit and stress tests verifying zero pixel drift on round-trip slicing.

### Task 004 — Isolated Worker & Model Manager
- **Acceptance Criteria**:
  - Dedicated worker binary communicating over local IPC with heartbeats and clean cancellation.
  - Simulated worker panic/abort is recovered by host without crashing host process.
  - Model manifest verification using SHA-256 before any model load.

### Task 005 — ONNX Runtime & CUDA Verification
- **Acceptance Criteria**:
  - Verified ONNX execution on NVIDIA GPU (CUDA) and deterministic CPU fallback on the same test model.
  - `ruhmanga doctor` updated to report real, measured runtime execution status (not static assumptions).
  - Measured cold-start and warm-inference baseline recorded in `docs/PERFORMANCE.md`.

### Task 006 — Detection & Segmentation
- **Acceptance Criteria**:
  - Verified model selection (license, I/O tensor spec, accuracy) documented in `docs/MODELS.md` and `docs/LICENSES.md`.
  - Persisted detection boxes and binary/soft text masks per page.
  - Regression suite covering manga (right-to-left) and manhwa/webtoon (vertical) layouts.

### Task 007 — Multi-Language OCR
- **Acceptance Criteria**:
  - Accurate text extraction across JA, KO, ZH, and EN test fixtures.
  - Per-block confidence scores persisted independently from downstream translation.

### Task 008 — Intelligent AI Cleaning Engine & LaMa Inpainting (COMPLETED — 2026-12-26)
- **Status**: `COMPLETED` (CPU & Classical Verified, Bit-Exact Python LaMa Parity, 7-Stage E2E Verified; ONNX CUDA EP blocked by host missing `cudnn64_9.dll`).
- **Acceptance Criteria**:
  - Verified `lama-manga-dynamic-fp32` (`Apache-2.0`, rev `ee4ed4a8447b`, opset 18) registered in `ruhmanga-models` with SHA-256 verification and `max_diff = 0` parity against independent Python ONNX Runtime.
  - Strict translation-aware cleaning authorization, protected-mask subtraction, clean-ring background analysis, adaptive `SolidFill` / `GradientReconstruction` / `ClassicalInpainting` / `LaMaAi` selection, lazy LaMa loading, bounded tiling up to `1080 × 50,000`, `outside_mask_changed_pixels == 0`, reversible region patches, and non-destructive lossless outputs.

### Task 009 — Professional Turkish Typesetting Engine & Non-Destructive Rendering (COMPLETED — 2026-12-26)
- **Status**: `COMPLETED` (Pure Rust, Zero AI Runtime Dependency, 8-Stage E2E Verified on English Manga `800×1200` and Korean Webtoon `1080×6000`).
- **Acceptance Criteria**:
  - Bundled verified SIL OFL-1.1 Turkish-complete starter fonts (`assets/fonts/`) with SHA-256 `manifest.json` and verbatim license texts (`Comic Neue` explicitly rejected for missing `ğ/Ğ/İ`).
  - Pure-Rust `ruhmanga-typesetting` (`cosmic-text 0.19`, `tiny-skia 0.12`, `unicode-segmentation 1.14`) enforcing strict Turkish casing, flood-fill ellipse/rect safe areas, 3-point ellipse chord shape-aware DP layout, 8 style presets, Euclidean stroke, Gaussian shadow, bilinear rotation, Union-Find atomic transactional cleaning rollback, incremental single-layer updates, deterministic recomposition, and `outside_allowed_changed_pixels == 0`.

### Task 010 — End-to-End Pipeline Orchestration & Automated Manga Translation (COMPLETED — 2026-12-26)
- **Status**: `COMPLETED` (Single-Command Real 5-Language Offline E2E Verified: JA/KO/ZH-S/ZH-T/EN -> TR; `Hy-MT3` CUDA + CPU verified; ONNX vision models CPU verified, CUDA EP blocked by host missing `cudnn64_9.dll`).
- **Acceptance Criteria**:
  - Central `ruhmanga-pipeline` crate orchestrating all 9 engines via real Rust APIs (zero CLI shelling, zero new third-party crates, zero GUI/CLI deps).
  - Versioned `PipelineConfig` v1, `Fast`/`Balanced`/`Accurate` presets, cycle-checked `DependencyGraph`, 14-state `JobStatus` machine, PID-locked jobs with stale-lock recovery, generation-scoped atomic checkpoints with rollback, dependency-scoped SHA-256 `PipelineStageCache` (`25.0×`–`46.2×` verified speedup), incremental font (`111.3×`) / manual translation / manual OCR edits, cooperative pause/cancel, GUI-ready `EventBus`/`BackgroundJobHandle`, and mandatory 5-invariant `FinalValidationReport` (`0` unauthorized pixel changes, `0` unrendered cleaned bubbles, `0` source mutations).

### Task 011 — Advanced GPU/Memory Optimization, Resource Scheduling & Native Worker Isolation (COMPLETED — 2026-12-26)
- **Status**: `COMPLETED` (Isolated `ruhmanga-vision-worker.exe` + Windows Job Objects Verified, Bit-Exact Parity, `-29.42%` Single-Page / `-58.49%` 3-Page Consecutive Speedup, `-95.38%` Parent RAM, 10-Page Stability Zero Leaks / Zero Orphans).
- **Acceptance Criteria**:
  - `ruhmanga-resources`, `ruhmanga-worker-protocol`, and standalone `ruhmanga-vision-worker` OS binary.
  - Audited Windows Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and `K32GetProcessMemoryInfo` Working Set vs Private Commit separation.
  - Crash recovery (`taskkill /F`, hung watchdog, protocol mismatch, oversized frame, circuit breaker), OOM recovery preserving strict CUDA, GUI-ready `StudioBackendController`, and real before/after benchmarks.

### Task 012 — Native Desktop Application & Real-Time Studio Workspace (COMPLETED — 2026-12-27)
- **Status**: `COMPLETED` (Standalone offline `ruhmanga-desktop.exe` built & live-verified on Windows 11 WebView2, real E2E translation passed with `outside_allowed_changed_pixels == 0`, 12 live screenshots visually verified, `ORPHAN_WORKERS = 0`).
- **Acceptance Criteria**:
  - Tauri 2 + React 19 + TypeScript + Vite + Zustand desktop app (`apps/desktop/`) wired directly to `StudioBackendController`, `ModelRegistry`, `ModelStorage`, and `FontManager` with zero ONNX in main process.
  - 8 live Turkish screens, 4-mode comparison viewport, bounded `ruhmanga-preview://` protocol, real Rust Turkish font preview, least-privilege capabilities, versioned settings with corruption recovery, and clean active-job shutdown.

### Task 013 — Professional Interactive Manga Editor (COMPLETED — 2026-12-27)
- **Status**: `COMPLETED` (`ruhmanga-editor` crate + 17 Tauri IPC commands + Konva.js/React Konva Turkish interactive editor, 12 real-model scenarios verified, long-webtoon `1080×30,000` tile benchmarks, 8 live Windows 11 screenshots, `ORPHAN_WORKERS = 0`).
- **Acceptance Criteria**:
  - Authoritative Rust editor engine separating AI outputs from manual overrides, enforcing `outside_allowed_changed_pixels == 0`, `protected_pixels_changed == 0`, transactional cleaning rollback, and source SHA-256 immutability.
  - Konva interactive canvas (`10` tools, `6` inspector tabs, `<Transformer>` scale-reset to Rust Cosmic Text, input-focus-safe shortcuts, debounced autosave, stale AI candidate rejection, and verified lossless Rust export).

### Task 014 — Persistent Series Memory, Character DB, Glossary & Cross-Chapter Context (COMPLETED — 2026-12-27)
- **Status**: `COMPLETED` (`ruhmanga-storage` + `ruhmanga-memory`, 45 typed Tauri IPC commands, 8-tab Turkish Series UI + Context Inspector + Editor Memory Integration, 100k-row SQLite scale benchmarks, real `hy-mt3-7b-q4-k-m` A/B/C/D & `0`-contamination Series Isolation proof, and live desktop screenshots).
- **Acceptance Criteria**:
  - Bundled SQLite with `WAL`, `PRAGMA foreign_keys = ON`, FTS5, 4 transactional migrations, future-schema rejection, Online Backup API + SHA-256 verification + corrupted-DB offline recovery.
  - Strict series isolation, explicit integer `chronological_order`, spoiler-aware default retrieval, locked character/glossary protection, human-gated AI candidates, immutable `ContextSnapshotRecord`, granular entity-level invalidation, and zero generic SQL IPC commands.

### Task 015 — Advanced Chapter Batch Processing, Archive Import & Persistent Job Queue (COMPLETED — 2026-12-27)
- **Status**: `COMPLETED` (`ruhmanga-batch` + SQLite v5 + CLI `batch`/`chapter` + 39 Tauri IPC commands + Turkish `Toplu İşlemler` UI & Editor Page Navigation, real 2-chapter / 4-page multilingual AI benchmark `-15.17%` / `-75%` model loads, 300-page / 10-chapter synthetic stress test, verified ZIP/CBZ archives & Task 016 manifests).
- **Acceptance Criteria**:
  - Multi-image, recursive folder, ZIP, and CBZ import with strict archive security, bounded byte/ratio ZIP bomb protection, zero files created outside staging root, natural page ordering, non-float chapter chronology, duplicate warnings, and idempotent commit.
  - Persistent SQLite queue with transactional lease claiming (`0` duplicate active claims), frozen Series Memory snapshots, pause/resume/cancel/crash recovery, editor lock & manual edit protection, chapter completeness validation, and post-write verified Folder/ZIP/CBZ export.

### Task 016 — Professional Publication Pipeline, Watermarking & Web Optimization (COMPLETED — 2026-12-28)
- **Status**: `COMPLETED` (Local Publication Pipeline Fully Verified; Remote `ruhmanga.net` Live Upload Honestly `NOT CONFIGURED / LocalExportOnly` Pending Verified API Documentation).
- **Acceptance Criteria**:
  - Dedicated `ruhmanga-publication` crate + SQLite Migration `0006`, strict 3-layer immutability (`Original Source` -> `Translated Master` -> `Publication Output`), zero AI model initialization during publication, zero double-watermarking on re-export.
  - Real `libwebp` lossy & lossless WebP, optimized PNG, configurable JPEG, decode-back verification, manga quality validation, PNG & Turkish Cosmic Text watermarks, collision-aware placement, encoder-aware webtoon slicing, verified clean ZIP/Folder export, interrupted checkpoint recovery, CLI `publication`, 27 Tauri IPC commands, and 7-tab Turkish `Yayın Merkezi` desktop screen.

### Task 017 — Advanced Quality Assurance Engine, Visual Defect Detection & Publication Quality Gates (COMPLETED — 2026-12-28)
- **Status**: `COMPLETED` (Deterministic & Measured 8-Stage QA, Controlled Auto-Correction with Rollback, Publication Quality Gate, CLI & Desktop Center Verified; Independent Local Semantic Evaluator Honestly `Unavailable` on Host Pending General-Purpose Evaluator Model Download).
- **Acceptance Criteria**:
  - Centralized pure-Rust `ruhmanga-quality` crate (`#![forbid(unsafe_code)]`, zero direct ONNX loading) + SQLite Migration `0007` (`schema v7`), strict `QualitySeverity` / `EvidenceKind` / `CheckExecutionStatus` separation, immutable mandatory rules, non-bypassable deterministic Critical violations, honest non-accuracy-claiming `QualityIndex`, controlled `SuggestOnly` auto-correction with manual/locked edit protection & Task 013 Undo rollback, incremental recheck cache, `PublicationQualityGateAdapter`, CLI `quality`, 23 Tauri IPC commands, Turkish `Kalite Kontrol` desktop center + Editor Quality bar, controlled TP/FP/TN/FN/F1 + Correction A/B/C/D + real chapter benchmarks.

### Task 018 — Comprehensive Performance Optimization, Production Hardening & Stability Testing (COMPLETED — 2026-12-29)
- **Status**: `COMPLETED` (`0` P0/P1 blockers, `223/223` Rust tests, `28/28` frontend tests, `0` prod npm vulnerabilities, `0` bytes private-commit leak over 50 cycles, `-45.07%` initial JS bundle, LTO-thin release binaries verified, Task 019 handoff documented).

### Task 019 — Windows x64 Installer, Portable Distribution & Final Release (`v1.0.0-rc.1`, COMPLETED — 2026-12-29)
- **Status**: `COMPLETED (READY FOR RELEASE CANDIDATE)` — Verified NSIS installer (`10.67 MiB`), Portable ZIP (`24.96 MiB`), `release-manifest.json`, `runtime-manifest.json`, `SHA256SUMS.txt`, licenses, Turkish user guides, and real install/launch/relocate/uninstall tests (`0` orphans, existing models intact). Stable `1.0.0` promotion awaits separate clean Windows VM testing, optional code signing, and verified live `ruhmanga.net` API if desired.
