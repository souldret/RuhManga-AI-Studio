# Region-Level Isolated AI Reprocessing

Implemented in `crates/editor/src/reprocessing.rs` and dispatched asynchronously via `apps/desktop/src-tauri/src/editor_bridge.rs`.

## 1. Single-Region Isolated OCR (`request_region_ocr`)

- Reads strictly from the **immutable original source image** (never from cleaned/composited pixels).
- Builds a minimal single-region detection contract and dispatches `WorkerOperation::Recognize` through `WorkerSupervisor` into the isolated `ruhmanga-vision-worker.exe` process.
- Stages an `AiCandidateRecord` (`kind: RegionOcr`) without auto-overwriting corrected OCR text.

## 2. Single-Region Local AI Retranslation (`request_region_translation`)

- Invokes `TranslationEngine` / local `llama-server.exe` offline with the region's effective OCR text, selected `TranslationProfile`, optional model override, and neighboring reading-order context.
- Supports all 7 Turkish editor actions:
  - `retranslate` (Yeniden Çevir)
  - `more_natural` (Daha Doğal Türkçe)
  - `shorter` (Daha Kısa Alternatif)
  - `more_formal` (Daha Resmî)
  - `more_casual` (Daha Samimi)
  - `preserve_terms` (Terimleri Koru)
  - `custom_instruction` (Özel Talimatla Çevir)

## 3. Single-Region Cleaning (`request_region_cleaning`)

- Uses the region's edited effective mask (`((ai | added) \ removed) \ protected`) and respects protected pixels strictly.
- Supports fast model-free methods (`solid_fill`, `gradient`, `classical_inpainting`, `auto`) AND isolated-worker **LaMa AI** (`lama_ai` -> `WorkerOperation::Inpaint` via `ruhmanga-vision-worker.exe`).
- `RestoreOriginalRegion` instantly disables cleaning patches for a region and restores original artwork non-destructively.
