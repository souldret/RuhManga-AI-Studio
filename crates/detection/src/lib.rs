//! RT-DETR manga/manhwa/manhua text and speech bubble detection engine for RuhManga AI Studio.

pub mod association;
pub mod config;
pub mod deduplication;
pub mod engine;
pub mod error;
pub mod postprocessing;
pub mod preprocessing;
pub mod reading_order;
pub mod types;
pub mod visualization;

pub use association::{AssociationStats, associate_text_to_bubbles};
pub use config::{
    ClassThresholds, DeduplicationConfig, DetectionConfig, DetectionTileMode, OverlayConfig,
    ReadingOrderMode,
};
pub use deduplication::{DeduplicationOutcome, deduplicate_cross_tile};
pub use engine::{RtdetrDetector, compute_image_fingerprint, resolve_effective_tile_mode};
pub use error::{DetectionError, DetectionResultError};
pub use postprocessing::{
    CandidateDetection, DecodedTileBatch, InternalTileEdges, RTDETR_MAX_QUERIES,
    decode_rtdetr_outputs,
};
pub use preprocessing::{RTDETR_INPUT_SIZE, RtdetrPreparedInput, prepare_rtdetr_input};
pub use reading_order::assign_reading_order;
pub use types::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionRegion, DetectionResult,
    DetectionStatistics, DetectionTimingMs, ExecutionSummary, ImageRefSummary, ModelRefSummary,
    TileRegionRecord,
};
pub use visualization::render_detection_overlay;
