# RuhManga AI Studio

**RuhManga AI Studio** is a personal, local-first, Rust-powered desktop studio being built for translating manga, manhwa, and manhua (Japanese, Korean, Chinese, and English) into Turkish.

The project is built from scratch with an original modular Rust architecture targeting **Windows x64** with zero runtime Python dependency.

## Current Development Status

**Active Stage**: `Task 019 — Windows Installer, Portable Distribution, Native Runtime Packaging, Final Release Validation & Production Delivery` (`v1.0.0-rc.1` Release Candidate Completed — NSIS Turkish/English User-Level Installer `10.67 MiB`, Self-Contained Portable ZIP `24.96 MiB` with `portable.toml` Isolation & Existing Model Reuse, `ruhmanga-vision-worker.exe` Bundled, Reproducible `scripts/` Release Pipeline, SHA-256 Manifests, Third-Party Licenses, Turkish User Guides, and Verified Install/Launch/Relocate/Uninstall)

### Implemented Now
- Rust **2024 edition** Cargo workspace (`MSRV 1.92`, stable toolchain) with strict safety lints (`unsafe_code = "forbid"`, clippy deny on `unwrap_used`/`expect_used`/`panic`/`todo`/`unimplemented`).
- `ruhmanga-core` (free of heavy ML/CUDA/image dependencies):
  - Single-source application metadata (`app_info`), extensible `thiserror` error types (`error`), and type-safe host hardware detection (`hardware`: CPU/SIMD, byte-based RAM, bounded-timeout `nvidia-smi` GPU probing, native DLL discovery).
- `ruhmanga-inference`:
  - Dynamic ONNX Runtime integration (`ort = "=2.0.0-rc.15"`, `load-dynamic`, `api-31`) with `ComputeDevice::{Auto, Cpu, Cuda}`, strict CUDA mode (`session.disable_cpu_ep_fallback = "1"`), node-level profiling verification, and deterministic ONNX smoke-test fixture.
- `ruhmanga-image` (runtime-independent, pure Rust, zero ONNX/CUDA dependency):
  - Content-based safe image inspection/decoding/encoding (PNG lossless, JPEG quality, WebP lossless) with EXIF orientation normalization, APNG/animated WebP rejection, 16-bit downconversion disclosure, configurable `ImageLimits`, and atomic overwrite-protected file saving.
  - Canonical top-left half-open coordinate system (`ImageSize`, `PixelRect`, `FloatRect`), composable/invertible `SpatialTransform`, `ResizeMode::{Exact, FitAspect, Letterbox}`, and strict/clamped borrowed crop views.
  - Lightweight metadata-only `TilePlan` (`Single`, `Vertical`, `Grid2D`), sequential memory-bounded extraction, path-traversal-hardened `manifest.json` v1, and deterministic ownership-based `TileStitcher` (verified 0-diff pixel round-trip up to `1080 × 50,000`).
  - `MaskBuffer` (`Binary` / `Soft`, `imageproc` dilation/erosion, outside-pixel-preserving compositing) and runtime-independent AI `TensorBufferF32` / `TensorBufferU8` (`NCHW`/`NHWC`, `RGB`/`BGR`/`Grayscale`, configurable normalizations).
- `ruhmanga-models` (generic AI model management):
  - Trusted versioned JSON manifests (`manifests/models/*.json`, schema `v1`) with pinned immutable Hugging Face revisions, exact sizes, and SHA-256 digests (weights never committed to Git).
  - Path-traversal-hardened local `ModelStorage`, explicit streaming HTTPS downloader (`ureq 3.6` with OS `native-tls`), streaming SHA-256 verification (`sha2`), Git LFS/HTML rejection, and `.verified.json` receipts.
- `ruhmanga-detection` (real RT-DETR-v2 comic/manga/webtoon detection):
  - Verified `ogkalu/comic-text-and-bubble-detector` (`detector.onnx` FP32 primary + `detector_int8.onnx` / `detector-v4-s_int8.onnx` evaluated variants) with `<= 0.01 px` parity against Python ONNX Runtime reference.
  - Reusable single-session inference, adaptive full-image / sequential vertical & grid tiling up to `1080 × 50,000`, class-aware & tile-edge-aware cross-tile deduplication + seam merging, bubble-text association, geometric reading order (`Webtoon`, `MangaRtl`, `ComicLtr`, etc.), versioned JSON schema (`v1`), and pure-Rust debug overlay renderer.
- `ruhmanga-segmentation` (real AI pixel-level text segmentation):
  - Verified `DeWoke/comic-text-mask-onnx` (`comic-text-mask-fp32`, `MIT`, `UInt8 [1,3,384,384]` top-left letterbox, `IoU = 0.99964` parity with Python reference) + evaluated `comic-text-mask-distill-int8` (`DINOv3 License`, `Experimental`).
  - Single-session sequential region & extreme-aspect sub-crop processing, punctuation/dakuten-preserving morphological refinement, artwork/bubble protection heuristics, `FreeTextPolicy::{Preserve, SegmentForReview, Conservative}`, quality review flags, and strict separation of lossless PNG `Candidate`, `Automatic-Cleaning`, and `Review` page masks.
- `ruhmanga-ocr` (real offline multilingual OCR engine):
  - Verified **5-language local OCR** via `ruhmanga-models` multi-file SHA-256 manifests: Japanese (`manga-ocr-base-onnx` `Apache-2.0` + `manga-ocr-2025-onnx` compact opt-in), Korean (`paddle-ocr-v5-korean` `Apache-2.0`), Simplified & Traditional Chinese (`paddle-ocr-v5-chinese` `Apache-2.0`, preserving Traditional Han verbatim), and English (`paddle-ocr-v5-english` `Apache-2.0`), with **7/7 (100%) exact text parity** against independent Python ONNX Runtime.
  - Lazy session-reusing `OcrEngine`, Task 004/005 integration with exact pixel-coordinate segmentation mask projection and border bubble-outline suppression, explicit & script-verified `Auto` language routing (flagging Han-only ambiguity), pre-inference blank-crop hallucination guard, repetition-loop protection, bounded retries, safe `NFC`-default normalization, versioned `OcrResult` JSON (`schema_version = 1`), and debug crops/overlays/UTF-8 reports.
- `ruhmanga-translation` (real offline local GGUF / `llama.cpp` Turkish AI translation engine):
  - Verified `Apache-2.0` GGUF manifests (`hy-mt3-7b-q4-k-m` primary balanced, `hy-mt3-1.8b-q4-k-m` fast, `qwen3.5-9b-q4-k-m` optional context/editor) managed via `ruhmanga-models` with streaming SHA-256 + pure-Rust GGUF v2/v3 header validation.
  - Managed loopback-only (`127.0.0.1`) `llama-server` child-process lifecycle (`ggml-org/llama.cpp b13721`) with ephemeral auth token, proxy-disabled HTTP client, pipe-drain deadlock prevention, CPU / NVIDIA CUDA / Auto GPU layer placement, and zero-orphan `Drop` cleanup.
  - Model-specific versioned prompts (`prompts/translation/`), 7 Turkish fansub profiles, CJK/Latin longest-match JSON glossary with Turkish agglutinative suffix validation, sliding-window context & token budgeting, strict structured JSON batch validation with deterministic single-region fallback, measurable quality control & bounded retries, optional source-aware 2nd-pass AI editor, context-sensitive local cache, and disabled-by-default opt-in OpenAI-compatible API adapter.
- `ruhmanga-cleaner` (real offline artwork-preserving AI & classical cleaning engine):
  - Verified `ogkalu/lama-manga-onnx-dynamic` (`lama-manga-dynamic-fp32`, `Apache-2.0`, rev `ee4ed4a8447b`, opset 18, `196.74 MiB`) with **bit-exact (`max_diff = 0`) parity** against independent Python ONNX Runtime.
  - Strict translation-aware cleaning authorization across Detection → Segmentation → OCR → Translation (source SHA-256 fingerprint validation, protected-mask subtraction, untranslated & review-required preservation, `FreeText` protection).
  - Clean-ring heuristic background analysis (`SolidFill`, `GradientReconstruction`, `ClassicalInpainting`, `LaMaAi`, `Preserve` / `ManualReview`), lazy reusable LaMa ONNX loading (never loads LaMa on solid-bubble pages), bounded tiled inpainting up to `1080 × 50,000`, guaranteed `outside_mask_changed_pixels == 0` (including RGBA alpha), and reversible region-local cleaning patches.
- `ruhmanga-typesetting` (pure-Rust Turkish typesetting engine — zero ONNX/CUDA/`llama.cpp` dependency):
  - Bundled verified **SIL OFL-1.1** Turkish-complete starter font pack in `assets/fonts/` (`Balsamiq Sans` Regular/Bold/Italic/BoldItalic, `Patrick Hand`, `Bangers`, `Roboto Condensed`, SHA-256 `manifest.json`, verbatim `OFL-*.txt` texts), real `skrifa` `cmap` Turkish glyph auditing, user font import, and whole-region Turkish fallback.
  - Strict Turkish locale casing (`i↔İ`, `ı↔I`, NFC combining-mark normalization), clamped flood-fill bubble interior & ellipse/rounded-rect extraction with tail trimming, `cosmic-text 0.19` HarfBuzz shaping with `Greedy`/`Balanced` DP/`ShapeAware` 3-point chord/`PreserveExplicitBreaks` wrapping, 8 style presets, WCAG 2.1 contrast analysis, `tiny-skia 0.12` rotation, Euclidean stroke, Gaussian drop shadow, Union-Find atomic **transactional cleaning rollback** (zero empty auto-cleaned bubbles), incremental single-layer editing, and guaranteed `outside_allowed_changed_pixels == 0`.
- `ruhmanga-pipeline` (central end-to-end Rust pipeline orchestration engine — zero CLI/GUI deps):
  - Orchestrates all 9 engines via real Rust library APIs (`ValidateInput -> Detect -> Segment -> Recognize -> Translate -> Clean -> Typeset -> ValidateOutput -> Finalize`), now defaulting to **native isolated vision worker execution (`ruhmanga-vision-worker`)** via `WorkerSupervisor` & `StudioBackendController`, with `Fast`/`Balanced`/`Accurate` quality presets, `HardwareProfile` execution profiles, DAG dependency planning, 14-state `JobStatus` machine, PID-tracked `JobLockGuard`, generation-scoped atomic checkpoints, dependency-scoped SHA-256 `PipelineStageCache`, incremental font/translation/OCR edits, cooperative pause/cancel, GUI-ready `EventBus` + `BackgroundJobHandle`, and mandatory 5-invariant `FinalValidationReport`.
- `ruhmanga-resources`, `ruhmanga-worker-protocol`, and `ruhmanga-vision-worker` (Task 011 — Zero new registry dependencies beyond existing `windows-sys 0.61.2`):
  - Extended hardware detection with 5-stage CUDA readiness ladder, float-safe `nvidia-smi` telemetry (`Measured`/`Estimated`/`Unavailable`/`Stale`, explicit Windows WDDM per-process VRAM disclosure), Windows `K32GetProcessMemoryInfo` Working Set vs Private Commit separation, audited Windows Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), dynamic `ResourceBudget`, coordinated `CpuThreadBudget`, thread-safe `ResourceScheduler` with zero-leak RAII leases, `ModelLifecycleManager`, `OomRecoveryPolicy`, and standalone `ruhmanga-vision-worker.exe` keeping parent process RAM at `~36 MiB` (`-95.4%`) while cutting 3-page consecutive translation time by **`-58.49%` (`2.41×`)** (`1.84 s / warm page`!).
- `ruhmanga-cli` (`ruhmanga` binary):
  - `ruhmanga run --input <page> --language <lang> --hardware-profile auto --output <final.png>`
  - `ruhmanga hardware {info, diagnose}`
  - `ruhmanga resources {status, recommend, plan, self-test}`
  - `ruhmanga workers {diagnose, self-test [--real-models]}`
  - `ruhmanga pipeline {preflight, plan, profile, run-batch, verify, self-test [--real-models]}`
  - `ruhmanga jobs {list, inspect, resume, retry, invalidate, edit-font, edit-translation, remove --confirm}`
  - `ruhmanga doctor [--json]`
  - `ruhmanga inference {info, self-test, inspect}`
  - `ruhmanga image {info, resize, crop, tile-plan, tile, stitch, self-test}`
  - `ruhmanga models {list, info, download, verify, path}`
  - `ruhmanga detect` and `ruhmanga detection self-test`
  - `ruhmanga segment` and `ruhmanga segmentation {self-test, inspect}`
  - `ruhmanga ocr` and `ruhmanga ocr {recognize, self-test, inspect}`
  - `ruhmanga translate [--ocr ... | text ...]` and `ruhmanga translation {runtime info, runtime self-test, self-test, inspect}`
  - `ruhmanga clean` and `ruhmanga cleaner {manual, plan, inspect, verify, self-test}`
  - `ruhmanga fonts {list, inspect, check, import}`, `ruhmanga typeset`, and `ruhmanga typesetting {plan, render-text, update-layer, compose, inspect, verify, self-test}`

- `ruhmanga-editor` (`crates/editor/` — Task 013, authoritative non-destructive manga editor engine, `unsafe_code = "forbid"`, zero direct ONNX in main desktop process):
  - Revisioned `EditorDocument` (`v1`), canonical coordinate math, original-resolution mask painting (Round/Square Brush, Eraser, Artwork Protection Brush, Rectangle & Polygon Selection, Region-Bounded Invert, RGBA overlays), non-destructive Clone Stamp, bounded revisioned Undo/Redo (`100` entries / `32 MiB`, `0.18 ms/op`), atomic autosave & corrupted-revision crash recovery, stale AI candidate flagging, isolated-worker Region OCR (`ruhmanga-vision-worker.exe`), local `llama-server` 7-mode Turkish Region Retranslation, classical/LaMa Region Cleaning + Original Restoration, bounded `1080×1024` long-webtoon viewport tiles (up to `1080×30,000`), and authoritative Rust compositor enforcing `outside_allowed_changed_pixels == 0`, `protected_pixels_changed == 0`, and transactional cleaning rollback.
- `ruhmanga-storage` (`crates/storage/` — Task 014, bundled SQLite `3.55.0` via `rusqlite 0.44`, `unsafe_code = "forbid"`):
  - Embedded `<LocalAppData>/RuhManga AI Studio/database/studio.sqlite3` with `PRAGMA foreign_keys = ON`, `busy_timeout = 5000`, `synchronous = FULL`, `WAL` mode, 4 transactional SHA-256 migrations + future-schema rejection, FTS5 multilingual indexes + triggers, SQLite Online Backup API + SHA-256 manifests + verified corrupted-DB offline restore, and `EXPLAIN QUERY PLAN` diagnostics.
- `ruhmanga-memory` (`crates/memory/` — Task 014, zero ONNX/`llama.cpp` runtime dependency, `unsafe_code = "forbid"`):
  - Strict series-isolated Series/Chapter/Page management (explicit integer `chronological_order`), Character Database (multilingual aliases with ambiguity detection, chapter-scoped relationships, speaking styles, locked protection), Multi-Scope Glossary (`Locked > Chapter > Series > Global`, revision history, Turkish agglutinative suffix & `i↔İ`/`ı↔I` checks, JSON & formula-safe UTF-8 CSV dry-run import/export), Human-Approved Translation Memory (separate from Task 007 inference cache, short-text fuzzy guard), Story Memory (approved chapter summaries, ranged story facts, human-gated AI candidates with rejection deduplication, explicit conflict resolution), Spoiler-Aware Priority Token-Budgeted Retrieval, immutable `ContextSnapshotRecord`, and granular entity-level cache invalidation (`100k` TM exact lookup `7.75 ms`, retrieval+snapshot `12.94 ms`, `0` cross-series contamination on real `hy-mt3-7b-q4-k-m`).
- `ruhmanga-batch` (`crates/batch/` — Task 015, persistent multi-chapter batch processing, `zip 9.10` + `walkdir 2.5`, `unsafe_code = "forbid"`):
  - Multi-image, recursive folder, ZIP, and CBZ import with strict archive security (path traversal, Windows drive/UNC/ADS/reserved names, symlinks, encrypted/empty archives, stream-capped extraction bytes & bounded ZIP bomb protection), Unicode NFC natural sorting with leading-zero preservation, non-float chapter chronology (`10.5` < `10.10`), duplicate warnings without auto-deletion, versioned `ImportPlan` previews, and idempotent staging commit.
  - Persistent SQLite batch queue (`0005_batch_processing.sql`, schema `v5`) with short `BEGIN IMMEDIATE` lease-based task claiming (`0` duplicate active claims), chapter priority/reordering with chronology dependency guards, frozen point-in-time SQLite Series Memory snapshots, cooperative pause/cancel/crash recovery, circuit breaker, bounded retry budgets, Task 013 Editor page-lock & revision sync, chapter completeness validation, and post-write verified Folder/ZIP/CBZ export with Task 016-ready `ExportManifest`s (`-15.17%` wall time & `-75%` model loads on real 2-chapter / 4-page multilingual AI benchmark).
- `ruhmanga-publication` (`crates/publication/` — Task 016, non-destructive publication pipeline targeting `ruhmanga.net`, adding `webp 0.3.1` / `libwebp-sys 0.9.6` BSD-3-Clause, `unsafe_code = "forbid"`):
  - Enforces strict 3-layer separation (`Original Source` -> `Translated Master` -> `Publication Output`) with before/after SHA-256 verification, zero AI model initialization during publication, and zero double-watermarking on re-export.
  - 5 built-in publication profiles (`RuhManga — Dengeli`, `RuhManga — Yüksek Kalite`, `RuhManga — Düşük Dosya Boyutu`, `Arşiv`, `Özel`), 6 seasonal branding templates, series-specific overrides, managed Branding Asset Library (magic-byte validation, alpha detection, SHA-256 deduplication, revisioning, in-use delete protection).
  - Straight/premultiplied-alpha PNG watermarks and Task 009 `ruhmanga-typesetting` Turkish text watermarks (default `ruhmanga.net`), collision-aware heuristic automatic placement avoiding speech bubbles/text layers, 8 deterministic distribution policies, manual image-space placement, chapter-start/chapter-end (`AppendAsSeparatePage` & `AppendToLastPage`), aspect-preserving Lanczos3 resize, and `FixedHeight`/`SmartBoundary`/`EncoderAware` webtoon slicing (respecting WebP's `16,383 px` max dimension).
  - Real `libwebp` lossy & lossless WebP, optimized PNG, and configurable JPEG with bounded adaptive size search, decode-back verification, full-page + text-region + high-edge PSNR/SSIM, clean image-only ZIP/Folder atomic export with post-write reopen verification, SQLite Migration `0006` (`schema v6`), interrupted checkpoint recovery, CLI `ruhmanga publication ...`, 27 typed Tauri IPC commands, Turkish `Yayın Merkezi` desktop screen (7 tabs), and honest `LocalExportOnly` website integration (`NOT CONFIGURED` — zero guessed endpoints, zero plaintext credential fallback).
- `ruhmanga-quality` (`crates/quality/` — Task 017, centralized pure-Rust Quality Assurance engine, `#![forbid(unsafe_code)]`, zero direct ONNX Runtime loading, SQLite Migration `0007` `schema v7`):
  - Enforces strict epistemic separation (`QualitySeverity` vs `EvidenceKind::{DeterministicViolation, MeasuredQualityRisk, HeuristicSuspicion, ModelAssessment, HumanConfirmed}`), honest `CheckExecutionStatus` (`Unavailable`/`Skipped` never reported as `Passed`), and non-accuracy-claiming `QualityIndex`.
  - Immutable mandatory rules (source identity, region mapping, cleaner `outside_mask_changed == 0`, protected pixels, missing translation, numbers/placeholders, locked glossary, Rust typesetting overflow/glyphs, chapter completeness, slice coverage, archive/manifest integrity) cannot be disabled, and deterministic `Critical` violations cannot be bypassed via `FalsePositive` or `AcceptedWithWarning`.
  - Covers Detection (missed-text heuristic, overlap/edge), Segmentation (empty/excessive/artwork), OCR (grapheme NFC CER, truncation/repetition/noise/exclamations), Translation (numbers/placeholders/Turkish casing & foreign-script leak/glossary & character consistency), honest `Unavailable` guard for independent local semantic verification (rejects self-evaluation / `hy-mt3-*`), Cleaner (exact pixel diff + RGBA heatmap evidence PNG), Typesetting (Rust Cosmic Text re-check, collision, WCAG 2.1 contrast), and Publication (missing/corrupted pages, watermark collision, verified ZIP).
  - Controlled auto-correction (`SuggestOnly` default), manual/locked edit protection, stale revision rejection, bounded 2 auto-attempts, automatic Task 013 Undo rollback if a new Critical defect appears, incremental SQLite recheck cache (`FontChanged` reuses upstream OCR/Translation checks), `PublicationQualityGateAdapter` wired into Task 016 `PublicationService`, CLI `ruhmanga quality ...`, 23 typed Tauri IPC commands, and Turkish `Kalite Kontrol` desktop center + Editor Quality bar.
- `ruhmanga-desktop` (`apps/desktop/` — Tasks 012–017, Tauri 2 + React 19 + TypeScript 5.8 + Vite 6 + Zustand 5 + Konva.js 10 + React Konva 19 + Lucide):
  - Standalone offline Windows x64 executable (`target/release/ruhmanga-desktop.exe`, embedded `apps/desktop/dist` via `custom-protocol`, zero ONNX loaded in main process).
  - Full Turkish dark-first UI across 13 live backend-connected screens (`Genel Bakış`, `Çeviri Stüdyosu`, `Görsel Editör`, `Toplu İşlemler`, `Yayın Merkezi`, **`Kalite Kontrol`**, `Seri Kütüphanesi`, `İşlem Geçmişi`, `Model Merkezi`, `Font Kütüphanesi`, `Performans`, `Ayarlar`, `Sorun Giderme`), 23 quality IPC commands + 27 publication IPC commands + 39 batch IPC commands + 45 memory IPC commands, custom bounded `ruhmanga-preview://` streaming protocol, and verified `0` orphan processes.

### Not Implemented Yet
- Verified `ruhmanga.net` live upload API (pending official API documentation) and offline Windows x64 installer packaging — Tasks 018–019

## Quickstart — Single-Command Automated Manga Translation

After downloading the required verified local models once (`ruhmanga models download --id ...`) and verifying readiness with `ruhmanga pipeline preflight`, translate any Japanese, Korean, Simplified/Traditional Chinese, or English manga/webtoon page to Turkish in **one command**:

```powershell
# 1. Verify local runtimes, verified models, and Turkish fonts offline
ruhmanga pipeline preflight --language korean --preset balanced

# 2. Translate a page or long webtoon end-to-end in one command (source image is never modified)
ruhmanga run --input page.png --language korean --preset balanced --output final.png

# 3. Inspect job artifacts, apply an instant incremental font change, or resume after edits
ruhmanga jobs list
ruhmanga jobs edit-font --id <job_id> --font "Patrick Hand" --resume
ruhmanga jobs edit-translation --id <job_id> --region-id region-0003 --text "DİKKAT ET!" --resume
ruhmanga pipeline verify --job-id <job_id>
```

## Build, Test & Verification Commands

```powershell
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p ruhmanga-image --locked
cargo test -p ruhmanga-models --locked
cargo test -p ruhmanga-detection --locked
cargo test -p ruhmanga-segmentation --locked
cargo test -p ruhmanga-ocr --locked
cargo test -p ruhmanga-translation --locked
cargo test -p ruhmanga-cleaner --locked
cargo test -p ruhmanga-typesetting --locked
cargo test -p ruhmanga-pipeline --locked
cargo build --workspace --locked
cargo build --workspace --release --locked
```

## Running the CLI

```powershell
cargo run -p ruhmanga-cli -- --help
cargo run -p ruhmanga-cli -- doctor
cargo run -p ruhmanga-cli -- inference self-test --device cpu
cargo run -p ruhmanga-cli -- image self-test
cargo run -p ruhmanga-cli -- models list
cargo run -p ruhmanga-cli -- models download --id comic-text-bubble-rtdetr-v2-fp32
cargo run -p ruhmanga-cli -- models download --id comic-text-mask-fp32
cargo run -p ruhmanga-cli -- detection self-test --device cpu
cargo run -p ruhmanga-cli -- segmentation self-test --device cpu
cargo run -p ruhmanga-cli -- detect --input page.png --output page.det.json --overlay page.overlay.png --reading-order manga-rtl --device cpu
cargo run -p ruhmanga-cli -- segment --input page.png --detections page.det.json --output-dir seg_out --debug --device cpu
cargo run -p ruhmanga-cli -- segmentation inspect --result seg_out/result.json
cargo run -p ruhmanga-cli -- models download --id manga-ocr-base-onnx
cargo run -p ruhmanga-cli -- models download --id paddle-ocr-v5-korean
cargo run -p ruhmanga-cli -- models download --id paddle-ocr-v5-chinese
cargo run -p ruhmanga-cli -- models download --id paddle-ocr-v5-english
cargo run -p ruhmanga-cli -- ocr self-test --language japanese --device cpu
cargo run -p ruhmanga-cli -- ocr --input page.png --detections page.det.json --segmentation seg_out/result.json --language japanese --output page.ocr.json --debug-dir ocr_debug --device cpu
cargo run -p ruhmanga-cli -- ocr inspect --result page.ocr.json
cargo run -p ruhmanga-cli -- translation runtime info
cargo run -p ruhmanga-cli -- models download --id hy-mt3-7b-q4-k-m
cargo run -p ruhmanga-cli -- translation self-test --device auto
cargo run -p ruhmanga-cli -- translate --ocr page.ocr.json --output page.tr.json --profile murim --device auto
cargo run -p ruhmanga-cli -- translation inspect --result page.tr.json
cargo run -p ruhmanga-cli -- models download --id lama-manga-dynamic-fp32
cargo run -p ruhmanga-cli -- cleaner self-test --device cpu
cargo run -p ruhmanga-cli -- cleaner plan --input page.png --detections page.det.json --segmentation seg_out/result.json --ocr page.ocr.json --translation page.tr.json --json
cargo run -p ruhmanga-cli -- clean --input page.png --detections page.det.json --segmentation seg_out/result.json --ocr page.ocr.json --translation page.tr.json --output-dir clean_out --debug --device auto
cargo run -p ruhmanga-cli -- cleaner verify --original page.png --cleaned clean_out/cleaned.png --mask clean_out/effective-mask.png
cargo run -p ruhmanga-cli -- fonts list
cargo run -p ruhmanga-cli -- fonts check --font "Balsamiq Sans" --language turkish
cargo run -p ruhmanga-cli -- typesetting self-test
cargo run -p ruhmanga-cli -- typeset --input page.png --detections page.det.json --translation page.tr.json --cleaning clean_out/result.json --output-dir final_out --debug
cargo run -p ruhmanga-cli -- typesetting verify --original page.png --final final_out/final.png --typesetting final_out/result.json
cargo run -p ruhmanga-cli -- typesetting update-layer --input page.png --typesetting final_out/result.json --layer-id text-layer-0001 --font-size 22 --output-dir final_v2
```

## Documentation Index

- [AGENTS.md](AGENTS.md) — Permanent engineering rules and standards
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — Current and planned system architecture & crate boundaries
- [docs/INFERENCE_RUNTIME.md](docs/INFERENCE_RUNTIME.md) — ONNX Runtime setup, CUDA/CPU modes, DLLs, and troubleshooting
- [docs/IMAGE_PROCESSING.md](docs/IMAGE_PROCESSING.md) — Supported formats, buffers, limits, masks, tensor prep, and CLI
- [docs/COORDINATE_SYSTEM.md](docs/COORDINATE_SYSTEM.md) — Spatial conventions, transforms, rounding, and examples
- [docs/TILING.md](docs/TILING.md) — Smart tiling, ownership stitching, manifest security, and benchmarks
- [docs/MODEL_MANAGEMENT.md](docs/MODEL_MANAGEMENT.md) — Versioned manifests, storage containment, streaming HTTPS/SHA-256 downloads
- [docs/DETECTION_ENGINE.md](docs/DETECTION_ENGINE.md) — RT-DETR-v2 preprocessing, tiled detection, cross-tile dedup, association & reading order
- [docs/DETECTION_SCHEMA.md](docs/DETECTION_SCHEMA.md) — Versioned JSON detection output contract (`schema_version = 1`)
- [docs/DETECTION_BENCHMARKS.md](docs/DETECTION_BENCHMARKS.md) — Real CPU release benchmarks (`800×1200` to `1080×50000`), variant comparison, and Python parity
- [docs/SEGMENTATION_ENGINE.md](docs/SEGMENTATION_ENGINE.md) — Comic Text Mask ONNX contracts, letterbox preprocessing, sub-cropping, and CLI
- [docs/SEGMENTATION_SCHEMA.md](docs/SEGMENTATION_SCHEMA.md) — Versioned JSON segmentation output (`schema_version = 1`) and separated page masks
- [docs/MASK_REFINEMENT.md](docs/MASK_REFINEMENT.md) — Refinement presets, punctuation preservation, artwork protection, FreeText policy & review flags
- [docs/SEGMENTATION_BENCHMARKS.md](docs/SEGMENTATION_BENCHMARKS.md) — Real CPU release benchmarks (`1` to `100` regions + `1080×20000` webtoon), Python parity & FP32 vs Distill INT8 comparison
- [docs/OCR_ENGINE.md](docs/OCR_ENGINE.md) — Multilingual OCR architecture, verified ONNX contracts (Manga OCR + PP-OCRv5), line extraction & CLI
- [docs/OCR_SCHEMA.md](docs/OCR_SCHEMA.md) — Versioned JSON OCR output contract (`schema_version = 1`)
- [docs/OCR_LANGUAGE_ROUTING.md](docs/OCR_LANGUAGE_ROUTING.md) — Explicit & `Auto` language routing, script classification & Han-only ambiguity policy
- [docs/OCR_QUALITY_CONTROL.md](docs/OCR_QUALITY_CONTROL.md) — Hallucination guards, review flags, bounded retries & safe NFC normalization
- [docs/OCR_BENCHMARKS.md](docs/OCR_BENCHMARKS.md) — Independent Python parity (7/7), 5-language accuracy evaluation, Manga OCR Base vs 2025 comparison & CPU release benchmarks
- [docs/CLEANER_ENGINE.md](docs/CLEANER_ENGINE.md) — Adaptive cleaner architecture, verified LaMa ONNX contract (opset 18), padding, tiling & CLI
- [docs/CLEANER_AUTHORIZATION.md](docs/CLEANER_AUTHORIZATION.md) — Translation-aware cleaning authorization, source fingerprint checks & protected masks
- [docs/CLEANER_SCHEMA.md](docs/CLEANER_SCHEMA.md) — Versioned JSON cleaner output (`schema_version = 1`) & typesetting readiness contract
- [docs/CLEANER_STRATEGIES.md](docs/CLEANER_STRATEGIES.md) — Clean-ring background analysis, SolidFill, Gradient, Classical Harmonic Diffusion & LaMaAI selection
- [docs/CLEANER_PATCHES.md](docs/CLEANER_PATCHES.md) — Reversible region-local patches, path security & original restoration
- [docs/CLEANER_QUALITY.md](docs/CLEANER_QUALITY.md) — Hard `outside_mask_changed == 0` pixel integrity, measurable QC & bounded retries
- [docs/CLEANER_BENCHMARKS.md](docs/CLEANER_BENCHMARKS.md) — Independent Python LaMa parity (`max_diff=0`), 8-category ground truth, Auto vs AI-Only & `1080×50,000` webtoon scaling
- [docs/TYPESETTING_ENGINE.md](docs/TYPESETTING_ENGINE.md) — Pure-Rust Turkish typesetting architecture (zero AI runtime dependency) & CLI
- [docs/FONT_MANAGEMENT.md](docs/FONT_MANAGEMENT.md) — Bundled SIL OFL-1.1 Turkish starter fonts, `skrifa` `cmap` coverage auditing, import & fallback
- [docs/TURKISH_TYPOGRAPHY.md](docs/TURKISH_TYPOGRAPHY.md) — Strict Turkish `i↔İ`/`ı↔I` casing, NFD->NFC normalization & zero-truncation guarantees
- [docs/TEXT_LAYOUT.md](docs/TEXT_LAYOUT.md) — `cosmic-text 0.19` HarfBuzz shaping, balanced DP & 3-point ellipse chord wrapping, auto-fit & retries
- [docs/TEXT_STYLES.md](docs/TEXT_STYLES.md) — 8 manga/webtoon style presets, heuristic auto-style classification & WCAG 2.1 contrast analysis
- [docs/TEXT_RENDERING.md](docs/TEXT_RENDERING.md) — Swash rasterization, Euclidean stroke, Gaussian drop shadow, `tiny-skia 0.12` rotation & pixel integrity
- [docs/TEXT_LAYERS.md](docs/TEXT_LAYERS.md) — Non-destructive transparent RGBA layers, deterministic recomposition & incremental single-layer editing
- [docs/TYPESETTING_SCHEMA.md](docs/TYPESETTING_SCHEMA.md) — Versioned JSON typesetting output contract (`schema_version = 1`)
- [docs/TYPESETTING_ROLLBACK.md](docs/TYPESETTING_ROLLBACK.md) — Union-Find atomic cleaning transaction rollback (zero empty auto-cleaned bubbles)
- [docs/TYPESETTING_BENCHMARKS.md](docs/TYPESETTING_BENCHMARKS.md) — Real release CPU benchmarks (`1`–`100` layers, `1080×50,000` webtoons, incremental speedup & E2E timings)
- [docs/PIPELINE_ENGINE.md](docs/PIPELINE_ENGINE.md) — End-to-end Rust pipeline orchestration, sequential model lifecycle, 5 mandatory invariants & CLI
- [docs/PIPELINE_CONFIGURATION.md](docs/PIPELINE_CONFIGURATION.md) — Versioned `PipelineConfig` v1, `Fast`/`Balanced`/`Accurate` presets, failure policies & secret scrubbing
- [docs/JOB_MANAGEMENT.md](docs/JOB_MANAGEMENT.md) — Job workspace layout, 14-state `JobStatus` machine, PID lock & stale-lock recovery, `jobs` CLI
- [docs/CHECKPOINT_RECOVERY.md](docs/CHECKPOINT_RECOVERY.md) — Generation-scoped atomic checkpoints, SHA-256 verification, previous-generation rollback & crash recovery
- [docs/PIPELINE_CACHE.md](docs/PIPELINE_CACHE.md) — Dependency-scoped persistent stage cache, integrity verification & `--no-cache` bypass
- [docs/INCREMENTAL_PROCESSING.md](docs/INCREMENTAL_PROCESSING.md) — Minimal DAG invalidation plans, manual translation/OCR provenance preservation & font-only re-rendering
- [docs/PIPELINE_EVENTS.md](docs/PIPELINE_EVENTS.md) — Structured `PipelineEvent` stream, bounded `EventBus`, honest `EtaEstimator`, cooperative pause/cancel & GUI `BackgroundJobHandle`
- [docs/PIPELINE_SCHEMA.md](docs/PIPELINE_SCHEMA.md) — Versioned JSON schemas (`manifest.json`, `state.json`, `commit.json`, `validation.json`, `PipelineResult`)
- [docs/PIPELINE_BENCHMARKS.md](docs/PIPELINE_BENCHMARKS.md) — Real multi-language single-command E2E runs (`JA`/`KO`/`ZH-S`/`ZH-T`/`EN`), preset comparison, cache (`46.2×`) & incremental (`111.3×`) benchmarks
- [docs/RESOURCE_MANAGER.md](docs/RESOURCE_MANAGER.md) — Extended hardware detection, 5-stage CUDA readiness, live telemetry, WDDM limits, hard vs advisory budgets & CPU thread budgets
- [docs/HARDWARE_PROFILES.md](docs/HARDWARE_PROFILES.md) — Hardware execution profiles (`Auto`, `CpuOnly`, `LowMemory`, `Balanced`, `HighPerformance`, `Custom`)
- [docs/GPU_SCHEDULER.md](docs/GPU_SCHEDULER.md) — Thread-safe `ResourceScheduler`, zero-leak RAII leases, adaptive batching & stage-specific adaptive tiling
- [docs/MODEL_LIFECYCLE.md](docs/MODEL_LIFECYCLE.md) — Model session identity, warm reuse, active-request eviction protection & worker recycling
- [docs/VISION_WORKER.md](docs/VISION_WORKER.md) — Isolated `ruhmanga-vision-worker` OS process architecture & crash containment boundaries
- [docs/WORKER_PROTOCOL.md](docs/WORKER_PROTOCOL.md) — Versioned length-prefixed IPC protocol (`v1`, 4 MiB pre-allocation cap, path validation)
- [docs/WORKER_SUPERVISION.md](docs/WORKER_SUPERVISION.md) — Audited Windows Job Objects (`KILL_ON_JOB_CLOSE`), watchdog timeouts & circuit-breaker crash recovery
- [docs/MEMORY_MANAGEMENT.md](docs/MEMORY_MANAGEMENT.md) — Windows Working Set vs Private Commit separation, memory pressure policy & 10-page stability study
- [docs/OOM_RECOVERY.md](docs/OOM_RECOVERY.md) — Native error classification, ordered OOM recovery ladder & strict CUDA preservation
- [docs/PERFORMANCE_OPTIMIZATION.md](docs/PERFORMANCE_OPTIMIZATION.md) — Optimization ledger with measured impact & bit-exact output parity proofs
- [docs/PERFORMANCE_BASELINE.md](docs/PERFORMANCE_BASELINE.md) — Phase C pre-optimization baseline measurements (`--no-cache`)
- [docs/PERFORMANCE_COMPARISON.md](docs/PERFORMANCE_COMPARISON.md) — Side-by-side before-and-after benchmarks (`-29.4%` single page, `-58.5%` 3-page batch, `-95.4%` parent RAM)
- [docs/TRANSLATION_ENGINE.md](docs/TRANSLATION_ENGINE.md) — Local GGUF / `llama.cpp` translation architecture, verified models, profiles & CLI
- [docs/LLM_RUNTIME.md](docs/LLM_RUNTIME.md) — Pinned `llama.cpp b13721` runtime, loopback security, CPU/CUDA offloading & troubleshooting
- [docs/TRANSLATION_SCHEMA.md](docs/TRANSLATION_SCHEMA.md) — Versioned JSON translation output contract (`schema_version = 1`)
- [docs/TRANSLATION_PROMPTS.md](docs/TRANSLATION_PROMPTS.md) — Model-specific versioned templates (Hy-MT3 & Qwen3.5), fansub rules & untrusted input isolation
- [docs/TRANSLATION_CONTEXT.md](docs/TRANSLATION_CONTEXT.md) — Sliding-window context, glossary matching, Turkish suffix validation & context-sensitive cache
- [docs/TRANSLATION_QUALITY.md](docs/TRANSLATION_QUALITY.md) — Measurable quality checks, bounded retries, optional 2nd-pass AI editor & review flags
- [docs/TRANSLATION_BENCHMARKS.md](docs/TRANSLATION_BENCHMARKS.md) — Independent parity, 5-language 100-unit evaluation, 1.8B vs 7B comparison & CPU/CUDA release benchmarks
- [docs/QUALITY_ENGINE.md](docs/QUALITY_ENGINE.md) — Centralized pure-Rust QA architecture, revisioned reports & incremental cache
- [docs/QUALITY_RULES.md](docs/QUALITY_RULES.md) — Versioned rule catalog, immutable mandatory rules & epistemic evidence classes
- [docs/QUALITY_SCHEMA.md](docs/QUALITY_SCHEMA.md) — SQLite Migration `0007` (`schema v7`) & versioned JSON/CSV/HTML report schemas
- [docs/QUALITY_PROFILES.md](docs/QUALITY_PROFILES.md) — `Fast`, `Balanced`, `Deep` & `Custom` quality profiles
- [docs/OCR_QUALITY_EVALUATION.md](docs/OCR_QUALITY_EVALUATION.md) — Reference-free OCR checks & Unicode NFC grapheme CER methodology
- [docs/VISUAL_QUALITY.md](docs/VISUAL_QUALITY.md) — Cleaner exact pixel integrity, RGBA difference heatmaps, typesetting & watermark checks
- [docs/QUALITY_SCORING.md](docs/QUALITY_SCORING.md) — Non-accuracy-claiming `QualityIndex` & honest `Unavailable`/`Skipped` accounting
- [docs/AUTO_CORRECTION.md](docs/AUTO_CORRECTION.md) — `SuggestOnly` default, manual/locked edit protection & automatic Task 013 Undo rollback
- [docs/QUALITY_REVIEW.md](docs/QUALITY_REVIEW.md) — Human review workflow, non-bypassable Critical violations & Editor jump integration
- [docs/PUBLICATION_QUALITY_GATES.md](docs/PUBLICATION_QUALITY_GATES.md) — `PublicationQualityGateAdapter` integration with Task 016 publication readiness
- [docs/QUALITY_BENCHMARKS.md](docs/QUALITY_BENCHMARKS.md) — Controlled defect TP/FP/TN/FN/F1, Correction A/B/C/D, Release throughput & real chapter QA
- [docs/PRODUCTION_READINESS.md](docs/PRODUCTION_READINESS.md) — Task 018 production hardening, optimization ledger & stability summary
- [docs/RELEASE_REQUIREMENTS.md](docs/RELEASE_REQUIREMENTS.md) — Task 019 Windows x64 binaries, native DLLs, assets & licensing handoff
- [docs/ROADMAP.md](docs/ROADMAP.md) — Development phases and acceptance criteria
- [docs/MODELS.md](docs/MODELS.md) — Future model manifest schema & researched candidate AI models
- [docs/LICENSES.md](docs/LICENSES.md) — Code and model weight licensing policy
- [docs/TESTING.md](docs/TESTING.md) — Testing strategy and quality gates
- [docs/PERFORMANCE.md](docs/PERFORMANCE.md) — Benchmarking methodology & measured Task 003 baselines
- [docs/SECURITY.md](docs/SECURITY.md) — Privacy, integrity, manifest traversal defense, and worker security
- [CHANGELOG.md](CHANGELOG.md) — Release and task history
