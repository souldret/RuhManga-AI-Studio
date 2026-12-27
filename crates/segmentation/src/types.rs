//! Versioned segmentation result structures (`schema_version = 1`), quality reports,
//! mask asset references, and path-safety validation.

use std::path::Component;

use ruhmanga_detection::{DetectionBBox, DetectionClass};
use serde::{Deserialize, Serialize};

use crate::config::{FreeTextPolicy, MaskPreset, PostprocessOrder, ThresholdComparison};
use crate::error::{SegmentationError, SegmentationResultError};

/// Current segmentation JSON output schema version.
pub const SEGMENTATION_SCHEMA_VERSION: u32 = 1;

/// Half-open integer pixel rectangle serialized in segmentation metadata (`[x0, x1) x [y0, y1)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerializedRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl SerializedRect {
    #[must_use]
    pub const fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    #[must_use]
    pub const fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }
}

/// Lifecycle outcome of a single detection region during segmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionSegmentationStatus {
    Segmented,
    Preserved,
    Skipped,
    Failed,
}

/// Structured machine-readable reasons requiring manual human review of a mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskReviewReason {
    EmptyMask,
    NearFullRegionMask,
    ExcessiveCoverage,
    ExcessiveRefinementExpansion,
    BoundaryContact,
    ExtremeAspectRatio,
    SmallTextRegion,
    LowDetectionConfidence,
    UncertainSegmentation,
    PotentialArtworkOverlap,
    UnverifiedBubbleContour,
    AmbiguousBubbleAssociation,
    OrphanTextInBubble,
    FreeTextReviewRequired,
    UpstreamDetectionReviewRequired,
    InvalidModelOutput,
}

/// Measurable heuristic quality report for a single segmented region.
///
/// NOTE: `heuristic_quality_score` and `mean_foreground_probability` are diagnostic heuristics,
/// NEVER measured ground-truth segmentation accuracy or OCR confidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskQualityReport {
    pub mask_pixel_count: u64,
    pub raw_pixel_count: u64,
    pub refined_pixel_count: u64,
    pub crop_total_pixels: u64,
    pub mask_coverage_ratio: f32,
    pub raw_vs_refined_expansion_ratio: f32,
    pub mask_bbox_local: Option<SerializedRect>,
    pub connected_component_count: usize,
    pub small_component_count: usize,
    pub boundary_contact_pixels: u64,
    pub boundary_contact_ratio: f32,
    pub mean_foreground_probability: Option<f32>,
    pub uncertain_pixel_ratio: f32,
    pub outside_allowed_clipped_pixels: u64,
    pub protected_excluded_pixels: u64,
    pub high_gradient_overlap_ratio: f32,
    pub bubble_contour_verified: bool,
    /// Heuristic indicator in `[0.0, 1.0]` summarizing warning severity (NOT ground-truth accuracy).
    pub heuristic_quality_score: f32,
    pub requires_review: bool,
    pub review_reasons: Vec<MaskReviewReason>,
}

/// Reference to a saved region-local or page-level binary mask file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskAssetRef {
    pub origin_x: u32,
    pub origin_y: u32,
    pub width: u32,
    pub height: u32,
    pub mask_type: String,
    pub convention: String,
    /// Relative path inside the segmentation output directory (no absolute or `..` traversal).
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Optional per-region debug image artifact paths (populated when `--debug` is enabled).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionDebugArtifacts {
    pub crop_path: String,
    pub raw_mask_path: String,
    pub refined_mask_path: String,
    pub overlay_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatmap_path: Option<String>,
}

/// Complete segmentation record for one detection region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationRegionRecord {
    pub region_id: String,
    pub source_detection_id: String,
    pub source_class: DetectionClass,
    pub parent_bubble_id: Option<String>,
    pub status: RegionSegmentationStatus,
    /// `true` iff this region passed automatic quality & policy gates (NOT human approval).
    pub automatic_cleaning_eligible: bool,
    pub original_bbox: DetectionBBox,
    pub expanded_crop_rect: Option<SerializedRect>,
    pub actual_mask_rect: Option<SerializedRect>,
    pub sub_crop_count: usize,
    pub model_id: String,
    pub model_revision: String,
    pub model_sha256: String,
    pub threshold_used: f32,
    pub preset_used: MaskPreset,
    pub mask: Option<MaskAssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_mask: Option<MaskAssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_artifacts: Option<RegionDebugArtifacts>,
    pub quality: Option<MaskQualityReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    pub processing_ms: f64,
}

/// Source image identity recorded in segmentation result JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceImageIdentity {
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub image_fingerprint_sha256: String,
    pub detection_fingerprint_verified: bool,
}

/// Detection artifact provenance recorded in segmentation result JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionSourceRef {
    pub detection_schema_version: u32,
    pub detector_model_id: String,
    pub detector_model_revision: String,
    pub total_detection_regions: usize,
}

/// Segmentation model provenance recorded in result JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentationModelSummary {
    pub id: String,
    pub revision: String,
    pub sha256: String,
    pub architecture: String,
    pub license: String,
    pub input_size: u32,
}

/// Effective execution provider and configuration snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationExecutionSummary {
    pub requested_device: String,
    pub effective_provider: String,
    pub fallback_reason: Option<String>,
    pub threshold: f32,
    pub threshold_comparison: ThresholdComparison,
    pub postprocess_order: PostprocessOrder,
    pub preset: MaskPreset,
    pub free_text_policy: FreeTextPolicy,
}

/// Aggregate statistics across all detection regions processed on a page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentationStatistics {
    pub total_detection_regions: usize,
    pub segmented_regions: usize,
    pub automatic_cleaning_eligible_regions: usize,
    pub review_required_regions: usize,
    pub preserved_regions: usize,
    pub skipped_regions: usize,
    pub failed_regions: usize,
    pub empty_masks: usize,
    pub total_sub_crops: usize,
}

/// Per-stage measured wall-clock durations in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SegmentationTimingMs {
    pub model_verify_ms: f64,
    pub session_load_ms: f64,
    pub region_planning_ms: f64,
    pub crop_extraction_ms: f64,
    pub preprocessing_ms: f64,
    pub inference_ms: f64,
    pub postprocessing_ms: f64,
    pub refinement_ms: f64,
    pub quality_analysis_ms: f64,
    pub composition_ms: f64,
    pub io_ms: f64,
    pub total_ms: f64,
}

/// Saved page-level binary masks & preview overlays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageMaskAssets {
    pub candidate_mask: Option<MaskAssetRef>,
    pub automatic_cleaning_mask: Option<MaskAssetRef>,
    pub review_mask: Option<MaskAssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_overlay_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_overlay_path: Option<String>,
}

/// Top-level versioned segmentation output (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationResult {
    pub schema_version: u32,
    pub image: SourceImageIdentity,
    pub detection_source: DetectionSourceRef,
    pub model: SegmentationModelSummary,
    pub execution: SegmentationExecutionSummary,
    pub statistics: SegmentationStatistics,
    pub timing_ms: SegmentationTimingMs,
    pub page_masks: PageMaskAssets,
    pub regions: Vec<SegmentationRegionRecord>,
}

impl SegmentationResult {
    /// Serializes deterministically as pretty-printed JSON.
    pub fn to_json_pretty(&self) -> SegmentationResultError<String> {
        serde_json::to_string_pretty(self).map_err(|err| SegmentationError::Json {
            detail: err.to_string(),
        })
    }

    /// Parses and validates a segmentation result JSON document, including asset path safety.
    pub fn from_json_str(raw: &str) -> SegmentationResultError<Self> {
        let parsed: Self = serde_json::from_str(raw).map_err(|err| SegmentationError::Json {
            detail: err.to_string(),
        })?;
        if parsed.schema_version != SEGMENTATION_SCHEMA_VERSION {
            return Err(SegmentationError::UnsupportedSchemaVersion {
                found: parsed.schema_version,
                expected: SEGMENTATION_SCHEMA_VERSION,
            });
        }
        parsed.validate_asset_paths()?;
        Ok(parsed)
    }

    /// Validates that every recorded asset path is a safe relative path without traversal.
    pub fn validate_asset_paths(&self) -> SegmentationResultError<()> {
        for asset in [
            self.page_masks.candidate_mask.as_ref(),
            self.page_masks.automatic_cleaning_mask.as_ref(),
            self.page_masks.review_mask.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            validate_relative_asset_path(&asset.path)?;
        }
        if let Some(p) = &self.page_masks.mask_overlay_path {
            validate_relative_asset_path(p)?;
        }
        if let Some(p) = &self.page_masks.review_overlay_path {
            validate_relative_asset_path(p)?;
        }
        for reg in &self.regions {
            if let Some(m) = &reg.mask {
                validate_relative_asset_path(&m.path)?;
            }
            if let Some(m) = &reg.raw_mask {
                validate_relative_asset_path(&m.path)?;
            }
            if let Some(dbg) = &reg.debug_artifacts {
                validate_relative_asset_path(&dbg.crop_path)?;
                validate_relative_asset_path(&dbg.raw_mask_path)?;
                validate_relative_asset_path(&dbg.refined_mask_path)?;
                validate_relative_asset_path(&dbg.overlay_path)?;
                if let Some(h) = &dbg.heatmap_path {
                    validate_relative_asset_path(h)?;
                }
            }
        }
        Ok(())
    }
}

/// Validates a relative asset path stored in segmentation JSON against traversal, NUL bytes,
/// absolute paths, and Windows drive prefixes.
pub fn validate_relative_asset_path(path: &str) -> SegmentationResultError<()> {
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return Err(SegmentationError::InvalidAssetPath {
            path: path.to_owned(),
            reason: "path must be non-empty relative POSIX path without NUL or backslashes"
                .to_owned(),
        });
    }
    let p = std::path::Path::new(path);
    if p.is_absolute() {
        return Err(SegmentationError::InvalidAssetPath {
            path: path.to_owned(),
            reason: "absolute paths are forbidden in segmentation asset references".to_owned(),
        });
    }
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                if seg.to_string_lossy().contains(':') {
                    return Err(SegmentationError::InvalidAssetPath {
                        path: path.to_owned(),
                        reason: "drive or stream colon is forbidden in asset path".to_owned(),
                    });
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SegmentationError::InvalidAssetPath {
                    path: path.to_owned(),
                    reason: "path traversal or root prefix is forbidden".to_owned(),
                });
            }
        }
    }
    Ok(())
}
