//! Versioned cleaner result schema (`schema_version = 1`), authorization states,
//! background analysis structures, reversible patch metadata, quality reports,
//! and decoupled serde views for Task 006 OCR & Task 007 Translation results.

use std::path::Component;

use ruhmanga_detection::{DetectionBBox, DetectionClass};
use ruhmanga_segmentation::SerializedRect;
use serde::{Deserialize, Serialize};

use crate::config::{CleanerConfig, CleaningStrategy};
use crate::error::{CleanerError, CleanerResultError};

/// Current cleaner JSON output schema version.
pub const CLEANER_SCHEMA_VERSION: u32 = 1;

/// Translation-aware cleaning authorization decision for a single region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningAuthorization {
    Authorized,
    Preserved,
    ReviewRequired,
    MissingSegmentation,
    MissingOcr,
    MissingTranslation,
    InvalidRegionMapping,
    SourceMismatch,
    InvalidMask,
    TranslationFailed,
    ProtectedRegion,
}

impl CleaningAuthorization {
    #[must_use]
    pub const fn is_authorized(self) -> bool {
        matches!(self, Self::Authorized)
    }
}

/// Heuristic background classification around a text mask (NOT claimed as AI-verified ground truth).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundClass {
    WhiteSolid,
    BlackSolid,
    ColoredSolid,
    SmoothGradient,
    SimpleTexture,
    LineArt,
    Screentone,
    ComplexArtwork,
    Transparent,
    Unknown,
}

/// Measured local background statistics sampled strictly outside text masks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundAnalysis {
    pub background_class: BackgroundClass,
    pub sample_count: u64,
    pub median_rgb: [u8; 3],
    pub mean_rgb: [f32; 3],
    /// Mean per-channel robust standard deviation (MAD * 1.4826) across clean ring samples.
    pub color_std_dev: f32,
    pub luminance_std_dev: f32,
    /// Residual RMSE (in 0..255 units) of a 2D linear planar fit `c(x,y) = a + bx + cy`.
    pub gradient_fit_rmse: f32,
    /// Peak-to-peak spatial RGB span predicted by the fitted linear gradient across the crop.
    pub gradient_span: f32,
    /// Fraction of clean ring samples exhibiting strong local edge magnitude (`> 24.0`).
    pub edge_density: f32,
    /// Mean local gradient magnitude across clean ring samples.
    pub mean_gradient_magnitude: f32,
    /// High-frequency alternating-pixel screentone indicator in `[0.0, 1.0]`.
    pub screentone_score: f32,
    /// Fraction of clean ring samples with non-opaque alpha (`alpha < 250`).
    pub transparent_ratio: f32,
    pub mask_coverage_ratio: f32,
    pub inside_parent_bubble: bool,
    /// Heuristic uncertainty in `[0.0, 1.0]` (higher = less certain).
    pub uncertainty: f32,
    pub recommended_strategy: CleaningStrategy,
    pub reason: String,
}

/// Structured machine-readable reasons why a cleaned or preserved region requires manual review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningReviewReason {
    ResidualText,
    UnsafeMask,
    InsufficientBackgroundSamples,
    ColorMismatch,
    BoundaryArtefact,
    PotentialSeam,
    PotentialArtworkDamage,
    UnexpectedOutput,
    InferenceFailed,
    OutOfMemory,
    ProtectedRegionConflict,
    IncompleteCleaning,
    ManualModeUnverified,
    FreeTextPolicyReview,
    UpstreamReviewRequired,
    ClassicalOnlyComplexBackground,
}

/// Processing outcome for one region in `CleanerResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningRegionStatus {
    Cleaned,
    CleanedReviewRequired,
    Preserved,
    Skipped,
    Failed,
}

/// Measurable quality report for a single region's cleaning result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CleaningQualityReport {
    pub authorized_mask_pixels: u64,
    pub effective_mask_pixels: u64,
    pub protected_subtracted_pixels: u64,
    pub changed_pixels: u64,
    pub outside_mask_changed_pixels: u64,
    pub boundary_discontinuity: f32,
    pub color_shift_from_ring: f32,
    pub residual_text_evidence: f32,
    pub gradient_residual_rmse: Option<f32>,
    pub seam_score: f32,
    pub invalid_pixel_values_detected: bool,
    pub requires_review: bool,
    pub review_reasons: Vec<CleaningReviewReason>,
    /// Advisory readiness signal for future Task 009+ typesetting (true ONLY if cleaned cleanly without blocking flags).
    pub ready_for_typesetting: bool,
}

/// Record of a single cleaning attempt or retry escalation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleaningRetryRecord {
    pub attempt: usize,
    pub strategy: CleaningStrategy,
    pub context_padding_px: u32,
    pub trigger_reasons: Vec<CleaningReviewReason>,
    pub accepted: bool,
    pub processing_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Non-destructive region-local patch metadata enabling reversible composition & patch exclusion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleaningPatchMetadata {
    pub patch_id: String,
    pub source_image_fingerprint: String,
    pub source_region_ids: Vec<String>,
    pub origin_x: u32,
    pub origin_y: u32,
    pub width: u32,
    pub height: u32,
    /// Relative path to region-local cleaned crop PNG inside output directory.
    pub cleaned_pixel_asset: String,
    /// Relative path to region-local binary mask PNG (`0=preserve`, `255=replace`).
    pub mask_asset: String,
    pub selected_strategy: CleaningStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_revision: Option<String>,
    pub configuration_hash: String,
    pub quality_status: CleaningRegionStatus,
}

/// Complete record for a single region in `CleanerResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleaningRegionRecord {
    pub cleaning_id: String,
    pub source_detection_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_segmentation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ocr_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_translation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_bubble_id: Option<String>,
    pub source_class: DetectionClass,
    pub original_bbox: DetectionBBox,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_bbox: Option<SerializedRect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_crop: Option<SerializedRect>,
    pub authorization: CleaningAuthorization,
    pub authorization_reason: String,
    pub selected_strategy: CleaningStrategy,
    pub strategy_reason: String,
    pub status: CleaningRegionStatus,
    pub requires_review: bool,
    pub outside_mask_changed_pixels: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_analysis: Option<BackgroundAnalysis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<CleaningPatchMetadata>,
    pub quality: CleaningQualityReport,
    #[serde(default)]
    pub retry_history: Vec<CleaningRetryRecord>,
    pub processing_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Dry-run plan entry returned by `ruhmanga cleaner plan` without mutating any image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleaningPlanEntry {
    pub cleaning_id: String,
    pub source_detection_id: String,
    pub source_segmentation_id: Option<String>,
    pub source_ocr_id: Option<String>,
    pub source_translation_id: Option<String>,
    pub parent_bubble_id: Option<String>,
    pub source_class: DetectionClass,
    pub authorization: CleaningAuthorization,
    pub authorization_reason: String,
    pub planned_strategy: CleaningStrategy,
    pub strategy_reason: String,
    pub background_analysis: Option<BackgroundAnalysis>,
}

/// Dry-run cleaning plan output (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleaningPlan {
    pub schema_version: u32,
    pub source_image_width: u32,
    pub source_image_height: u32,
    pub source_image_fingerprint: String,
    pub authorized_count: usize,
    pub preserved_count: usize,
    pub review_required_count: usize,
    pub requires_lama_model: bool,
    pub entries: Vec<CleaningPlanEntry>,
}

/// Image identity & provenance metadata recorded in `CleanerResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanerImageSummary {
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub source_image_fingerprint: String,
    pub source_file_sha256: Option<String>,
    pub detection_identity: Option<String>,
    pub segmentation_identity: Option<String>,
    pub ocr_identity: Option<String>,
    pub translation_identity: Option<String>,
}

/// LaMa AI model & execution provider summary (present only when LaMa was loaded/invoked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanerModelSummary {
    pub model_id: String,
    pub revision: String,
    pub sha256: String,
    pub license: String,
    pub requested_device: String,
    pub effective_provider: String,
    pub fallback_reason: Option<String>,
    pub loaded: bool,
}

/// Page-wide pixel integrity verification report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelIntegrityReport {
    pub total_pixels: u64,
    pub effective_mask_pixels: u64,
    pub protected_mask_pixels: u64,
    pub changed_pixels_inside_mask: u64,
    pub outside_mask_changed_pixels: u64,
    pub protected_pixels_changed: u64,
    pub alpha_pixels_changed_outside_mask: u64,
    pub integrity_passed: bool,
}

/// Aggregate cleaning statistics across all regions on a page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleaningStatistics {
    pub total_regions: usize,
    pub authorized_regions: usize,
    pub cleaned_regions: usize,
    pub cleaned_review_required_regions: usize,
    pub preserved_regions: usize,
    pub skipped_regions: usize,
    pub failed_regions: usize,
    pub solid_fill_regions: usize,
    pub gradient_regions: usize,
    pub classical_inpainting_regions: usize,
    pub lama_ai_regions: usize,
    pub total_lama_tiles: usize,
    pub total_retries: usize,
}

/// Per-stage measured durations in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CleaningTimingMs {
    pub input_validation_ms: f64,
    pub authorization_ms: f64,
    pub mask_loading_ms: f64,
    pub background_analysis_ms: f64,
    pub classical_cleaning_ms: f64,
    pub model_load_ms: f64,
    pub lama_inference_ms: f64,
    pub composition_ms: f64,
    pub quality_control_ms: f64,
    pub encoding_and_io_ms: f64,
    pub total_ms: f64,
}

/// Output artifact references saved by a page cleaning run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanerOutputAssets {
    pub cleaned_image_path: Option<String>,
    pub effective_mask_path: Option<String>,
    pub authorized_mask_path: Option<String>,
    pub protected_mask_path: Option<String>,
    pub strategy_overlay_path: Option<String>,
    pub difference_map_path: Option<String>,
    pub review_overlay_path: Option<String>,
}

/// Top-level versioned cleaner output (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerResult {
    pub schema_version: u32,
    pub manual_mode: bool,
    pub image: CleanerImageSummary,
    pub config: CleanerConfig,
    pub model: Option<CleanerModelSummary>,
    pub statistics: CleaningStatistics,
    pub timing_ms: CleaningTimingMs,
    pub pixel_integrity: PixelIntegrityReport,
    pub assets: CleanerOutputAssets,
    pub regions: Vec<CleaningRegionRecord>,
}

impl CleanerResult {
    pub fn to_pretty_json(&self) -> CleanerResultError<String> {
        serde_json::to_string_pretty(self).map_err(|err| CleanerError::Json {
            detail: err.to_string(),
        })
    }

    pub fn from_json_str(raw: &str) -> CleanerResultError<Self> {
        let parsed: Self = serde_json::from_str(raw).map_err(|err| CleanerError::Json {
            detail: err.to_string(),
        })?;
        if parsed.schema_version != CLEANER_SCHEMA_VERSION {
            return Err(CleanerError::InvalidUpstreamInput {
                artifact: "cleaner_result",
                detail: format!(
                    "unsupported cleaner schema_version `{}` (expected {})",
                    parsed.schema_version, CLEANER_SCHEMA_VERSION
                ),
            });
        }
        Ok(parsed)
    }
}

/// Ground-truth reconstruction metrics computed strictly over masked pixels (`mask == 255`)
/// plus global outside-mask pixel-difference count.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GroundTruthMetrics {
    pub masked_pixels: u64,
    pub masked_mae: f64,
    pub masked_mse: f64,
    pub masked_psnr_db: f64,
    pub masked_ssim: f64,
    pub boundary_mae: f64,
    pub outside_mask_changed_pixels: u64,
}

// ---------------------------------------------------------------------------
// Lightweight decoupled serde adapters for Task 006 OCR & Task 007 Translation
// (avoids pulling llama-server or OCR ONNX runtime into `ruhmanga-cleaner`).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrCleanerInput {
    pub schema_version: u32,
    pub image: OcrCleanerImage,
    pub regions: Vec<OcrCleanerRegion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrCleanerImage {
    pub width: u32,
    pub height: u32,
    pub image_fingerprint_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrCleanerQuality {
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default)]
    pub review_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrCleanerRegion {
    pub ocr_region_id: String,
    pub source_detection_id: String,
    #[serde(default)]
    pub source_segmentation_id: Option<String>,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    pub status: String,
    #[serde(default)]
    pub raw_text: String,
    #[serde(default)]
    pub normalized_text: String,
    #[serde(default)]
    pub quality: Option<OcrCleanerQuality>,
}

impl OcrCleanerInput {
    pub fn from_json_str(raw: &str) -> CleanerResultError<Self> {
        let parsed: Self =
            serde_json::from_str(raw).map_err(|err| CleanerError::InvalidUpstreamInput {
                artifact: "ocr_result",
                detail: err.to_string(),
            })?;
        if parsed.schema_version != 1 {
            return Err(CleanerError::InvalidUpstreamInput {
                artifact: "ocr_result",
                detail: format!("unsupported OCR schema_version `{}`", parsed.schema_version),
            });
        }
        Ok(parsed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationCleanerSource {
    pub image_width: u32,
    pub image_height: u32,
    pub image_fingerprint_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationCleanerInput {
    pub schema_version: u32,
    #[serde(default)]
    pub source: Option<TranslationCleanerSource>,
    #[serde(default)]
    pub source_image_fingerprint: Option<String>,
    #[serde(default)]
    pub source_image_width: Option<u32>,
    #[serde(default)]
    pub source_image_height: Option<u32>,
    #[serde(alias = "regions")]
    pub units: Vec<TranslationCleanerUnit>,
}

impl TranslationCleanerInput {
    #[must_use]
    pub fn effective_fingerprint(&self) -> Option<&str> {
        self.source
            .as_ref()
            .map(|s| s.image_fingerprint_sha256.as_str())
            .or(self.source_image_fingerprint.as_deref())
    }

    #[must_use]
    pub fn effective_dimensions(&self) -> Option<(u32, u32)> {
        if let Some(ref s) = self.source {
            return Some((s.image_width, s.image_height));
        }
        match (self.source_image_width, self.source_image_height) {
            (Some(w), Some(h)) => Some((w, h)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationCleanerQuality {
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default)]
    pub ready_for_downstream_typesetting: bool,
    #[serde(default)]
    pub review_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationCleanerUnit {
    pub translation_id: String,
    pub source_ocr_id: String,
    pub source_detection_id: String,
    #[serde(default)]
    pub source_segmentation_id: Option<String>,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    pub status: String,
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default)]
    pub raw_source_text: String,
    #[serde(default)]
    pub effective_source_text: String,
    #[serde(default)]
    pub translated_text: Option<String>,
    #[serde(default)]
    pub quality: Option<TranslationCleanerQuality>,
}

impl TranslationCleanerInput {
    pub fn from_json_str(raw: &str) -> CleanerResultError<Self> {
        let parsed: Self =
            serde_json::from_str(raw).map_err(|err| CleanerError::InvalidUpstreamInput {
                artifact: "translation_result",
                detail: err.to_string(),
            })?;
        if parsed.schema_version != 1 {
            return Err(CleanerError::InvalidUpstreamInput {
                artifact: "translation_result",
                detail: format!(
                    "unsupported translation schema_version `{}`",
                    parsed.schema_version
                ),
            });
        }
        Ok(parsed)
    }
}

/// Validates that a relative asset path from JSON contains no root, drive prefix, or `..` traversal.
pub fn validate_safe_relative_asset_path(rel: &str) -> CleanerResultError<()> {
    if rel.trim().is_empty() {
        return Err(CleanerError::UnsafeAssetPath {
            path: rel.to_owned(),
            detail: "asset path cannot be empty".to_owned(),
        });
    }
    let p = std::path::Path::new(rel);
    if p.is_absolute() {
        return Err(CleanerError::UnsafeAssetPath {
            path: rel.to_owned(),
            detail: "absolute paths are forbidden for mask/patch assets".to_owned(),
        });
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CleanerError::UnsafeAssetPath {
                    path: rel.to_owned(),
                    detail: "path traversal or root component forbidden".to_owned(),
                });
            }
        }
    }
    Ok(())
}
