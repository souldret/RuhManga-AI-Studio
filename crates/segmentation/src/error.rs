//! Typed error hierarchy for `ruhmanga-segmentation`.

use std::path::PathBuf;

use ruhmanga_detection::DetectionError;
use ruhmanga_image::ImageError;
use ruhmanga_inference::InferenceError;
use ruhmanga_models::ModelError;
use thiserror::Error;

/// Convenience result alias for segmentation operations.
pub type SegmentationResultError<T> = Result<T, SegmentationError>;

/// Errors produced during text segmentation, mask refinement, validation, or serialization.
#[derive(Debug, Error)]
pub enum SegmentationError {
    #[error("model management error: {0}")]
    Model(#[from] ModelError),

    #[error("inference error: {0}")]
    Inference(#[from] InferenceError),

    #[error("image error: {0}")]
    Image(#[from] ImageError),

    #[error("detection error: {0}")]
    Detection(#[from] DetectionError),

    #[error("I/O error on `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON serialization error: {detail}")]
    Json { detail: String },

    #[error("source image mismatch with detection result: {detail}")]
    SourceImageMismatch { detail: String },

    #[error(
        "detection result lacks a source image fingerprint ({detail}); pass `--allow-unverified-source` to explicitly override"
    )]
    UnverifiedSourceImage { detail: String },

    #[error("invalid detection input: {detail}")]
    InvalidDetectionInput { detail: String },

    #[error("invalid segmentation configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("invalid segmentation model contract: {detail}")]
    InvalidModelContract { detail: String },

    #[error("invalid segmentation model output: {detail}")]
    InvalidModelOutput { detail: String },

    #[error("invalid mask asset path `{path}`: {reason}")]
    InvalidAssetPath { path: String, reason: String },

    #[error("unsupported segmentation result schema_version {found} (expected {expected})")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },
}

impl SegmentationError {
    /// Builds an `Io` error preserving the offending path.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
