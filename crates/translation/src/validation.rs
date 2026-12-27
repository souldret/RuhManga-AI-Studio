//! Strict structured JSON batch response parser and ID-mapping validator.
//!
//! Guarantees 100% deterministic region-ID mapping: rejects unknown IDs, duplicate IDs,
//! missing IDs, empty outputs, and corrupted JSON without ever guessing order-based fallbacks.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::error::{TranslationError, TranslationResultError};
use crate::normalization::normalize_turkish_output;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchTranslationEnvelope {
    translations: Vec<BatchTranslationItem>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchTranslationItem {
    id: String,
    text: String,
}

/// Validated region-ID -> normalized Turkish translation mapping from a structured batch call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedBatchOutput {
    pub translations: HashMap<String, String>,
    pub missing_ids: Vec<String>,
    pub duplicate_ids: Vec<String>,
    pub unknown_ids: Vec<String>,
    pub empty_ids: Vec<String>,
}

impl ValidatedBatchOutput {
    /// Returns `true` only if every expected ID was matched uniquely with non-empty text and zero anomalies.
    #[must_use]
    pub fn is_complete_and_exact(&self) -> bool {
        self.missing_ids.is_empty()
            && self.duplicate_ids.is_empty()
            && self.unknown_ids.is_empty()
            && self.empty_ids.is_empty()
    }
}

/// Safely extracts a JSON object payload from raw LLM text, stripping at most one enclosing
/// Markdown ` ```json ... ``` ` code fence if present. Never attempts heuristic repair on broken JSON.
#[must_use]
pub fn strip_single_markdown_json_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```JSON"))
        .or_else(|| trimmed.strip_prefix("```"))
        && let Some(inner) = rest.strip_suffix("```")
    {
        return inner.trim();
    }
    trimmed
}

/// Parses and validates a structured batch JSON response against `expected_ids`.
///
/// Rules:
/// - Rejects invalid JSON or unknown top-level/item fields (`deny_unknown_fields`).
/// - Rejects unknown IDs (never maps unknown IDs by array position!).
/// - Flags duplicate IDs (never silently overwrites).
/// - Reports missing IDs and empty translation IDs so the caller can fall back to single-region mode.
pub fn parse_and_validate_batch_response(
    raw_response: &str,
    expected_ids: &[String],
) -> TranslationResultError<ValidatedBatchOutput> {
    let cleaned = normalize_turkish_output(raw_response);
    let json_slice = strip_single_markdown_json_fence(&cleaned);
    if json_slice.len() > 256 * 1024 {
        return Err(TranslationError::InvalidStructuredOutput {
            detail: format!(
                "structured response exceeds 256 KiB safety cap ({} bytes)",
                json_slice.len()
            ),
        });
    }

    let envelope: BatchTranslationEnvelope = serde_json::from_str(json_slice).map_err(|err| {
        TranslationError::InvalidStructuredOutput {
            detail: format!("failed to parse structured translation JSON: {err}"),
        }
    })?;

    let expected_set: HashSet<&str> = expected_ids.iter().map(String::as_str).collect();
    let mut translations = HashMap::with_capacity(expected_ids.len());
    let mut duplicate_ids = Vec::new();
    let mut unknown_ids = Vec::new();
    let mut empty_ids = Vec::new();

    for item in envelope.translations {
        let id = item.id.trim().to_owned();
        if !expected_set.contains(id.as_str()) {
            unknown_ids.push(id);
            continue;
        }
        if translations.contains_key(&id) {
            duplicate_ids.push(id);
            continue;
        }
        let text = normalize_turkish_output(&item.text);
        if text.is_empty() {
            empty_ids.push(id);
            continue;
        }
        translations.insert(id, text);
    }

    let mut missing_ids = Vec::new();
    for exp in expected_ids {
        if !translations.contains_key(exp) && !empty_ids.contains(exp) {
            missing_ids.push(exp.clone());
        }
    }

    if !unknown_ids.is_empty() || !duplicate_ids.is_empty() {
        return Err(TranslationError::InvalidStructuredOutput {
            detail: format!(
                "region ID integrity violation: unknown={unknown_ids:?}, duplicate={duplicate_ids:?}"
            ),
        });
    }

    Ok(ValidatedBatchOutput {
        translations,
        missing_ids,
        duplicate_ids,
        unknown_ids,
        empty_ids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_reordered_exact_ids_and_rejects_unknown_or_duplicate_ids()
    -> Result<(), Box<dyn std::error::Error>> {
        let expected = vec!["ocr-0001".to_owned(), "ocr-0002".to_owned()];

        // Reordered response with code fence MUST map strictly by ID:
        let ok_raw = "```json\n{\"translations\":[{\"id\":\"ocr-0002\",\"text\":\"Benim adım Jinwoo.\"},{\"id\":\"ocr-0001\",\"text\":\"Sen kimsin?\"}]}\n```";
        let res = parse_and_validate_batch_response(ok_raw, &expected)?;
        assert!(res.is_complete_and_exact());
        assert_eq!(
            res.translations.get("ocr-0001").map(String::as_str),
            Some("Sen kimsin?")
        );
        assert_eq!(
            res.translations.get("ocr-0002").map(String::as_str),
            Some("Benim adım Jinwoo.")
        );

        // Unknown ID rejected:
        let bad_unknown = r#"{"translations":[{"id":"ocr-9999","text":"Merhaba"}]}"#;
        assert!(parse_and_validate_batch_response(bad_unknown, &expected).is_err());

        // Duplicate ID rejected:
        let bad_dup =
            r#"{"translations":[{"id":"ocr-0001","text":"A"},{"id":"ocr-0001","text":"B"}]}"#;
        assert!(parse_and_validate_batch_response(bad_dup, &expected).is_err());

        // Missing ID detected cleanly without erroring valid items:
        let partial = r#"{"translations":[{"id":"ocr-0001","text":"Sen kimsin?"}]}"#;
        let part = parse_and_validate_batch_response(partial, &expected)?;
        assert!(!part.is_complete_and_exact());
        assert_eq!(part.missing_ids, vec!["ocr-0002"]);
        Ok(())
    }
}
