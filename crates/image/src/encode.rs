//! Safe image encoding and atomic file persistence (PNG lossless, JPEG quality, WebP lossless).
//!
//! # Metadata & Lossless Policy
//! - PNG and WebP lossless preserve the decoded pixel buffer bit-for-bit for supported formats.
//! - Original container metadata (ICC profiles, EXIF tags, ancillary chunks) is NOT guaranteed
//!   to be preserved verbatim across re-encoding.
//! - Lossy WebP encoding is intentionally NOT claimed because pure-Rust `image-webp` only
//!   provides lossless WebP encoding.

use std::fs::File;
use std::io::{BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder};
use serde::{Deserialize, Serialize};

use crate::buffer::{ImageBuffer, PixelFormat};
use crate::decode::{ImageFormat, inspect_image_file};
use crate::error::{ImageError, ImageResult};
use crate::geometry::ImageSize;
use crate::limits::ImageLimits;

/// PNG lossless compression effort (distinct from lossy quality).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PngCompression {
    Fast,
    #[default]
    Default,
    Best,
}

/// Supported output encoding formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum OutputFormat {
    /// Lossless PNG encoding (RGB8, RGBA8, Grayscale8).
    Png { compression: PngCompression },
    /// Lossy JPEG encoding (`quality`: 1..=100; RGB8 or Grayscale8; RGBA8 is flattened).
    Jpeg { quality: u8 },
    /// Lossless WebP encoding via pure-Rust `image-webp` (RGB8, RGBA8; Grayscale8 promoted to RGB8).
    WebpLossless,
}

impl OutputFormat {
    /// Infers an `OutputFormat` from a file extension when the caller did not specify one explicitly.
    pub fn from_extension(path: &Path) -> ImageResult<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| ImageError::UnsupportedFormat {
                detail: format!(
                    "output path `{}` has no recognized extension",
                    path.display()
                ),
            })?;
        match ext.as_str() {
            "png" => Ok(Self::Png {
                compression: PngCompression::Default,
            }),
            "jpg" | "jpeg" => Ok(Self::Jpeg { quality: 92 }),
            "webp" => Ok(Self::WebpLossless),
            other => Err(ImageError::UnsupportedFormat {
                detail: format!(
                    "unsupported output extension `.{other}`; supported: .png, .jpg/.jpeg, .webp"
                ),
            }),
        }
    }

    /// Corresponding container format.
    #[must_use]
    pub const fn container_format(self) -> ImageFormat {
        match self {
            Self::Png { .. } => ImageFormat::Png,
            Self::Jpeg { .. } => ImageFormat::Jpeg,
            Self::WebpLossless => ImageFormat::Webp,
        }
    }
}

/// Options controlling safe file saving behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveOptions {
    /// Output format and encoder settings.
    pub format: OutputFormat,
    /// Must be explicitly `true` to replace an existing output file (default: `false`).
    pub overwrite: bool,
    /// Background RGB color used when flattening `Rgba8` to JPEG (default: white `[255, 255, 255]`).
    pub jpeg_alpha_background: [u8; 3],
    /// Verify written file header dimensions after saving (default: `true`).
    pub verify_after_save: bool,
}

impl SaveOptions {
    /// Creates safe default options (`overwrite = false`, white JPEG alpha background).
    #[must_use]
    pub const fn new(format: OutputFormat) -> Self {
        Self {
            format,
            overwrite: false,
            jpeg_alpha_background: [255, 255, 255],
            verify_after_save: true,
        }
    }

    /// Enables or disables replacing an existing file.
    #[must_use]
    pub const fn with_overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }
}

/// Summary returned after safely persisting an image to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedImageInfo {
    pub path: PathBuf,
    pub format: ImageFormat,
    pub size: ImageSize,
    pub bytes_written: u64,
    pub verified: bool,
}

/// Encodes an `ImageBuffer` into an in-memory byte vector.
pub fn encode_image_to_bytes(
    image: &ImageBuffer,
    format: OutputFormat,
    jpeg_alpha_background: [u8; 3],
) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    encode_into_writer(
        image,
        format,
        jpeg_alpha_background,
        &mut Cursor::new(&mut out),
    )?;
    Ok(out)
}

/// Safely saves `image` to `output_path` using a sibling temporary file and atomic rename.
///
/// - Refuses to overwrite `source_path` (if provided) regardless of `overwrite`.
/// - Refuses to overwrite an existing `output_path` unless `options.overwrite == true`.
/// - Cleans up temporary files automatically if encoding, flushing, or renaming fails.
pub fn save_image_file(
    image: &ImageBuffer,
    output_path: &Path,
    source_path: Option<&Path>,
    options: &SaveOptions,
    limits: &ImageLimits,
) -> ImageResult<SavedImageInfo> {
    if output_path.as_os_str().is_empty() {
        return Err(ImageError::InvalidConfig {
            detail: "output path cannot be empty".to_owned(),
        });
    }

    if let Some(src) = source_path
        && same_path_or_canonical(src, output_path)
    {
        return Err(ImageError::ExistingOutput {
            path: output_path.to_path_buf(),
        });
    }

    if output_path.exists() && !options.overwrite {
        return Err(ImageError::ExistingOutput {
            path: output_path.to_path_buf(),
        });
    }

    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|err| ImageError::io(parent, err))?;
    }

    let temp_path = build_temp_path(parent, output_path);
    let write_result = (|| -> ImageResult<u64> {
        let file = File::create(&temp_path).map_err(|err| ImageError::io(&temp_path, err))?;
        let mut writer = BufWriter::new(file);
        encode_into_writer(
            image,
            options.format,
            options.jpeg_alpha_background,
            &mut writer,
        )?;
        writer
            .flush()
            .map_err(|err| ImageError::io(&temp_path, err))?;
        let inner = writer
            .into_inner()
            .map_err(|err| ImageError::io(&temp_path, err.into_error()))?;
        inner
            .sync_all()
            .map_err(|err| ImageError::io(&temp_path, err))?;
        let bytes_written = std::fs::metadata(&temp_path)
            .map_err(|err| ImageError::io(&temp_path, err))?
            .len();
        Ok(bytes_written)
    })();

    let bytes_written = match write_result {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }
    };

    if let Err(err) = persist_temp_file(&temp_path, output_path, options.overwrite) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    let verified = if options.verify_after_save {
        let inspected = inspect_image_file(output_path, limits)?;
        if inspected.width != image.width() || inspected.height != image.height() {
            return Err(ImageError::EncodeFailed {
                detail: format!(
                    "post-save verification failed: expected {}x{}, got {}x{}",
                    image.width(),
                    image.height(),
                    inspected.width,
                    inspected.height
                ),
            });
        }
        true
    } else {
        false
    };

    Ok(SavedImageInfo {
        path: output_path.to_path_buf(),
        format: options.format.container_format(),
        size: image.size(),
        bytes_written,
        verified,
    })
}

fn encode_into_writer<W: Write>(
    image: &ImageBuffer,
    format: OutputFormat,
    jpeg_alpha_background: [u8; 3],
    writer: &mut W,
) -> ImageResult<()> {
    match format {
        OutputFormat::Png { compression } => {
            let comp = match compression {
                PngCompression::Fast => CompressionType::Fast,
                PngCompression::Default => CompressionType::Default,
                PngCompression::Best => CompressionType::Best,
            };
            let color = match image.format() {
                PixelFormat::Grayscale8 => ExtendedColorType::L8,
                PixelFormat::Rgb8 => ExtendedColorType::Rgb8,
                PixelFormat::Rgba8 => ExtendedColorType::Rgba8,
            };
            let encoder = PngEncoder::new_with_quality(writer, comp, FilterType::Adaptive);
            encoder
                .write_image(image.as_bytes(), image.width(), image.height(), color)
                .map_err(|err| ImageError::EncodeFailed {
                    detail: format!("PNG encode failed: {err}"),
                })
        }
        OutputFormat::Jpeg { quality } => {
            if quality == 0 || quality > 100 {
                return Err(ImageError::InvalidConfig {
                    detail: format!("JPEG quality must be in 1..=100, got {quality}"),
                });
            }
            let encoder = JpegEncoder::new_with_quality(writer, quality);
            match image.format() {
                PixelFormat::Rgb8 => encoder
                    .write_image(
                        image.as_bytes(),
                        image.width(),
                        image.height(),
                        ExtendedColorType::Rgb8,
                    )
                    .map_err(|err| ImageError::EncodeFailed {
                        detail: format!("JPEG encode failed: {err}"),
                    }),
                PixelFormat::Grayscale8 => encoder
                    .write_image(
                        image.as_bytes(),
                        image.width(),
                        image.height(),
                        ExtendedColorType::L8,
                    )
                    .map_err(|err| ImageError::EncodeFailed {
                        detail: format!("JPEG encode failed: {err}"),
                    }),
                PixelFormat::Rgba8 => {
                    let flattened = image.to_rgb8(Some(jpeg_alpha_background))?;
                    encoder
                        .write_image(
                            flattened.as_bytes(),
                            flattened.width(),
                            flattened.height(),
                            ExtendedColorType::Rgb8,
                        )
                        .map_err(|err| ImageError::EncodeFailed {
                            detail: format!("JPEG encode failed: {err}"),
                        })
                }
            }
        }
        OutputFormat::WebpLossless => {
            let encoder = WebPEncoder::new_lossless(writer);
            match image.format() {
                PixelFormat::Rgb8 => encoder
                    .write_image(
                        image.as_bytes(),
                        image.width(),
                        image.height(),
                        ExtendedColorType::Rgb8,
                    )
                    .map_err(|err| ImageError::EncodeFailed {
                        detail: format!("WebP lossless encode failed: {err}"),
                    }),
                PixelFormat::Rgba8 => encoder
                    .write_image(
                        image.as_bytes(),
                        image.width(),
                        image.height(),
                        ExtendedColorType::Rgba8,
                    )
                    .map_err(|err| ImageError::EncodeFailed {
                        detail: format!("WebP lossless encode failed: {err}"),
                    }),
                PixelFormat::Grayscale8 => {
                    // Pure-Rust image-webp encodes RGB8/RGBA8; promote L8 losslessly to RGB8.
                    let rgb = image.to_rgb8(None)?;
                    encoder
                        .write_image(
                            rgb.as_bytes(),
                            rgb.width(),
                            rgb.height(),
                            ExtendedColorType::Rgb8,
                        )
                        .map_err(|err| ImageError::EncodeFailed {
                            detail: format!("WebP lossless encode failed: {err}"),
                        })
                }
            }
        }
    }
}

fn persist_temp_file(temp_path: &Path, dst_path: &Path, overwrite: bool) -> ImageResult<()> {
    if !dst_path.exists() {
        return std::fs::rename(temp_path, dst_path).map_err(|err| ImageError::io(dst_path, err));
    }

    if !overwrite {
        return Err(ImageError::ExistingOutput {
            path: dst_path.to_path_buf(),
        });
    }

    // On Windows, `std::fs::rename` does not replace an existing file.
    // Use a safe backup swap so an interrupted replacement never leaves both files missing.
    let backup_path = build_temp_path(
        dst_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
        dst_path,
    );
    std::fs::rename(dst_path, &backup_path).map_err(|err| ImageError::io(dst_path, err))?;

    match std::fs::rename(temp_path, dst_path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup_path);
            Ok(())
        }
        Err(err) => {
            // Roll back original file if final rename fails.
            let _ = std::fs::rename(&backup_path, dst_path);
            Err(ImageError::io(dst_path, err))
        }
    }
}

fn build_temp_path(parent: &Path, dst_path: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let stem = dst_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".to_owned());
    let ext = dst_path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tmp".to_owned());
    parent.join(format!(".{stem}.ruhmanga_tmp_{pid}_{nanos}.{ext}"))
}

fn same_path_or_canonical(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}
