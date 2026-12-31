//! Safe Turkish Unicode NFC normalization, defensive `<think>` block stripping,
//! and numeric/placeholder extraction utilities.

use unicode_normalization::UnicodeNormalization;

use crate::config::TranslationLanguage;

/// Context & normalization policy version mixed into translation cache keys so
/// prompt/context upgrades automatically invalidate stale cached translations.
pub const TRANSLATION_CONTEXT_POLICY_VERSION: &str = "v4-honorific-credits-quality";

/// Returns `true` when `text` looks like scanlation credits, donation links, URLs,
/// or single-character stray OCR noise that should be preserved untouched without
/// wasting LLM inference time.
#[must_use]
pub fn is_credits_url_or_noise(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("ko-fi.com")
        || lower.contains("paypal.me")
        || lower.contains("trakteer.id")
        || lower.contains("patreon.com")
        || lower.contains("discord.gg")
        || lower.contains("roliascan.com")
        || lower.contains(".com/")
        || lower.contains(".net/")
        || lower.contains(".org/")
    {
        return true;
    }
    let alpha_count = trimmed.chars().filter(|c| c.is_alphabetic()).count();
    let digit_count = trimmed.chars().filter(|c| c.is_ascii_digit()).count();
    if alpha_count <= 1 && digit_count == 0 && !trimmed.contains('!') && !trimmed.contains('?') {
        return true;
    }
    false
}

/// Returns `true` when `text` contains ONLY silence/pause punctuation (dots, ellipses,
/// colons from vertical-dot OCR, dashes, tildes) and zero letters or digits.
///
/// Used to preserve silence bubbles (`......`, `...`, `:\n:`) untouched without invoking
/// the LLM or erasing original artwork.
#[must_use]
pub fn is_punctuation_only_silence(text: &str) -> bool {
    let mut saw_punct = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if ch.is_alphanumeric() {
            return false;
        }
        let is_silence_punct = matches!(
            ch,
            '.' | '…'
                | '・'
                | ':'
                | ';'
                | ','
                | '·'
                | '•'
                | '-'
                | '—'
                | '–'
                | '~'
                | '。'
                | '、'
                | '︙'
                | '⋮'
                | '⋯'
        );
        if !is_silence_punct {
            return false;
        }
        saw_punct = true;
    }
    saw_punct
}

/// Normalizes raw OCR text into clean dialogue text for LLM translation without modifying
/// the preserved raw OCR string:
/// 1. Collapses visual speech-bubble line breaks into spaces (while keeping system-window
///    key/value lines intact and joining CJK lines without bogus ASCII spaces).
/// 2. Converts English/Latin comic ALL-CAPS lettering (`GO\nBUY A\nWHOLE\nBUNCH!`) into
///    natural sentence case (`Go buy a whole bunch!`) while preserving `"I"` contractions
///    (`I'm`, `I'll`, `I've`, `I'd`) and common RPG/manga acronyms (`HP`, `MP`, `LV`, `OK`).
#[must_use]
pub fn prepare_source_for_translation(raw: &str, source_lang: TranslationLanguage) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = unified
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }

    // Preserve structured system-window / stat-box lines (e.g. "HP: 500\nMP: 200" or bulleted lists).
    let looks_structured = lines.len() >= 2
        && lines.iter().any(|l| {
            l.starts_with("- ")
                || l.starts_with("• ")
                || l.starts_with('[')
                || (l.contains(':') && l.chars().any(|c| c.is_ascii_digit()))
        });

    let joined = if looks_structured {
        lines.join("\n")
    } else if matches!(
        source_lang,
        TranslationLanguage::Japanese
            | TranslationLanguage::ChineseSimplified
            | TranslationLanguage::ChineseTraditional
    ) {
        lines.concat()
    } else {
        // English, Korean, or Auto: join visual line breaks cleanly, de-hyphenating soft splits
        // while preserving explicit hyphens before Japanese honorifics (`Kimiya-\nkun` -> `Kimiya-kun`).
        let mut out = String::with_capacity(unified.len());
        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                if out.ends_with('-')
                    && !out.ends_with("--")
                    && line.chars().next().is_some_and(char::is_alphabetic)
                {
                    let lower_line = line
                        .trim_matches(|c: char| !c.is_alphabetic())
                        .to_ascii_lowercase();
                    let is_honorific = matches!(
                        lower_line.as_str(),
                        "kun" | "san" | "chan" | "sama" | "senpai" | "sensei" | "dono"
                    ) || lower_line.starts_with("saa")
                        || lower_line.starts_with("kuu")
                        || lower_line.starts_with("chaa");
                    if !is_honorific {
                        out.pop();
                    }
                } else {
                    out.push(' ');
                }
            }
            out.push_str(line);
        }
        out
    };

    if is_all_caps_latin(&joined) && !looks_structured {
        all_caps_comic_to_sentence_case(&joined)
    } else {
        joined
    }
}

fn is_all_caps_latin(text: &str) -> bool {
    let mut upper = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_lowercase() {
            return false;
        }
        if ch.is_ascii_uppercase() {
            upper += 1;
        }
    }
    upper >= 2
}

fn is_preserved_acronym(word_upper: &str) -> bool {
    matches!(
        word_upper,
        "HP" | "MP"
            | "XP"
            | "EXP"
            | "LV"
            | "LVL"
            | "ATK"
            | "DEF"
            | "STR"
            | "AGI"
            | "INT"
            | "VIT"
            | "SP"
            | "OK"
            | "ID"
            | "AI"
            | "NPC"
            | "VIP"
            | "TV"
            | "PC"
            | "DNA"
            | "USA"
            | "UK"
            | "FBI"
            | "CIA"
            | "KO"
            | "GG"
            | "SFX"
    )
}

fn all_caps_comic_to_sentence_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_sentence_start = true;
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0usize;

    while i < n {
        if chars[i].is_ascii_alphabetic() {
            let start = i;
            while i < n
                && (chars[i].is_ascii_alphabetic()
                    || (chars[i] == '\'' && i + 1 < n && chars[i + 1].is_ascii_alphabetic()))
            {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let upper = token.to_ascii_uppercase();
            let is_i_pronoun = upper == "I"
                || upper == "I'M"
                || upper == "I'LL"
                || upper == "I'VE"
                || upper == "I'D";

            if is_preserved_acronym(&upper) {
                out.push_str(&upper);
            } else if is_i_pronoun {
                let mut tchars = upper.chars();
                if let Some(first) = tchars.next() {
                    out.push(first);
                    for c in tchars {
                        out.push(c.to_ascii_lowercase());
                    }
                }
            } else if at_sentence_start {
                let mut tchars = token.chars();
                if let Some(first) = tchars.next() {
                    out.push(first.to_ascii_uppercase());
                    for c in tchars {
                        out.push(c.to_ascii_lowercase());
                    }
                }
            } else {
                out.push_str(&token.to_ascii_lowercase());
            }
            at_sentence_start = false;
        } else {
            let ch = chars[i];
            out.push(ch);
            if matches!(ch, '.' | '!' | '?' | '…') {
                at_sentence_start = true;
            }
            i += 1;
        }
    }
    out
}

/// Safely normalizes translated Turkish text while preserving every Turkish diacritic
/// (`ç Ç ğ Ğ ı I i İ ö Ö ş Ş ü Ü`), punctuation, numbers, placeholders, and intentional newlines.
///
/// Never uppercases text, never rewrites meaning, and strips any stray `<think>...</think>`
/// reasoning tags defensively so model chain-of-thought never leaks into `translated_text`.
#[must_use]
pub fn normalize_turkish_output(raw: &str) -> String {
    let without_think = strip_thinking_blocks(raw);
    let unified_newlines = without_think.replace("\r\n", "\n").replace('\r', "\n");

    let mut filtered = String::with_capacity(unified_newlines.len());
    for ch in unified_newlines.chars() {
        if ch == '\n' || ch == '\t' || (!ch.is_control() && ch != '\u{FEFF}') {
            filtered.push(ch);
        }
    }

    // Normalize line-by-line trailing horizontal whitespace while keeping intentional blank lines minimal.
    let cleaned_lines: Vec<String> = filtered
        .lines()
        .map(|ln| ln.trim_end_matches([' ', '\t']).to_owned())
        .collect();
    let joined = cleaned_lines.join("\n");
    let trimmed = joined.trim();
    trimmed.nfc().collect()
}

/// Strips `<think>...</think>` blocks if a reasoning-capable model emits them despite non-thinking mode.
#[must_use]
pub fn strip_thinking_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + "<think>".len()..];
        if let Some(end) = after_start.find("</think>") {
            rest = &after_start[end + "</think>".len()..];
        } else {
            // Unclosed thinking tag — drop remainder so thinking text is never emitted as translation.
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Extracts all digit sequences (including decimal/grouped numbers like `99.5`, `99,5`,
/// `1,250`, `1.250`, `+500`, `50%`) canonicalized across English/CJK and Turkish
/// thousands/decimal conventions for number-preservation checks.
#[must_use]
pub fn extract_numeric_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut nums = Vec::new();
    let mut i = 0usize;
    while i < n {
        if chars[i].is_ascii_digit() {
            let start = i;
            let mut current = String::new();
            while i < n
                && (chars[i].is_ascii_digit()
                    || ((chars[i] == '.' || chars[i] == ',') && !current.is_empty()))
            {
                current.push(chars[i]);
                i += 1;
            }
            let prev_alpha = start > 0 && chars[start - 1].is_ascii_alphabetic();
            let next_alpha = i < n && chars[i].is_ascii_alphabetic();
            if prev_alpha && next_alpha {
                continue;
            }
            let trimmed = current.trim_end_matches(['.', ',']);
            if !trimmed.is_empty() {
                nums.push(canonicalize_numeric_token(trimmed));
            }
        } else {
            i += 1;
        }
    }
    nums
}

/// Canonicalizes English/CJK (`1,250.50`, `99.5`) and Turkish (`1.250,50`, `99,5`, `1.500`)
/// numeric formatting into a single locale-neutral representation without masking value changes.
fn canonicalize_numeric_token(raw: &str) -> String {
    let has_dot = raw.contains('.');
    let has_comma = raw.contains(',');

    if has_dot && has_comma {
        // The last separator is the decimal point; the earlier one is the thousands grouping separator.
        let last_dot = raw.rfind('.').unwrap_or(0);
        let last_comma = raw.rfind(',').unwrap_or(0);
        if last_comma > last_dot {
            // Turkish/European: 1.250,50 -> 1250.50
            return raw.replace('.', "").replace(',', ".");
        }
        // English/CJK: 1,250.50 -> 1250.50
        return raw.replace(',', "");
    }

    if let Some(sep) = if has_comma {
        Some(',')
    } else if has_dot {
        Some('.')
    } else {
        None
    } {
        let parts: Vec<&str> = raw.split(sep).collect();
        let is_thousands_grouping = parts.len() >= 2
            && !parts[0].is_empty()
            && parts[0].len() <= 3
            && parts[1..].iter().all(|p| p.len() == 3);
        if is_thousands_grouping {
            return parts.concat();
        }
        if sep == ',' {
            return raw.replace(',', ".");
        }
    }

    raw.to_owned()
}

/// Extracts format placeholders (`{name}`, `{{var}}`, `%s`, `%d`, `${var}`) so translations never drop them.
#[must_use]
pub fn extract_placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let start = i;
            let double = i + 1 < bytes.len() && bytes[i + 1] == b'{';
            let close_seq = if double { "}}" } else { "}" };
            if let Some(rel) = text[i..].find(close_seq) {
                let end = i + rel + close_seq.len();
                let candidate = &text[start..end];
                if candidate.len() <= 48 && !candidate.contains('\n') {
                    out.push(candidate.to_owned());
                    i = end;
                    continue;
                }
            }
        } else if bytes[i] == b'%' && i + 1 < bytes.len() {
            let nxt = bytes[i + 1];
            if matches!(nxt, b's' | b'd' | b'f' | b'u' | b'i') {
                out.push(text[i..i + 2].to_owned());
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Extracts the second-bubble continuation clause after the ellipsis (`...` or `…`) from an
/// ellipsis-joined split-sentence translation (e.g. `"O zaman... gidip bir sürü alacağım!"` ->
/// `Some("Gidip bir sürü alacağım!")`). Returns `None` if no clean split marker is present.
#[must_use]
pub fn extract_continuation_tail(joined_translation: &str) -> Option<String> {
    let trimmed = joined_translation.trim();
    let split_pos = trimmed
        .rfind("...")
        .map(|i| i + 3)
        .or_else(|| trimmed.rfind('…').map(|i| i + '…'.len_utf8()))?;
    let tail = trimmed[split_pos..].trim_start_matches([' ', '\t', '.', '…', '-', '—']);
    let tail = tail.trim();
    if tail.is_empty() || !tail.chars().any(char::is_alphanumeric) {
        return None;
    }
    let mut chars = tail.chars();
    let first = chars.next()?;
    let cap_first = match first {
        'i' => "İ".to_owned(),
        'ı' => "I".to_owned(),
        other => other.to_uppercase().collect(),
    };
    Some(format!("{cap_first}{}", chars.as_str()))
}

/// Turkish-aware lowercase helper (`İ -> i`, `I -> ı`) for suffix-tolerant glossary comparison.
#[must_use]
pub fn turkish_lowercase(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out.nfc().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_all_turkish_diacritics_and_strips_think_blocks() {
        let raw = "<think>let me think about this</think>\n  Çağdaş İstanbul'da güneşli öğle şöleni, ılık ümitler!  \r\n";
        let norm = normalize_turkish_output(raw);
        assert_eq!(
            norm,
            "Çağdaş İstanbul'da güneşli öğle şöleni, ılık ümitler!"
        );
        assert_eq!(turkish_lowercase("İSTANBUL IŞIK"), "istanbul ışık");
    }

    #[test]
    fn extracts_numbers_and_placeholders_reliably() {
        assert_eq!(
            extract_numeric_tokens("Seviye 99, HP +1,250, %99.5"),
            vec!["99", "1250", "99.5"]
        );
        assert_eq!(
            extract_numeric_tokens("HP +1.250, %99,5, 10.000 altın, 1.250,75 TL"),
            vec!["1250", "99.5", "10000", "1250.75"]
        );
        assert_eq!(
            extract_placeholders("Merhaba {player}, seviye {{lvl}} (%d)"),
            vec!["{player}", "{{lvl}}", "%d"]
        );
    }

    #[test]
    fn normalizes_english_comic_all_caps_and_detects_silence_bubbles() {
        assert_eq!(
            prepare_source_for_translation("I\nSEE.", TranslationLanguage::English),
            "I see."
        );
        assert_eq!(
            prepare_source_for_translation("THEN\nI'LL...", TranslationLanguage::English),
            "Then I'll..."
        );
        assert_eq!(
            prepare_source_for_translation(
                "GO\nBUY A\nWHOLE\nBUNCH!",
                TranslationLanguage::English
            ),
            "Go buy a whole bunch!"
        );
        assert_eq!(
            prepare_source_for_translation("HP: 500\nMP: 200", TranslationLanguage::English),
            "HP: 500\nMP: 200"
        );
        assert!(is_punctuation_only_silence(":\n:"));
        assert!(is_punctuation_only_silence("......"));
        assert!(is_punctuation_only_silence("…"));
        assert!(!is_punctuation_only_silence("I see."));
        assert!(!is_punctuation_only_silence("GO!"));
        assert_eq!(
            extract_continuation_tail("O zaman... gidip bir sürü alacağım!"),
            Some("Gidip bir sürü alacağım!".to_owned())
        );
        assert_eq!(
            extract_continuation_tail("O zaman… ileri git!"),
            Some("İleri git!".to_owned())
        );
        assert_eq!(extract_continuation_tail("No ellipsis here"), None);
    }

    #[test]
    fn preserves_honorific_hyphen_and_filters_credits_and_embedded_ocr_zero() {
        assert_eq!(
            prepare_source_for_translation("KIMIYA-\nKUN.", TranslationLanguage::English),
            "Kimiya-kun."
        );
        assert!(is_credits_url_or_noise("Ko-fi.com/tomoshibi"));
        assert!(is_credits_url_or_noise("Paypal.me/tomoshibiscan"));
        assert!(is_credits_url_or_noise("T"));
        assert!(!is_credits_url_or_noise("I WANT TO WEAR A CUTE COSTUME"));
        assert!(extract_numeric_tokens("THAT'S SO0O CUTE!").is_empty());
        assert_eq!(extract_numeric_tokens("7 DAYS TO GO"), vec!["7"]);
    }
}
