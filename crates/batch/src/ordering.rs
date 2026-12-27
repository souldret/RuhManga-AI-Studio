//! Deterministic Unicode natural page sorting and explicit chapter chronology parsing.
//!
//! Chapter numbers are NEVER compared as floating-point values: `10.5` and `10.10` keep
//! distinct numeric keys (`major`, fractional digit sequence) compared as arbitrary-length
//! decimal strings, and chapter order is stored separately from display labels.

use std::cmp::Ordering;

use unicode_normalization::UnicodeNormalization;

/// Compares two strings using natural numeric ordering with Unicode NFC normalization.
///
/// - Digit runs are compared by numeric magnitude using trimmed-length + lexicographic
///   comparison, so arbitrarily long digit sequences never overflow.
/// - Leading zeros are preserved as distinct file identities and resolved by a deterministic
///   tie-break (`1.png` vs `01.png` vs `001.png`).
/// - Non-digit segments compare case-insensitively (Unicode lowercase), with raw string
///   comparison as final deterministic tie-break.
#[must_use]
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let na: String = a.nfc().collect();
    let nb: String = b.nfc().collect();
    let primary = compare_natural_casefolded(&na, &nb);
    if primary == Ordering::Equal {
        na.cmp(&nb)
    } else {
        primary
    }
}

fn compare_natural_casefolded(a: &str, b: &str) -> Ordering {
    let mut ia = a.char_indices().peekable();
    let mut ib = b.char_indices().peekable();
    while ia.peek().is_some() && ib.peek().is_some() {
        let (a_idx, a_ch) = match ia.peek() {
            Some(&(idx, ch)) => (idx, ch),
            None => break,
        };
        let (b_idx, b_ch) = match ib.peek() {
            Some(&(idx, ch)) => (idx, ch),
            None => break,
        };
        if a_ch.is_ascii_digit() && b_ch.is_ascii_digit() {
            let a_digits = take_ascii_digits(a, a_idx, &mut ia);
            let b_digits = take_ascii_digits(b, b_idx, &mut ib);
            let ord = compare_digit_runs(&a_digits, &b_digits);
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let a_low = a_ch.to_lowercase().collect::<String>();
            let b_low = b_ch.to_lowercase().collect::<String>();
            let ord = a_low.cmp(&b_low);
            if ord != Ordering::Equal {
                return ord;
            }
            ia.next();
            ib.next();
        }
    }
    match (ia.peek().is_some(), ib.peek().is_some()) {
        (false, false) => Ordering::Equal,
        (false, true) => Ordering::Less,
        (true, false) => Ordering::Greater,
        (true, true) => Ordering::Equal,
    }
}

fn take_ascii_digits<'a>(
    src: &'a str,
    start: usize,
    iter: &mut std::iter::Peekable<std::str::CharIndices<'a>>,
) -> String {
    let mut end = start;
    while let Some(&(idx, ch)) = iter.peek() {
        if ch.is_ascii_digit() {
            end = idx + ch.len_utf8();
            iter.next();
        } else {
            break;
        }
    }
    src[start..end].to_owned()
}

fn compare_digit_runs(a: &str, b: &str) -> Ordering {
    let a_trim = a.trim_start_matches('0');
    let b_trim = b.trim_start_matches('0');
    let a_sig = if a_trim.is_empty() { "0" } else { a_trim };
    let b_sig = if b_trim.is_empty() { "0" } else { b_trim };
    a_sig
        .len()
        .cmp(&b_sig.len())
        .then_with(|| a_sig.cmp(b_sig))
        .then_with(|| a.len().cmp(&b.len()))
        .then_with(|| a.cmp(b))
}

/// Sorts a slice of strings using [`natural_cmp`].
#[must_use]
pub fn sorted_naturally(items: &[String]) -> Vec<String> {
    let mut out = items.to_vec();
    out.sort_by(|a, b| natural_cmp(a, b));
    out
}

/// Major/minor chapter number with arbitrary-length decimal digits (no float conversion).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChapterNumberKey {
    pub major: String,
    pub minor: Option<String>,
}

impl ChapterNumberKey {
    fn compare(&self, other: &Self) -> Ordering {
        compare_unsigned_decimal(&self.major, &other.major).then_with(|| {
            match (&self.minor, &other.minor) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (Some(a), Some(b)) => {
                    compare_unsigned_decimal(a, b).then_with(|| a.len().cmp(&b.len()))
                }
            }
        })
    }
}

fn compare_unsigned_decimal(a: &str, b: &str) -> Ordering {
    let at = a.trim_start_matches('0');
    let bt = b.trim_start_matches('0');
    let a_sig = if at.is_empty() { "0" } else { at };
    let b_sig = if bt.is_empty() { "0" } else { bt };
    a_sig.len().cmp(&b_sig.len()).then_with(|| a_sig.cmp(b_sig))
}

/// Explicit chapter sort key separating chronology from display label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChapterSortKey {
    /// Prologue / intro labels sort before numbered chapters.
    Prologue,
    /// Numeric chapter labels (`1`, `10.5`, `10.10`).
    Numbered(ChapterNumberKey),
    /// Extra / Side Story / Special Chapter labels sort after numbered chapters.
    Special {
        rank: u8,
        tail: Option<ChapterNumberKey>,
    },
    /// Completely unnumbered labels sort last deterministically by natural label order.
    Unnumbered,
}

impl ChapterSortKey {
    fn compare(&self, other: &Self) -> Ordering {
        let class = |k: &Self| match k {
            Self::Prologue => 0u8,
            Self::Numbered(_) => 1,
            Self::Special { .. } => 2,
            Self::Unnumbered => 3,
        };
        class(self)
            .cmp(&class(other))
            .then_with(|| match (self, other) {
                (Self::Numbered(a), Self::Numbered(b)) => a.compare(b),
                (Self::Special { rank: ra, tail: ta }, Self::Special { rank: rb, tail: tb }) => {
                    ra.cmp(rb).then_with(|| match (ta, tb) {
                        (Some(a), Some(b)) => a.compare(b),
                        (None, Some(_)) => Ordering::Less,
                        (Some(_), None) => Ordering::Greater,
                        (None, None) => Ordering::Equal,
                    })
                }
                _ => Ordering::Equal,
            })
    }
}

/// Parsed chapter label preserving the display label and chronology separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedChapterLabel {
    pub display: String,
    pub key: ChapterSortKey,
}

/// Parses a chapter label/folder name into a display label and explicit chronology key.
#[must_use]
pub fn parse_chapter_label(raw: &str) -> ParsedChapterLabel {
    let display = raw.trim().to_owned();
    let lower = display.to_lowercase();

    if lower.contains("prologue") || lower.contains("önsöz") || lower.contains("onsuz") {
        return ParsedChapterLabel {
            display,
            key: ChapterSortKey::Prologue,
        };
    }

    let special_rank = if lower.contains("side story") || lower.contains("yan hik") {
        Some(10u8)
    } else if lower.contains("extra") || lower.contains("bonus") {
        Some(20u8)
    } else if lower.contains("special") || lower.contains("özel") {
        Some(30u8)
    } else {
        None
    };

    let number = extract_first_chapter_number(&display);

    if let Some(rank) = special_rank {
        // Extract trailing number after the special keyword if present (e.g. `Extra 1`).
        let tail = extract_last_number(&display);
        return ParsedChapterLabel {
            display,
            key: ChapterSortKey::Special { rank, tail },
        };
    }

    if let Some(number) = number {
        return ParsedChapterLabel {
            display,
            key: ChapterSortKey::Numbered(number),
        };
    }

    ParsedChapterLabel {
        display,
        key: ChapterSortKey::Unnumbered,
    }
}

fn extract_first_chapter_number(label: &str) -> Option<ChapterNumberKey> {
    let bytes = label.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx].is_ascii_digit() {
            let start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
            let major = label[start..idx].to_owned();
            let mut minor = None;
            if idx < bytes.len() && bytes[idx] == b'.' {
                idx += 1;
                let frac_start = idx;
                while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                    idx += 1;
                }
                if idx > frac_start {
                    minor = Some(label[frac_start..idx].to_owned());
                }
            }
            return Some(ChapterNumberKey { major, minor });
        }
        idx += 1;
    }
    None
}

fn extract_last_number(label: &str) -> Option<ChapterNumberKey> {
    let bytes = label.as_bytes();
    let mut last: Option<(usize, usize)> = None;
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx].is_ascii_digit() {
            let start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
            last = Some((start, idx));
        } else {
            idx += 1;
        }
    }
    let (start, end) = last?;
    Some(ChapterNumberKey {
        major: label[start..end].to_owned(),
        minor: None,
    })
}

/// Compares two chapter labels using display labels as deterministic tie-break.
#[must_use]
pub fn chapter_label_cmp(a: &str, b: &str) -> Ordering {
    let pa = parse_chapter_label(a);
    let pb = parse_chapter_label(b);
    pa.key
        .compare(&pb.key)
        .then_with(|| natural_cmp(&pa.display, &pb.display))
}

/// Assigns explicit integer chronological orders (step 100) from labels without mutating labels.
#[must_use]
pub fn assign_chronological_orders(labels: &[String]) -> Vec<i64> {
    let mut indexed: Vec<(usize, &String)> = labels.iter().enumerate().collect();
    indexed.sort_by(|(_, a), (_, b)| chapter_label_cmp(a, b));
    let mut orders = vec![0i64; labels.len()];
    for (pos, (orig_idx, _)) in indexed.into_iter().enumerate() {
        orders[orig_idx] = (pos as i64 + 1) * 100;
    }
    orders
}

/// Detects ambiguous `part N` style filenames (`chapter_15_part_1.zip`, `chapter_15_part_2.zip`).
/// Such files must NOT be silently treated as independent chapters.
#[must_use]
pub fn detect_ambiguous_part_name(name: &str) -> Option<(String, u32)> {
    let stem = strip_known_extension(name);
    let lower = stem.to_lowercase();
    for marker in ["_part_", "-part-", " part ", "_part", "-part"] {
        if let Some(pos) = lower.rfind(marker) {
            let tail = stem[pos + marker.len()..].trim();
            let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty()
                && digits.len() == tail.len()
                && let Ok(part) = digits.parse::<u32>()
            {
                let mut base = stem[..pos].trim().to_owned();
                if base.is_empty() {
                    base = stem.to_owned();
                }
                let base = base.trim_end_matches(['_', '-', ' ']).to_owned();
                return Some((base, part));
            }
        }
    }
    None
}

fn strip_known_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for ext in [".zip", ".cbz", ".png", ".jpg", ".jpeg", ".webp"] {
        if lower.ends_with(ext) {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// Sanitizes a label into a Windows-safe folder/file base name (Unicode preserved).
#[must_use]
pub fn sanitize_label_for_filename(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['.', ' ']);
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        let forbidden =
            matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control();
        if forbidden {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let out = out.trim_matches(['.', ' ', '_']).to_owned();
    if out.is_empty() || is_reserved_windows_name(&out) {
        fallback.to_owned()
    } else {
        out
    }
}

/// Checks Windows reserved device names (case-insensitive, including extensions and COM0/LPT0 forms).
#[must_use]
pub fn is_reserved_windows_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = base.as_bytes();
    if bytes.len() == 4 && (bytes.starts_with(b"COM") || bytes.starts_with(b"LPT")) {
        let d = bytes[3];
        if d.is_ascii_digit() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sorting_orders_numbers_and_preserves_distinct_leading_zero_files() {
        let mut names = vec![
            "10.png".to_owned(),
            "2.png".to_owned(),
            "1.png".to_owned(),
            "001.png".to_owned(),
            "01.png".to_owned(),
            "11.png".to_owned(),
            "3.png".to_owned(),
            "page_10.jpg".to_owned(),
            "page_2.jpg".to_owned(),
            "page_1.jpg".to_owned(),
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        let lower: Vec<String> = names.iter().map(|s| s.to_lowercase()).collect();
        let idx = |needle: &str| lower.iter().position(|s| s == needle).unwrap_or(999);
        assert!(idx("1.png") < idx("01.png"));
        assert!(idx("01.png") < idx("001.png"));
        assert!(idx("001.png") < idx("2.png"));
        assert!(idx("2.png") < idx("3.png"));
        assert!(idx("3.png") < idx("10.png"));
        assert!(idx("10.png") < idx("11.png"));
        // All six distinct identity strings survive sorting.
        assert_eq!(names.len(), 10);
        let page_order: Vec<&String> = names.iter().filter(|n| n.starts_with("page_")).collect();
        assert_eq!(page_order, vec!["page_1.jpg", "page_2.jpg", "page_10.jpg"]);
    }

    #[test]
    fn natural_sorting_handles_huge_digits_unicode_and_turkish() {
        let huge_a = format!("{}.png", "9".repeat(80));
        let huge_b = format!("{}0.png", "9".repeat(80));
        assert_eq!(natural_cmp(&huge_a, &huge_b), Ordering::Less);
        assert_eq!(natural_cmp("Çilek.png", "çilek.png"), Ordering::Less);
        assert_ne!(natural_cmp("İstanbul.png", "istanbul.png"), Ordering::Equal);
        let mut turkish = [
            "şeftali.png".to_owned(),
            "çilek.png".to_owned(),
            "armut.png".to_owned(),
        ];
        turkish.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(turkish[0], "armut.png");
    }

    #[test]
    fn chapter_chronology_separates_display_from_order_and_handles_decimals() {
        let labels = vec![
            "11".to_owned(),
            "10.10".to_owned(),
            "Extra 1".to_owned(),
            "1".to_owned(),
            "10.5".to_owned(),
            "2".to_owned(),
            "Prologue".to_owned(),
            "Side Story".to_owned(),
            "Special Chapter".to_owned(),
            "10".to_owned(),
        ];
        let mut sorted = labels.clone();
        sorted.sort_by(|a, b| chapter_label_cmp(a, b));
        assert_eq!(
            sorted,
            vec![
                "Prologue",
                "1",
                "2",
                "10",
                "10.5",
                "10.10",
                "11",
                "Side Story",
                "Extra 1",
                "Special Chapter",
            ]
        );
        let orders = assign_chronological_orders(&labels);
        let order_of = |label: &str| orders[labels.iter().position(|l| l == label).unwrap_or(0)];
        assert!(order_of("10.5") < order_of("10.10"));
        assert!(order_of("10.10") < order_of("11"));
        assert!(order_of("Prologue") < order_of("1"));
        assert_ne!(order_of("10.5"), order_of("10.10"));
    }

    #[test]
    fn ambiguous_part_names_are_detected() {
        assert_eq!(
            detect_ambiguous_part_name("chapter_15_part_1.zip"),
            Some(("chapter_15".to_owned(), 1))
        );
        assert_eq!(
            detect_ambiguous_part_name("chapter_15_part_2.cbz"),
            Some(("chapter_15".to_owned(), 2))
        );
        assert_eq!(detect_ambiguous_part_name("Chapter 101"), None);
    }

    #[test]
    fn windows_reserved_names_and_sanitization() {
        assert!(is_reserved_windows_name("CON"));
        assert!(is_reserved_windows_name("con.png"));
        assert!(is_reserved_windows_name("COM1.txt"));
        assert!(!is_reserved_windows_name("COM10"));
        assert_eq!(
            sanitize_label_for_filename("Chapter: 101?", "Chapter"),
            "Chapter_ 101"
        );
        assert_eq!(sanitize_label_for_filename(".. ", "Chapter"), "Chapter");
    }
}
