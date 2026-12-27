//! Professional Pure-Rust Turkish Typesetting Engine, Shape-Aware Text Layout,
//! Font Management, and Transactional Non-Destructive Rendering for RuhManga AI Studio.
//!
//! Strictly decoupled from ONNX Runtime, CUDA, and `llama.cpp`!

pub mod balloon;
pub mod config;
pub mod engine;
pub mod error;
pub mod fonts;
pub mod layout;
pub mod rendering;
pub mod rollback;
pub mod turkish;
pub mod types;
pub mod visualization;

pub use balloon::{
    RegionColorAnalysis, analyze_region_colors, bbox_to_clamped_ts_rect, choose_region_style,
    estimate_safe_text_area, horizontal_interval_at_y, partition_shared_bubble_area,
    wcag_contrast_ratio,
};
pub use config::{
    FontRole, FontSizePolicy, FontSlant, FontWeight, LayoutMode, ShadowStyle, StrokeJoin,
    StrokeStyle, StylePreset, TextAlignment, TextStyle, TypesettingConfig, VerticalAlignment,
};
pub use engine::{
    LayerUpdatePatch, PageTypesettingOutput, TypesettingEngine, TypesettingSelfTestReport,
};
pub use error::{TypesettingError, TypesettingResultError};
pub use fonts::{
    FontManager, default_family_for_role, discover_bundled_fonts_dir, resolve_user_fonts_dir,
};
pub use layout::{build_cosmic_attrs, fit_text_layout, measure_shaped_line};
pub use rendering::{
    RenderedTextLayer, composite_text_layer_onto_canvas, render_text_layer,
    verify_typesetting_pixel_integrity,
};
pub use rollback::{
    compose_final_from_original, detect_layer_collisions, plan_cleaning_transactions,
};
pub use turkish::{
    TURKISH_CORE_CHARS, TURKISH_PUNCTUATION_AND_SYMBOLS, TextCaseTransform,
    apply_turkish_case_transform, count_non_whitespace_graphemes, non_whitespace_content_matches,
    normalize_turkish_nfc, split_words_grapheme_safe, turkish_lowercase, turkish_uppercase,
};
pub use types::{
    CleanerPatchRef, CleanerTsAssets, CleanerTsImage, CleanerTsInput, CleanerTsQuality,
    CleanerTsRegion, CleaningTransactionGroup, DetectionTsImage, DetectionTsInput,
    DetectionTsRegion, FontCoverageReport, FontDescriptor, FontSelection, FontSource,
    LayoutRetryRecord, LayoutShape, SafeTextArea, TYPESETTING_SCHEMA_VERSION, TextLayer,
    TextLayerStatus, TextLayout, TextLineMetrics, TranslationTsInput, TranslationTsSource,
    TranslationTsUnit, TsBBox, TsRect, TypesettingAuthorization, TypesettingImageSummary,
    TypesettingOutputAssets, TypesettingPixelIntegrity, TypesettingPlan, TypesettingQualityReport,
    TypesettingResult, TypesettingReviewReason, TypesettingStatistics, TypesettingTimingMs,
    bytes_to_lower_hex, compute_image_fingerprint, validate_safe_relative_asset_path,
};
pub use visualization::{
    render_difference_map, render_line_layout_overlay, render_rollback_and_review_overlay,
    render_safe_area_and_shape_overlay,
};
