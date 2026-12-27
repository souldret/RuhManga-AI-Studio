# OCR Language Routing Policy — RuhManga AI Studio

This document explains how `ruhmanga-ocr` maps source languages to verified local ONNX models, how `Auto` language routing operates without guessing from raw pixels, and how ambiguous CJK (Han-only) regions are handled transparently.

## 1. Explicit Language Routing (Recommended Default for Known Series)

When the operator or series profile specifies an explicit `OcrLanguage`, `OcrEngine` loads **only** the required model for that language (lazy loading, zero unnecessary RAM overhead):

| `OcrLanguage` | CLI Flag | Primary Verified Model | Architecture | Vertical Support |
|---------------|----------|------------------------|--------------|------------------|
| `Japanese` | `--language japanese` | `manga-ocr-base-onnx` (alt: `manga-ocr-2025-onnx`) | ViT + BERT Encoder-Decoder | Native vertical & horizontal bubble recognition |
| `Korean` | `--language korean` | `paddle-ocr-v5-korean` | PP-OCRv5 Mobile CTC (`H=48`) | Horizontal line extraction (standard manhwa/webtoon) |
| `ChineseSimplified` | `--language chinese-simplified` | `paddle-ocr-v5-chinese` | PP-OCRv5 Mobile CTC (`H=48`) | Horizontal line extraction; vertical strips rotated/column-extracted |
| `ChineseTraditional` | `--language chinese-traditional` | `paddle-ocr-v5-chinese` | PP-OCRv5 Mobile CTC (`H=48`) | Same verified 18,383-char dictionary preserving Traditional Han characters verbatim |
| `English` | `--language english` | `paddle-ocr-v5-english` | PP-OCRv5 Mobile CTC (`H=48`) | Horizontal line extraction |

## 2. Priority Hierarchy in `--language auto` Mode

`Auto` routing follows a strict, deterministic, hint-first hierarchy:

1. **Page-level hint** (`--page-language <LANG>`): If provided and not `Auto`, routes directly to that language.
2. **Series-level hint** (`--series-language <LANG>`): If provided and not `Auto`, routes directly to that language.
3. **Cached page/session auto-language**: Once an earlier region on the same page unambiguously resolves a script (e.g., Hangul or Japanese Kana), subsequent regions try that language first to avoid redundant multi-model probing while still verifying script consistency.
4. **Script-verified candidate probing (when no hints exist)**:
   - Never guesses language from raw pixel histograms.
   - Probes compact fast CTC models (`paddle-ocr-v5-korean`, `paddle-ocr-v5-english`, `paddle-ocr-v5-chinese`) and `manga-ocr-base-onnx` (only when needed for Kana/vertical cues or low-confidence CJK) and analyzes the **recognized Unicode codepoints** via `analyze_unicode_script`:
     - Presence of Hiragana (`U+3040..=U+309F`) or Katakana (`U+30A0..=U+30FF`) -> `DetectedScript::JapaneseKanaHan` -> routes to **`Japanese`** (`manga-ocr-base-onnx`).
     - Presence of Hangul (`U+AC00..=U+D7AF`, Jamo) -> `DetectedScript::Hangul` -> routes to **`Korean`** (`paddle-ocr-v5-korean`).
     - Predominantly ASCII Latin -> `DetectedScript::Latin` -> routes to **`English`** (`paddle-ocr-v5-english`).
     - **Han-Only (`U+4E00..=U+9FFF`, zero Kana/Hangul)** -> `DetectedScript::HanOnly`.

## 3. Han-Only Ambiguity Policy (Kanji vs. Simplified vs. Traditional Chinese)

A short text region containing only Han ideographs (e.g., `「攻撃」`, `「最強」`, `「你没事吧？」` without Kana or Hangul) is **fundamentally ambiguous** between Japanese Kanji, Simplified Chinese, and Traditional Chinese without page/series context.

Therefore, in `--language auto` without hints:
- `OcrEngine` **never** pretends to have resolved Han-only ambiguity with certainty.
- It selects the highest-quality candidate and **explicitly flags `OcrReviewReason::AmbiguousLanguage`** in `quality.review_reasons` (verified empirically in Task 006 evaluation case `auto_han`: `detected_script = "han_only"`, `review_reasons = ["ambiguous_language"]`).
- Providing `--series-language` or `--page-language` eliminates this ambiguity cleanly for an entire manga/manhua volume.

## 4. Traditional vs. Simplified Chinese Preservation

`paddle-ocr-v5-chinese` (`dict.txt` with `18,383` characters) was empirically verified to contain both Simplified and Traditional Chinese characters. `ruhmanga-ocr`:
- Never runs OpenCC or Simplified/Traditional conversion during normalization.
- Preserves Traditional characters (`這、體、國、龍、劍、學、開、關、門、書、電、話、時、機、會、現、實`) verbatim (empirically verified at **0.68% CER, 19/20 exact** on the Task 006 Traditional Chinese evaluation set, with the lone edit being fullwidth `？` vs ASCII `?`).
