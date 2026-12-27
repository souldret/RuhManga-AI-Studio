//! Versioned translation result schema (`schema_version = 1`), OCR input adapter types,
//! model capability descriptors, runtime lifecycle states, and quality/statistics records.

use serde::{Deserialize, Serialize};

use crate::config::{
    GenerationSettings, TranslationDevice, TranslationLanguage, TranslationPreset,
    TranslationProfile,
};
use crate::error::{TranslationError, TranslationResultError};

/// Current translation result JSON schema version.
pub const TRANSLATION_SCHEMA_VERSION: u32 = 1;

/// Managed lifecycle state of the local `llama-server` child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalRuntimeState {
    NotInstalled,
    Stopped,
    Starting,
    LoadingModel,
    Ready,
    Busy,
    Stopping,
    Failed,
}

/// Explicit capability flags distinguishing specialized translation models (Hy-MT3) from general LLMs (Qwen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationModelCapabilities {
    pub supports_context: bool,
    pub supports_terminology: bool,
    pub supports_structured_output: bool,
    pub supports_batch_translation: bool,
    pub supports_token_counting: bool,
    pub supports_cancellation: bool,
    pub supports_system_prompt: bool,
    pub supports_editing: bool,
}

impl TranslationModelCapabilities {
    /// Capabilities verified for Tencent Hy-MT3 (1.8B / 7B): specialized translator, no default system prompt.
    #[must_use]
    pub const fn hy_mt3() -> Self {
        Self {
            supports_context: true,
            supports_terminology: true,
            supports_structured_output: false, // Single-region is primary safe mode for Hy-MT3
            supports_batch_translation: false,
            supports_token_counting: true,
            supports_cancellation: true,
            supports_system_prompt: false,
            supports_editing: false,
        }
    }

    /// Capabilities for general instruction LLMs (Qwen3.5 / OpenAI-compatible endpoints).
    #[must_use]
    pub const fn general_instruction_llm() -> Self {
        Self {
            supports_context: true,
            supports_terminology: true,
            supports_structured_output: true,
            supports_batch_translation: true,
            supports_token_counting: true,
            supports_cancellation: true,
            supports_system_prompt: true,
            supports_editing: true,
        }
    }
}

/// Lightweight serde view of Task 006 `OcrResult` JSON (`schema_version = 1`),
/// keeping `ruhmanga-translation` completely decoupled from ONNX Runtime and image crates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrInputDocument {
    pub schema_version: u32,
    pub image: OcrInputImageIdentity,
    pub language: OcrInputLanguageSummary,
    pub regions: Vec<OcrInputRegion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrInputImageIdentity {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub pixel_format: String,
    pub image_fingerprint_sha256: String,
    #[serde(default)]
    pub detection_fingerprint_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrInputLanguageSummary {
    pub requested: String,
    pub effective: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrInputQuality {
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default)]
    pub review_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrInputRegion {
    pub ocr_region_id: String,
    pub source_detection_id: String,
    #[serde(default)]
    pub source_segmentation_id: Option<String>,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    #[serde(default)]
    pub source_class: String,
    pub status: String,
    #[serde(default)]
    pub requested_language: String,
    #[serde(default)]
    pub effective_language: String,
    #[serde(default)]
    pub raw_text: String,
    #[serde(default)]
    pub normalized_text: String,
    #[serde(default)]
    pub quality: Option<OcrInputQuality>,
    #[serde(default)]
    pub reading_order_index: Option<usize>,
    #[serde(default)]
    pub error: Option<String>,
}

impl OcrInputDocument {
    /// Parses and validates a Task 006 `OcrResult` JSON string.
    pub fn from_json_str(raw: &str) -> TranslationResultError<Self> {
        let doc: Self =
            serde_json::from_str(raw).map_err(|err| TranslationError::InvalidOcrInput {
                detail: err.to_string(),
            })?;
        if doc.schema_version != 1 {
            return Err(TranslationError::InvalidOcrInput {
                detail: format!(
                    "unsupported OCR schema_version `{}` (expected 1)",
                    doc.schema_version
                ),
            });
        }
        Ok(doc)
    }
}

/// Optional external chapter/series context JSON provided by the user or calling workflow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesContextFile {
    #[serde(default)]
    pub series_title: Option<String>,
    #[serde(default)]
    pub chapter_summary: Option<String>,
    #[serde(default)]
    pub series_notes: Option<String>,
    #[serde(default)]
    pub character_notes: Vec<CharacterNote>,
    #[serde(default)]
    pub previous_page_dialogues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterNote {
    pub name: String,
    #[serde(default)]
    pub speech_style: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Machine-readable translation quality review reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationReviewReason {
    EmptyTranslation,
    WrongLanguage,
    UntranslatedSource,
    MissingRegion,
    DuplicateRegion,
    TruncatedOutput,
    TerminologyMismatch,
    NumberMismatch,
    PlaceholderMismatch,
    PotentialSemanticLoss,
    PotentialHallucination,
    RepeatedOutput,
    UnexpectedExplanation,
    SuspiciousOcr,
    ContextAmbiguity,
    InvalidStructuredOutput,
    EditorDegradedOutput,
    ModelInferenceFailed,
}

/// Processing status of one translation unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationUnitStatus {
    Success,
    ReviewRequired,
    Skipped,
    Failed,
}

/// Token consumption metrics reported by `llama-server` or external endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

/// Record of a single retry attempt for auditing & debugging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryRecord {
    pub attempt: usize,
    pub strategy: String,
    pub trigger_reasons: Vec<TranslationReviewReason>,
    pub succeeded: bool,
}

/// Measurable quality validation report for a translation unit (never a fake accuracy %).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationQualityReport {
    pub numbers_preserved: bool,
    pub placeholders_preserved: bool,
    pub locked_terms_matched: usize,
    pub locked_terms_missing: Vec<String>,
    pub truncated: bool,
    pub repetition_detected: bool,
    pub requires_review: bool,
    pub review_reasons: Vec<TranslationReviewReason>,
    /// Advisory signal for future Task 008+ cleaner/typesetter (final cleaning policy is Task 008's responsibility).
    pub ready_for_downstream_typesetting: bool,
}

/// Single translated text region preserving all upstream Task 004/005/006 identities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationUnit {
    pub translation_id: String,
    pub source_ocr_id: String,
    pub source_detection_id: String,
    #[serde(default)]
    pub source_segmentation_id: Option<String>,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    #[serde(default)]
    pub reading_order: Option<usize>,
    pub source_language: TranslationLanguage,
    pub target_language: TranslationLanguage,
    /// Verbatim OCR source text (NEVER overwritten by translation!).
    pub raw_source_text: String,
    /// Normalized OCR source text fed to translator.
    pub effective_source_text: String,
    /// Primary model raw translation (normalized safely).
    pub raw_translation: Option<String>,
    /// Optional source-aware second-pass AI editor output.
    pub edited_translation: Option<String>,
    /// Final selected Turkish translation (`edited_translation` if validated & accepted, else `raw_translation`).
    pub translated_text: Option<String>,
    /// Optional advisory compact candidate when text is unusually long (never overwrites `translated_text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_candidate: Option<String>,
    pub status: TranslationUnitStatus,
    pub requires_review: bool,
    pub model_id: String,
    pub model_revision: String,
    pub prompt_version: String,
    pub profile: TranslationProfile,
    pub context_region_ids: Vec<String>,
    pub matched_glossary_terms: Vec<String>,
    pub quality: TranslationQualityReport,
    pub cache_hit: bool,
    pub retry_history: Vec<RetryRecord>,
    pub token_usage: TokenUsage,
    pub processing_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Provenance summary of the active translation model and runtime backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationModelSummary {
    pub id: String,
    pub revision: String,
    pub sha256: String,
    pub architecture: String,
    pub quantization: Option<String>,
    pub license: String,
    pub backend_kind: String,
    pub runtime_version: String,
    pub requested_device: TranslationDevice,
    pub effective_device: String,
    pub gpu_layers_offloaded: Option<u32>,
    pub fallback_reason: Option<String>,
    pub capabilities: TranslationModelCapabilities,
}

/// Aggregate translation statistics across a page or batch run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationStatistics {
    pub total_input_regions: usize,
    pub translated_regions: usize,
    pub review_required_regions: usize,
    pub skipped_regions: usize,
    pub failed_regions: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub retries_executed: usize,
    pub editor_passes_executed: usize,
    pub missing_region_errors: usize,
    pub duplicate_region_errors: usize,
    pub number_mismatches: usize,
    pub glossary_mismatches: usize,
    pub total_tokens: TokenUsage,
}

/// Wall-clock stage timings in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TranslationTimingMs {
    pub runtime_startup_ms: f64,
    pub model_load_ms: f64,
    pub context_and_glossary_ms: f64,
    pub inference_ms: f64,
    pub editing_ms: f64,
    pub validation_ms: f64,
    pub cache_lookup_ms: f64,
    pub total_ms: f64,
}

/// Source page provenance carried forward from Task 006 `OcrResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationSourceRef {
    pub image_width: u32,
    pub image_height: u32,
    pub image_fingerprint_sha256: String,
    pub ocr_schema_version: u32,
}

/// Top-level versioned translation result (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationResult {
    pub schema_version: u32,
    pub source: Option<TranslationSourceRef>,
    pub source_language: TranslationLanguage,
    pub target_language: TranslationLanguage,
    pub preset: TranslationPreset,
    pub profile: TranslationProfile,
    pub prompt_version: String,
    pub glossary_identity: Option<String>,
    pub generation_settings: GenerationSettings,
    pub model: TranslationModelSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_model: Option<TranslationModelSummary>,
    pub statistics: TranslationStatistics,
    pub timing_ms: TranslationTimingMs,
    pub regions: Vec<TranslationUnit>,
}

impl TranslationResult {
    /// Serializes deterministically as pretty-printed UTF-8 JSON.
    pub fn to_json_pretty(&self) -> TranslationResultError<String> {
        serde_json::to_string_pretty(self).map_err(|err| TranslationError::Json {
            detail: err.to_string(),
        })
    }

    /// Parses and validates a saved `TranslationResult` JSON document.
    pub fn from_json_str(raw: &str) -> TranslationResultError<Self> {
        let parsed: Self = serde_json::from_str(raw).map_err(|err| TranslationError::Json {
            detail: err.to_string(),
        })?;
        if parsed.schema_version != TRANSLATION_SCHEMA_VERSION {
            return Err(TranslationError::UnsupportedSchemaVersion {
                found: parsed.schema_version,
                expected: TRANSLATION_SCHEMA_VERSION,
            });
        }
        Ok(parsed)
    }
}
