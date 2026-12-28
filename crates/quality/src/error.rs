//! Typed error model for `ruhmanga-quality`.

use std::path::Path;

use thiserror::Error;

pub type QualityResult<T> = Result<T, QualityError>;

#[derive(Debug, Error)]
pub enum QualityError {
    #[error("invalid quality configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("invalid quality input: {detail}")]
    InvalidInput { detail: String },

    #[error("{entity} `{id}` not found")]
    NotFound { entity: String, id: String },

    #[error("revision conflict for {entity} `{id}`: expected {expected}, found {actual}")]
    RevisionConflict {
        entity: String,
        id: String,
        expected: u64,
        actual: u64,
    },

    #[error("mandatory rule `{rule_id}` cannot be disabled")]
    MandatoryRuleCannotBeDisabled { rule_id: String },

    #[error("deterministic critical violation `{issue_id}` cannot be bypassed via `{decision}`")]
    DeterministicBypassForbidden { issue_id: String, decision: String },

    #[error(
        "manual or locked edit protection blocked automatic modification on `{target}`: {detail}"
    )]
    ManualEditProtected { target: String, detail: String },

    #[error("correction retry budget exhausted for issue `{issue_id}` (max {max_attempts})")]
    RetryBudgetExhausted { issue_id: String, max_attempts: u32 },

    #[error("stale correction candidate `{candidate_id}`: {reason}")]
    StaleCandidate {
        candidate_id: String,
        reason: String,
    },

    #[error("correction candidate validation failed: {detail}")]
    CandidateValidationFailed { detail: String },

    #[error("publication blocked by quality gate: {detail}")]
    PublicationGateBlocked { detail: String },

    #[error("quality check cancelled")]
    Cancelled,

    #[error("security policy rejected path or input: {detail}")]
    SecurityRejected { detail: String },

    #[error("I/O error at `{path}`: {detail}")]
    Io { path: String, detail: String },

    #[error("serialization error: {detail}")]
    Serialization { detail: String },

    #[error("storage error: {0}")]
    Storage(#[from] ruhmanga_storage::StorageError),

    #[error("memory error: {0}")]
    Memory(#[from] ruhmanga_memory::MemoryError),

    #[error("batch error: {0}")]
    Batch(#[from] ruhmanga_batch::BatchError),

    #[error("publication error: {0}")]
    Publication(#[from] ruhmanga_publication::PublicationError),

    #[error("editor error: {0}")]
    Editor(#[from] ruhmanga_editor::EditorError),

    #[error("image error: {0}")]
    Image(#[from] ruhmanga_image::ImageError),
}

impl QualityError {
    #[must_use]
    pub fn invalid_config(detail: impl Into<String>) -> Self {
        Self::InvalidConfig {
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn invalid_input(detail: impl Into<String>) -> Self {
        Self::InvalidInput {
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
    pub fn io(path: &Path, err: &std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            detail: err.to_string(),
        }
    }

    #[must_use]
    pub fn serialization(err: serde_json::Error) -> Self {
        Self::Serialization {
            detail: err.to_string(),
        }
    }

    #[must_use]
    pub fn security(detail: impl Into<String>) -> Self {
        Self::SecurityRejected {
            detail: detail.into(),
        }
    }
}
