//! Safe Turkish Unicode NFC normalization, defensive `<think>` block stripping,
//! and numeric/placeholder extraction utilities.

use unicode_normalization::UnicodeNormalization;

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
    let mut nums = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || ((ch == '.' || ch == ',') && !current.is_empty()) {
            current.push(ch);
        } else if !current.is_empty() {
            let trimmed = current.trim_end_matches(['.', ',']);
            if !trimmed.is_empty() {
                nums.push(canonicalize_numeric_token(trimmed));
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        let trimmed = current.trim_end_matches(['.', ',']);
        if !trimmed.is_empty() {
            nums.push(canonicalize_numeric_token(trimmed));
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
}
