//! Typed error hierarchy for `ruhmanga-batch`.

use std::path::PathBuf;

use thiserror::Error;

pub type BatchResult<T> = Result<T, BatchError>;

/// Structured batch processing error with actionable root cause categories.
#[derive(Debug, Error)]
pub enum BatchError {
    #[error("invalid batch input: {detail}")]
    InvalidInput { detail: String },

    #[error("invalid batch configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("not found: {entity} `{id}`")]
    NotFound { entity: String, id: String },

    #[error("invalid state transition for {entity} `{id}`: {from} -> {to}")]
    InvalidStateTransition {
        entity: String,
        id: String,
        from: String,
        to: String,
    },

    #[error(
        "import plan changed (expected revision {expected}, current {actual}) — refresh preview"
    )]
    RevisionConflict { expected: u64, actual: u64 },

    #[error("source inputs changed since import preview: {detail}")]
    SourceChanged { detail: String },

    #[error("archive rejected: {detail}")]
    ArchiveRejected { detail: String },

    #[error("archive exceeds configured security limit `{limit}` ({detail})")]
    ArchiveLimitExceeded { limit: String, detail: String },

    #[error("archive entry `{entry}` rejected: {reason}")]
    UnsafeArchiveEntry { entry: String, reason: String },

    #[error("database error: {0}")]
    Storage(#[from] ruhmanga_storage::StorageError),

    #[error("memory error: {0}")]
    Memory(#[from] ruhmanga_memory::MemoryError),

    #[error("pipeline error: {0}")]
    Pipeline(#[from] ruhmanga_pipeline::PipelineError),

    #[error("image error: {0}")]
    Image(#[from] ruhmanga_image::ImageError),

    #[error("editor error: {0}")]
    Editor(String),

    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("archive error: {0}")]
    Zip(String),

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error(
        "insufficient disk space at `{path}`: required {required_bytes} bytes, available {available_bytes} bytes"
    )]
    InsufficientDiskSpace {
        path: PathBuf,
        required_bytes: u64,
        available_bytes: u64,
    },

    #[error("manual edits exist for page `{page_id}`; explicit overwrite approval is required")]
    ManualEditConflict { page_id: String },

    #[error("export blocked: {detail}")]
    ExportBlocked { detail: String },

    #[error("export destination already exists: `{path}`")]
    DestinationExists { path: PathBuf },

    #[error(
        "stale claim for page task `{task_id}`: worker response rejected (ownership changed or attempt superseded)"
    )]
    StaleClaim { task_id: String },

    #[error("operation cancelled")]
    Cancelled,

    #[error("internal batch error: {detail}")]
    Internal { detail: String },
}

impl BatchError {
    #[must_use]
    pub fn invalid_input(detail: impl Into<String>) -> Self {
        Self::InvalidInput {
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn invalid_config(detail: impl Into<String>) -> Self {
        Self::InvalidConfig {
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn not_found(entity: impl Into<String>, id: impl Into<String>) -> Self {
        Self::NotFound {
            entity: entity.into(),
            id: id.into(),
        }
    }

    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: &std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source: std::io::Error::new(source.kind(), source.to_string()),
        }
    }

    #[must_use]
    pub fn serialization(err: impl std::fmt::Display) -> Self {
        Self::Serialization(err.to_string())
    }

    #[must_use]
    pub fn io_kind(
        path: impl Into<PathBuf>,
        kind: std::io::ErrorKind,
        message: impl Into<String>,
    ) -> Self {
        Self::Io {
            path: path.into(),
            source: std::io::Error::new(kind, message.into()),
        }
    }

    #[must_use]
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl From<zip::result::ZipError> for BatchError {
    fn from(err: zip::result::ZipError) -> Self {
        Self::Zip(err.to_string())
    }
}
