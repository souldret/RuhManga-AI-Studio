# Multilingual OCR Engine (`ruhmanga-ocr`) — RuhManga AI Studio

This document describes the architecture, verified ONNX model contracts, preprocessing, decoding, multi-line extraction, and CLI interface of **RuhManga AI Studio's** local offline OCR engine implemented in **Task 006**.

> **Scope Boundary**: `ruhmanga-ocr` extracts verbatim source text (`raw_text`) and safely NFC-normalized text (`normalized_text`) across **Japanese**, **Korean**, **Simplified Chinese**, **Traditional Chinese**, and **English**. It **never** translates, rewrites, paraphrases, or simplifies source text. Translation, inpainting, and typesetting remain later tasks.

## 1. Crate Architecture & Dependency Boundaries

`ruhmanga-ocr` lives at `crates/ocr/` and depends strictly acyclically on existing workspace crates (`ruhmanga-core`, `ruhmanga-image`, `ruhmanga-inference`, `ruhmanga-models`, `ruhmanga-detection`, `ruhmanga-segmentation`) plus a single lightweight pure-Rust crate (`unicode-normalization = "0.1"`, `MIT OR Apache-2.0`).

| Module | Responsibility |
|--------|----------------|
| `config.rs` | `OcrLanguage`, `TextOrientation`, `OcrPreset` (`Fast`, `Balanced`, `Accurate`), `OcrFreeTextPolicy`, `OcrQualityThresholds`, and `OcrConfig` validation (`max_manga_ocr_tokens <= 300`, `max_retries_per_region <= 3`). |
| `types.rs` | Versioned `OcrResult` (`schema_version = 1`), `OcrRegionRecord`, `OcrLineRecord`, `OcrCandidateRecord`, `OcrConfidenceKind`, `OcrQualityReport`, `OcrReviewReason`, `OcrStatistics`, `OcrTimingMs`. |
| `manga_ocr.rs` | `MangaOcrTokenizer` (`vocab.txt` + `generation_config.json`), `MangaOcrSession` (ViT encoder executed once per crop + greedy autoregressive BERT decoder), repetition-loop guard, and token-level confidence extraction. |
| `paddle_ocr.rs` | `PaddleVocabulary` (strict `dict.txt` loading preserving space entries + ONNX class-count validation), `PaddleRecognizerSession` (dynamic-width `H=48` CTC inference), and `ctc_greedy_decode` (pre-normalized softmax detection — never double-softmax). |
| `lines.rs` | Text-line / vertical-column extraction, optional Task 005 segmentation mask guidance, border-connected speech-bubble outline suppression, punctuation-preserving band merging, `rotate_90_ccw`, ink contrast estimation, and contrast enhancement for retries. |
| `normalization.rs` | Safe Unicode `NFC` normalization (optional `NFKC` opt-in, default `false`), control-character filtering, and post-recognition Unicode script analysis (`DetectedScript`). |
| `quality.rs` | Measurable quality checks (`evaluate_ocr_quality`), hallucination/repetition detection, and cross-candidate scoring (`prefer_candidate_b`) that never naively equates incompatible model confidences. |
| `engine.rs` | Lazy-loading, session-reusing `OcrEngine`, page-level Task 004/005 integration with exact pixel-coordinate mask projection, `Auto` language routing, controlled retry loop, and debug artifact export. |

## 2. Verified ONNX Model Contracts

All OCR models are managed exclusively through `ruhmanga-models` (`manifests/models/*.json`) with pinned immutable Hugging Face revisions, multi-file companion verification (`vocab.txt`, `dict.txt`, `generation_config.json`, `preprocessor_config.json`, `config.json`), and SHA-256 verification prior to inference.

### 2.1 Japanese — Manga OCR Base (`manga-ocr-base-onnx`, Primary Default)
- **Source**: `https://huggingface.co/mayocream/manga-ocr-onnx` (ONNX export of `kha-white/manga-ocr-base`, `Apache-2.0`)
- **Pinned Revision**: `24b12778d85800835e2ca409236de281b8ab7b9f`
- **Verified Bundle Files**:
  - `encoder_model.onnx` (`343,454,249` B, `327.5 MiB`) — `pixel_values: Float32 [B, C, H, W]` -> `last_hidden_state: Float32 [B, 197, 768]`
  - `decoder_model.onnx` (`117,480,262` B, `112.0 MiB`) — `input_ids: Int64 [B, seq]`, `encoder_hidden_states: Float32 [B, 197, 768]` -> `logits: Float32 [B, seq, 6144]`
  - `vocab.txt` (`30,216` B, 6,144 entries), `generation_config.json` (`273` B: `start=2, eos=3, pad=0, max_length=300`), `preprocessor_config.json` (`376` B)
- **Preprocessing**: Grayscale -> 3-channel RGB -> exact bilinear resize `224 × 224` -> `(pixel / 255.0 - 0.5) / 0.5` (`NCHW`, `Float32`).
- **Decoding**: ViT encoder runs **once** per bubble crop; greedy autoregressive decoder runs step-by-step until `EOS (3)`, `max_tokens` (default `160`, max `300`), or repetition-loop detection (`>= 8` identical consecutive tokens or `>= 4` consecutive 2–4 token n-gram repeats). Upstream ONNX export contains **no KV-cache** (`kv_cache_used: false` reported transparently in JSON).
- **Vertical & Multi-Column Japanese**: Recognizes whole vertical/horizontal Japanese speech-bubble text blocks natively (`has_line_boxes: false`).

### 2.2 Japanese Compact Alternative — Manga OCR 2025 (`manga-ocr-2025-onnx`, Experimental)
- **Source**: `https://huggingface.co/l0wgear/manga-ocr-2025-onnx` (rev `e8b27bbd3f424fe3877e0bda704d6a920e4f0a33`)
- **Verified Bundle**: `encoder_model.onnx` (`22,356,885` B, `21.3 MiB`, `last_hidden_state: [B, 197, 192]`) + `decoder_model.onnx` (`118,053,454` B, `112.6 MiB`, `logits: [B, seq, 6144]`) + `vocab.txt` (`24,072` B) + configs. Total `133.9 MiB` (~3.3× smaller on disk, ~2.0× faster on CPU; see [OCR_BENCHMARKS.md](OCR_BENCHMARKS.md)).
- **Status**: Opt-in via `--model-id manga-ocr-2025-onnx` (kept non-default because the upstream HF model card omits an explicit license declaration).

### 2.3 Korean, Simplified/Traditional Chinese & English — PP-OCRv5 Mobile (`monkt/paddleocr-onnx`)
- **Source**: `https://huggingface.co/monkt/paddleocr-onnx` (`Apache-2.0`, rev `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65`)
- **Models**:
  - `paddle-ocr-v5-english`: `rec.onnx` (`7,830,888` B, `7.5 MiB`) + `dict.txt` (436 entries -> `438` output classes)
  - `paddle-ocr-v5-korean`: `rec.onnx` (`13,401,252` B, `12.8 MiB`) + `dict.txt` (11,945 entries -> `11,947` output classes)
  - `paddle-ocr-v5-chinese`: `rec.onnx` (`84,468,836` B, `80.6 MiB`) + `dict.txt` (18,383 entries -> `18,385` output classes, verified to cover both Simplified and Traditional Chinese characters without conversion)
- **Critical Verified Contract Findings**:
  1. Upstream `config.json` lists `height: 32`, but direct ONNX inspection (`ruhmanga inference inspect`) proved all three PP-OCRv5 models require **fixed height `48`** (`x: Float32 [B, 3, 48, dynamic_W]`). `PaddleRecognizerSession` reads `target_height` directly from the live ONNX graph input shape.
  2. Output tensor `fetch_name_0: Float32 [B, seq, num_classes]` is **already softmax-normalized** (`row sum ≈ 1.0`, values in `[0, 1]`). `ctc_greedy_decode` detects pre-normalized probabilities and never applies double softmax.
  3. Exact CTC index mapping: `0 = blank`, `1..=N = dict.txt[i - 1]`, `N + 1 = ' '` (trailing space token). Dictionary loading splits strictly on `\n` (stripping only `\r`) so space lines are never lost, and validates `num_classes ∈ {N + 1, N + 2}`.
- **Why PP-OCRv6 Was Not Adopted as Default**: Official `PaddlePaddle/PP-OCRv6_*` Hugging Face repositories publish `safetensors` (`en`/`zh` only, no Korean, no official verified ONNX exports). PP-OCRv5 ONNX remains the verified default across Korean, Chinese, and English.

## 3. Detection & Optional Segmentation Integration

`OcrEngine::recognize_page` consumes Task 004 `DetectionResult` and optionally Task 005 `SegmentationResult`:
1. Verifies source image dimensions and canonical pixel SHA-256 (`SourceValidationPolicy::Strict` by default; legacy unverified detections require `--allow-unverified-source`).
2. Preserves exact `source_detection_id`, `source_segmentation_id`, `parent_bubble_id`, and `reading_order_index`.
3. Skips `DetectionClass::Bubble` containers whenever explicit text regions exist on the page; processes `TextInBubble` and `OrphanText`, and handles `FreeText` per `OcrFreeTextPolicy::{Recognize, Skip}`.
4. **Exact Mask Projection**: When Task 005 segmentation masks are supplied, `project_segmentation_mask` copies the binary mask onto OCR's expanded crop via exact full-image pixel-coordinate intersection (zero resizing), handling differing crop margins cleanly.
5. **Detection-Only Bubble Outline Suppression**: When segmentation is not provided, `suppress_border_bubble_strokes` removes border-connected speech-bubble walls/arcs from the foreground projection map so multi-line bubbles split cleanly without losing real edge glyphs.

## 4. CLI Usage

```powershell
# Full page OCR (detection JSON required; segmentation JSON optional)
ruhmanga ocr --input page.png --detections det.json --segmentation seg/result.json --language english --output ocr.json --debug-dir ocr_debug --device auto

# Single cropped text image recognition
ruhmanga ocr recognize --input crop.png --language japanese --preset balanced --device cpu

# Offline real-model self-test for any supported language
ruhmanga ocr self-test --language japanese --device cpu
ruhmanga ocr self-test --language korean --device cpu
ruhmanga ocr self-test --language chinese-simplified --device cpu
ruhmanga ocr self-test --language chinese-traditional --device cpu
ruhmanga ocr self-test --language english --device auto

# Inspect and validate a saved OCR JSON result
ruhmanga ocr inspect --result ocr.json
```

All OCR commands run strictly **offline** and never initiate network downloads when models are missing.
