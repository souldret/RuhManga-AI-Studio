# OCR Quality Control, Hallucination Guards & Normalization — RuhManga AI Studio

This document specifies how `ruhmanga-ocr` detects unreliable recognitions, prevents autoregressive hallucinations on blank crops, bounds retries, and normalizes Unicode text safely without corrupting source content.

## 1. Hallucination Prevention & Autoregressive Safety

Vision encoder-decoder models such as **Manga OCR** can hallucinate plausible Japanese phrases when fed blank, uniform, or non-text crops, or enter infinite repetition loops on degraded scans. `ruhmanga-ocr` enforces three independent safeguards:

1. **Pre-Inference Blank/Text-Free Crop Guard (`estimate_crop_ink_std`)**:
   - Before executing OCR inference, `OcrEngine` computes the grayscale luminance standard deviation of the extracted crop.
   - Crops with `ink_std < quality.min_crop_ink_std` (default `4.0`) skip model decoding, emit empty `raw_text` (`""`), and flag `OcrReviewReason::BlankOrTextFreeCrop` + `OcrReviewReason::EmptyRecognition`.
   - Verified empirically: **0 hallucinated characters** on both pure white (`#FFFFFF`) and flat gray (`#BEBEBE`) blank crops across Manga OCR and PaddleOCR.
2. **Decoder Token Repetition Loop Guard (`detect_token_repetition_loop`)**:
   - Stops greedy decoding early if `>= 8` identical consecutive tokens OR `>= 4` consecutive repeats of any 2-to-4 token n-gram occur.
   - Thresholds are calibrated so natural manga expressions (`……`, `！？`, `ああああ`) are **never** falsely aborted.
3. **Hard Token Ceiling (`max_manga_ocr_tokens`)**:
   - Default `160` tokens, hard-validated ceiling `300` tokens (`generation_config.json` max). Reaching the cap without `EOS` flags `OcrReviewReason::TruncatedOutput`.

## 2. Measurable Quality Flags (`OcrReviewReason`)

`evaluate_ocr_quality` inspects every region and attaches machine-readable review flags:

| `OcrReviewReason` | Trigger Condition |
|-------------------|-------------------|
| `BlankOrTextFreeCrop` | Crop ink luminance std below `min_crop_ink_std` (`4.0`). |
| `EmptyRecognition` | Zero non-whitespace characters decoded. |
| `LowConfidence` | Mean probability below family-specific threshold (`< 0.72` for CTC PaddleOCR; `< 0.60` for autoregressive Manga OCR). |
| `UnknownToken` | One or more `[UNK]` tokens or Unicode replacement characters (`U+FFFD`). |
| `UnexpectedScript` | Recognized script conflicts with explicitly requested language (e.g., pure Hangul under `--language english`). |
| `AmbiguousLanguage` | `Auto` routing resolved a `HanOnly` text region without page/series hints. |
| `AmbiguousOrientation` | Unresolved orientation conflict on ambiguous aspect-ratio crop. |
| `TruncatedOutput` | Autoregressive decoder hit `max_manga_ocr_tokens` without emitting `EOS`. |
| `RepeatedTokenPattern` | Token-level or character-level degenerate repetition loop detected. |
| `PotentialHallucination` | Excessive character count (`> max_reasonable_chars`, default `240`) or repetition + low confidence. |
| `IncompleteLine` | One or more extracted text lines produced empty or suspiciously cut output. |
| `ConflictingCandidates` | Retry/routing candidates produced materially different texts with comparable quality. |
| `ModelInferenceFailed` | Inference session error (region recorded with `status = "failed"`, never silently dropped). |

## 3. Controlled Retry Budgets & Presets

Retries are strictly bounded (`max_retries_per_region <= 3`, validated in `OcrConfig::validate()`):

- **`OcrPreset::Fast`**: `0` retries. Single pass with primary model.
- **`OcrPreset::Balanced`** (Default): Up to `1` retry when a region triggers review flags (e.g., `LowConfidence`, `EmptyRecognition`, `RepeatedTokenPattern`, `TruncatedOutput`). Applies gentle contrast stretching (`enhance_contrast_for_retry`) and compares candidates via `prefer_candidate_b`.
- **`OcrPreset::Accurate`**: Up to `2` controlled retries (contrast enhancement + alternate margin/orientation pass), preserving all tried candidates in `regions[].candidates[]`.

### Cross-Candidate Scoring (`prefer_candidate_b`)
- Never naively compares raw Manga OCR softmax probabilities against PaddleOCR CTC probabilities.
- Prioritizes: (1) non-empty over empty, (2) fewer severe review flags (`RepeatedTokenPattern`, `TruncatedOutput`, `PotentialHallucination`, `UnexpectedScript`), (3) fewer total review flags, and (4) higher confidence **only** when both candidates share the same `OcrConfidenceKind`.

## 4. Safe Unicode Normalization (`normalize_ocr_text`)

- **Default (`apply_nfkc = false`)**: Applies **Unicode NFC** (Canonical Composition) only—merging decomposed Hangul Jamo or combining accents cleanly—and strips non-printable C0/C1 control characters while preserving `\n`.
- **What Is Never Altered**: Character names, numbers, currency/percentages, honorifics, manga punctuation (`！？……「」`), fullwidth/halfwidth distinctions (unless the user explicitly opts into `--nfkc`), and Traditional vs. Simplified Chinese characters.
- Both `raw_text` and `normalized_text` are persisted side-by-side in `OcrResult`.
