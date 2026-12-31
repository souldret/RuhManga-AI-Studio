//! Measurable translation quality validation (numbers, placeholders, locked glossary with
//! Turkish suffixes, untranslated/wrong-script guards, repetition, explanation leakage, and truncation).

use crate::config::{TranslationLanguage, TranslationProfile};
use crate::glossary::{GlossaryEntry, turkish_term_present};
use crate::normalization::{extract_numeric_tokens, extract_placeholders};
use crate::types::{TranslationQualityReport, TranslationReviewReason};

/// Evaluates measurable quality properties for a single translated region.
///
/// Never fabricates a "human accuracy %" or trusts LLM self-reported confidence.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn evaluate_translation_quality(
    source_text: &str,
    translated_text: &str,
    source_lang: TranslationLanguage,
    target_lang: TranslationLanguage,
    profile: TranslationProfile,
    matched_glossary: &[GlossaryEntry],
    finish_reason: Option<&str>,
    source_ocr_flagged: bool,
) -> TranslationQualityReport {
    let mut reasons = Vec::new();
    let trimmed = translated_text.trim();
    let src_trimmed = source_text.trim();

    if source_ocr_flagged {
        reasons.push(TranslationReviewReason::SuspiciousOcr);
    }

    if trimmed.is_empty() {
        reasons.push(TranslationReviewReason::EmptyTranslation);
        return TranslationQualityReport {
            numbers_preserved: false,
            placeholders_preserved: false,
            locked_terms_matched: 0,
            locked_terms_missing: Vec::new(),
            truncated: finish_reason == Some("length"),
            repetition_detected: false,
            requires_review: true,
            review_reasons: reasons,
            ready_for_downstream_typesetting: false,
        };
    }

    let truncated = matches!(finish_reason, Some("length" | "max_tokens"));
    if truncated {
        reasons.push(TranslationReviewReason::TruncatedOutput);
    }

    // 1. Untranslated source check (ignore pure numbers/punctuation/system tags/single proper names).
    let src_has_letters = src_trimmed.chars().any(|c| c.is_alphabetic());
    if src_has_letters
        && source_lang != target_lang
        && src_trimmed.chars().count() >= 4
        && trimmed.eq_ignore_ascii_case(src_trimmed)
        && !is_short_preserved_system_tag(src_trimmed)
        && !is_single_proper_name_or_honorific(src_trimmed)
    {
        reasons.push(TranslationReviewReason::UntranslatedSource);
    }

    // 2. Target script check when translating into Turkish:
    // Remaining CJK/Hangul/Kana characters in a Turkish output indicate untranslated fragments / wrong language!
    if target_lang == TranslationLanguage::Turkish {
        let remaining_cjk_or_hangul = trimmed.chars().filter(|&c| is_cjk_or_hangul(c)).count();
        let total_alpha = trimmed.chars().filter(|c| c.is_alphabetic()).count().max(1);
        if remaining_cjk_or_hangul >= 2
            || (remaining_cjk_or_hangul * 100 / total_alpha >= 20 && remaining_cjk_or_hangul >= 1)
        {
            reasons.push(TranslationReviewReason::WrongLanguage);
        }
    }

    // 3. Numeric preservation (with Turkish spoken-number equivalence for 0..=10 outside strict System UI).
    let src_nums = extract_numeric_tokens(src_trimmed);
    let tgt_nums = extract_numeric_tokens(trimmed);
    let strict_system_numbers =
        profile == TranslationProfile::System || looks_like_system_stat_window(src_trimmed);
    let mut numbers_preserved = true;
    for num in &src_nums {
        let present = tgt_nums.contains(num)
            || (!strict_system_numbers && turkish_spoken_number_present(trimmed, num));
        if !present {
            numbers_preserved = false;
            break;
        }
    }
    if !numbers_preserved {
        reasons.push(TranslationReviewReason::NumberMismatch);
    }

    // 4. Placeholder preservation (`{var}`, `{{var}}`, `%s`, `%d`).
    let src_ph = extract_placeholders(src_trimmed);
    let placeholders_preserved = src_ph.iter().all(|ph| trimmed.contains(ph.as_str()));
    if !placeholders_preserved {
        reasons.push(TranslationReviewReason::PlaceholderMismatch);
    }

    // 5. Locked glossary validation (Turkish agglutinative suffix & consonant-softening aware).
    let mut locked_terms_matched = 0usize;
    let mut locked_terms_missing = Vec::new();
    for entry in matched_glossary {
        if entry.locked {
            if turkish_term_present(trimmed, &entry.target) {
                locked_terms_matched += 1;
            } else {
                locked_terms_missing.push(format!("{} => {}", entry.source, entry.target));
            }
        }
    }
    if !locked_terms_missing.is_empty() {
        reasons.push(TranslationReviewReason::TerminologyMismatch);
    }

    // 6. Unexpected translator notes / meta explanations leaked by LLM.
    if has_unexpected_meta_explanation(trimmed) {
        reasons.push(TranslationReviewReason::UnexpectedExplanation);
    }

    // 7. Degenerate repetition or severe length bloat (possible hallucination).
    let repetition_detected = detect_degenerate_repetition(trimmed);
    if repetition_detected {
        reasons.push(TranslationReviewReason::RepeatedOutput);
    }

    // CJK->Turkish naturally expands up to ~4-6x in chars; flag only extreme hallucination bloat (> 12x & > 240 chars).
    let src_chars = src_trimmed.chars().count().max(1);
    let tgt_chars = trimmed.chars().count();
    if tgt_chars > 240 && tgt_chars > src_chars.saturating_mul(12) {
        reasons.push(TranslationReviewReason::PotentialHallucination);
    }

    reasons.sort();
    reasons.dedup();
    let requires_review = !reasons.is_empty();
    let blocking_issue = reasons.iter().any(|r| {
        matches!(
            r,
            TranslationReviewReason::EmptyTranslation
                | TranslationReviewReason::WrongLanguage
                | TranslationReviewReason::UntranslatedSource
                | TranslationReviewReason::TruncatedOutput
                | TranslationReviewReason::PotentialHallucination
                | TranslationReviewReason::RepeatedOutput
                | TranslationReviewReason::ModelInferenceFailed
        )
    });

    TranslationQualityReport {
        numbers_preserved,
        placeholders_preserved,
        locked_terms_matched,
        locked_terms_missing,
        truncated,
        repetition_detected,
        requires_review,
        review_reasons: reasons,
        ready_for_downstream_typesetting: !blocking_issue,
    }
}

/// Checks whether a retry candidate is strictly better than the previous candidate.
#[must_use]
pub fn prefer_translation_b(a: &TranslationQualityReport, b: &TranslationQualityReport) -> bool {
    let score = |q: &TranslationQualityReport| -> i32 {
        let mut s = 100i32;
        for r in &q.review_reasons {
            s -= match r {
                TranslationReviewReason::EmptyTranslation
                | TranslationReviewReason::ModelInferenceFailed => 80,
                TranslationReviewReason::WrongLanguage
                | TranslationReviewReason::UntranslatedSource
                | TranslationReviewReason::PotentialHallucination
                | TranslationReviewReason::RepeatedOutput => 45,
                TranslationReviewReason::TruncatedOutput
                | TranslationReviewReason::PlaceholderMismatch => 35,
                TranslationReviewReason::TerminologyMismatch
                | TranslationReviewReason::NumberMismatch => 25,
                TranslationReviewReason::UnexpectedExplanation => 15,
                _ => 5,
            };
        }
        s
    };
    score(b) > score(a)
}

fn is_cjk_or_hangul(ch: char) -> bool {
    let cp = ch as u32;
    (0x3040..=0x30FF).contains(&cp) // Hiragana + Katakana
        || (0x4E00..=0x9FFF).contains(&cp) // CJK Unified Ideographs
        || (0x3400..=0x4DBF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp) // Hangul Syllables
        || (0x1100..=0x11FF).contains(&cp)
        || (0x3130..=0x318F).contains(&cp)
}

fn is_short_preserved_system_tag(s: &str) -> bool {
    s.len() <= 14 && (s.contains("HP") || s.contains("MP") || s.contains("LV.") || s.contains("XP"))
}

/// Returns `true` when `s` is a single proper noun or Japanese name + honorific
/// (e.g., `"Urumin."`, `"Kimiya!"`, `"Kimiya-kun."`) whose Turkish form is legitimately identical.
fn is_single_proper_name_or_honorific(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.contains(char::is_whitespace) {
        return false;
    }
    let core = trimmed.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
    if core.len() < 3 || core.len() > 24 {
        return false;
    }
    if !core.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
        return false;
    }
    let lower = core.to_ascii_lowercase();
    if lower.ends_with("-kun")
        || lower.ends_with("-san")
        || lower.ends_with("-chan")
        || lower.ends_with("-sama")
        || lower.ends_with("-senpai")
        || lower.ends_with("-sensei")
    {
        return true;
    }
    !matches!(
        lower.as_str(),
        "wait"
            | "stop"
            | "sorry"
            | "hello"
            | "thanks"
            | "please"
            | "never"
            | "always"
            | "maybe"
            | "really"
            | "right"
            | "about"
            | "after"
            | "before"
            | "because"
            | "enough"
            | "nothing"
            | "something"
            | "everyone"
            | "anything"
            | "sure"
            | "fine"
            | "good"
            | "great"
            | "what"
            | "when"
            | "where"
            | "why"
            | "okay"
            | "well"
            | "look"
            | "help"
            | "come"
            | "here"
            | "there"
            | "then"
            | "very"
            | "more"
            | "much"
            | "just"
            | "only"
            | "even"
            | "still"
            | "back"
            | "down"
            | "over"
            | "away"
            | "again"
            | "done"
            | "true"
            | "false"
            | "start"
            | "finish"
            | "pardon"
            | "excuse"
            | "marvelous"
            | "quiet"
            | "listen"
            | "forget"
            | "remember"
            | "promise"
            | "believe"
            | "understand"
            | "welcome"
    )
}

fn looks_like_system_stat_window(s: &str) -> bool {
    s.contains("HP")
        || s.contains("MP")
        || s.contains("LV.")
        || s.contains('%')
        || s.contains('+')
        || s.contains('[')
}

fn turkish_spoken_number_present(text: &str, digit: &str) -> bool {
    let lower = text.to_lowercase();
    let word = match digit {
        "0" => "sıfır",
        "1" => "bir",
        "2" => "iki",
        "3" => "üç",
        "4" => "dört",
        "5" => "beş",
        "6" => "altı",
        "7" => "yedi",
        "8" => "sekiz",
        "9" => "dokuz",
        "10" => "on",
        _ => return false,
    };
    lower.contains(word)
}

fn has_unexpected_meta_explanation(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.starts_with("translation:")
        || lower.starts_with("çeviri:")
        || lower.starts_with("here is the translation")
        || lower.contains("(çevirmen notu")
        || lower.contains("not: bu ifade")
        || lower.contains("note: ")
}

fn detect_degenerate_repetition(text: &str) -> bool {
    // Check >= 4 identical consecutive lines or >= 5 identical consecutive whitespace words.
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() >= 4 {
        let mut run = 1usize;
        for i in 1..lines.len() {
            if lines[i] == lines[i - 1] && lines[i].len() >= 4 {
                run += 1;
                if run >= 4 {
                    return true;
                }
            } else {
                run = 1;
            }
        }
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() >= 6 {
        let mut run = 1usize;
        for i in 1..words.len() {
            if words[i].eq_ignore_ascii_case(words[i - 1]) && words[i].chars().count() >= 3 {
                run += 1;
                if run >= 5 {
                    return true;
                }
            } else {
                run = 1;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glossary::GlossaryTermType;

    #[test]
    fn flags_wrong_language_number_mismatch_and_glossary_mismatch_while_accepting_turkish_words() {
        let glossary = vec![GlossaryEntry {
            source: "Heavenly Demon".to_owned(),
            target: "Göksel İblis".to_owned(),
            language: Some(TranslationLanguage::English),
            locked: true,
            term_type: GlossaryTermType::Title,
            case_sensitive: false,
            context_note: None,
        }];

        // Good translation with Turkish suffix + spoken number "üç":
        let good = evaluate_translation_quality(
            "3 disciples of the Heavenly Demon arrived.",
            "Göksel İblis'in üç müridi geldi.",
            TranslationLanguage::English,
            TranslationLanguage::Turkish,
            TranslationProfile::Murim,
            &glossary,
            Some("stop"),
            false,
        );
        assert!(!good.requires_review, "reasons: {:?}", good.review_reasons);

        // Strict system profile requires exact digit preservation:
        let sys_bad = evaluate_translation_quality(
            "HP +500 RESTORED",
            "Can beş yüz yenilendi",
            TranslationLanguage::English,
            TranslationLanguage::Turkish,
            TranslationProfile::System,
            &[],
            Some("stop"),
            false,
        );
        assert!(
            sys_bad
                .review_reasons
                .contains(&TranslationReviewReason::NumberMismatch)
        );

        // Remaining Korean Hangul in Turkish output flagged as WrongLanguage:
        let wrong_lang = evaluate_translation_quality(
            "지금 당장 가야 해!",
            "Hemen 지금 당장 gitmeliyiz!",
            TranslationLanguage::Korean,
            TranslationLanguage::Turkish,
            TranslationProfile::General,
            &[],
            Some("stop"),
            false,
        );
        assert!(
            wrong_lang
                .review_reasons
                .contains(&TranslationReviewReason::WrongLanguage)
        );
    }

    #[test]
    fn proper_names_and_honorifics_are_not_flagged_untranslated() {
        let q_name = evaluate_translation_quality(
            "URUMIN.",
            "Urumin.",
            TranslationLanguage::English,
            TranslationLanguage::Turkish,
            TranslationProfile::General,
            &[],
            Some("stop"),
            false,
        );
        assert!(!q_name.requires_review);

        let q_hon = evaluate_translation_quality(
            "Kimiya-kun.",
            "Kimiya-kun.",
            TranslationLanguage::English,
            TranslationLanguage::Turkish,
            TranslationProfile::General,
            &[],
            Some("stop"),
            false,
        );
        assert!(!q_hon.requires_review);

        let q_word = evaluate_translation_quality(
            "SORRY",
            "SORRY",
            TranslationLanguage::English,
            TranslationLanguage::Turkish,
            TranslationProfile::General,
            &[],
            Some("stop"),
            false,
        );
        assert!(q_word.requires_review);
    }
}
