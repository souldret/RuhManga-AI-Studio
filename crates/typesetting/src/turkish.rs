//! Turkish-locale-accurate Unicode casing, NFC normalization, combining-mark safety,
//! and grapheme-cluster helpers.
//!
//! Standard Rust `.to_uppercase()` / `.to_lowercase()` violates Turkish dotted/dotless `I` rules
//! (`i -> I` instead of `i -> İ`, `I -> i` instead of `I -> ı`). This module implements strict
//! Turkish casing while preserving numbers, symbols, punctuation, and explicit line breaks.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// Required Turkish diacritics (all 12 uppercase/lowercase forms + dotted/dotless I).
pub const TURKISH_CORE_CHARS: &[char] = &[
    'ç', 'Ç', 'ğ', 'Ğ', 'ı', 'I', 'i', 'İ', 'ö', 'Ö', 'ş', 'Ş', 'ü', 'Ü',
];

/// Extended punctuation & system symbols expected in Turkish manga/manhwa typesetting.
pub const TURKISH_PUNCTUATION_AND_SYMBOLS: &[char] = &[
    '!', '?', '.', ',', ':', ';', '-', '\'', '"', '“', '”', '+', '−', '%', '0', '1', '2', '3', '4',
    '5', '6', '7', '8', '9',
];

/// Text casing transformation applied strictly to `display_text` (NEVER mutates `translation_text`!).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextCaseTransform {
    #[default]
    Preserve,
    TurkishUppercase,
    TurkishLowercase,
}

/// Normalizes input text to Unicode NFC while unifying CRLF/CR to `\n` and preserving
/// all intentional newlines and Turkish diacritics.
#[must_use]
pub fn normalize_turkish_nfc(input: &str) -> String {
    input
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .nfc()
        .collect()
}

/// Converts UTF-8 text to uppercase strictly following Turkish dotted/dotless `I` rules:
/// - `i` -> `İ`
/// - `ı` -> `I`
/// - Decomposed `i + \u{0307}` or `I + \u{0307}` -> `İ` (NFC normalized)
#[must_use]
pub fn turkish_uppercase(input: &str) -> String {
    let nfc = normalize_turkish_nfc(input);
    let mut out = String::with_capacity(nfc.len() + 8);
    let mut chars = nfc.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            'i' => {
                // Consume redundant combining dot above if present.
                if chars.peek() == Some(&'\u{0307}') {
                    chars.next();
                }
                out.push('İ');
            }
            'ı' => out.push('I'),
            'İ' => out.push('İ'),
            'I' => {
                if chars.peek() == Some(&'\u{0307}') {
                    chars.next();
                    out.push('İ');
                } else {
                    out.push('I');
                }
            }
            other => {
                for uc in other.to_uppercase() {
                    out.push(uc);
                }
            }
        }
    }
    out.nfc().collect()
}

/// Converts UTF-8 text to lowercase strictly following Turkish dotted/dotless `I` rules:
/// - `İ` -> `i`
/// - `I` + `\u{0307}` -> `i`
/// - `I` -> `ı`
#[must_use]
pub fn turkish_lowercase(input: &str) -> String {
    let nfc = normalize_turkish_nfc(input);
    let mut out = String::with_capacity(nfc.len() + 8);
    let mut chars = nfc.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            'İ' => out.push('i'),
            'I' => {
                if chars.peek() == Some(&'\u{0307}') {
                    chars.next();
                    out.push('i');
                } else {
                    out.push('ı');
                }
            }
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out.nfc().collect()
}

/// Applies `TextCaseTransform` to produce `display_text` without modifying original `translation`.
#[must_use]
pub fn apply_turkish_case_transform(translation: &str, transform: TextCaseTransform) -> String {
    match transform {
        TextCaseTransform::Preserve => normalize_turkish_nfc(translation),
        TextCaseTransform::TurkishUppercase => turkish_uppercase(translation),
        TextCaseTransform::TurkishLowercase => turkish_lowercase(translation),
    }
}

/// Splits a paragraph (single explicit line) into non-empty whitespace-delimited word tokens
/// while never splitting grapheme clusters or combining marks.
#[must_use]
pub fn split_words_grapheme_safe(line: &str) -> Vec<String> {
    line.split_whitespace()
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Counts Unicode extended grapheme clusters (ignoring ASCII whitespace) for completeness validation.
#[must_use]
pub fn count_non_whitespace_graphemes(text: &str) -> usize {
    text.graphemes(true)
        .filter(|g| !g.chars().all(char::is_whitespace))
        .count()
}

/// Strips whitespace and compares NFC-normalized non-whitespace content to guarantee zero dropped words.
#[must_use]
pub fn non_whitespace_content_matches(expected: &str, rendered: &str) -> bool {
    let a: String = normalize_turkish_nfc(expected)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let b: String = normalize_turkish_nfc(rendered)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_uppercase_and_lowercase_preserve_dotted_and_dotless_i() {
        assert_eq!(turkish_uppercase("güçlü savaşçı"), "GÜÇLÜ SAVAŞÇI");
        assert_eq!(turkish_uppercase("işini bitir!"), "İŞİNİ BİTİR!");
        assert_eq!(turkish_uppercase("ışığın gücü"), "IŞIĞIN GÜCÜ");
        assert_eq!(turkish_uppercase("şimdi gidelim."), "ŞİMDİ GİDELİM.");
        assert_eq!(turkish_lowercase("İSTANBUL"), "istanbul");
        assert_eq!(turkish_lowercase("IŞIK"), "ışık");
        // Combining dot above (NFD form of İ)
        assert_eq!(turkish_lowercase("I\u{0307}STANBUL"), "istanbul");
        assert_eq!(turkish_uppercase("i\u{0307}blis"), "İBLİS");
    }

    #[test]
    fn preserves_numbers_symbols_and_explicit_newlines() {
        let sys = "Çeviklik +15\r\nGüç +20\nDayanıklılık +10\n%25 / −50 / 1.250";
        let up = turkish_uppercase(sys);
        assert_eq!(
            up,
            "ÇEVİKLİK +15\nGÜÇ +20\nDAYANIKLILIK +10\n%25 / −50 / 1.250"
        );
        assert!(non_whitespace_content_matches(&up, &up.replace('\n', " ")));
    }
}
