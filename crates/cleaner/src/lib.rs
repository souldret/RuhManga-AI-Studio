//! Intelligent AI Cleaning Engine, LaMa ONNX Inpainting, Artwork Preservation,
//! and Adaptive Background Reconstruction for RuhManga AI Studio.

pub mod authorization;
pub mod background_analysis;
pub mod classical;
pub mod config;
pub mod engine;
pub mod error;
pub mod lama;
pub mod patches;
pub mod quality;
pub mod types;
pub mod visualization;

pub use authorization::{
    AuthorizedRegionWorkItem, PageAuthorizationBundle, build_page_authorization,
    count_nonzero_mask_pixels, load_region_mask_asset,
};
pub use background_analysis::{
    analyze_region_background, compute_context_crop, project_local_mask_to_crop,
    select_strategy_for_mode,
};
pub use classical::{
    GradientReconstructionOutput, classical_inpaint_region, gradient_reconstruct_region,
    solid_fill_region,
};
pub use config::{
    CleanerConfig, CleaningMode, CleaningStrategy, FreeTextCleaningPolicy, InpaintingConfig,
    LamaPaddingMode,
};
pub use engine::{CleanerEngine, CleanerSelfTestReport, PageCleaningOutput};
pub use error::{CleanerError, CleanerResultError};
pub use lama::{
    LamaInpaintOutput, LamaInpainter, LamaPaddingMetadata, PreparedLamaInput,
    build_synthetic_lama_self_test_fixture, ceil_to_multiple, map_padded_coord,
    plan_1d_tile_starts, postprocess_lama_output, preprocess_lama_tensors,
};
pub use patches::{
    compose_patch_into_canvas, recompose_from_saved_patches, save_patch_assets,
    verify_pixel_integrity,
};
pub use quality::{evaluate_ground_truth_metrics, evaluate_region_cleaning_quality};
pub use types::{
    BackgroundAnalysis, BackgroundClass, CLEANER_SCHEMA_VERSION, CleanerImageSummary,
    CleanerModelSummary, CleanerOutputAssets, CleanerResult, CleaningAuthorization,
    CleaningPatchMetadata, CleaningPlan, CleaningPlanEntry, CleaningQualityReport,
    CleaningRegionRecord, CleaningRegionStatus, CleaningRetryRecord, CleaningReviewReason,
    CleaningStatistics, CleaningTimingMs, GroundTruthMetrics, OcrCleanerImage, OcrCleanerInput,
    OcrCleanerQuality, OcrCleanerRegion, PixelIntegrityReport, TranslationCleanerInput,
    TranslationCleanerQuality, TranslationCleanerUnit, validate_safe_relative_asset_path,
};
pub use visualization::{render_difference_map, render_review_overlay, render_strategy_overlay};
