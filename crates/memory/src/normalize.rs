//! Unicode-aware normalization, Turkish locale case-folding (`i↔İ`, `ı↔I`),
//! multilingual term/alias matching (CJK, Korean, Latin, Turkish suffixes),
//! conservative fuzzy similarity, and formula-injection-safe CSV utilities.

use std::collections::HashSet;

use ruhmanga_translation::{turkish_lowercase, turkish_term_present};
use unicode_normalization::UnicodeNormalization;

/// Normalizes text to Unicode NFC, collapses whitespace, and applies Turkish-safe lowercase
/// (`İ -> i`, `I -> ı`) for reliable cross-script & Turkish search keys.
#[must_use]
pub fn normalize_search_key(input: &str, case_sensitive: bool) -> String {
    let nfc: String = input.trim().nfc().collect();
    let collapsed = collapse_whitespace(&nfc);
    if case_sensitive {
        collapsed
    } else {
        turkish_lowercase(&collapsed)
    }
}

#[must_use]
pub fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[must_use]
pub fn contains_cjk_or_hangul(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        (0x3040..=0x30FF).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0x4E00..=0x9FFF).contains(&cp)
            || (0xAC00..=0xD7AF).contains(&cp)
            || (0x1100..=0x11FF).contains(&cp)
    })
}

/// Checks whether `term` appears in `haystack`, handling:
/// - CJK / Japanese / Korean direct NFC substring matching (no Latin space assumptions!)
/// - Latin / Turkish word-boundary & apostrophe/suffix matching (`Göksel İblis'in`, `Jin-Woo`)
#[must_use]
pub fn text_matches_term(haystack: &str, term: &str, case_sensitive: bool) -> bool {
    let hay_nfc: String = haystack.nfc().collect();
    let term_nfc: String = term.trim().nfc().collect();
    if term_nfc.is_empty() || hay_nfc.is_empty() {
        return false;
    }

    if contains_cjk_or_hangul(&term_nfc) {
        return hay_nfc.contains(&term_nfc);
    }

    if !case_sensitive && turkish_term_present(&hay_nfc, &term_nfc) {
        return true;
    }

    let hay_cmp = if case_sensitive {
        hay_nfc
    } else {
        turkish_lowercase(&hay_nfc)
    };
    let term_cmp = if case_sensitive {
        term_nfc
    } else {
        turkish_lowercase(&term_nfc)
    };

    let mut search_start = 0usize;
    while let Some(rel) = hay_cmp[search_start..].find(&term_cmp) {
        let start = search_start + rel;
        let end = start + term_cmp.len();
        let left_ok = hay_cmp[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let right_ok = hay_cmp[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() || c == '\'' || c == '\u{2019}');
        if left_ok && right_ok {
            return true;
        }
        search_start = start + term_cmp.len().max(1);
    }
    false
}

/// Computes a conservative fuzzy similarity score in `[0.0, 1.0]` combining character trigrams
/// (or bigrams for CJK) and normalized Levenshtein distance.
/// Short strings (`<= 6` chars) require near-exact similarity to avoid false TM matches!
#[must_use]
pub fn conservative_fuzzy_similarity(a: &str, b: &str) -> f64 {
    let na = normalize_search_key(a, false);
    let nb = normalize_search_key(b, false);
    if na.is_empty() || nb.is_empty() {
        return 0.0;
    }
    if na == nb {
        return 1.0;
    }
    let ca: Vec<char> = na.chars().collect();
    let cb: Vec<char> = nb.chars().collect();
    let max_len = ca.len().max(cb.len());
    let min_len = ca.len().min(cb.len());

    // Reject wild length ratios early.
    if (min_len as f64) / (max_len as f64) < 0.5 {
        return 0.0;
    }

    let dist = levenshtein_chars(&ca, &cb);
    let edit_sim = 1.0 - (dist as f64) / (max_len as f64);

    // For short utterances (e.g. "정말?", "Wait!"), forbid loose fuzzy matches!
    if max_len <= 6 {
        return if dist <= 1 && max_len >= 4 {
            edit_sim
        } else {
            0.0
        };
    }

    let n = if contains_cjk_or_hangul(&na) { 2 } else { 3 };
    let ga = char_ngrams(&ca, n);
    let gb = char_ngrams(&cb, n);
    let inter = ga.intersection(&gb).count();
    let union = ga.union(&gb).count().max(1);
    let jaccard = (inter as f64) / (union as f64);

    0.55 * edit_sim + 0.45 * jaccard
}

fn char_ngrams(chars: &[char], n: usize) -> HashSet<String> {
    if chars.len() < n {
        let mut s = HashSet::new();
        s.insert(chars.iter().collect());
        return s;
    }
    chars
        .windows(n)
        .map(|w| w.iter().collect::<String>())
        .collect()
}

fn levenshtein_chars(a: &[char], b: &[char]) -> usize {
    let m = a.len();
    let n = b.len();
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Escapes a CSV cell safely and neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`).
#[must_use]
pub fn escape_csv_cell(raw: &str) -> String {
    let trimmed_start = raw.trim_start();
    let neutralized = if trimmed_start.starts_with(['=', '+', '-', '@']) {
        format!("'{raw}")
    } else {
        raw.to_owned()
    };
    if neutralized.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

/// Parses RFC-4180 UTF-8 CSV rows (handling quoted commas, doubled quotes, and CRLF).
pub fn parse_csv_rows(input: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    let _ = chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                '"' if field.is_empty() => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        let _ = chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|s| !s.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|s| !s.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                _ => field.push(c),
            }
        }
    }
    if in_quotes {
        return Err("unterminated quoted CSV field".to_owned());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|s| !s.trim().is_empty()) {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Generates a deterministic-prefix collision-free ID using timestamp + atomic counter.
#[must_use]
pub fn next_entity_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    format!("{prefix}-{}-{seq:04}", ruhmanga_storage::now_unix_ms())
}
