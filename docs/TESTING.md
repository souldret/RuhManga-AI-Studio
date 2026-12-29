# Testing Strategy — RuhManga AI Studio

Quality verification is enforced at every phase. Tests must never be deleted, weakened, or bypassed to hide failures.

## 1. Test Categories

### 1.1 Unit Tests
- Co-located with Rust modules (`#[cfg(test)] mod tests`).
- Cover pure logic: metadata invariants, error formatting, Unicode/Turkish path preservation, command output parsers (`nvidia-smi`, Windows `ver`), geometry/slicing math, glossary matching, and CLI argument validation.
- Must run deterministically offline without requiring GPU hardware or downloaded model weights.

### 1.2 Integration Tests
- Placed under `crates/*/tests/`:
  - `crates/inference/tests/inference_integration.rs` (Task 002): deterministic ONNX smoke fixture reproducibility, CPU/Auto/strict-CUDA execution & profiling verification, invalid models/shapes/dtypes, missing runtime errors.
  - `crates/image/tests/image_integration.rs` (Task 003): PNG/JPEG/WebP decode & content detection (including misleading extensions), PNG & WebP lossless round-trip (RGB/RGBA/Gray), Unicode/Turkish paths, overwrite protection, corrupted/truncated/oversized headers, APNG/animated WebP rejection, 1D vertical & 2D grid tiling + reverse-order deterministic stitching (0 pixel diffs), manifest path-traversal attacks, nested tile+letterbox coordinate round-trips, binary/soft mask compositing, and NCHW/NHWC/RGB/BGR tensor preprocessing.
  - `crates/models/tests/models_integration.rs` (Task 004): trusted built-in manifest validation, traversal/reserved-name rejection, offline loopback HTTP download + SHA-256 verification, corrupted-download rejection preserving existing verified weights, HTTPS-only enforcement, and Git LFS/HTML error page rejection.
  - `crates/detection/tests/detection_tests.rs` (Task 004): RGB/RGBA/Grayscale preprocessing, exact `[width, height]` target-size order, bad shape/NaN/Inf/unknown-class rejection, tile translation offset accuracy, auto-tiling policy, tile-edge-aware cross-tile deduplication & seam merging, bubble-text association, geometric reading order, versioned JSON round-trip, non-mutating debug overlay rendering, and an opt-in real-model integration test (`cargo test -p ruhmanga-detection -- --ignored`).
  - `crates/segmentation/tests/segmentation_tests.rs` (Task 005): primary (`384×384` top-left `>`) & distill (`256×256` center `>=`) manifest contracts, RGB/RGBA/Grayscale/odd/non-square UInt8 preprocessing, extreme aspect ratio sub-crop planning & max-prob merging, NaN/Inf/bad-shape/raw-logit rejection, padding stripping, punctuation/dakuten preservation under morphological opening, quality review flagging (`EmptyMask`, `NearFullRegionMask`, `ExcessiveCoverage`, `UncertainSegmentation`, `FreeTextReviewRequired`), strict Candidate/Automatic-Cleaning/Review page mask separation, source image fingerprint mismatch & legacy unverified rejection, asset path traversal rejection, overwrite protection, non-mutating overlays/heatmaps, and an opt-in real-model integration test (`cargo test -p ruhmanga-segmentation -- --ignored`).
  - `crates/ocr/tests/ocr_tests.rs` & unit tests (Task 006): 5-model multi-file manifest contract validation, offline missing-model/companion-file rejection without downloads, Manga OCR WordPiece/special-token decoding & degenerate token-loop guards, PaddleOCR CTC duplicate/blank/space decoding & vocab-size mismatch rejection, horizontal/vertical multi-line extraction & border-connected bubble-outline suppression regression, Unicode NFC & Traditional-Chinese preservation, quality control & blank-crop hallucination guards, source image fingerprint mismatch & Bubble/FreeText skip policies, versioned JSON schema round-trip, and an opt-in real 5-language ONNX + session-reuse integration test (`cargo test -p ruhmanga-ocr --release --locked -- --ignored --nocapture`).
  - `crates/translation/tests/translation_tests.rs` & unit tests (Task 007): 3 GGUF manifest contracts, offline missing-runtime/missing-model rejection without downloads, Hy-MT3 vs Qwen model-specific prompt templates, untrusted tag escaping & progressive context trimming, multilingual glossary matching (JA/KO/ZH/EN), duplicate/conflict detection & Turkish agglutinative suffix validation, strict structured JSON batch validation (reordered/unknown/duplicate/missing IDs) with deterministic single-region fallback, quality checks (numbers, placeholders, locked glossary, wrong script, truncation, repetition), bounded retries & cancellation, context-sensitive cache hit/invalidation/corruption recovery, disabled-by-default external OpenAI-compatible API secret redaction & loopback mock server verification, plus an opt-in real `llama-server` 5-language integration test (`cargo test -p ruhmanga-translation --release --locked -- --ignored --nocapture`).
- Build matrix coverage for both default (`cuda` enabled) and `--no-default-features` (CPU-only) builds, plus independent `cargo test -p ruhmanga-image --locked`.
- Must clean up temporary test files and support paths containing Turkish characters (`ç, ğ, ı, İ, ö, ş, ü`).

### 1.3 Regression Tests
- Every reported defect or visual/pipeline edge case (e.g., broken right-to-left reading order, misbehaving Turkish `İ/ı` casing, seam artifacts on stitched strips, corrupted cache resumption) must receive a permanent regression test before the fix is considered complete.
- Golden test fixtures (small synthetic or permissively licensed images, JSON stage snapshots) will be versioned carefully without committing copyrighted manga pages.

### 1.4 Model Comparison Tests (Future Phases)
- Controlled evaluation harness comparing candidate models (detection, segmentation, OCR, inpainting, local translation) against standardized, labeled test sets:
  - **Detection**: Precision, recall, IoU, and bubble vs. free-text separation.
  - **Segmentation**: Mask IoU and edge precision over screentones.
  - **OCR**: Character Error Rate (CER) across Japanese, Korean, Chinese, and English.
  - **Inpainting**: Visual fidelity metrics (PSNR/SSIM on synthetic text overlays) + manual spot checks.
  - **Translation**: Glossary adherence, formatting preservation, and native Turkish fluency reviews.

### 1.5 Long Image Stress Tests (Webtoon / Manhwa)
- Validate vertical strip images with extreme aspect ratios (e.g., `800 x 15,000 px`, `1200 x 40,000+ px`, multi-page stitched chapters).
- Verify:
  - Peak RAM stays within configured bounds (no full-image uncompressed duplication across stages).
  - Tile overlap slicing and stitching introduce zero coordinate drift or seam discontinuities.
  - Graceful rejection or chunked handling of oversized or corrupted image files.

### 1.6 GPU and CPU Fallback Tests
- Every AI stage must be tested in two execution modes:
  1. **GPU (CUDA) mode**: Confirms hardware acceleration works, produces consistent outputs, and releases VRAM cleanly on unload/cancel.
  2. **Forced CPU fallback mode**: Confirms identical functional behavior when CUDA is absent, disabled, or encounters a simulated OOM condition.
- Worker crash-injection tests must confirm that an unexpected worker exit does not terminate the host application or corrupt SQLite state.

## 2. Phase-Gate Acceptance Criteria

No development task is considered `COMPLETED` until all applicable gates pass:

1. **Formatting**: `cargo fmt --all -- --check` exits `0`.
2. **Compilation**: `cargo check --workspace` and `cargo build --workspace` exit `0`.
3. **Static Analysis**: `cargo clippy --workspace --all-targets -- -D warnings` exits `0` with zero warnings and zero lint suppressions hiding real bugs.
4. **Test Suite**: `cargo test --workspace` passes 100% of unit and integration tests.
5. **CLI / Runtime Smoke Verification**: Real commands (`ruhmanga --help`, `ruhmanga --version`, `ruhmanga doctor`, and future subcommands) executed and outputs inspected directly.
6. **Honesty Check**: Unverified capabilities (such as CUDA inference in Task 001 or CUDA ONNX vision models without host cuDNN 9) are explicitly reported as `NOT VERIFIED` or `NOT IMPLEMENTED`.

## Task 008 Cleaner Verification Gates

- **Offline Unit & Integration (`cargo test -p ruhmanga-cleaner --locked`)**: Verifies translation-aware authorization, source fingerprint checks, protected-mask subtraction, background analysis (solid/gradient/screentone/transparent), classical SolidFill/Gradient/Harmonic Diffusion, LaMa symmetric modulo-8 padding & NaN rejection, bit-exact pixel integrity (`outside_mask_changed == 0`, RGBA alpha preservation), reversible patch exclusion & original restoration, and missing-model AI-only error handling.
- **Explicit Real-Model Integration (`cargo test -p ruhmanga-cleaner --release --locked -- --ignored`)**: Verifies real `lama-manga-dynamic-fp32` session reuse, dynamic shapes, bounded multi-tile inpainting, and pixel integrity.
- **CLI & Parity Gates**: `ruhmanga cleaner self-test --device cpu`, `ruhmanga cleaner plan`, `ruhmanga clean`, `ruhmanga cleaner verify`, and independent Python ONNX Runtime parity (`max_diff = 0`).

### Task 009 — Typesetting Engine & Font Management (`ruhmanga-typesetting`)
- **Unit & Integration Tests** (`cargo test -p ruhmanga-typesetting --locked`): Turkish `i↔İ`/`ı↔I` casing & NFC normalization, bundled OFL-1.1 font discovery, corrupted-font rejection, local font import, whole-region Turkish fallback, `cosmic-text` shaping & Greedy/Balanced/ShapeAware/overflow layout, all 8 style presets + WCAG contrast, collision detection, **atomic single- & shared-patch transactional cleaning rollback**, non-destructive layer saving, deterministic recomposition, tamper detection (`outside_allowed_changed_pixels == 1` caught), incremental single-layer updates, and path-traversal security.
- **Zero AI Runtime Isolation Gate**: `cargo tree -p ruhmanga-typesetting` verified to contain zero `ort`, `onnx`, `llama`, or `cuda` dependencies.
- **CLI & 8-Stage E2E Gates**: `ruhmanga fonts {list, inspect, check, import}`, `ruhmanga typesetting self-test`, `ruhmanga typeset`, `ruhmanga typesetting {plan, render-text, update-layer, compose, inspect, verify}` verified end-to-end on English manga (`800×1200`) and Korean webtoon (`1080×6000`) plus forced-overflow transactional rollback.

### Task 010 — End-to-End Pipeline Orchestration (`ruhmanga-pipeline`)
- **Offline Integration & Failure-Injection Suite (`cargo test -p ruhmanga-pipeline --locked` — 9 suites)**:
  - 14-state `JobStatus` machine transitions, PID-tracked `JobLockGuard` conflict & stale-lock recovery, `JobId` & relative-path traversal/reserved-name rejection.
  - `PipelineConfig` v1 presets (`Fast`/`Balanced`/`Accurate`), override precedence, secret scrubbing before persistence, and validation bounds.
  - `DependencyGraph` topological sort, cycle rejection, optional `Segment -> Recognize` edge, and exact minimal invalidation sets.
  - Failure injection & crash recovery: interrupted `Translate` & `Clean` (no partial final published), crashed partial `gen-0002` missing `commit.json` rolling back cleanly to committed `gen-0001`, corrupted OCR artifact SHA-256 detection re-running only OCR + downstream while preserving `Detect` & `Segment`, and source-file tampering triggering `JobStatus::Blocked` / `SourceMismatch`.
  - Real `CleanerEngine` + `TypesettingEngine` forced-overflow transactional rollback producing `JobStatus::PartiallyCompleted` with `outside_allowed_changed_pixels == 0` and `unrendered_cleaned_regions == 0`.
  - Cross-job dependency-scoped `PipelineStageCache` (`6/6` cache hits), `--no-cache` bypass, and incremental font / manual translation (`manual_provenance` preserved) / manual OCR (context neighbors flagged) edits.
  - Cooperative `CancellationToken` (cancel & pause/resume), honest `EtaEstimator` (>= 2 warm samples), bounded `EventBus`, and non-blocking `BackgroundJobHandle`.
  - Unicode/Turkish file paths, source-overwrite refusal, existing-output overwrite protection, `pipeline verify`, and `jobs remove` preserving original input files.
- **Real-Model Single-Command E2E & CLI Gates**: `ruhmanga pipeline preflight`, `ruhmanga pipeline plan`, `ruhmanga pipeline self-test` (honestly labeled orchestration fixture), `ruhmanga pipeline self-test --real-models --device auto`, `ruhmanga run` across all 5 languages (`JA`/`KO`/`ZH-S`/`ZH-T`/`EN`), `Fast`/`Balanced`/`Accurate` + pure CPU, warm 6/6 cache reuse, incremental `jobs edit-font` / `jobs edit-translation`, `jobs invalidate` + `jobs resume`, and `pipeline verify`.

### Task 011 — Resource Scheduling, Hardware Telemetry & Native Worker Isolation
- **Worker Protocol (`cargo test -p ruhmanga-worker-protocol --locked`)**: Bounded length-prefixed framing round-trip, pre-allocation rejection of `u32::MAX` oversized headers, truncated payload errors, and staging path-traversal rejection.
- **Resources & Windows Job Objects (`cargo test -p ruhmanga-resources --locked` — 5 suites)**: Float-safe multi-GPU `nvidia-smi` CSV parser, live `K32GetProcessMemoryInfo` Working Set vs Private Commit verification, dynamic `ResourceBudget` validation & `MemoryPressureLevel` classification, live available-VRAM hardware profile resolution, concurrent multi-thread `ResourceScheduler` admission & zero-leak RAII `ResourceLease` cleanup, strict-CUDA no-fallback enforcement, fixed-batch-1 adaptive batching & stage-specific tiling, `ModelLifecycleManager` active-session eviction protection, `OomRecoveryPolicy`, coalescing `ResourceEventQueue`, and live Windows `ProcessJobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) child termination test.
- **Real Process Isolation & Fault Injection (`cargo test -p ruhmanga-pipeline --test worker_supervision_tests --locked` — 4 suites)**: Missing worker executable handling, real `ruhmanga-vision-worker.exe` separate PID & Windows Job Object check + live `taskkill /F` worker kill recovery into fresh `gen-2` PID, protocol v999 mismatch, malformed JSON, 64 MiB oversized frame, hung-worker watchdog timeout (`400 ms`), cooperative cancellation during hang, repeated `os._exit(134)` crash circuit breaker stopping cleanly at `max_restarts = 2`, and `StudioBackendController` diagnostics/shutdown.
- **Real-Model CLI & Stability Gates**: `ruhmanga hardware {info, diagnose}`, `ruhmanga resources {status, recommend, plan, self-test}`, `ruhmanga workers {diagnose, self-test [--real-models]}`, `ruhmanga pipeline {profile, run-batch}`, before/after `--no-cache` benchmarks with bit-exact `SHA-256` parity, and 10-iteration long-run stability study (`0` crashes, `0` orphans, `0 MiB` VRAM leak).

### Task 012 — Native Desktop Application (`apps/desktop` & `ruhmanga-desktop`)
- **Frontend Gates (`apps/desktop/`)**: `npm.cmd run typecheck` (`0` errors), `npm.cmd run lint` (`--max-warnings=0`), `npm.cmd run test` (4/4 Vitest + RTL tests covering Turkish UI, 8-screen navigation, stale job event filtering, shutdown modal, and actionable error recovery), and `npm.cmd run build`.
- **Rust Desktop Backend Integration (`cargo test -p ruhmanga-desktop --locked`)**: 4/4 default tests (settings validation/atomic save/corruption recovery, path-traversal & source-overwrite rejection, `1080×5400` Unicode webtoon bounded preview & source SHA-256 preservation, zero in-process ONNX + real Rust Turkish font preview + secret-redacted diagnostics export) + real-model E2E test (`real_desktop_backend_end_to_end_turkish_translation` passing in `25.22 s`, `outside_allowed_changed_pixels == 0`, `source_unchanged == true`).
- **Live Windows 11 WebView2 Verification**: 12 real screenshots visually verified under `outputs/task012_review/screenshots/` and `ORPHAN_WORKERS = 0`. See [DESKTOP_TESTING.md](DESKTOP_TESTING.md).


## Task 013 — Interactive Manga Editor Test Matrix

- **Rust Editor Engine (`crates/editor/tests/editor_tests.rs`)**:
  - Offline integration tests (`4/4` passing): canonical coordinate transforms & polygon validation, brush/eraser/protection/polygon/clone-stamp + undo/redo, stale revision & stale AI candidate protection + autosave crash recovery, long-webtoon `1080×10000` viewport tile composition.
  - Real-AI 12-scenario E2E & benchmark suite (`real_editor_12_scenarios_and_benchmarks`, `#[ignore]`, verified passing in `48.67s`): real isolated-worker Region OCR, real local `llama-server` Turkish retranslation, real isolated-worker LaMa AI cleaning, locked-translation protection, stale candidate flagging, 50 undo/redo, 10/50/100 layer scaling, `1080×5000..30000` webtoon tiles, and verified lossless export (`outside_allowed_changed_pixels == 0`, `protected_pixels_changed == 0`, `source_file_unchanged == true`).
- **Desktop Backend Editor Bridge (`apps/desktop/src-tauri/tests/desktop_backend_tests.rs`)**: `desktop_editor_bridge_commands_preview_undo_redo_and_export_preserve_source` (`5/5` passing).
- **Frontend Editor Tests (`apps/desktop/src/test/editor.test.tsx`)**: `8` new Vitest + RTL tests (`12/12` total passing, `0` warnings) covering coordinate round-trips, cursor-centered zoom, long-webtoon tile culling, input-focus shortcut suppression, toolbar switching, locked original layer, stale AI candidate warning & foreign-document rejection, and Rust integrity summary rendering.


## Task 014 — Persistent SQLite Storage, Series Memory & Cross-Chapter Verification

- **`crates/storage/tests/storage_tests.rs`**: Transactional migrations, FK/UNIQUE enforcement, rollback, future-schema rejection, FTS5 sync/rebuild/injection escaping, `EXPLAIN QUERY PLAN` index verification, concurrent multi-thread writes, SQLite Online Backup, live restore, and corrupted-file offline recovery.
- **`crates/memory/tests/memory_tests.rs`**: Series isolation, explicit chronological chapter ordering (`10.5` vs `10.10`), character alias ambiguity & locked-character protection, glossary precedence/revisions/Turkish suffix checks/JSON+CSV dry-run import, TM short-text guard, spoiler protection (`chapter_order <= current`), granular entity-level snapshot invalidation, plus two `#[ignore]` release integration tests:
  - `real_sqlite_scale_benchmarks_100k_tm_and_explain_query_plan` (100 series, 10k glossary, 100k TM, `EXPLAIN QUERY PLAN`, online backup/restore).
  - `real_cross_chapter_memory_assisted_translation_abcd_and_isolation` (real local `hy-mt3-7b-q4-k-m` across KO/EN/JA/ZH-S/ZH-T -> TR Modes A/B/C/D and Series A vs B zero-contamination check).
- **`apps/desktop/src-tauri/tests/desktop_backend_tests.rs`**: `desktop_memory_service_persistence_isolation_and_backup_restore_work` verifying `DesktopAppState.memory`, `capabilities().series_glossary_database == true`, locked glossary guard, and backup/restore round-trip.
- **`apps/desktop/src/test/memory.test.tsx`**: 4 Vitest + RTL tests covering Turkish Series Library, 8-tab Series Detail switching, human candidate approval & conflict resolution, and immutable Context Inspector rendering (`16/16` frontend tests passing).

## Task 015 — Batch Processing, Archive Security, Recovery & Export Verification

- **`crates/batch/src/{archive,ordering}.rs` unit tests (`7/7`)**: Unix/Windows path traversal, absolute/UNC/drive/NTFS ADS/reserved device name/trailing-dot-and-space rejection, OS junk & nested archive filtering, Unicode NFC natural sorting with 80+ digit non-overflow & distinct leading-zero identity preservation, non-float chapter chronology (`10.5 < 10.10 < 11`), and ambiguous multi-part detection.
- **`crates/batch/tests/batch_tests.rs`**:
  - `archive_security_rejects_malicious_archives_and_protects_staging_root`: valid ZIP/CBZ, empty/corrupted/truncated archives, path traversal, absolute/drive/UNC/reserved names, case-insensitive collision, bounded ZIP bomb ratio/byte caps, entry count cap, cancelled extraction cleanup, and verified `0` files created outside staging root.
  - `import_queue_concurrency_recovery_editor_and_verified_zip_cbz_export`: recursive multi-chapter scan, duplicate warning, revision conflict guard, idempotent commit, 4-thread concurrent claiming (`0` duplicate claims), startup crash recovery, controlled page failure + `ContinueWithReview` + `OnlyEligible` export block + explicit partial export (`publication_ready = false`), failed-page retry, Task 013 editor lock + `ManualEditConflict`, verified CBZ export & re-open ordering, original SHA-256 immutability, and global circuit breaker (`BatchStatus::Blocked`).
  - `synthetic_300_page_10_chapter_queue_stress_and_export_benchmark`: 300-page / 10-chapter synthetic scheduler + Stored vs Deflate ZIP benchmark (`outputs/task015_review/synthetic_stress_300pages.json`).
  - `real_multichapter_ai_batch_vs_standalone_benchmark` (`#[ignore]`): real 2-chapter / 4-page multilingual offline AI benchmark comparing cold Standalone vs warm Batch with frozen SQLite Series Memory snapshot and verified ZIP/CBZ exports (`outputs/task015_review/real_batch_vs_standalone_benchmark.json`).
- **`apps/desktop/src-tauri/tests/desktop_backend_tests.rs`**: `desktop_batch_service_import_queue_editor_lock_and_safe_shutdown`.
- **`apps/desktop/src/features/batch/__tests__/batchUi.test.tsx`**: 4 Vitest + RTL tests covering Turkish Batch UI empty state, interrupted recovery banner, `BatchConfigPanel`, and 3-option `ShutdownModal` (`20/20` total frontend tests passing).

## Task 016 — Publication Pipeline Test Coverage

- **Unit tests (`ruhmanga-publication --lib`, 31 tests)**: Profile validation & precedence, filename sanitization & collision dedup, Lanczos3 resize & upscale policy, `libwebp` lossless/lossy WebP + PNG + JPEG + adaptive bounded search + strict size limits, PSNR/SSIM & lossless pixel equality, premultiplied-alpha PNG & Turkish `ruhmanga.net` text watermark rendering, collision-aware automatic placement & deterministic distribution, `1080×50,000` encoder-aware slicing & lossless reassembly, and `AppendToLastPage` pixel preservation.
- **Integration & security tests (`crates/publication/tests/publication_tests.rs`, 4 comprehensive suites covering Scenarios 1–12)**: Normal publication + verified ZIP, watermark swap without double-watermarking & source/master SHA-256 invariance, asset dedup & in-use delete protection, webtoon slicing + chapter-start/end assets, interrupted checkpoint recovery, editor-revision stale invalidation, seasonal templates, incomplete chapter blocking, batch publication, path-traversal rejection, output-alias blocking, credential redaction, no-plaintext credential store, HTTPS/origin policy, and isolated mock website adapter (auth fail, timeout, cancel, draft-first, duplicate block).
- **Desktop UI tests (`apps/desktop/src/features/publication/__tests__/publicationUi.test.tsx`, 4 Vitest + RTL tests)**: All 7 Turkish tabs, PNG lossless quality-slider disabling, honest `Yapılandırılmadı` Site Bağlantısı view, and profile/history rendering (`24/24` total desktop tests).

## Task 017 — Quality Assurance Engine Test Coverage

- **SQLite Migration `0007` (`crates/storage/tests/storage_tests.rs`, `3/3` passing)**: Verifies `LATEST_SCHEMA_VERSION == 7`, all 9 quality tables, FK/UNIQUE constraints, FTS5 sync, and online backup/restore compatibility.
- **Core QA Integration Suite (`crates/quality/tests/quality_tests.rs`, `6/6` passing)**:
  - Rule catalog immutability (mandatory rules reject disabling) and offline `self-test` verification.
  - Detection missed-text heuristic, bounding-box edge/overlap, and Segmentation empty/excessive/artwork checks.
  - OCR Unicode NFC grapheme CER (exact/sub/del/empty-ref) + punctuation/noise checks, Translation numbers/placeholders/Turkish casing/script-leak, and Series Memory locked glossary (`ApprovalStatus::Locked`) + character consistency checks.
  - Cleaner exact pixel integrity (`outside_mask_changed == 0`) + RGBA pixel difference heatmap PNG generation, Typesetting live Rust Cosmic Text overflow/glyph/collision/WCAG contrast checks.
  - Publication missing page, watermark collision, and corrupted ZIP archive detection.
  - Controlled auto-correction lifecycle: `SuggestOnly` default, stale revision rejection, locked/manual edit protection, deterministic Critical non-bypassability (`FalsePositive` / `AcceptedWithWarning` rejected), automatic Task 013 Undo rollback, incremental `FontChanged` cache hits, and restart persistence in SQLite.
- **Release Benchmark & Real Chapter QA Harness (`crates/quality/examples/task017_benchmark.rs`)**: Measures 8-category controlled TP/FP/TN/FN/Precision/Recall/F1, Correction A/B/C/D comparison, `1..100` region Fast/Balanced/Deep throughput, incremental `FontChanged` recheck, and real `Chapter_101` & `Chapter_102` QA + verified ZIP/JSON/CSV/HTML report exports.
- **Desktop Quality UI Tests (`apps/desktop/src/features/quality/__tests__/qualityUi.test.tsx`, 4 Vitest + RTL tests)**: Covers Turkish `Kalite Kontrol` tabs, honest `Kullanılamıyor` semantic evaluator badge, non-bypassable Critical review guard, and issue filtering/evidence inspection (`28/28` total desktop tests).

## Task 018 — Production Hardening, Retention & Stability Verification

- **Bounded Retention & Storage Tests (`5` new Rust integration tests, total `223/223` across `65` suites)**:
  - `crates/pipeline/tests/cache_retention_tests.rs` (`2/2`): max-age expiry and oldest-entry byte eviction without touching unrelated directories.
  - `crates/quality/tests/cache_retention_tests.rs` (`1/1`): SQLite `quality_check_cache` hard-cap pruning (`4,096 -> 3,072`).
  - `apps/desktop/src-tauri/tests/storage_retention_tests.rs` (`2/2`): desktop storage report, orphan preview pruning, bounded registered images, and safe cache-clear commands.
- **Release Stability & Preview Benchmarks**: `task018_cache_bench` (50-cycle `0`-byte private-commit delta) and `task018_preview_bench` (`1080×5000` webtoon `1,330.9×` warm hit speedup, 50-cycle bounded preview cap).
- **CLI & Desktop Regression**: All 9 CLI self-tests (`EXIT 0`), `npm.cmd run typecheck/lint/test/build` (`28/28` passed, `0` prod vulnerabilities in `npm audit --omit=dev`), and live `ruhmanga-desktop.exe` clean shutdown (`0` orphans).
