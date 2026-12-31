# RuhManga AI Studio — Release Notes (`v1.0.0-rc.9`)

**Release Channel**: Release Candidate (`1.0.0-rc.9`)  
**Target Platform**: Windows x64 (`windows-x86_64`)  
**Code Signing**: Unsigned (verify integrity via `SHA256SUMS.txt`; Windows SmartScreen warning may appear on first launch)

## Webtoon Coverage Hotfix `v1.0.0-rc.9` (Task 027 — Tight-Leading Shout Bubble OCR & Long Webtoon Completeness)
- Added adaptive horizontal projection-valley splitting (`split_tall_band_by_valleys` in `crates/ocr/src/lines.rs`) so bold/italic shout bubbles with tight leading or punctuation descenders (`ATTENTION, / EVERYONE!`, `WHY DID / THEY REFUSE / TO USE THE GIFTS / I GAVE THEM?!`) split cleanly into individual lines instead of collapsing into 1 garbled band.
- Bumped `OCR_LINE_EXTRACTION_VERSION` (`"v3-ink-intersect-valley-split"`) to automatically invalidate stale `rc.8` cached OCR results on upgrade.
- Verified 9/9 real dialogue bubbles translated, cleaned, and rendered end-to-end on the `750×14,893` English webtoon strip (`0001_stitched.webp`) with zero manga regression and full RTX 3060 CUDA acceleration.

## GPU Hotfix `v1.0.0-rc.8` (Task 026 — Explicit CUDA Repair, Live Telemetry & Hardware Screen)
- Fixed explicit `CUDA` device selection failing on `RT-DETR` and other real vision models due to ONNX Runtime `.with_disable_cpu_fallback()` rejecting scalar `Shape` nodes (preserving `cuda_ep.error_on_failure()` strict CUDA enforcement).
- Added active-inference `1.2 s` live GPU telemetry polling during running jobs while keeping quiet idle polling and Task 020 `CREATE_NO_WINDOW`.
- Added real isolated-worker **`GPU Hızlandırmasını Test Et`** button (`test_gpu_acceleration`) and clear Turkish CUDA/WDDM VRAM explanations on the `Donanım` screen.
- Fixed false `CompletedWithReview` / `75%` coverage warnings caused by intentionally preserved silence bubbles (`......`).

## Translation Quality Hotfix `v1.0.0-rc.7` (Task 025 — Context-Aware Natural Turkish Dialogue)
- Normalized visual OCR line breaks and English comic ALL-CAPS lettering into natural sentence case before `Hy-MT3` inference (eliminating literal word-by-word translations like `"GÖRÜYORUM."` / `"SONRA YAPACAĞIM..."` and ALL-CAPS hallucinations like `"DOSTLUK DEMETİ"`).
- Added ellipsis-anchored split-sentence continuation across adjacent speech bubbles (`"Then I'll..."` + `"Go buy a whole bunch!"` → `"O zaman ben..."` + `"Gidip bir sürü alacağım!"`) so speaker person and tense remain faithful across bubbles.
- Preserved punctuation-only silence bubbles (`......`, `:\n:`) untouched without invoking the LLM or erasing original dots.
- Invalidated stale `rc.6` translation cache entries via `v2-*` prompt/context policy versioning while preserving manual edits and series memory.

## OCR Quality Hotfix `v1.0.0-rc.6` (Task 024 — English Multi-Line OCR Repair)
- Fixed English multi-line speech bubble OCR collapse caused by dilated Task 005 cleaner masks merging adjacent horizontal lines into one band (`crates/ocr/src/lines.rs` ink-mask intersection + multi-line luminance guard).
- Fixed tall narrow English speech bubbles being auto-classified as vertical and rotated 90° CCW; added targeted per-line contrast retry and incomplete-line review flagging (`crates/ocr/src/engine.rs`).
- Added automatic OCR stage cache key versioning (`OCR_LINE_EXTRACTION_VERSION`) so stale `rc.5` cached OCR failures invalidate cleanly on upgrade without losing manual edits.
- Preserved Japanese Manga OCR, Korean/Chinese PP-OCRv5, RTX 3060 CUDA acceleration, and Task 020–023 improvements.

## Polish, Quality & Maintenance `v1.0.0-rc.5` (Task 023)
- **Publication Center Redesign**: Eliminated 140 dead Tailwind classes and shipped a dedicated dark-studio 3-column workspace (`publication.css`) with collapsible side panels, 9-position visual watermark grid, PNG/Text switcher, real `clip-path` slider compare mode, stale-preview race rejection, profile-to-controls auto-sync, and Explorer `"Klasörü Aç"` integration (`reveal_publication_output`).
- **Global Dark Studio Polish**: Added `color-scheme: dark`, custom dark scrollbars, dark native `<select>` popups, styled range/checkbox controls, and unified `.stat-card` styling across Storage, Series, and Backup panels.
- **Editor Contextual Inspector**: Switching tools automatically focuses the matching inspector tab (`Maske`, `Metin`, `Bölge`).
- **CUDA & Silent Process Preservation**: Preserved full RTX 3060 CUDA vision + `llama.cpp` acceleration and Task 020 zero-console-popup behavior.

## Hotfix `v1.0.0-rc.4` (Task 022 — Full RTX 3060 CUDA Vision Acceleration)
- Provisioned official SHA-256-verified NVIDIA cuDNN `9.14.0.64` (CUDA 13) DLLs in application-local `runtime/` with process-local `SetDllDirectoryW` registration (zero `System32` or global `PATH` changes).
- Fixed ONNX Runtime `Auto` hybrid CUDA+CPU partitioning so RT-DETR detection, Comic Text Mask segmentation, PP-OCRv5 & Manga OCR, and LaMa inpainting execute on `CUDAExecutionProvider` alongside `llama.cpp` CUDA translation.
- Updated StatusBar to report Vision (`Görsel: CUDA/CPU`) and Translation (`Çeviri: CUDA/CPU`) devices separately and honestly.

## UI/UX Polish & Fixes `v1.0.0-rc.3` (Task 021)
- Streamlined 5-item collapsible sidebar navigation with contextual workspace sub-tabs (all 13 screens accessible in 1–2 clicks with zero removed functionality).
- Refined dark studio design tokens (`#121318` / `#191B22` / `#9466E8`), compact clickable status bar, natural Turkish progress wording, and beginner-friendly Studio controls.
- Fixed Studio `keydown` listener re-attachment on every render and added identical toast deduplication.

## Hotfix `v1.0.0-rc.2` (Task 020)
- Fixed flashing Windows CMD/console windows caused by background child processes (`nvidia-smi.exe`, `nvcc.exe`, `ruhmanga-vision-worker.exe`, `llama-server.exe`) via centralized `CREATE_NO_WINDOW` (`0x08000000`) spawning (`ruhmanga_core::silent_command`).
- Replaced legacy `cmd.exe /C ver` probe with direct `sysinfo` OS version queries.
- Reduced idle GPU telemetry polling frequency (`15 s` idle cache interval) and removed duplicate GPU probes in diagnostics.

## Highlights
- Complete offline-first, Rust-powered manga/manhwa/manhua Turkish translation studio (zero runtime Python dependency).
- Native Windows x64 NSIS user-level installer (`Turkish` + `English`) and self-contained Portable ZIP distribution (`portable.toml` isolated data + optional shared model directory reuse).
- Isolated native vision worker (`ruhmanga-vision-worker.exe`) bound to Windows Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) — zero in-process ONNX Runtime in the desktop UI.
- 13 Turkish desktop screens: `Genel Bakış`, `Çeviri Stüdyosu`, `Görsel Editör`, `Toplu İşlemler`, `Yayın Merkezi`, `Kalite Kontrol`, `Seri Kütüphanesi`, `İşlem Geçmişi`, `Model Merkezi`, `Font Kütüphanesi`, `Performans`, `Ayarlar` (with `Depolama Yönetimi`), and `Sorun Giderme` (with `Hakkında`).

## Supported Source Languages (→ Turkish)
- Japanese (`manga-ocr-base-onnx` / `manga-ocr-2025-onnx`)
- Korean (`paddle-ocr-v5-korean`)
- Simplified & Traditional Chinese (`paddle-ocr-v5-chinese`)
- English (`paddle-ocr-v5-english`)

## Known Limitations (`1.0.0-rc.1`)
- **ONNX CUDA CNN Acceleration**: Requires host `cudnn64_9.dll` for vision models; when absent, `Auto` mode safely executes vision models on CPU EP while `llama.cpp` uses NVIDIA CUDA 13 offload directly.
- **Independent Semantic Quality Evaluator**: Requires a separate general-purpose local GGUF model (e.g. `qwen3.5-9b-q4-k-m`); when not installed, semantic verification honestly reports `Unavailable`.
- **Live `ruhmanga.net` Upload**: Defaults to `LocalExportOnly` until official site API documentation is provided; local verified WebP/PNG/JPEG/ZIP publication packages are fully functional.
- **Unsigned Binaries & Clean-VM Testing**: Release candidate binaries are unsigned and verified via isolated host install/portable runs rather than a separate clean Windows VM.
