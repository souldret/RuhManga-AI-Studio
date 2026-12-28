//! Typed error hierarchy for `ruhmanga-publication`.

use std::path::PathBuf;

use thiserror::Error;

pub type PublicationResult<T> = Result<T, PublicationError>;

/// Structured publication pipeline error with actionable root cause categories.
#[derive(Debug, Error)]
pub enum PublicationError {
    #[error("invalid publication input: {detail}")]
    InvalidInput { detail: String },

    #[error("invalid publication configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("not found: {entity} `{id}`")]
    NotFound { entity: String, id: String },

    #[error("revision conflict for {entity} `{id}`: expected {expected}, actual {actual}")]
    RevisionConflict {
        entity: String,
        id: String,
        expected: u64,
        actual: u64,
    },

    #[error("invalid branding asset: {detail}")]
    InvalidAsset { detail: String },

    #[error("branding asset `{asset_id}` is in use by: {used_by}")]
    AssetInUse { asset_id: String, used_by: String },

    #[error("missing branding asset `{asset_id}`")]
    MissingAsset { asset_id: String },

    #[error(
        "master image changed since publication plan was created: `{path}` (expected {expected}, actual {actual})"
    )]
    MasterChanged {
        path: String,
        expected: String,
        actual: String,
    },

    #[error("publication blocked: {detail}")]
    PublicationBlocked {
        detail: String,
        reasons: Vec<String>,
    },

    #[error("publication validation failed: {detail}")]
    ValidationFailed { detail: String },

    #[error(
        "strict file size limit not satisfiable for `{filename}`: target {target_bytes} bytes, best {achieved_bytes} bytes"
    )]
    SizeLimitUnsatisfied {
        filename: String,
        target_bytes: u64,
        achieved_bytes: u64,
    },

    #[error("encoding failed: {detail}")]
    EncodingFailed { detail: String },

    #[error("decoding failed: {detail}")]
    DecodingFailed { detail: String },

    #[error("export destination already exists: `{path}`")]
    DestinationExists { path: PathBuf },

    #[error("package verification failed: {detail}")]
    ArchiveVerificationFailed { detail: String },

    #[error("invalid state transition for publication `{id}`: {from} -> {to}")]
    InvalidState {
        id: String,
        from: String,
        to: String,
    },

    #[error("operation cancelled")]
    Cancelled,

    #[error("website integration is not configured: {detail}")]
    WebsiteNotConfigured { detail: String },

    #[error("OS credential storage is unavailable; plaintext fallback is forbidden")]
    CredentialStoreUnavailable,

    #[error("upload rejected: {code}: {message}")]
    UploadRejected { code: String, message: String },

    #[error("unsupported operation: {detail}")]
    UnsupportedOperation { detail: String },

    #[error("storage error: {0}")]
    Storage(#[from] ruhmanga_storage::StorageError),

    #[error("batch error: {0}")]
    Batch(#[from] ruhmanga_batch::BatchError),

    #[error("image error: {0}")]
    Image(#[from] ruhmanga_image::ImageError),

    #[error("typesetting error: {0}")]
    Typesetting(String),

    #[error("archive error: {0}")]
    Zip(String),

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("internal publication error: {detail}")]
    Internal { detail: String },
}

impl PublicationError {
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
    pub fn blocked(detail: impl Into<String>, reasons: Vec<String>) -> Self {
        Self::PublicationBlocked {
            detail: detail.into(),
            reasons,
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
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::Internal {
            detail: detail.into(),
        }
    }

    #[must_use]
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl From<zip::result::ZipError> for PublicationError {
    fn from(err: zip::result::ZipError) -> Self {
        Self::Zip(err.to_string())
    }
}

impl From<ruhmanga_typesetting::TypesettingError> for PublicationError {
    fn from(err: ruhmanga_typesetting::TypesettingError) -> Self {
        Self::Typesetting(err.to_string())
    }
}
