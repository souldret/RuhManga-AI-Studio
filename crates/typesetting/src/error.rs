//! Typed error definitions for `ruhmanga-typesetting`.

use std::path::PathBuf;

use thiserror::Error;

/// Result alias for typesetting operations.
pub type TypesettingResultError<T> = Result<T, TypesettingError>;

/// Errors produced during font discovery/import, Turkish text layout, glyph rendering,
/// transactional cleaning rollback, or pixel-integrity verification.
#[derive(Debug, Error)]
pub enum TypesettingError {
    #[error("invalid typesetting configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("invalid upstream artifact `{artifact}`: {detail}")]
    InvalidUpstreamInput {
        artifact: &'static str,
        detail: String,
    },

    #[error("source image identity mismatch for `{artifact}`: {detail}")]
    SourceMismatch {
        artifact: &'static str,
        detail: String,
    },

    #[error("unsafe or out-of-bounds asset path `{path}`: {detail}")]
    UnsafeAssetPath { path: String, detail: String },

    #[error("font error: {detail}")]
    Font { detail: String },

    #[error("layout failed: {detail}")]
    LayoutFailed { detail: String },

    #[error("rendering failed: {detail}")]
    RenderingFailed { detail: String },

    #[error("pixel integrity violation: {detail}")]
    PixelIntegrityViolation { detail: String },

    #[error("layer `{layer_id}` not found in typesetting result")]
    LayerNotFound { layer_id: String },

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
}

impl TypesettingError {
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
