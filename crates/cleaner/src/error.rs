//! Typed error definitions for `ruhmanga-cleaner`.

use std::path::PathBuf;

use thiserror::Error;

/// Result alias for cleaner operations.
pub type CleanerResultError<T> = Result<T, CleanerError>;

/// Errors produced during cleaning authorization, background analysis, classical/AI inpainting,
/// pixel integrity validation, or patch persistence.
#[derive(Debug, Error)]
pub enum CleanerError {
    #[error("invalid cleaner configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("invalid upstream artifact `{artifact}`: {detail}")]
    InvalidUpstreamInput {
        artifact: &'static str,
        detail: String,
    },

    #[error("source image identity mismatch between `{artifact}` and target image: {detail}")]
    SourceMismatch {
        artifact: &'static str,
        detail: String,
    },

    #[error("unsafe or out-of-bounds asset path `{path}`: {detail}")]
    UnsafeAssetPath { path: String, detail: String },

    #[error("required AI inpainting model `{model_id}` is not installed or verified: {detail}")]
    ModelUnavailable { model_id: String, detail: String },

    #[error("LaMa ONNX inference failed: {detail}")]
    InferenceFailed { detail: String },

    #[error("invalid LaMa model output: {detail}")]
    InvalidModelOutput { detail: String },

    #[error("classical reconstruction failed ({method}): {detail}")]
    ClassicalFailed {
        method: &'static str,
        detail: String,
    },

    #[error("pixel integrity violation: {detail}")]
    PixelIntegrityViolation { detail: String },

    #[error("cleaning operation cancelled by caller")]
    Cancelled,

    #[error("filesystem I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON serialization/deserialization error: {detail}")]
    Json { detail: String },

    #[error("image processing error: {0}")]
    Image(#[from] ruhmanga_image::ImageError),

    #[error("inference runtime error: {0}")]
    Inference(#[from] ruhmanga_inference::InferenceError),

    #[error("model management error: {0}")]
    Model(#[from] ruhmanga_models::ModelError),

    #[error("detection schema error: {0}")]
    Detection(#[from] ruhmanga_detection::DetectionError),

    #[error("segmentation schema error: {0}")]
    Segmentation(#[from] ruhmanga_segmentation::SegmentationError),
}

impl CleanerError {
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
