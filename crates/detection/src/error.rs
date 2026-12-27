//! Typed errors for RT-DETR detection, postprocessing, deduplication, and visualization.

use thiserror::Error;

/// Convenience result alias for detection operations.
pub type DetectionResultError<T> = Result<T, DetectionError>;

/// Structured error categories for `ruhmanga-detection`.
#[derive(Debug, Error)]
pub enum DetectionError {
    #[error("model management error: {0}")]
    Model(#[from] ruhmanga_models::ModelError),

    #[error("inference error: {0}")]
    Inference(#[from] ruhmanga_inference::InferenceError),

    #[error("image processing error: {0}")]
    Image(#[from] ruhmanga_image::ImageError),

    #[error("invalid detection configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("invalid model output contract: {detail}")]
    InvalidModelOutput { detail: String },

    #[error("serialization error: {detail}")]
    Serialization { detail: String },
}
