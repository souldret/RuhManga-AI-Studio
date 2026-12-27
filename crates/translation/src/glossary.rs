//! Local JSON glossary management with CJK/Latin longest-match lookup, conflict detection,
//! and Turkish agglutinative suffix-aware locked-terminology validation.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::config::TranslationLanguage;
use crate::error::{TranslationError, TranslationResultError};
use crate::normalization::turkish_lowercase;

/// Current glossary JSON schema version.
pub const GLOSSARY_SCHEMA_VERSION: u32 = 1;

/// Semantic category of a glossary entry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryTermType {
    Character,
    Title,
    Organization,
    Place,
    Skill,
    Item,
    Rank,
    CultivationLevel,
    SystemTerm,
    #[default]
    CustomPhrase,
}

/// Single terminology mapping owned by the user / series.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryEntry {
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub language: Option<TranslationLanguage>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default, rename = "type")]
    pub term_type: GlossaryTermType,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub context_note: Option<String>,
}

/// Versioned local glossary document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glossary {
    pub schema_version: u32,
    pub series_id: String,
    pub entries: Vec<GlossaryEntry>,
}

/// Validation warnings detected when loading a glossary (duplicates, conflicting targets).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlossaryDiagnostics {
    pub duplicate_count: usize,
    pub conflicting_sources: Vec<String>,
}

impl Glossary {
    /// Creates an empty glossary for a series.
    #[must_use]
    pub fn empty(series_id: impl Into<String>) -> Self {
        Self {
            schema_version: GLOSSARY_SCHEMA_VERSION,
            series_id: series_id.into(),
            entries: Vec::new(),
        }
    }

    /// Loads and validates a glossary JSON file from disk.
    pub fn from_file(path: &Path) -> TranslationResultError<(Self, GlossaryDiagnostics)> {
        let raw = std::fs::read_to_string(path).map_err(|err| TranslationError::io(path, err))?;
        Self::from_json_str(&raw)
    }

    /// Parses and validates a glossary JSON string, detecting duplicates and conflicting targets.
    pub fn from_json_str(raw: &str) -> TranslationResultError<(Self, GlossaryDiagnostics)> {
        let mut parsed: Self =
            serde_json::from_str(raw).map_err(|err| TranslationError::Glossary {
                detail: format!("failed to parse glossary JSON: {err}"),
            })?;
        if parsed.schema_version != GLOSSARY_SCHEMA_VERSION {
            return Err(TranslationError::Glossary {
                detail: format!(
                    "unsupported glossary schema_version `{}` (expected {})",
                    parsed.schema_version, GLOSSARY_SCHEMA_VERSION
                ),
            });
        }
        let diag = parsed.normalize_and_validate()?;
        Ok((parsed, diag))
    }

    /// Normalizes entries to NFC, checks empty entries, and reports duplicates/conflicts.
    pub fn normalize_and_validate(&mut self) -> TranslationResultError<GlossaryDiagnostics> {
        let mut seen_exact: HashSet<(String, Option<TranslationLanguage>, String)> = HashSet::new();
        let mut source_to_targets: HashMap<(String, Option<TranslationLanguage>), HashSet<String>> =
            HashMap::new();
        let mut diag = GlossaryDiagnostics::default();
        let mut deduped = Vec::with_capacity(self.entries.len());

        for entry in &self.entries {
            let src: String = entry.source.trim().nfc().collect();
            let tgt: String = entry.target.trim().nfc().collect();
            if src.is_empty() || tgt.is_empty() {
                return Err(TranslationError::Glossary {
                    detail: "glossary entry cannot have empty `source` or `target`".to_owned(),
                });
            }
            let norm_key = if entry.case_sensitive {
                src.clone()
            } else {
                src.to_lowercase()
            };
            let exact_sig = (norm_key.clone(), entry.language, tgt.clone());
            if !seen_exact.insert(exact_sig) {
                diag.duplicate_count += 1;
                continue;
            }
            source_to_targets
                .entry((norm_key, entry.language))
                .or_default()
                .insert(tgt.clone());
            let mut normalized = entry.clone();
            normalized.source = src;
            normalized.target = tgt;
            deduped.push(normalized);
        }

        for ((src, _), targets) in source_to_targets {
            if targets.len() > 1 {
                diag.conflicting_sources.push(src);
            }
        }
        diag.conflicting_sources.sort();
        self.entries = deduped;
        Ok(diag)
    }

    /// Computes a deterministic SHA-256 identity hash over all glossary entries (for cache keying).
    #[must_use]
    pub fn identity_sha256(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.series_id.as_bytes());
        hasher.update(b"\n");
        let mut sorted = self.entries.clone();
        sorted.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
        });
        for e in &sorted {
            hasher.update(e.source.as_bytes());
            hasher.update(b"=>");
            hasher.update(e.target.as_bytes());
            hasher.update(if e.locked { b"|L|" } else { b"|U|" });
            if let Some(lang) = e.language {
                hasher.update(lang.as_str().as_bytes());
            }
            hasher.update(b"\n");
        }
        ruhmanga_models::bytes_to_lower_hex(&hasher.finalize())
    }

    /// Selects ONLY the relevant glossary entries matching `source_text` (or optional context),
    /// sorted longest-match-first, without forcing ASCII word boundaries on CJK scripts!
    #[must_use]
    pub fn match_relevant(
        &self,
        source_text: &str,
        source_lang: TranslationLanguage,
        max_entries: usize,
    ) -> Vec<GlossaryEntry> {
        let src_nfc: String = source_text.nfc().collect();
        let src_lower = src_nfc.to_lowercase();

        let mut candidates: Vec<&GlossaryEntry> = self
            .entries
            .iter()
            .filter(|e| match e.language {
                Some(el) if source_lang != TranslationLanguage::Auto => {
                    el == source_lang
                        || (matches!(
                            el,
                            TranslationLanguage::ChineseSimplified
                                | TranslationLanguage::ChineseTraditional
                        ) && matches!(
                            source_lang,
                            TranslationLanguage::ChineseSimplified
                                | TranslationLanguage::ChineseTraditional
                        ))
                }
                _ => true,
            })
            .filter(|e| term_matches_source(&src_nfc, &src_lower, e))
            .collect();

        // Prefer longest source phrase first, then locked terms, then deterministic order.
        candidates.sort_by(|a, b| {
            b.source
                .chars()
                .count()
                .cmp(&a.source.chars().count())
                .then_with(|| b.locked.cmp(&a.locked))
                .then_with(|| a.source.cmp(&b.source))
        });

        let mut selected = Vec::new();
        let mut covered_sources: Vec<String> = Vec::new();
        for entry in candidates {
            if selected.len() >= max_entries {
                break;
            }
            // Skip shorter sub-terms already subsumed by a longer matched phrase unless locked.
            let is_subsumed = !entry.locked
                && covered_sources
                    .iter()
                    .any(|longer| longer.contains(&entry.source));
            if !is_subsumed {
                covered_sources.push(entry.source.clone());
                selected.push(entry.clone());
            }
        }
        selected
    }
}

/// Checks whether a glossary source term matches `source_text`.
///
/// For CJK/Hangul phrases, uses substring matching (since Japanese and Chinese do not use
/// ASCII spaces between words). For pure ASCII Latin phrases, enforces word boundaries so
/// `"Ki"` does not falsely match `"King"`.
fn term_matches_source(src_nfc: &str, src_lower: &str, entry: &GlossaryEntry) -> bool {
    let is_ascii_latin = entry
        .source
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || c == '-' || c == '\'');

    let haystack = if entry.case_sensitive {
        src_nfc
    } else {
        src_lower
    };
    let needle = if entry.case_sensitive {
        entry.source.clone()
    } else {
        entry.source.to_lowercase()
    };

    if !is_ascii_latin {
        return haystack.contains(&needle);
    }

    // ASCII Latin word-boundary match.
    let mut start = 0usize;
    while let Some(pos) = haystack[start..].find(&needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let left_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
        if start >= haystack.len() {
            break;
        }
    }
    false
}

/// Checks whether a locked Turkish target term appears in `translated_text`, properly tolerating
/// Turkish agglutinative suffixes and apostrophe inflections (`Göksel İblis'in`, `Göksel İblis'e`,
/// `Murim İttifakı'na`, `kılıcıyla`, consonant softening `k->ğ`, `p->b`, `t->d`, `ç->c`).
#[must_use]
pub fn turkish_term_present(translated_text: &str, expected_target: &str) -> bool {
    let hay = turkish_lowercase(translated_text);
    let needle = turkish_lowercase(expected_target.trim());
    if needle.is_empty() {
        return true;
    }

    if contains_with_turkish_boundary(&hay, &needle) {
        return true;
    }

    // Handle Turkish final-stop consonant lenition (e.g., `İttifak` -> `İttifağı`, `Kılıç` -> `Kılıcı`,
    // `Kitap` -> `Kitabı`, `Kurt` -> `Kurdu`) when term length >= 4 chars.
    let chars: Vec<char> = needle.chars().collect();
    if chars.len() >= 4 {
        let softened_last = match chars.last().copied() {
            Some('k') => Some('ğ'),
            Some('p') => Some('b'),
            Some('t') => Some('d'),
            Some('ç') => Some('c'),
            _ => None,
        };
        if let Some(rep) = softened_last {
            let mut stem: String = chars[..chars.len() - 1].iter().collect();
            stem.push(rep);
            if contains_with_turkish_boundary(&hay, &stem) {
                return true;
            }
        }
    }
    false
}

fn contains_with_turkish_boundary(hay: &str, stem: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = hay[start..].find(stem) {
        let abs = start + pos;
        let end = abs + stem.len();
        let left_ok = abs == 0
            || !hay[..abs]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        // Right boundary allows apostrophe, punctuation, whitespace, OR Turkish agglutinative suffix letters!
        let right_ok = end == hay.len()
            || hay[end..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_ascii_digit());
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
        if start >= hay.len() {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_cjk_without_spaces_and_validates_turkish_inflections()
    -> Result<(), Box<dyn std::error::Error>> {
        let json = r#"{
            "schema_version": 1,
            "series_id": "murim-test",
            "entries": [
                {"source": "天魔", "target": "Göksel İblis", "language": "chinese_traditional", "locked": true, "type": "title"},
                {"source": "무림맹", "target": "Murim İttifakı", "language": "korean", "locked": true, "type": "organization"},
                {"source": "Heavenly Demon", "target": "Göksel İblis", "language": "english", "locked": true, "type": "title"},
                {"source": "Ki", "target": "İç Enerji", "language": "english", "locked": false, "type": "system_term"}
            ]
        }"#;
        let (glossary, diag) = Glossary::from_json_str(json)?;
        assert_eq!(diag.duplicate_count, 0);
        assert!(diag.conflicting_sources.is_empty());

        // CJK match without spaces:
        let m_zh =
            glossary.match_relevant("天魔降臨了！", TranslationLanguage::ChineseTraditional, 8);
        assert_eq!(m_zh.len(), 1);
        assert_eq!(m_zh[0].target, "Göksel İblis");

        // Korean match:
        let m_ko = glossary.match_relevant("무림맹의 명령이다!", TranslationLanguage::Korean, 8);
        assert_eq!(m_ko.len(), 1);

        // English word boundary ("King" must NOT match "Ki"):
        let m_en = glossary.match_relevant(
            "The King bowed to the Heavenly Demon.",
            TranslationLanguage::English,
            8,
        );
        assert_eq!(m_en.len(), 1);
        assert_eq!(m_en[0].source, "Heavenly Demon");

        // Turkish agglutinative suffixes & consonant softening:
        assert!(turkish_term_present(
            "Göksel İblis'in emriyle geldik!",
            "Göksel İblis"
        ));
        assert!(turkish_term_present(
            "Murim İttifakı'na ihanet ettin.",
            "Murim İttifakı"
        ));
        assert!(turkish_term_present("Kutsal Kılıcı çekti.", "Kutsal Kılıç"));
        assert!(!turkish_term_present(
            "Karanlık Lord geldi.",
            "Göksel İblis"
        ));
        Ok(())
    }
}
