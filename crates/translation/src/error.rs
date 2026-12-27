//! Typed error definitions for `ruhmanga-translation`.

use std::path::PathBuf;

use ruhmanga_models::ModelError;
use thiserror::Error;

/// Convenience result alias for translation operations.
pub type TranslationResultError<T> = Result<T, TranslationError>;

/// Structured, recoverable error variants for local and optional external translation.
#[derive(Debug, Error)]
pub enum TranslationError {
    #[error("invalid translation configuration: {detail}")]
    InvalidConfig { detail: String },

    #[error("model management error: {0}")]
    Model(#[from] ModelError),

    #[error("llama.cpp runtime executable not found: {detail}")]
    RuntimeNotFound { detail: String },

    #[error("failed to start local llama-server runtime: {detail}")]
    RuntimeStartFailed { detail: String },

    #[error("local llama-server runtime exited unexpectedly: {detail}")]
    RuntimeCrashed { detail: String },

    #[error("local llama-server request or startup timed out after {timeout_secs}s: {detail}")]
    RuntimeTimeout { timeout_secs: u64, detail: String },

    #[error("CUDA translation requested but unavailable or GPU offload failed: {detail}")]
    CudaUnavailable { detail: String },

    #[error("insufficient host memory/VRAM for model `{model_id}`: {detail}")]
    MemoryInsufficient { model_id: String, detail: String },

    #[error("failed to allocate loopback port on 127.0.0.1: {detail}")]
    PortAllocationFailed { detail: String },

    #[error("HTTP communication error with translation backend: {detail}")]
    HttpFailed { detail: String },

    #[error("invalid structured translation output: {detail}")]
    InvalidStructuredOutput { detail: String },

    #[error("prompt exceeds model context budget ({estimated_tokens} > {context_limit}): {detail}")]
    ContextOverflow {
        estimated_tokens: usize,
        context_limit: usize,
        detail: String,
    },

    #[error("external API backend is disabled by default; enable it explicitly with user consent")]
    ExternalApiDisabled,

    #[error("external API error: {detail}")]
    ExternalApiError { detail: String },

    #[error("glossary error: {detail}")]
    Glossary { detail: String },

    #[error("prompt template error: {detail}")]
    Prompt { detail: String },

    #[error("translation cache error: {detail}")]
    Cache { detail: String },

    #[error("invalid OCR input JSON: {detail}")]
    InvalidOcrInput { detail: String },

    #[error("unsupported translation schema version `{found}` (expected `{expected}`)")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },

    #[error("translation cancelled by caller")]
    Cancelled,

    #[error("JSON serialization/deserialization error: {detail}")]
    Json { detail: String },

    #[error("filesystem I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl TranslationError {
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
