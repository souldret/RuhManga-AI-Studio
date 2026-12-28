# OCR Quality Evaluation & Controlled Secondary Recognition

## Validation Rules
- **Deterministic**: Missing OCR record (`ocr.missing_result`), empty recognized text (`ocr.empty_text`), invalid Unicode replacement characters (`U+FFFD`), control characters, and `[UNK]`/`<unk>` decoder artifacts (`ocr.invalid_unicode`).
- **Language-Aware Heuristics**: Script mismatch (`Japanese`, `Korean`, `ChineseSimplified`, `ChineseTraditional`, `English`), decoder token-limit truncation, abnormal repetition loops, suspiciously long hallucinated output, low uncalibrated confidence (ONLY when the model actually emits real confidence), and conflicting candidate records.
- **Natural Manga Exclamation Preservation**: Valid repeated manga expressions (`きゃあああ!!`, `하하하하...`, `!!!`, `...`, `ㅋㅋㅋ`) are explicitly excluded from abnormal repetition alarms.
- **Confidence Honesty**: Models without calibrated confidence (such as autoregressive Manga OCR when unavailable) report `OcrConfidenceKind::Unavailable`; raw confidences are NEVER fabricated or compared across different model families without calibration.

## Controlled Secondary OCR
- Secondary recognition NEVER runs blindly across every region on a page.
- Plans (`expanded_crop`, `upscale_2x`, `contrast_enhance`, `alternative_orientation`) are generated ONLY for suspicious, failed, or user-selected regions, bounded per page (`max_secondary_ocr_regions_per_page`).
- Existing manual OCR corrections (`manual_corrected = true`) are NEVER overwritten automatically.

## Character Error Rate (CER)
Computed strictly when verified ground-truth reference text exists (NEVER estimated on user images without ground truth):
- Formula: `CER = (Substitutions + Deletions + Insertions) / Reference grapheme count`
- Unit policy: Unicode UAX #29 extended grapheme clusters after Unicode NFC normalization
- Empty-reference policy: `""` vs `""` -> `Some(0.0)`; `""` vs non-empty -> `None` (division by zero reported explicitly)
- Unclamped: `CER` may legitimately exceed `1.0` when insertions exceed reference length.
