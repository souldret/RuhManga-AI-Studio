# Translation Quality Control, Retries & Editing — RuhManga AI Studio

This document specifies measurable translation validation, review flagging, bounded retries, optional source-aware editing, and honest evaluation limits in `ruhmanga-translation`.

## 1. Measurable Quality Checks (`evaluate_translation_quality`)

Every translated unit is evaluated deterministically without relying on fake LLM self-confidence scores:

| `TranslationReviewReason` | Trigger |
|---------------------------|---------|
| `EmptyTranslation` | Normalized output is empty. |
| `TruncatedOutput` | Backend `finish_reason` is `length` or `max_tokens`. |
| `UntranslatedSource` | Output identically copies source text (`>= 4` alphabetic chars, excluding short RPG tags like `HP 500`). |
| `WrongLanguage` | Target is Turkish, yet `>= 2` (or `>= 20%`) CJK/Kana/Hangul characters remain in output. |
| `NumberMismatch` | Numeric values in source are missing from output (allows Turkish spoken equivalence `0..=10` like `3` <-> `üç` outside strict `System` / stat-window regions). |
| `PlaceholderMismatch` | Format placeholders (`{var}`, `{{var}}`, `%s`, `%d`) from source are altered or dropped. |
| `TerminologyMismatch` | A matched `locked: true` glossary entry's Turkish target stem (including valid inflections) is missing from output. |
| `UnexpectedExplanation` | Meta prefixes or translator notes (`Translation:`, `Çeviri:`, `(çevirmen notu...)`) leaked into output. |
| `RepeatedOutput` | Degenerate consecutive repeated lines (`>= 4`) or words (`>= 5`). |
| `PotentialHallucination` | Extreme output bloat (`> 240` chars AND `> 12×` source length). |
| `SuspiciousOcr` | Upstream Task 006 OCR region was flagged `requires_review` or `failed`. |
| `EditorDegradedOutput` | Optional 2nd-pass AI editor introduced quality issues; primary translation retained and flagged. |
| `InvalidStructuredOutput` / `MissingRegion` / `DuplicateRegion` | Structured JSON batch failed exact region-ID validation (automatically falls back to single-region translation). |
| `ModelInferenceFailed` | Backend call failed after bounded retries. |

## 2. Controlled Retry Policy

- Default retry budget: `max_retries_per_unit = 2` (hard ceiling `3`; `Fast` preset `<= 1`).
- **Adaptive Strategies**:
  - `TruncatedOutput` -> `expand_output_budget` (doubles `max_output_tokens` up to 4096, lowers temperature).
  - Attempt 1 (terminology / number / language / repetition issue) -> `lower_temperature_high_fidelity` (`temperature = 0.2`, slightly increased `repetition_penalty`).
  - Attempt 2 -> `reduced_context_deterministic` (`temperature = 0.1`, strips extra dialogue noise while retaining locked glossary entries).
- Every attempt is recorded in `regions[].retry_history[]`; retry output replaces the previous candidate **only** if `prefer_translation_b` confirms strictly fewer/less-severe quality issues.

## 3. Optional Source-Aware Second-Pass AI Editor

- Disabled by default; enabled via `--editor` (same session if `capabilities.supports_editing`) or `--editor --editor-model-id <id>` (controlled sequential model switch after primary pass so two large models never compete for VRAM).
- Always receives **both** original `<source_text>` and `<draft_translation>` plus matched glossary entries.
- Stores `raw_translation` and `edited_translation` separately; automatically falls back to `raw_translation` and raises `EditorDegradedOutput` if the editor drops numbers, placeholders, or locked glossary terms.

## 4. Honest Evaluation Limits

- Heuristic quality flags detect structural/terminology/numeric defects; they are **not** a substitute for native Turkish human fansub review.
- Automatic string metrics (BLEU/chrF) do not fully capture natural Turkish idiom, honorific nuance, or comedic timing and are never misrepresented as human quality scores.
