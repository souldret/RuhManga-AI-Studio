//! Structured error types for `ruhmanga-editor`.

use std::path::PathBuf;

use thiserror::Error;

pub type EditorResult<T> = Result<T, EditorError>;

#[derive(Debug, Error)]
pub enum EditorError {
    #[error("invalid document ID `{id}`: {reason}")]
    InvalidDocumentId { id: String, reason: String },

    #[error("document `{id}` not found")]
    DocumentNotFound { id: String },

    #[error("invalid region ID `{id}`: {reason}")]
    InvalidRegionId { id: String, reason: String },

    #[error("region `{id}` not found in document `{document_id}`")]
    RegionNotFound { document_id: String, id: String },

    #[error("layer `{id}` not found in document `{document_id}`")]
    LayerNotFound { document_id: String, id: String },

    #[error("layer `{id}` is locked and cannot be modified")]
    LayerLocked { id: String },

    #[error("stale document revision: expected {expected}, current is {current}")]
    StaleRevision { expected: u64, current: u64 },

    #[error("invalid geometry or coordinates: {detail}")]
    InvalidGeometry { detail: String },

    #[error("invalid mask operation: {detail}")]
    InvalidMask { detail: String },

    #[error("operation blocked by protected pixels: {detail}")]
    ProtectedPixelsBlocked { detail: String },

    #[error("source image mismatch or missing: {detail}")]
    SourceMismatch { detail: String },

    #[error("corrupted or missing editor asset `{asset}`: {detail}")]
    CorruptedAsset { asset: String, detail: String },

    #[error("document validation failed: {detail}")]
    ValidationFailed { detail: String },

    #[error("AI region reprocessing failed: {detail}")]
    ReprocessingFailed { detail: String },

    #[error("history operation unavailable: {detail}")]
    HistoryUnavailable { detail: String },

    #[error("security policy rejected path or action: {detail}")]
    SecurityRejected { detail: String },

    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl EditorError {
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
