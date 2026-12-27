//! Core error types for RuhManga AI Studio.

use std::path::PathBuf;
use thiserror::Error;

/// Convenience result alias for core operations.
pub type CoreResult<T> = Result<T, CoreError>;

/// Structured, extensible error enum for core library operations.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Input supplied by a caller or external command failed validation.
    #[error("invalid input: {message}")]
    InvalidInput { message: String },

    /// An external diagnostic command failed to spawn or exited abnormally.
    #[error("command `{program}` failed: {reason}")]
    CommandFailed { program: String, reason: String },

    /// A filesystem or I/O operation failed at a specific path.
    #[error("I/O error at `{path}`: {source}")]
    PathIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A generic I/O error without an associated filesystem path.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// An environment probe could not parse or inspect system data.
    #[error("environment probe `{probe}` failed: {reason}")]
    EnvironmentProbe { probe: &'static str, reason: String },

    /// Operation is recognized architecturally but intentionally not implemented yet.
    #[error("unsupported operation: {feature}")]
    UnsupportedOperation { feature: &'static str },
}

impl CoreError {
    /// Creates an `InvalidInput` error with a descriptive message.
    #[must_use]
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::InvalidInput {
            message: message.into(),
        }
    }

    /// Creates a `CommandFailed` error for an external tool invocation.
    #[must_use]
    pub fn command_failed(program: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::CommandFailed {
            program: program.into(),
            reason: reason.into(),
        }
    }

    /// Creates a `PathIo` error preserving the original Unicode path and `io::Error`.
    #[must_use]
    pub fn path_io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::PathIo {
            path: path.into(),
            source,
        }
    }

    /// Creates an `EnvironmentProbe` error.
    #[must_use]
    pub fn environment_probe(probe: &'static str, reason: impl Into<String>) -> Self {
        Self::EnvironmentProbe {
            probe,
            reason: reason.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn invalid_input_formats_cleanly() {
        let err = CoreError::invalid_input("missing GPU column");
        assert_eq!(err.to_string(), "invalid input: missing GPU column");
    }

    #[test]
    fn path_io_preserves_turkish_unicode_paths_and_source() {
        let turkish_path = PathBuf::from(r"C:\Kullanıcılar\Çeviri\Bölüm_01_ŞİĞÜÖÇ\sayfa.png");
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file not found");
        let err = CoreError::path_io(turkish_path, io_err);

        let rendered = err.to_string();
        assert!(rendered.contains("Çeviri"));
        assert!(rendered.contains("Bölüm_01_ŞİĞÜÖÇ"));
        assert!(err.source().is_some());
    }

    #[test]
    fn command_failed_retains_program_and_reason() {
        let err = CoreError::command_failed("nvidia-smi", "exit code 1");
        assert_eq!(err.to_string(), "command `nvidia-smi` failed: exit code 1");
    }
}
