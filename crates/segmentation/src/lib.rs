//! AI pixel-level text segmentation, intelligent mask refinement, artwork protection,
//! quality analysis, and page-level mask composition for RuhManga AI Studio.

pub mod composition;
pub mod config;
pub mod engine;
pub mod error;
pub mod postprocessing;
pub mod preprocessing;
pub mod protection;
pub mod quality;
pub mod refinement;
pub mod types;
pub mod visualization;

pub use composition::{
    MASK_CONVENTION_LABEL, PageMaskComposer, save_binary_mask_png, validate_strict_binary_mask,
};
pub use config::{
    CropExpansionConfig, FreeTextPolicy, MaskPreset, PostprocessOrder, QualityThresholds,
    RefinementConfig, SegmentationConfig, SegmentationModelContract, SourceValidationPolicy,
    SubCropConfig, ThresholdComparison,
};
pub use engine::{TextMaskSegmenter, validate_source_image_match};
pub use error::{SegmentationError, SegmentationResultError};
pub use postprocessing::{DecodedSegmentationCrop, ProbabilityMap, decode_probability_output};
pub use preprocessing::{
    PreparedSegmentationInput, RegionCropPlan, SubCropSpec, plan_region_crop,
    prepare_segmentation_input,
};
pub use protection::{ProtectionOutcome, apply_artwork_protection};
pub use quality::evaluate_mask_quality;
pub use refinement::{
    ConnectedComponentStats, RefinementOutcome, analyze_connected_components, clip_mask_to_rect,
    count_foreground_pixels, refine_binary_mask,
};
pub use types::{
    DetectionSourceRef, MaskAssetRef, MaskQualityReport, MaskReviewReason, PageMaskAssets,
    RegionDebugArtifacts, RegionSegmentationStatus, SEGMENTATION_SCHEMA_VERSION,
    SegmentationExecutionSummary, SegmentationModelSummary, SegmentationRegionRecord,
    SegmentationResult, SegmentationStatistics, SegmentationTimingMs, SerializedRect,
    SourceImageIdentity, validate_relative_asset_path,
};
pub use visualization::{render_mask_overlay, render_probability_heatmap};
