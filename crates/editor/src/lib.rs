//! Authoritative Non-Destructive Interactive Manga Editor Engine (`ruhmanga-editor`).
//!
//! Provides revisioned documents, canonical coordinate math, original-resolution mask
//! painting (brush/eraser/polygon/rectangle/protection), non-destructive clone stamp,
//! bounded undo/redo history, atomic autosave & crash recovery, region-level isolated AI
//! reprocessing, and Rust final composition with bit-exact pixel integrity verification.

pub mod clone_stamp;
pub mod compositor;
pub mod coordinates;
pub mod document;
pub mod error;
pub mod history;
pub mod masks;
pub mod reprocessing;
pub mod service;
pub mod storage;

pub use clone_stamp::{CloneSourcePolicy, CloneStampInput, CloneStampResult, execute_clone_stamp};
pub use compositor::{
    EditorExportReport, EditorValidationReport, compose_and_validate_document, crop_canvas_tile,
    default_lossless_png_format, export_verified_document, render_editable_text_layer,
};
pub use coordinates::{
    ImageRect, Point2D, PreviewMapping, ViewportTransform, local_to_original, original_to_local,
    rotate_point, round_and_clip_pixel, validate_simple_polygon,
};
pub use document::{
    AiCandidateKind, AiCandidateRecord, BubbleGeometry, EDITOR_DOCUMENT_SCHEMA_VERSION,
    EditProvenance, EditableArtworkPatch, EditableCleaningPatch, EditableMaskState,
    EditableOcrState, EditableRegion, EditableTextLayer, EditableTranslationState, EditorDocument,
    EditorLayerKind, EditorStageMetrics, LayerStackEntry,
};
pub use error::{EditorError, EditorResult};
pub use history::{
    DEFAULT_HISTORY_MEMORY_BUDGET_BYTES, DEFAULT_MAX_HISTORY_ENTRIES, EditorHistory, HistoryEntry,
    HistoryEntrySummary,
};
pub use masks::{
    BrushShape, MaskSelectionInput, MaskSelectionOperation, MaskSelectionShape, MaskStrokeInput,
    MaskStrokeMode, RegionMaskPlanes, binary_plane_to_image,
};
pub use reprocessing::{
    RegionCleanMethod, RetranslateAction, run_region_cleaning, run_region_ocr_via_worker,
    run_region_retranslation_local,
};
pub use ruhmanga_detection::{DetectionBBox, DetectionClass};
pub use service::{EditorCommand, EditorService, EditorSessionSnapshot};
pub use storage::{EditorWorkspace, RecoveryReport, sha256_hex_bytes};
