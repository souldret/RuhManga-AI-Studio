//! Versioned quality rule catalog, mandatory rule registry, and incremental
//! change-dependency graph for targeted quality rechecking (Phase AG).

use std::collections::BTreeSet;

use ruhmanga_storage::sha256_str_hex;
use serde::{Deserialize, Serialize};

use crate::types::QualityCategory;

/// Artifact/setting change triggers used to compute the minimal set of rules to re-run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeScope {
    SourceImageChanged,
    DetectionChanged,
    MaskChanged,
    OcrChanged,
    TranslationChanged,
    GlossaryChanged,
    CleanerChanged,
    FontChanged,
    TextLayoutChanged,
    WatermarkChanged,
    CompressionChanged,
    PublicationConfigChanged,
    UnrelatedSettingChanged,
    UnknownChange,
}

/// Metadata for a single registered quality rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleDefinition {
    pub rule_id: &'static str,
    pub rule_version: &'static str,
    pub category: QualityCategory,
    /// Mandatory rules can NEVER be disabled in any profile (`Fast`, `Balanced`, `Deep`).
    pub mandatory: bool,
    pub deterministic: bool,
    pub description: &'static str,
    pub dependencies: &'static [ChangeScope],
}

/// Complete ordered catalog of quality rules registered by `ruhmanga-quality`.
pub const RULE_CATALOG: &[RuleDefinition] = &[
    // --- Integrity / Mandatory identity ---
    RuleDefinition {
        rule_id: "integrity.source_identity",
        rule_version: "1.0.0",
        category: QualityCategory::Integrity,
        mandatory: true,
        deterministic: true,
        description: "Verify original source image SHA-256 and dimensions match recorded fingerprints.",
        dependencies: &[ChangeScope::SourceImageChanged],
    },
    RuleDefinition {
        rule_id: "integrity.region_mapping",
        rule_version: "1.0.0",
        category: QualityCategory::Integrity,
        mandatory: true,
        deterministic: true,
        description: "Verify region IDs stay consistent across detection, segmentation, OCR, translation, cleaner, and typesetting.",
        dependencies: &[
            ChangeScope::DetectionChanged,
            ChangeScope::OcrChanged,
            ChangeScope::TranslationChanged,
            ChangeScope::CleanerChanged,
            ChangeScope::TextLayoutChanged,
        ],
    },
    RuleDefinition {
        rule_id: "integrity.final_composition",
        rule_version: "1.0.0",
        category: QualityCategory::Integrity,
        mandatory: true,
        deterministic: true,
        description: "Verify no automatically erased source text lacks a rendered Turkish text layer and protected pixels remain intact.",
        dependencies: &[
            ChangeScope::MaskChanged,
            ChangeScope::CleanerChanged,
            ChangeScope::TextLayoutChanged,
            ChangeScope::FontChanged,
        ],
    },
    // --- Detection ---
    RuleDefinition {
        rule_id: "detection.invalid_bbox",
        rule_version: "1.0.0",
        category: QualityCategory::Detection,
        mandatory: true,
        deterministic: true,
        description: "Reject NaN, zero-area, inverted, or out-of-bounds detection bounding boxes.",
        dependencies: &[
            ChangeScope::SourceImageChanged,
            ChangeScope::DetectionChanged,
        ],
    },
    RuleDefinition {
        rule_id: "detection.duplicate_region",
        rule_version: "1.0.0",
        category: QualityCategory::Detection,
        mandatory: false,
        deterministic: false,
        description: "Flag suspicious same-class overlapping detections without penalizing text inside parent bubbles.",
        dependencies: &[ChangeScope::DetectionChanged],
    },
    RuleDefinition {
        rule_id: "detection.bubble_association",
        rule_version: "1.0.0",
        category: QualityCategory::Detection,
        mandatory: false,
        deterministic: false,
        description: "Flag invalid parent bubble references or orphan TextInBubble regions.",
        dependencies: &[ChangeScope::DetectionChanged],
    },
    RuleDefinition {
        rule_id: "detection.reading_order",
        rule_version: "1.0.0",
        category: QualityCategory::Detection,
        mandatory: false,
        deterministic: false,
        description: "Flag duplicate or out-of-range reading order indices and strong geometric inversions.",
        dependencies: &[ChangeScope::DetectionChanged],
    },
    RuleDefinition {
        rule_id: "detection.anomaly_geometry",
        rule_version: "1.0.0",
        category: QualityCategory::Detection,
        mandatory: false,
        deterministic: false,
        description: "Flag unusually tiny, oversized, edge-clipped, low-confidence, or tile-seam detections.",
        dependencies: &[ChangeScope::DetectionChanged],
    },
    RuleDefinition {
        rule_id: "detection.missed_text_candidate",
        rule_version: "1.0.0",
        category: QualityCategory::Detection,
        mandatory: false,
        deterministic: false,
        description: "Heuristic connected-component text-like region finder outside existing detections (human review only).",
        dependencies: &[
            ChangeScope::SourceImageChanged,
            ChangeScope::DetectionChanged,
        ],
    },
    // --- Segmentation ---
    RuleDefinition {
        rule_id: "segmentation.mask_alignment",
        rule_version: "1.0.0",
        category: QualityCategory::Segmentation,
        mandatory: true,
        deterministic: true,
        description: "Verify mask dimensions, binary polarity, origin coordinates, and image bounds.",
        dependencies: &[ChangeScope::SourceImageChanged, ChangeScope::MaskChanged],
    },
    RuleDefinition {
        rule_id: "segmentation.empty_mask",
        rule_version: "1.0.0",
        category: QualityCategory::Segmentation,
        mandatory: false,
        deterministic: true,
        description: "Flag active text regions with zero effective foreground mask pixels.",
        dependencies: &[ChangeScope::MaskChanged],
    },
    RuleDefinition {
        rule_id: "segmentation.protected_overlap",
        rule_version: "1.0.0",
        category: QualityCategory::Segmentation,
        mandatory: true,
        deterministic: true,
        description: "Verify effective removal mask does not intersect protected artwork pixels.",
        dependencies: &[ChangeScope::MaskChanged],
    },
    RuleDefinition {
        rule_id: "segmentation.coverage_and_fragmentation",
        rule_version: "1.0.0",
        category: QualityCategory::Segmentation,
        mandatory: false,
        deterministic: false,
        description: "Evaluate excessive coverage, edge contact, excessive dilation, and severe fragmentation.",
        dependencies: &[ChangeScope::MaskChanged],
    },
    // --- OCR ---
    RuleDefinition {
        rule_id: "ocr.missing_result",
        rule_version: "1.0.0",
        category: QualityCategory::Ocr,
        mandatory: true,
        deterministic: true,
        description: "Detect text regions missing an OCR record.",
        dependencies: &[ChangeScope::DetectionChanged, ChangeScope::OcrChanged],
    },
    RuleDefinition {
        rule_id: "ocr.empty_text",
        rule_version: "1.0.0",
        category: QualityCategory::Ocr,
        mandatory: false,
        deterministic: true,
        description: "Detect empty recognized text on non-excluded text regions.",
        dependencies: &[ChangeScope::OcrChanged],
    },
    RuleDefinition {
        rule_id: "ocr.invalid_unicode",
        rule_version: "1.0.0",
        category: QualityCategory::Ocr,
        mandatory: true,
        deterministic: true,
        description: "Detect U+FFFD replacement characters, control garbage, or invalid unknown tokens in OCR output.",
        dependencies: &[ChangeScope::OcrChanged],
    },
    RuleDefinition {
        rule_id: "ocr.quality_heuristics",
        rule_version: "1.0.0",
        category: QualityCategory::Ocr,
        mandatory: false,
        deterministic: false,
        description: "Check script mismatch, abnormal repetition (preserving manga exclamations), truncation, length, and conflicting alternatives.",
        dependencies: &[ChangeScope::OcrChanged],
    },
    RuleDefinition {
        rule_id: "ocr.secondary_verification",
        rule_version: "1.0.0",
        category: QualityCategory::Ocr,
        mandatory: false,
        deterministic: false,
        description: "Plan or evaluate controlled secondary OCR alternatives on suspicious regions only.",
        dependencies: &[ChangeScope::OcrChanged],
    },
    // --- Translation ---
    RuleDefinition {
        rule_id: "translation.missing",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: true,
        deterministic: true,
        description: "Detect active OCR text regions missing a corresponding translation unit.",
        dependencies: &[ChangeScope::OcrChanged, ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.empty_target",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: true,
        deterministic: true,
        description: "Detect empty Turkish translation output for translatable regions.",
        dependencies: &[ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.untranslated_source",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: false,
        deterministic: false,
        description: "Detect unchanged source text or leaked CJK/Hangul scripts respecting preservation policies.",
        dependencies: &[ChangeScope::OcrChanged, ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.number_preservation",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: true,
        deterministic: true,
        description: "Verify numeric values, stats, signs, and percentages (+25 vs +52, %80) are preserved.",
        dependencies: &[ChangeScope::OcrChanged, ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.placeholder_preservation",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: true,
        deterministic: true,
        description: "Verify markup, placeholders ({var}, %s, %d), and system tags are preserved.",
        dependencies: &[ChangeScope::OcrChanged, ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.turkish_language",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: false,
        deterministic: false,
        description: "Check Turkish Unicode NFC, dotted/dotless I anomalies, broken punctuation, whitespace, and foreign-fragment heuristics.",
        dependencies: &[ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.hallucination_heuristics",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: false,
        deterministic: false,
        description: "Flag leaked LLM commentary, translator notes, invented numbers, degenerate repetition, and extreme bloat.",
        dependencies: &[ChangeScope::OcrChanged, ChangeScope::TranslationChanged],
    },
    RuleDefinition {
        rule_id: "translation.semantic_verification",
        rule_version: "1.0.0",
        category: QualityCategory::Translation,
        mandatory: false,
        deterministic: false,
        description: "AI-assisted semantic review via an independent compatible local LLM (strictly ModelAssessment; Unavailable if no independent model exists).",
        dependencies: &[
            ChangeScope::OcrChanged,
            ChangeScope::TranslationChanged,
            ChangeScope::GlossaryChanged,
        ],
    },
    // --- Terminology / Series Memory ---
    RuleDefinition {
        rule_id: "terminology.locked_glossary",
        rule_version: "1.0.0",
        category: QualityCategory::Terminology,
        mandatory: true,
        deterministic: true,
        description: "Verify locked series/global glossary terms appear with Turkish suffix awareness.",
        dependencies: &[
            ChangeScope::OcrChanged,
            ChangeScope::TranslationChanged,
            ChangeScope::GlossaryChanged,
        ],
    },
    RuleDefinition {
        rule_id: "terminology.character_consistency",
        rule_version: "1.0.0",
        category: QualityCategory::Terminology,
        mandatory: false,
        deterministic: false,
        description: "Verify approved character names/aliases, cross-series isolation, and spoiler-safe context snapshot freshness.",
        dependencies: &[
            ChangeScope::OcrChanged,
            ChangeScope::TranslationChanged,
            ChangeScope::GlossaryChanged,
        ],
    },
    // --- Cleaner & Artwork ---
    RuleDefinition {
        rule_id: "cleaner.pixel_integrity",
        rule_version: "1.0.0",
        category: QualityCategory::Cleaner,
        mandatory: true,
        deterministic: true,
        description: "Enforce exact zero changed pixels outside authorized cleaning mask and zero modified protected pixels.",
        dependencies: &[
            ChangeScope::SourceImageChanged,
            ChangeScope::MaskChanged,
            ChangeScope::CleanerChanged,
        ],
    },
    RuleDefinition {
        rule_id: "cleaner.residual_source_text",
        rule_version: "1.0.0",
        category: QualityCategory::Cleaner,
        mandatory: false,
        deterministic: false,
        description: "Analyze cleaned image (without Turkish text layer) for residual dark/bright stroke candidates.",
        dependencies: &[ChangeScope::MaskChanged, ChangeScope::CleanerChanged],
    },
    RuleDefinition {
        rule_id: "cleaner.artwork_seam_risk",
        rule_version: "1.0.0",
        category: QualityCategory::Cleaner,
        mandatory: false,
        deterministic: false,
        description: "Heuristic risk assessment for hard edges, seam discontinuities, color shifts, and unexpected transparency.",
        dependencies: &[ChangeScope::MaskChanged, ChangeScope::CleanerChanged],
    },
    // --- Typesetting ---
    RuleDefinition {
        rule_id: "typesetting.missing_layer",
        rule_version: "1.0.0",
        category: QualityCategory::Typesetting,
        mandatory: true,
        deterministic: true,
        description: "Verify every translated & cleaned region has a corresponding visible rendered Turkish text layer.",
        dependencies: &[
            ChangeScope::TranslationChanged,
            ChangeScope::CleanerChanged,
            ChangeScope::TextLayoutChanged,
        ],
    },
    RuleDefinition {
        rule_id: "typesetting.overflow_and_clipping",
        rule_version: "1.0.0",
        category: QualityCategory::Typesetting,
        mandatory: true,
        deterministic: true,
        description: "Detect text overflow, clipping, and missing final characters using real Rust Cosmic Text bounds.",
        dependencies: &[
            ChangeScope::TranslationChanged,
            ChangeScope::FontChanged,
            ChangeScope::TextLayoutChanged,
        ],
    },
    RuleDefinition {
        rule_id: "typesetting.font_coverage",
        rule_version: "1.0.0",
        category: QualityCategory::Typesetting,
        mandatory: true,
        deterministic: true,
        description: "Verify missing fonts, missing Turkish glyphs, and unexpected fallback fonts.",
        dependencies: &[
            ChangeScope::TranslationChanged,
            ChangeScope::FontChanged,
            ChangeScope::TextLayoutChanged,
        ],
    },
    RuleDefinition {
        rule_id: "typesetting.font_size_and_spacing",
        rule_version: "1.0.0",
        category: QualityCategory::Typesetting,
        mandatory: false,
        deterministic: false,
        description: "Flag invalid or unreadably tiny font sizes, excessive letter spacing, and extreme rotation.",
        dependencies: &[ChangeScope::FontChanged, ChangeScope::TextLayoutChanged],
    },
    RuleDefinition {
        rule_id: "typesetting.layer_collision",
        rule_version: "1.0.0",
        category: QualityCategory::Typesetting,
        mandatory: false,
        deterministic: true,
        description: "Detect overlapping text layers including stroke and drop-shadow padding.",
        dependencies: &[ChangeScope::FontChanged, ChangeScope::TextLayoutChanged],
    },
    RuleDefinition {
        rule_id: "typesetting.text_contrast",
        rule_version: "1.0.0",
        category: QualityCategory::Visual,
        mandatory: false,
        deterministic: false,
        description: "Local ink-surround WCAG luminance contrast heuristic around rendered text.",
        dependencies: &[
            ChangeScope::CleanerChanged,
            ChangeScope::FontChanged,
            ChangeScope::TextLayoutChanged,
        ],
    },
    // --- Publication ---
    RuleDefinition {
        rule_id: "publication.chapter_completeness",
        rule_version: "1.0.0",
        category: QualityCategory::Publication,
        mandatory: true,
        deterministic: true,
        description: "Verify expected translated page count, page order, missing pages, duplicate mapping, and latest master revision.",
        dependencies: &[ChangeScope::PublicationConfigChanged],
    },
    RuleDefinition {
        rule_id: "publication.archive_and_manifest",
        rule_version: "1.0.0",
        category: QualityCategory::Publication,
        mandatory: true,
        deterministic: true,
        description: "Verify ZIP archive readability, manifest SHA-256 checksums, valid filenames, and actual encoded image format.",
        dependencies: &[
            ChangeScope::CompressionChanged,
            ChangeScope::PublicationConfigChanged,
        ],
    },
    RuleDefinition {
        rule_id: "publication.watermark_collision",
        rule_version: "1.0.0",
        category: QualityCategory::Publication,
        mandatory: false,
        deterministic: true,
        description: "Detect watermark overlap with protected text regions or duplicate watermarks.",
        dependencies: &[
            ChangeScope::WatermarkChanged,
            ChangeScope::PublicationConfigChanged,
        ],
    },
    RuleDefinition {
        rule_id: "publication.slice_coverage",
        rule_version: "1.0.0",
        category: QualityCategory::Publication,
        mandatory: true,
        deterministic: true,
        description: "Verify webtoon slice rectangles cover 100% of processed height without gaps or unintended cuts.",
        dependencies: &[ChangeScope::PublicationConfigChanged],
    },
    RuleDefinition {
        rule_id: "publication.compression_quality",
        rule_version: "1.0.0",
        category: QualityCategory::Publication,
        mandatory: false,
        deterministic: false,
        description: "Verify lossless pixel equality or lossy text-region/high-edge PSNR & SSIM thresholds.",
        dependencies: &[
            ChangeScope::CompressionChanged,
            ChangeScope::PublicationConfigChanged,
        ],
    },
];

#[must_use]
pub fn mandatory_rule_ids() -> Vec<&'static str> {
    RULE_CATALOG
        .iter()
        .filter(|r| r.mandatory)
        .map(|r| r.rule_id)
        .collect()
}

#[must_use]
pub fn find_rule(rule_id: &str) -> Option<&'static RuleDefinition> {
    RULE_CATALOG.iter().find(|r| r.rule_id == rule_id)
}

/// Computes the exact set of rules invalidated by a set of `ChangeScope` triggers (Phase AG).
///
/// - `UnrelatedSettingChanged` invalidates ZERO rules.
/// - `UnknownChange` conservatively invalidates ALL rules and reports why.
#[must_use]
pub fn rules_affected_by(changes: &[ChangeScope]) -> BTreeSet<&'static str> {
    if changes.contains(&ChangeScope::UnknownChange) {
        return RULE_CATALOG.iter().map(|r| r.rule_id).collect();
    }
    let mut affected = BTreeSet::new();
    for rule in RULE_CATALOG {
        if rule.dependencies.iter().any(|d| changes.contains(d)) {
            affected.insert(rule.rule_id);
        }
    }
    affected
}

/// Builds a deterministic cache key incorporating rule version, artifact hash, document revision,
/// config fingerprint, model revision, and context snapshot ID.
#[must_use]
pub fn compute_check_cache_key(
    rule_id: &str,
    rule_version: &str,
    artifact_fingerprint: &str,
    document_revision: Option<u64>,
    config_fingerprint: &str,
    model_revision: Option<&str>,
    context_snapshot_id: Option<&str>,
) -> String {
    let raw = format!(
        "{rule_id}|{rule_version}|{artifact_fingerprint}|{}|{config_fingerprint}|{}|{}",
        document_revision.map_or_else(|| "-".to_owned(), |r| r.to_string()),
        model_revision.unwrap_or("-"),
        context_snapshot_id.unwrap_or("-")
    );
    sha256_str_hex(&raw)
}
