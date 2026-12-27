//! Structured error types for `ruhmanga-memory`.

use std::path::PathBuf;

use thiserror::Error;

pub type MemoryResult<T> = Result<T, MemoryError>;

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("{entity} `{id}` not found")]
    NotFound { entity: String, id: String },

    #[error("invalid input: {detail}")]
    InvalidInput { detail: String },

    #[error("series isolation violation: {detail}")]
    SeriesIsolationViolation { detail: String },

    #[error("locked memory entry `{id}` cannot be modified without explicit unlock/override")]
    LockedEntryProtected { id: String },

    #[error("memory conflict detected: {detail}")]
    ConflictDetected { detail: String },

    #[error("import/export error: {detail}")]
    ImportExport { detail: String },

    #[error("token budget exceeded for required locked terminology: {detail}")]
    TokenBudgetExceeded { detail: String },

    #[error("storage error: {0}")]
    Storage(#[from] ruhmanga_storage::StorageError),

    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl MemoryError {
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
