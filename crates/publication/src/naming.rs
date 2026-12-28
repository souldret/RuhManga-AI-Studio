//! Deterministic, Windows-safe and Unicode-safe publication output filename assignment.

use std::collections::HashSet;
use std::path::Path;

use ruhmanga_batch::is_reserved_windows_name;

use crate::config::FilenamePolicy;
use crate::error::{PublicationError, PublicationResult};

/// Sanitizes a label into a single Windows-safe path component (Unicode preserved).
#[must_use]
pub fn sanitize_component(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_whitespace()
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let collapsed = out
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c == '_' || c == ' ');
    let mut result = if trimmed.is_empty() {
        sanitize_stem(fallback)
    } else {
        trimmed.to_owned()
    };
    if result.len() > 96 {
        result.truncate(96);
        result = result.trim_end_matches('.').to_owned();
    }
    if result.is_empty() {
        result = "file".to_owned();
    }
    if is_reserved_windows_name(&result) {
        result = format!("_{result}");
    }
    result
}

fn sanitize_stem(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if out.is_empty() {
        out = "output".to_owned();
    }
    out
}

/// Extracts a deterministic chapter number token from a label (e.g. `Chapter 101` -> `101`).
#[must_use]
pub fn chapter_number_token(label: &str, explicit_order: i64) -> String {
    let mut digits = String::new();
    let mut best = String::new();
    for ch in label.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            if digits.len() > best.len() {
                best = std::mem::take(&mut digits);
            } else {
                digits.clear();
            }
        }
    }
    if digits.len() > best.len() {
        best = digits;
    }
    if best.is_empty() {
        explicit_order.to_string()
    } else {
        best
    }
}

/// Builds the safe chapter folder token (`Chapter_101` when label is `101` / `Chapter 101`).
#[must_use]
pub fn chapter_folder_token(label: &str, explicit_order: i64) -> String {
    let base = sanitize_component(label, &format!("Chapter_{explicit_order}"));
    if base.chars().all(|c| c.is_ascii_digit()) {
        format!("Chapter_{base}")
    } else {
        base
    }
}

/// Digit width for zero-padded sequential names (`>= 3`; grows beyond 999 pages).
#[must_use]
pub fn sequential_digit_width(total_outputs: usize) -> usize {
    total_outputs.max(1).to_string().len().max(3)
}

/// Stateful deterministic filename assigner guarding case-insensitive collisions and length.
#[derive(Debug)]
pub struct FilenameAssigner {
    policy: FilenamePolicy,
    digit_width: usize,
    chapter_token: String,
    used_lower: HashSet<String>,
}

impl FilenameAssigner {
    #[must_use]
    pub fn new(policy: FilenamePolicy, total_outputs: usize, chapter_token: String) -> Self {
        Self {
            policy,
            digit_width: sequential_digit_width(total_outputs),
            chapter_token,
            used_lower: HashSet::new(),
        }
    }

    /// Assigns the next sequential filename.
    ///
    /// `original_stem` is the sanitized source/asset filename stem when available.
    /// `slice_suffix` adds `_sliceNN` for OriginalFilename mode when a source page is sliced.
    pub fn next(
        &mut self,
        index_1based: usize,
        original_stem: Option<&str>,
        extension: &str,
        fallback_stem: &str,
        slice_suffix: Option<usize>,
    ) -> PublicationResult<(String, bool)> {
        let ext = sanitize_extension(extension)?;
        let mut candidate_stem = match &self.policy {
            FilenamePolicy::Sequential => {
                format!("{index_1based:0width$}", width = self.digit_width)
            }
            FilenamePolicy::OriginalFilename => {
                let raw = original_stem
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(fallback_stem);
                let base = sanitize_component(
                    Path::new(raw)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(raw),
                    &format!("{index_1based:0width$}", width = self.digit_width),
                );
                match slice_suffix {
                    Some(slice) => format!("{base}_slice{slice:02}"),
                    None => base,
                }
            }
            FilenamePolicy::CustomPrefix { prefix } => {
                let safe = sanitize_component(prefix, "page");
                format!("{safe}_{index_1based:0width$}", width = self.digit_width)
            }
            FilenamePolicy::ChapterAndPage { chapter_prefix } => {
                let chapter = chapter_prefix
                    .as_deref()
                    .map(|p| sanitize_component(p, &self.chapter_token))
                    .unwrap_or_else(|| sanitize_component(&self.chapter_token, "0"));
                format!("{chapter}_{index_1based:0width$}", width = self.digit_width)
            }
        };

        if candidate_stem.len() > 120 {
            candidate_stem.truncate(120);
            candidate_stem = candidate_stem.trim_end_matches(['.', '_']).to_owned();
        }
        if candidate_stem.is_empty() {
            candidate_stem = format!("{index_1based:0width$}", width = self.digit_width);
        }

        let mut deduplicated = false;
        let mut filename = format!("{candidate_stem}.{ext}");
        let mut suffix_counter = 2u32;
        while !self.used_lower.insert(filename.to_ascii_lowercase()) {
            deduplicated = true;
            let base = if candidate_stem.len() > 110 {
                &candidate_stem[..110]
            } else {
                candidate_stem.as_str()
            };
            filename = format!("{base}_{suffix_counter}.{ext}");
            suffix_counter = suffix_counter.saturating_add(1);
            if suffix_counter > 10_000 {
                return Err(PublicationError::invalid_input(format!(
                    "unable to assign a collision-free filename for `{candidate_stem}.{ext}`"
                )));
            }
        }
        let total_len = filename.chars().count();
        if total_len > 180 {
            return Err(PublicationError::invalid_input(format!(
                "generated filename `{filename}` is too long ({total_len} chars)"
            )));
        }
        Ok((filename, deduplicated))
    }
}

fn sanitize_extension(ext: &str) -> PublicationResult<String> {
    let cleaned: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() || cleaned.len() > 8 {
        return Err(PublicationError::invalid_input(format!(
            "invalid output extension `{ext}`"
        )));
    }
    Ok(cleaned)
}

/// Returns a safe archive base name for a chapter (e.g. `Series_Name_Chapter_101`).
#[must_use]
pub fn default_archive_filename(series_title: Option<&str>, chapter_folder_token: &str) -> String {
    let series = sanitize_component(series_title.unwrap_or("Series"), "Series");
    let chapter = sanitize_component(chapter_folder_token, "Chapter");
    format!("{series}_{chapter}.zip")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_names_pad_for_over_999_outputs() -> PublicationResult<()> {
        let mut assigner =
            FilenameAssigner::new(FilenamePolicy::Sequential, 1200, "101".to_owned());
        let (first, _) = assigner.next(1, None, "webp", "page", None)?;
        assert_eq!(first, "0001.webp");
        let (last, _) = assigner.next(1200, None, "webp", "page", None)?;
        assert_eq!(last, "1200.webp");
        Ok(())
    }

    #[test]
    fn chapter_and_page_and_reserved_names() -> PublicationResult<()> {
        assert_eq!(chapter_number_token("Chapter 101", 0), "101");
        assert_eq!(chapter_number_token("Bölüm", 7), "7");
        assert_eq!(chapter_folder_token("Chapter 101", 0), "Chapter_101");
        let mut assigner = FilenameAssigner::new(
            FilenamePolicy::ChapterAndPage {
                chapter_prefix: None,
            },
            3,
            "101".to_owned(),
        );
        let (name, _) = assigner.next(1, None, "webp", "x", None)?;
        assert_eq!(name, "101_001.webp");
        assert!(sanitize_component("CON", "fallback").starts_with('_'));
        Ok(())
    }

    #[test]
    fn original_filename_collisions_are_deduplicated_deterministically() -> PublicationResult<()> {
        let mut assigner =
            FilenameAssigner::new(FilenamePolicy::OriginalFilename, 4, "1".to_owned());
        let (a, dedup_a) = assigner.next(1, Some("Sayfa 1.png"), "webp", "page", None)?;
        let (b, dedup_b) = assigner.next(2, Some("Sayfa 1.png"), "webp", "page", None)?;
        assert_eq!(a, "Sayfa_1.webp");
        assert!(!dedup_a);
        assert_eq!(b, "Sayfa_1_2.webp");
        assert!(dedup_b);
        Ok(())
    }

    #[test]
    fn unicode_turkish_names_survive_sanitization() {
        let s = sanitize_component("Bölüm 101: İlk Işık", "fallback");
        assert!(s.contains("Bölüm"));
        assert!(s.contains("Işık"));
        assert!(!s.contains(':'));
    }
}
