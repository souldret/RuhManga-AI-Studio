//! Safe Unicode text normalization (NFC default, optional explicit NFKC) and post-OCR
//! Unicode script analysis (never mutating source meaning, names, numbers, or honorifics).

use unicode_normalization::UnicodeNormalization;

use crate::types::DetectedScript;

/// Detailed Unicode script character counts computed strictly on recognized text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScriptCounts {
    pub hiragana: usize,
    pub katakana: usize,
    pub hangul: usize,
    pub han: usize,
    pub latin: usize,
    pub digits: usize,
    pub punctuation_or_symbol: usize,
    pub other: usize,
}

impl ScriptCounts {
    /// Total alphabetic/ideographic script characters (excluding whitespace and punctuation).
    #[must_use]
    pub const fn script_total(self) -> usize {
        self.hiragana + self.katakana + self.hangul + self.han + self.latin
    }

    /// Classifies the dominant script observed in recognized text.
    #[must_use]
    pub fn classify(self) -> DetectedScript {
        let total = self.script_total();
        if total == 0 {
            if self.digits + self.punctuation_or_symbol > 0 {
                return DetectedScript::NumericPunctuationOnly;
            }
            return DetectedScript::Unknown;
        }
        let kana = self.hiragana + self.katakana;
        if self.hangul > 0 && kana == 0 && self.han == 0 {
            if self.latin == 0 || self.hangul * 2 >= self.latin {
                return DetectedScript::Hangul;
            }
            return DetectedScript::Mixed;
        }
        if kana > 0 && self.hangul == 0 {
            if self.latin == 0 || (kana + self.han) * 2 >= self.latin {
                return DetectedScript::JapaneseKanaHan;
            }
            return DetectedScript::Mixed;
        }
        if self.han > 0 && kana == 0 && self.hangul == 0 {
            if self.latin == 0 || self.han * 2 >= self.latin {
                return DetectedScript::HanOnly;
            }
            return DetectedScript::Mixed;
        }
        if self.latin > 0 && kana == 0 && self.hangul == 0 && self.han == 0 {
            return DetectedScript::Latin;
        }
        DetectedScript::Mixed
    }
}

/// Counts Unicode script categories on already-recognized text.
#[must_use]
pub fn analyze_unicode_script(text: &str) -> ScriptCounts {
    let mut counts = ScriptCounts::default();
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        let cp = ch as u32;
        if (0x3040..=0x309F).contains(&cp) {
            counts.hiragana += 1;
        } else if (0x30A0..=0x30FF).contains(&cp) || (0xFF66..=0xFF9F).contains(&cp) {
            counts.katakana += 1;
        } else if (0xAC00..=0xD7AF).contains(&cp)
            || (0x1100..=0x11FF).contains(&cp)
            || (0x3130..=0x318F).contains(&cp)
        {
            counts.hangul += 1;
        } else if (0x4E00..=0x9FFF).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
            || (0x20000..=0x2A6DF).contains(&cp)
        {
            counts.han += 1;
        } else if ch.is_ascii_alphabetic()
            || (0x00C0..=0x024F).contains(&cp)
            || (0xFF21..=0xFF3A).contains(&cp)
            || (0xFF41..=0xFF5A).contains(&cp)
        {
            counts.latin += 1;
        } else if ch.is_ascii_digit() || (0xFF10..=0xFF19).contains(&cp) {
            counts.digits += 1;
        } else if ch.is_ascii_punctuation()
            || (0x3000..=0x303F).contains(&cp)
            || (0xFF01..=0xFF20).contains(&cp)
            || (0x2000..=0x206F).contains(&cp)
        {
            counts.punctuation_or_symbol += 1;
        } else {
            counts.other += 1;
        }
    }
    counts
}

/// Applies safe, non-destructive source text normalization:
/// - Normalizes `\r\n` / `\r` to `\n`.
/// - Strips accidental C0 control characters (except `\n` and `\t`).
/// - Applies Unicode NFC (composes Hangul Jamo and combining marks without altering
///   traditional/simplified Han, full-width symbols, casing, numbers, or punctuation).
/// - Applies NFKC ONLY when explicitly requested via `apply_nfkc = true`.
#[must_use]
pub fn normalize_ocr_text(raw: &str, apply_nfkc: bool) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned: String = unified
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    let normalized: String = if apply_nfkc {
        cleaned.nfkc().collect()
    } else {
        cleaned.nfc().collect()
    };
    normalized
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Repairs obvious OCR `'0'`-for-`'O'` substitutions strictly inside alphabetic Latin words
/// (e.g., `"SO0O"` -> `"SOOO"`, `"G00D"` -> `"GOOD"`) while preserving genuine numbers,
/// RPG stats (`HP 500`, `Lv.99`), years (`2027`), and alphanumeric codes (`v2`, `3D`).
#[must_use]
pub fn repair_latin_digit_confusables(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < n {
        if chars[i].is_ascii_alphanumeric() {
            let start = i;
            while i < n && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let tok = &chars[start..i];
            let letters = tok.iter().filter(|c| c.is_ascii_alphabetic()).count();
            let zeros = tok.iter().filter(|&&c| c == '0').count();
            let non_zero_digits = tok
                .iter()
                .filter(|c| c.is_ascii_digit() && **c != '0')
                .count();
            // Only rewrite when the token has >= 2 letters, only '0' digits (no 1..9),
            // and begins with a letter (e.g. SO0O, G00D, G000 -> GOOO).
            if letters >= 2
                && zeros >= 1
                && non_zero_digits == 0
                && tok[0].is_ascii_alphabetic()
                && letters + zeros >= 3
            {
                let all_upper = tok
                    .iter()
                    .filter(|c| c.is_ascii_alphabetic())
                    .all(|c| c.is_ascii_uppercase());
                let rep = if all_upper { 'O' } else { 'o' };
                for &c in tok {
                    out.push(if c == '0' { rep } else { c });
                }
            } else {
                for &c in tok {
                    out.push(c);
                }
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_hangul_jamo_nfc_and_preserves_source_punctuation_and_traditional_han() {
        // Decomposed Hangul Jamo for "한" (ᄒ + ᅡ + ᆫ) -> NFC composed "한"
        let jamo = "\u{1112}\u{1161}\u{11AB}국어! Lv.99\r\n  繁體中文・テスト…  ";
        let norm = normalize_ocr_text(jamo, false);
        assert_eq!(norm, "한국어! Lv.99\n繁體中文・テスト…");
    }

    #[test]
    fn classifies_scripts_accurately() {
        assert_eq!(
            analyze_unicode_script("待って！だめだ").classify(),
            DetectedScript::JapaneseKanaHan
        );
        assert_eq!(
            analyze_unicode_script("반드시 강해질 거야!").classify(),
            DetectedScript::Hangul
        );
        assert_eq!(
            analyze_unicode_script("繁體中文測試").classify(),
            DetectedScript::HanOnly
        );
        assert_eq!(
            analyze_unicode_script("HELLO WORLD 123!").classify(),
            DetectedScript::Latin
        );
    }

    #[test]
    fn repairs_latin_zero_confusables_without_corrupting_real_numbers() {
        assert_eq!(
            repair_latin_digit_confusables("THAT'S SO0O CUTE!"),
            "THAT'S SOOO CUTE!"
        );
        assert_eq!(repair_latin_digit_confusables("VERY G00D"), "VERY GOOD");
        assert_eq!(
            repair_latin_digit_confusables("10 DAYS UNTIL 2027 HP 500 Lv.99 v2"),
            "10 DAYS UNTIL 2027 HP 500 Lv.99 v2"
        );
    }
}
