//! Typed error hierarchy for `ruhmanga-image`.

use std::path::PathBuf;

use thiserror::Error;

/// Convenience result alias for image processing operations.
pub type ImageResult<T> = Result<T, ImageError>;

/// Structured error categories for decoding, encoding, limits, geometry, tiling,
/// masking, and tensor preprocessing.
#[derive(Debug, Error)]
pub enum ImageError {
    /// Filesystem or stream I/O failure.
    #[error("I/O error at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Source image file does not exist or is not a regular file.
    #[error("image file not found: `{path}`")]
    FileNotFound { path: PathBuf },

    /// Format is not supported (detected from file content, not merely extension).
    #[error("unsupported image format: {detail}")]
    UnsupportedFormat { detail: String },

    /// Animated / multi-frame image (e.g., APNG or animated WebP) rejected explicitly.
    #[error(
        "animated or multi-frame `{format}` images are not supported in this stage; refusing to silently drop frames"
    )]
    UnsupportedAnimatedImage { format: &'static str },

    /// Image data could not be decoded due to corruption, truncation, or invalid headers.
    #[error("corrupted or invalid image data: {detail}")]
    CorruptedImage { detail: String },

    /// Image or operation exceeded configured `ImageLimits`.
    #[error("image limit exceeded ({limit}): actual {actual} > limit {max}")]
    LimitExceeded {
        limit: &'static str,
        actual: u64,
        max: u64,
    },

    /// Checked integer arithmetic overflowed during size, stride, offset, or tensor calculation.
    #[error("arithmetic overflow while computing `{context}`")]
    ArithmeticOverflow { context: &'static str },

    /// Zero-sized or invalid dimensions.
    #[error("invalid dimensions: {detail}")]
    InvalidDimensions { detail: String },

    /// Invalid or empty pixel rectangle.
    #[error("invalid rectangle: {detail}")]
    InvalidRect { detail: String },

    /// Requested rectangle or coordinate exceeds image bounds under strict validation.
    #[error("out of bounds: {detail}")]
    OutOfBounds { detail: String },

    /// Buffer byte length does not match expected `width * height * channels`.
    #[error("buffer length mismatch: expected {expected} bytes, got {actual} bytes")]
    BufferLengthMismatch { expected: usize, actual: usize },

    /// Dimensions of two images or an image and mask do not match.
    #[error("dimension mismatch: {detail}")]
    DimensionMismatch { detail: String },

    /// Output path already exists or matches source path and overwrite was not explicitly enabled.
    #[error("refusing to overwrite existing file `{path}` without explicit overwrite permission")]
    ExistingOutput { path: PathBuf },

    /// Encoding failed.
    #[error("image encoding failed: {detail}")]
    EncodeFailed { detail: String },

    /// Invalid configuration parameter (tiling, resize, normalization, or transform).
    #[error("invalid configuration: {detail}")]
    InvalidConfig { detail: String },

    /// Tile manifest is malformed, unsupported, missing tiles, or contains duplicate entries.
    #[error("invalid tile manifest: {detail}")]
    InvalidManifest { detail: String },

    /// Untrusted path attempted directory traversal or escaped the allowed root directory.
    #[error("unsafe path rejected (traversal or outside root): `{path}`")]
    PathTraversal { path: PathBuf },

    /// Tensor conversion or validation failed.
    #[error("invalid tensor configuration or data: {detail}")]
    InvalidTensor { detail: String },
}

impl ImageError {
    /// Helper for `Io` errors preserving path context.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
