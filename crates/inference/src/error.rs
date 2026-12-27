//! Typed error definitions for ONNX Runtime initialization, execution providers,
//! tensor validation, and model inference.

use std::path::PathBuf;

use ruhmanga_core::ExecutionProviderState;
use thiserror::Error;

/// Convenience result alias for inference operations.
pub type InferenceResult<T> = Result<T, InferenceError>;

/// Structured error categories for the inference engine.
#[derive(Debug, Error)]
pub enum InferenceError {
    /// ONNX Runtime dynamic library could not be located, validated, or loaded.
    #[error("ONNX Runtime unavailable: {reason}")]
    RuntimeUnavailable {
        reason: String,
        attempted_path: Option<PathBuf>,
    },

    /// Runtime was already initialized in this process with a different library path.
    #[error(
        "ONNX Runtime is already initialized from `{active_path}`; reloading from `{requested_path}` in the same process is not supported"
    )]
    RuntimeAlreadyInitialized {
        active_path: PathBuf,
        requested_path: PathBuf,
    },

    /// Requested execution provider is not compiled, hardware is missing, or dependencies are absent.
    #[error("execution provider `{provider}` unavailable ({state}): {reason}")]
    ProviderUnavailable {
        provider: &'static str,
        state: ExecutionProviderState,
        reason: String,
    },

    /// Execution provider registration or strict session creation failed.
    #[error("execution provider `{provider}` initialization failed: {reason}")]
    ProviderInitializationFailed {
        provider: &'static str,
        reason: String,
    },

    /// Target ONNX model file does not exist or is not a regular file.
    #[error("model file not found: `{path}`")]
    ModelNotFound { path: PathBuf },

    /// ONNX model file could not be read or parsed by ONNX Runtime.
    #[error("invalid ONNX model `{path}`: {reason}")]
    InvalidModel { path: PathBuf, reason: String },

    /// Input tensor shape, element count, or dimensions failed validation.
    #[error("invalid tensor: {reason}")]
    InvalidTensor { reason: String },

    /// Model or input uses a data type not supported by the invoked API.
    #[error("unsupported tensor data type: {detail}")]
    UnsupportedDataType { detail: String },

    /// Model execution failed inside ONNX Runtime.
    #[error("inference execution failed: {reason}")]
    InferenceFailed { reason: String },

    /// Underlying filesystem I/O failure.
    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl InferenceError {
    /// Constructs a `RuntimeUnavailable` error.
    #[must_use]
    pub fn runtime_unavailable(reason: impl Into<String>, attempted_path: Option<PathBuf>) -> Self {
        Self::RuntimeUnavailable {
            reason: reason.into(),
            attempted_path,
        }
    }

    /// Constructs an `InvalidTensor` error.
    #[must_use]
    pub fn invalid_tensor(reason: impl Into<String>) -> Self {
        Self::InvalidTensor {
            reason: reason.into(),
        }
    }

    /// Constructs an `UnsupportedDataType` error.
    #[must_use]
    pub fn unsupported_data_type(detail: impl Into<String>) -> Self {
        Self::UnsupportedDataType {
            detail: detail.into(),
        }
    }
}
