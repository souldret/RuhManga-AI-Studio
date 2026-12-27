//! Versioned OCR output schema (`schema_version = 1`), line metadata, candidate records,
//! and quality reports designed for downstream translation and typesetting.

use ruhmanga_detection::{DetectionBBox, DetectionClass};
use ruhmanga_segmentation::SerializedRect;
use serde::{Deserialize, Serialize};

use crate::config::{OcrLanguage, OcrPreset, TextOrientation};
use crate::error::{OcrError, OcrResultError};

/// Current OCR JSON output schema version.
pub const OCR_SCHEMA_VERSION: u32 = 1;

/// Processing outcome for one OCR region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrRegionStatus {
    Recognized,
    Skipped,
    Failed,
}

/// Semantics of a numeric confidence score (never directly comparable across model families!).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrConfidenceKind {
    /// Mean softmax probability across decoded non-blank CTC tokens (PaddleOCR).
    CtcNonBlankMeanProbability,
    /// Mean greedy token softmax probability excluding start/EOS/PAD tokens (Manga OCR).
    AutoregressiveTokenMeanProbability,
    /// Confidence score unavailable.
    Unavailable,
}

/// Dominant Unicode script observed AFTER text recognition (never inferred from raw pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedScript {
    JapaneseKanaHan,
    Hangul,
    HanOnly,
    Latin,
    Mixed,
    NumericPunctuationOnly,
    Unknown,
}

/// Structured machine-readable reasons flagging an OCR region for human review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrReviewReason {
    EmptyRecognition,
    LowConfidence,
    UnknownToken,
    UnexpectedScript,
    AmbiguousLanguage,
    AmbiguousOrientation,
    TruncatedOutput,
    PotentialHallucination,
    RepeatedTokenPattern,
    IncompleteLine,
    ConflictingCandidates,
    ModelInferenceFailed,
    BlankOrTextFreeCrop,
}

/// Recognized single text line with exact image and region-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLineRecord {
    pub line_index: usize,
    pub bbox_image: SerializedRect,
    pub bbox_region_local: SerializedRect,
    pub orientation: TextOrientation,
    pub rotation_degrees: i32,
    pub raw_text: String,
    pub normalized_text: String,
    pub confidence: Option<f32>,
    pub confidence_kind: OcrConfidenceKind,
    pub token_count: usize,
}

/// Alternate recognition candidate recorded during retry or auto language routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrCandidateRecord {
    pub model_id: String,
    pub language: OcrLanguage,
    pub variant_label: String,
    pub raw_text: String,
    pub normalized_text: String,
    pub confidence: Option<f32>,
    pub confidence_kind: OcrConfidenceKind,
    pub detected_script: DetectedScript,
    pub review_reasons: Vec<OcrReviewReason>,
}

/// Measurable OCR quality control report for a single region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrQualityReport {
    pub detected_script: DetectedScript,
    pub char_count: usize,
    pub unknown_token_count: usize,
    pub replacement_char_count: usize,
    pub truncated: bool,
    pub repetition_detected: bool,
    pub potential_hallucination: bool,
    pub retry_attempts: usize,
    pub requires_review: bool,
    pub review_reasons: Vec<OcrReviewReason>,
}

/// Complete OCR result for one source detection region (preserving region ID and bubble link).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrRegionRecord {
    pub ocr_region_id: String,
    pub source_detection_id: String,
    pub source_segmentation_id: Option<String>,
    pub parent_bubble_id: Option<String>,
    pub source_class: DetectionClass,
    pub status: OcrRegionStatus,
    pub original_bbox: DetectionBBox,
    pub crop_rect: Option<SerializedRect>,
    pub requested_language: OcrLanguage,
    pub effective_language: OcrLanguage,
    pub detected_script: DetectedScript,
    pub orientation: TextOrientation,
    /// Verbatim model-decoded text (never rewritten or translated).
    pub raw_text: String,
    /// Safely NFC-normalized text (preserves names, numbers, honorifics, traditional/simplified script).
    pub normalized_text: String,
    /// `true` when `lines` carry real extracted line boxes; `false` for whole-block recognizers like Manga OCR.
    pub has_line_boxes: bool,
    pub lines: Vec<OcrLineRecord>,
    pub model_id: String,
    pub model_revision: String,
    pub model_sha256: String,
    pub vocabulary_sha256: Option<String>,
    pub confidence: Option<f32>,
    pub confidence_kind: OcrConfidenceKind,
    pub candidates: Vec<OcrCandidateRecord>,
    pub quality: OcrQualityReport,
    pub reading_order_index: Option<usize>,
    pub processing_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
}

/// Source image identity embedded in OCR result JSON (no personal absolute paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrImageIdentity {
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub image_fingerprint_sha256: String,
    pub detection_fingerprint_verified: bool,
}

/// Provenance of upstream detection and optional segmentation inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrUpstreamRef {
    pub detection_schema_version: u32,
    pub detector_model_id: String,
    pub detector_model_revision: String,
    pub segmentation_used: bool,
    pub segmentation_model_id: Option<String>,
}

/// Summary of an OCR model loaded during the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedOcrModelSummary {
    pub model_id: String,
    pub revision: String,
    pub sha256: String,
    pub vocabulary_sha256: Option<String>,
    pub architecture: String,
    pub license: String,
    pub effective_provider: String,
    pub fallback_reason: Option<String>,
    pub kv_cache_used: bool,
}

/// Language selection summary for the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrLanguageSummary {
    pub requested: OcrLanguage,
    pub effective: OcrLanguage,
    pub series_hint: Option<OcrLanguage>,
    pub page_hint: Option<OcrLanguage>,
}

/// Aggregate OCR counts across all regions on a page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrStatistics {
    pub total_input_regions: usize,
    pub recognized_regions: usize,
    pub total_lines_recognized: usize,
    pub total_tokens_generated: usize,
    pub review_required_regions: usize,
    pub skipped_regions: usize,
    pub failed_regions: usize,
    pub empty_recognitions: usize,
    pub retries_executed: usize,
}

/// Per-stage measured wall-clock durations in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OcrTimingMs {
    pub model_load_ms: f64,
    pub crop_extraction_ms: f64,
    pub line_extraction_ms: f64,
    pub preprocessing_ms: f64,
    pub encoder_ms: f64,
    pub decoder_ms: f64,
    pub ctc_recognition_ms: f64,
    pub decoding_ms: f64,
    pub quality_ms: f64,
    pub retry_ms: f64,
    pub total_ms: f64,
}

/// Top-level versioned OCR output (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    pub schema_version: u32,
    pub image: OcrImageIdentity,
    pub upstream: OcrUpstreamRef,
    pub language: OcrLanguageSummary,
    pub preset: OcrPreset,
    pub models_used: Vec<LoadedOcrModelSummary>,
    pub statistics: OcrStatistics,
    pub timing_ms: OcrTimingMs,
    pub regions: Vec<OcrRegionRecord>,
}

impl OcrResult {
    /// Serializes deterministically as pretty-printed UTF-8 JSON.
    pub fn to_json_pretty(&self) -> OcrResultError<String> {
        serde_json::to_string_pretty(self).map_err(|err| OcrError::Json {
            detail: err.to_string(),
        })
    }

    /// Parses and validates an OCR result JSON document.
    pub fn from_json_str(raw: &str) -> OcrResultError<Self> {
        let parsed: Self = serde_json::from_str(raw).map_err(|err| OcrError::Json {
            detail: err.to_string(),
        })?;
        if parsed.schema_version != OCR_SCHEMA_VERSION {
            return Err(OcrError::UnsupportedSchemaVersion {
                found: parsed.schema_version,
                expected: OCR_SCHEMA_VERSION,
            });
        }
        Ok(parsed)
    }
}
