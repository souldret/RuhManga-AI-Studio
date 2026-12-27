//! Typed errors for model manifest validation, storage, downloading, and SHA-256 verification.

use std::path::PathBuf;

use thiserror::Error;

/// Convenience result alias for model management operations.
pub type ModelResult<T> = Result<T, ModelError>;

/// Structured error variants for `ruhmanga-models`.
#[derive(Debug, Error)]
pub enum ModelError {
    /// Filesystem I/O failure.
    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Manifest JSON failed parsing or invariant validation.
    #[error("invalid model manifest: {detail}")]
    InvalidManifest { detail: String },

    /// Manifest declares an unsupported schema version.
    #[error("unsupported model manifest schema version {found}; expected {expected}")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },

    /// Requested model ID is not registered.
    #[error("unknown model ID `{model_id}`; available models: {available}")]
    UnknownModel { model_id: String, available: String },

    /// Model ID violates safe identifier syntax.
    #[error("invalid model ID `{model_id}`: {reason}")]
    InvalidModelId { model_id: String, reason: String },

    /// Filename inside manifest is invalid or uses a Windows reserved device name.
    #[error("invalid model filename `{filename}`: {reason}")]
    InvalidFileName { filename: String, reason: String },

    /// Path attempted traversal, absolute escape, or symlink escape outside storage root.
    #[error("unsafe model path rejected: `{path}`")]
    PathTraversal { path: PathBuf },

    /// Model is not installed locally (download must be invoked explicitly).
    #[error(
        "model `{model_id}` is not installed locally; run `ruhmanga models download --id {model_id}` first"
    )]
    ModelNotInstalled { model_id: String },

    /// Local model file size does not match trusted manifest.
    #[error(
        "model `{model_id}` file `{filename}` size mismatch: expected {expected} bytes, found {actual} bytes"
    )]
    SizeMismatch {
        model_id: String,
        filename: String,
        expected: u64,
        actual: u64,
    },

    /// Local or downloaded file SHA-256 digest does not match trusted manifest.
    #[error(
        "model `{model_id}` file `{filename}` SHA-256 mismatch: expected {expected}, computed {actual}"
    )]
    HashMismatch {
        model_id: String,
        filename: String,
        expected: String,
        actual: String,
    },

    /// Downloaded or local file appears to be a Git LFS pointer rather than actual model weights.
    #[error("file `{path}` is a Git LFS pointer instead of binary model weights")]
    GitLfsPointerDetected { path: PathBuf },

    /// Downloaded or local file appears to be an HTML error page rather than binary model weights.
    #[error("file `{path}` appears to be an HTML document instead of binary model weights")]
    HtmlErrorPageDetected { path: PathBuf },

    /// HTTP request returned a non-success status code.
    #[error("HTTP download failed for `{url}` with status {status}")]
    HttpStatus { url: String, status: u16 },

    /// Download exceeded configured maximum byte cap.
    #[error("download for `{filename}` exceeded maximum allowed size ({max_bytes} bytes)")]
    DownloadOversized { filename: String, max_bytes: u64 },

    /// Network, TLS, timeout, or transfer error during download.
    #[error("model download failed for `{url}`: {reason}")]
    DownloadFailed { url: String, reason: String },

    /// Download was cancelled cooperatively by the operator before completion.
    #[error("model download cancelled for `{model_id}`")]
    DownloadCancelled { model_id: String },

    /// Model file failed format sanity or integrity checks.
    #[error("corrupted model `{model_id}`: {detail}")]
    CorruptedModel { model_id: String, detail: String },

    /// Storage root could not be resolved or is not writable.
    #[error("model storage unavailable: {detail}")]
    StorageUnavailable { detail: String },
}

impl ModelError {
    /// Helper preserving filesystem path context for `std::io::Error`.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
