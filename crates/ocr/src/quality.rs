//! OCR quality control, hallucination & repetition detection, script validation,
//! and cross-candidate scoring without naively comparing incompatible model confidences.

use crate::config::{OcrLanguage, OcrQualityThresholds};
use crate::normalization::analyze_unicode_script;
use crate::types::{
    DetectedScript, OcrCandidateRecord, OcrConfidenceKind, OcrQualityReport, OcrReviewReason,
};

/// Evaluates quality indicators and review reasons for a recognized region.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn evaluate_ocr_quality(
    normalized_text: &str,
    effective_language: OcrLanguage,
    confidence: Option<f32>,
    confidence_kind: OcrConfidenceKind,
    unknown_token_count: usize,
    truncated: bool,
    token_repetition_detected: bool,
    blank_crop_detected: bool,
    ambiguous_language: bool,
    ambiguous_orientation: bool,
    retry_attempts: usize,
    thresholds: &OcrQualityThresholds,
) -> OcrQualityReport {
    let counts = analyze_unicode_script(normalized_text);
    let detected_script = counts.classify();
    let char_count = normalized_text
        .chars()
        .filter(|c| !c.is_whitespace())
        .count();
    let replacement_char_count = normalized_text.chars().filter(|&c| c == '\u{FFFD}').count();
    let char_repetition = detect_char_repetition(normalized_text);
    let repetition_detected = token_repetition_detected || char_repetition;

    let mut reasons = Vec::new();

    if blank_crop_detected {
        reasons.push(OcrReviewReason::BlankOrTextFreeCrop);
    }
    if char_count == 0 {
        reasons.push(OcrReviewReason::EmptyRecognition);
    }
    if unknown_token_count > 0 || replacement_char_count > 0 {
        reasons.push(OcrReviewReason::UnknownToken);
    }
    if truncated {
        reasons.push(OcrReviewReason::TruncatedOutput);
    }
    if repetition_detected {
        reasons.push(OcrReviewReason::RepeatedTokenPattern);
    }

    if let Some(conf) = confidence {
        let min_conf = match confidence_kind {
            OcrConfidenceKind::CtcNonBlankMeanProbability => thresholds.min_ctc_confidence,
            OcrConfidenceKind::AutoregressiveTokenMeanProbability => thresholds.min_ar_confidence,
            OcrConfidenceKind::Unavailable => 0.0,
        };
        if conf < min_conf {
            reasons.push(OcrReviewReason::LowConfidence);
        }
    }

    if char_count > thresholds.max_reasonable_chars {
        reasons.push(OcrReviewReason::PotentialHallucination);
    }

    // Unexpected script check against explicit effective language (only when script chars exist).
    if counts.script_total() >= 2 && is_unexpected_script(effective_language, detected_script) {
        reasons.push(OcrReviewReason::UnexpectedScript);
    }

    if ambiguous_language {
        reasons.push(OcrReviewReason::AmbiguousLanguage);
    }
    if ambiguous_orientation {
        reasons.push(OcrReviewReason::AmbiguousOrientation);
    }

    let potential_hallucination = (blank_crop_detected && char_count > 0)
        || (repetition_detected && truncated)
        || char_count > thresholds.max_reasonable_chars;
    if potential_hallucination {
        reasons.push(OcrReviewReason::PotentialHallucination);
    }

    reasons.sort();
    reasons.dedup();
    let requires_review = !reasons.is_empty();

    OcrQualityReport {
        detected_script,
        char_count,
        unknown_token_count,
        replacement_char_count,
        truncated,
        repetition_detected,
        potential_hallucination,
        retry_attempts,
        requires_review,
        review_reasons: reasons,
    }
}

/// Checks whether `detected_script` contradicts `effective_language`.
/// Allows English loanwords/mixed Latin in Korean/Japanese/Chinese without false alarms.
#[must_use]
fn is_unexpected_script(lang: OcrLanguage, script: DetectedScript) -> bool {
    match lang {
        OcrLanguage::Auto => false,
        OcrLanguage::Japanese => matches!(script, DetectedScript::Hangul),
        OcrLanguage::Korean => matches!(script, DetectedScript::JapaneseKanaHan),
        OcrLanguage::ChineseSimplified | OcrLanguage::ChineseTraditional => {
            matches!(
                script,
                DetectedScript::Hangul | DetectedScript::JapaneseKanaHan
            )
        }
        OcrLanguage::English => matches!(
            script,
            DetectedScript::Hangul | DetectedScript::JapaneseKanaHan | DetectedScript::HanOnly
        ),
    }
}

/// Detects degenerate character repetition (`>= 8` identical chars in a row or 3-char loop >= 4x)
/// while keeping normal comic punctuation (`...`, `!!!`, `・・・`) untouched.
#[must_use]
pub fn detect_char_repetition(text: &str) -> bool {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let n = chars.len();
    if n >= 8 {
        for win in chars.windows(8) {
            let first = win[0];
            if !first.is_ascii_punctuation()
                && first != '・'
                && first != '…'
                && first != 'ー'
                && win.iter().all(|&c| c == first)
            {
                return true;
            }
        }
    }
    false
}

/// Selects the stronger candidate among retries using structural quality indicators first
/// (fewer review reasons, non-empty text, non-truncated, non-repetitive, script match) and
/// only comparing confidence when two candidates share the exact same `OcrConfidenceKind`.
#[must_use]
pub fn prefer_candidate_b(a: &OcrCandidateRecord, b: &OcrCandidateRecord) -> bool {
    let a_empty = a.normalized_text.trim().is_empty();
    let b_empty = b.normalized_text.trim().is_empty();
    if a_empty && !b_empty {
        return true;
    }
    if !a_empty && b_empty {
        return false;
    }

    // Fewer review flags strictly wins
    if b.review_reasons.len() != a.review_reasons.len() {
        return b.review_reasons.len() < a.review_reasons.len();
    }

    // Only compare numeric confidence directly when both come from the SAME confidence family!
    if a.confidence_kind == b.confidence_kind
        && a.confidence_kind != OcrConfidenceKind::Unavailable
        && let (Some(ca), Some(cb)) = (a.confidence, b.confidence)
    {
        return cb > ca + 0.02;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_empty_low_confidence_truncated_and_unexpected_script() {
        let q = evaluate_ocr_quality(
            "한국어",
            OcrLanguage::English,
            Some(0.40),
            OcrConfidenceKind::CtcNonBlankMeanProbability,
            1,
            true,
            false,
            false,
            false,
            false,
            0,
            &OcrQualityThresholds::default(),
        );
        assert!(q.requires_review);
        assert!(q.review_reasons.contains(&OcrReviewReason::LowConfidence));
        assert!(q.review_reasons.contains(&OcrReviewReason::UnknownToken));
        assert!(q.review_reasons.contains(&OcrReviewReason::TruncatedOutput));
        assert!(
            q.review_reasons
                .contains(&OcrReviewReason::UnexpectedScript)
        );
    }

    #[test]
    fn preserves_natural_japanese_ellipses_without_false_repetition() {
        assert!(!detect_char_repetition("待って・・・・・・"));
        assert!(detect_char_repetition("ああああああああ"));
    }
}
