//! Classified error types, severity levels, retry eligibility, and recovery hints
//! for `ruhmanga-pipeline`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::stage::PipelineStage;

/// Standardized pipeline error classification codes (Phase V).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineErrorCode {
    InvalidInput,
    InvalidConfiguration,
    MissingModel,
    CorruptedModel,
    RuntimeUnavailable,
    UnsupportedDevice,
    OutOfMemory,
    InferenceFailed,
    InvalidArtifact,
    InvalidRegionMapping,
    SourceMismatch,
    TranslationFailed,
    CleaningFailed,
    TypesettingFailed,
    OutputValidationFailed,
    DiskFull,
    PermissionDenied,
    CheckpointCorrupted,
    JobConflict,
    Cancelled,
    Interrupted,
    InternalError,
}

/// Error severity separating region-local recoverable issues from job-halting fatal failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorSeverity {
    Warning,
    RegionLocal,
    Recoverable,
    Fatal,
}

/// Structured serializable error record stored in `PipelineResult` and `JobManifest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineErrorRecord {
    pub code: PipelineErrorCode,
    pub severity: ErrorSeverity,
    pub retryable: bool,
    pub stage: Option<PipelineStage>,
    pub job_id: Option<String>,
    pub region_id: Option<String>,
    pub message: String,
    pub root_cause: Option<String>,
    pub suggested_recovery: String,
}

/// Main typed error returned by `ruhmanga-pipeline` APIs (boxed inner record keeps `Result` small!).
#[derive(Debug, Error)]
#[error("[{:?}] {}", self.0.code, self.0.message)]
pub struct PipelineError(Box<PipelineErrorRecord>);

impl std::ops::Deref for PipelineError {
    type Target = PipelineErrorRecord;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for PipelineError {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl PipelineError {
    #[must_use]
    pub fn new(
        code: PipelineErrorCode,
        severity: ErrorSeverity,
        retryable: bool,
        message: impl Into<String>,
        suggested_recovery: impl Into<String>,
    ) -> Self {
        Self(Box::new(PipelineErrorRecord {
            code,
            severity,
            retryable,
            stage: None,
            job_id: None,
            region_id: None,
            message: message.into(),
            root_cause: None,
            suggested_recovery: suggested_recovery.into(),
        }))
    }

    #[must_use]
    pub fn with_stage(mut self, stage: PipelineStage) -> Self {
        self.0.stage = Some(stage);
        self
    }

    #[must_use]
    pub fn with_job_id(mut self, job_id: impl Into<String>) -> Self {
        self.0.job_id = Some(job_id.into());
        self
    }

    #[must_use]
    pub fn with_region_id(mut self, region_id: impl Into<String>) -> Self {
        self.0.region_id = Some(region_id.into());
        self
    }

    #[must_use]
    pub fn with_root_cause(mut self, cause: impl Into<String>) -> Self {
        self.0.root_cause = Some(cause.into());
        self
    }

    #[must_use]
    pub fn to_record(&self) -> PipelineErrorRecord {
        (*self.0).clone()
    }

    /// Classifies an I/O error accurately (permission denied, disk full, generic I/O).
    #[must_use]
    pub fn from_io(path: &Path, err: &std::io::Error) -> Self {
        let raw = err.raw_os_error();
        let (code, recovery) = if err.kind() == std::io::ErrorKind::PermissionDenied {
            (
                PipelineErrorCode::PermissionDenied,
                "Check file/directory permissions and close any process holding the file.",
            )
        } else if matches!(raw, Some(112 | 39 | 28))
            || err.to_string().to_ascii_lowercase().contains("no space")
            || err.to_string().to_ascii_lowercase().contains("disk full")
        {
            (
                PipelineErrorCode::DiskFull,
                "Free local disk space before resuming the job.",
            )
        } else {
            (
                PipelineErrorCode::InvalidArtifact,
                "Verify path readability and available storage, then resume the job.",
            )
        };
        Self::new(
            code,
            ErrorSeverity::Fatal,
            false,
            format!("I/O error at `{}`: {err}", path.display()),
            recovery,
        )
        .with_root_cause(err.to_string())
    }

    #[must_use]
    pub fn invalid_input(msg: impl Into<String>) -> Self {
        Self::new(
            PipelineErrorCode::InvalidInput,
            ErrorSeverity::Fatal,
            false,
            msg,
            "Provide a valid, readable PNG, JPEG, or WebP manga image and safe output path.",
        )
    }

    #[must_use]
    pub fn invalid_config(msg: impl Into<String>) -> Self {
        Self::new(
            PipelineErrorCode::InvalidConfiguration,
            ErrorSeverity::Fatal,
            false,
            msg,
            "Review pipeline configuration flags, thresholds, or JSON schema values.",
        )
    }

    #[must_use]
    pub fn missing_model(model_id: &str, detail: impl Into<String>) -> Self {
        Self::new(
            PipelineErrorCode::MissingModel,
            ErrorSeverity::Fatal,
            false,
            detail,
            format!(
                "Install the required model explicitly with: `ruhmanga models download --id {model_id}`"
            ),
        )
    }

    #[must_use]
    pub fn source_mismatch(msg: impl Into<String>) -> Self {
        Self::new(
            PipelineErrorCode::SourceMismatch,
            ErrorSeverity::Fatal,
            false,
            msg,
            "Source image changed or artifact belongs to a different page; create a new job.",
        )
    }

    #[must_use]
    pub fn checkpoint_corrupted(msg: impl Into<String>) -> Self {
        Self::new(
            PipelineErrorCode::CheckpointCorrupted,
            ErrorSeverity::Recoverable,
            false,
            msg,
            "Resume the job to invalidate only the corrupted stage and downstream dependents.",
        )
    }

    #[must_use]
    pub fn cancelled(stage: Option<PipelineStage>) -> Self {
        let mut e = Self::new(
            PipelineErrorCode::Cancelled,
            ErrorSeverity::Recoverable,
            false,
            "Pipeline execution cancelled by operator request.",
            "Resume or create a new job whenever ready.",
        );
        if let Some(s) = stage {
            e = e.with_stage(s);
        }
        e
    }

    #[must_use]
    pub fn interrupted(stage: Option<PipelineStage>, detail: impl Into<String>) -> Self {
        let mut e = Self::new(
            PipelineErrorCode::Interrupted,
            ErrorSeverity::Recoverable,
            true,
            detail,
            "Run `ruhmanga jobs resume --id <job-id>` to continue from the last valid checkpoint.",
        );
        if let Some(s) = stage {
            e = e.with_stage(s);
        }
        e
    }

    #[must_use]
    pub fn job_conflict(job_id: &str, detail: impl Into<String>) -> Self {
        Self::new(
            PipelineErrorCode::JobConflict,
            ErrorSeverity::Fatal,
            false,
            detail,
            "Wait for the active writer to finish or remove stale lock only after confirming no process is running.",
        )
        .with_job_id(job_id)
    }

    /// Global integrity/identity errors that MUST NEVER be silently downgraded by `PreserveAndReview`.
    #[must_use]
    pub fn is_non_ignorable_global_error(&self) -> bool {
        matches!(
            self.0.code,
            PipelineErrorCode::SourceMismatch
                | PipelineErrorCode::InvalidRegionMapping
                | PipelineErrorCode::OutputValidationFailed
                | PipelineErrorCode::InvalidInput
                | PipelineErrorCode::InvalidConfiguration
                | PipelineErrorCode::JobConflict
                | PipelineErrorCode::DiskFull
                | PipelineErrorCode::PermissionDenied
                | PipelineErrorCode::Cancelled
        )
    }
}

pub type PipelineResultError<T> = Result<T, PipelineError>;
