//! Typed error hierarchy for `ruhmanga-ocr`.

use std::path::PathBuf;

use ruhmanga_detection::DetectionError;
use ruhmanga_image::ImageError;
use ruhmanga_inference::InferenceError;
use ruhmanga_models::ModelError;
use ruhmanga_segmentation::SegmentationError;
use thiserror::Error;

/// Convenience result alias for OCR operations.
pub type OcrResultError<T> = Result<T, OcrError>;

/// Errors produced during OCR model loading, preprocessing, decoding, routing, or validation.
#[derive(Debug, Error)]
pub enum OcrError {
    #[error("model management error: {0}")]
    Model(#[from] ModelError),

    #[error("inference error: {0}")]
    Inference(#[from] InferenceError),

    #[error("image error: {0}")]
    Image(#[from] ImageError),

    #[error("detection error: {0}")]
    Detection(#[from] DetectionError),

    #[error("segmentation error: {0}")]
    Segmentation(#[from] SegmentationError),

    #[error("I/O error on `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON serialization error: {detail}")]
    Json { detail: String },

    #[error("source image mismatch: {detail}")]
    SourceImageMismatch { detail: String },

    #[error(
        "detection result lacks a source image fingerprint ({detail}); pass `--allow-unverified-source` to explicitly override"
    )]
    UnverifiedSourceImage { detail: String },

    #[error("invalid OCR configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("invalid OCR model contract: {detail}")]
    InvalidModelContract { detail: String },

    #[error("invalid OCR model output: {detail}")]
    InvalidModelOutput { detail: String },

    #[error("vocabulary mismatch for model `{model_id}`: {detail}")]
    VocabularyMismatch { model_id: String, detail: String },

    #[error("unsupported OCR language `{language}`: {detail}")]
    UnsupportedLanguage { language: String, detail: String },

    #[error("unsupported OCR result schema_version {found} (expected {expected})")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },
}

impl OcrError {
    /// Builds an `Io` error preserving the offending path.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
