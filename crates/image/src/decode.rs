//! Safe content-based image inspection and decoding (PNG, JPEG, WebP).
//!
//! - Detects format from magic bytes rather than trusting file extensions.
//! - Rejects animated APNG and animated WebP explicitly (never silently drops frames).
//! - Applies EXIF orientation so all returned dimensions and coordinates are canonical.
//! - Enforces `ImageLimits` prior to full decode allocation.
//! - Discloses 16-bit / float-to-8-bit downconversion transparently.

use std::io::Cursor;
use std::path::Path;

use image::metadata::Orientation;
use image::{ColorType, ImageDecoder, ImageFormat as RsFormat, ImageReader};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::buffer::{ImageBuffer, PixelFormat};
use crate::error::{ImageError, ImageResult};
use crate::geometry::ImageSize;
use crate::limits::{ImageLimits, checked_buffer_bytes};

/// Supported input image container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    /// Human-readable canonical format label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
        }
    }

    fn from_image_rs(fmt: RsFormat) -> ImageResult<Self> {
        match fmt {
            RsFormat::Png => Ok(Self::Png),
            RsFormat::Jpeg => Ok(Self::Jpeg),
            RsFormat::WebP => Ok(Self::Webp),
            other => Err(ImageError::UnsupportedFormat {
                detail: format!(
                    "format `{other:?}` is not supported; supported formats are PNG, JPEG, and WebP"
                ),
            }),
        }
    }

    fn to_image_rs(self) -> RsFormat {
        match self {
            Self::Png => RsFormat::Png,
            Self::Jpeg => RsFormat::Jpeg,
            Self::Webp => RsFormat::WebP,
        }
    }
}

/// Lightweight metadata extracted from an image header without full pixel decoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageMetadata {
    pub format: ImageFormat,
    /// Raw encoded width before EXIF orientation rotation.
    pub raw_width: u32,
    /// Raw encoded height before EXIF orientation rotation.
    pub raw_height: u32,
    /// Canonical width after applying EXIF orientation.
    pub width: u32,
    /// Canonical height after applying EXIF orientation.
    pub height: u32,
    pub pixel_count: u64,
    pub source_color_type: String,
    pub canonical_pixel_format: PixelFormat,
    pub has_alpha: bool,
    pub bits_per_channel: u8,
    pub will_downconvert_to_8bit: bool,
    pub orientation: String,
    pub orientation_requires_transform: bool,
    pub file_size_bytes: Option<u64>,
    pub estimated_decoded_bytes: u64,
    pub limits_valid: bool,
    pub limits_error: Option<String>,
}

/// Decoded image paired with provenance metadata (post-orientation canonical coordinates).
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub buffer: ImageBuffer,
    pub metadata: ImageMetadata,
    pub orientation_applied: bool,
    pub was_downconverted_to_8bit: bool,
}

/// Inspects an image file on disk without performing a full pixel decode.
pub fn inspect_image_file(path: &Path, limits: &ImageLimits) -> ImageResult<ImageMetadata> {
    validate_source_file(path)?;
    let file_size = std::fs::metadata(path)
        .map_err(|err| ImageError::io(path, err))?
        .len();
    limits.validate_file_size(file_size)?;

    let bytes = std::fs::read(path).map_err(|err| ImageError::io(path, err))?;
    inspect_image_bytes(&bytes, Some(file_size), limits)
}

/// Inspects encoded image bytes without performing a full pixel decode.
pub fn inspect_image_bytes(
    bytes: &[u8],
    file_size_bytes: Option<u64>,
    limits: &ImageLimits,
) -> ImageResult<ImageMetadata> {
    if let Some(sz) = file_size_bytes {
        limits.validate_file_size(sz)?;
    } else {
        limits.validate_file_size(bytes.len() as u64)?;
    }

    let format = detect_format_from_bytes(bytes)?;
    reject_if_animated(format, bytes)?;

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format.to_image_rs());
    reader.limits(limits.to_image_rs_limits());

    let mut decoder = reader
        .into_decoder()
        .map_err(|err| map_image_decode_error(err, limits))?;

    let (raw_width, raw_height) = decoder.dimensions();
    let raw_size = ImageSize::new(raw_width, raw_height)?;
    let color_type = decoder.color_type();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

    let (width, height) = apply_orientation_to_dims(raw_size, orientation);
    let canonical_size = ImageSize::new(width, height)?;
    let pixel_count = canonical_size.pixel_count()?;

    let (canonical_pixel_format, has_alpha, bits_per_channel, will_downconvert_to_8bit) =
        classify_color_type(color_type);
    let estimated_decoded_bytes =
        checked_buffer_bytes(canonical_size, canonical_pixel_format.bytes_per_pixel())?;

    let (limits_valid, limits_error) = match limits
        .validate_dimensions(canonical_size, canonical_pixel_format.bytes_per_pixel())
    {
        Ok(_) => (true, None),
        Err(err) => (false, Some(err.to_string())),
    };

    Ok(ImageMetadata {
        format,
        raw_width,
        raw_height,
        width,
        height,
        pixel_count,
        source_color_type: format!("{color_type:?}"),
        canonical_pixel_format,
        has_alpha,
        bits_per_channel,
        will_downconvert_to_8bit,
        orientation: format!("{orientation:?}"),
        orientation_requires_transform: orientation != Orientation::NoTransforms,
        file_size_bytes: file_size_bytes.or(Some(bytes.len() as u64)),
        estimated_decoded_bytes,
        limits_valid,
        limits_error,
    })
}

/// Safely loads and decodes an image from disk with content detection, limit checks,
/// animated-image rejection, and EXIF orientation normalization.
pub fn decode_image_file(path: &Path, limits: &ImageLimits) -> ImageResult<DecodedImage> {
    validate_source_file(path)?;
    let file_size = std::fs::metadata(path)
        .map_err(|err| ImageError::io(path, err))?
        .len();
    limits.validate_file_size(file_size)?;

    let bytes = std::fs::read(path).map_err(|err| ImageError::io(path, err))?;
    decode_image_bytes(&bytes, Some(file_size), limits)
}

/// Safely decodes an image from an in-memory byte slice.
pub fn decode_image_bytes(
    bytes: &[u8],
    file_size_bytes: Option<u64>,
    limits: &ImageLimits,
) -> ImageResult<DecodedImage> {
    let metadata = inspect_image_bytes(bytes, file_size_bytes, limits)?;
    let canonical_size = ImageSize::new(metadata.width, metadata.height)?;
    limits.validate_dimensions(
        canonical_size,
        metadata.canonical_pixel_format.bytes_per_pixel(),
    )?;

    let mut reader = ImageReader::with_format(Cursor::new(bytes), metadata.format.to_image_rs());
    reader.limits(limits.to_image_rs_limits());

    let mut decoder = reader
        .into_decoder()
        .map_err(|err| map_image_decode_error(err, limits))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

    let mut dynamic = image::DynamicImage::from_decoder(decoder)
        .map_err(|err| map_image_decode_error(err, limits))?;

    let orientation_applied = orientation != Orientation::NoTransforms;
    if orientation_applied {
        dynamic.apply_orientation(orientation);
    }

    let (buffer, was_downconverted_to_8bit) = ImageBuffer::from_dynamic_image(dynamic)?;
    if was_downconverted_to_8bit {
        warn!(
            source_color_type = %metadata.source_color_type,
            target_format = ?buffer.format(),
            "source image exceeded 8 bits per channel and was downconverted to 8-bit canonical format"
        );
    }

    Ok(DecodedImage {
        buffer,
        metadata,
        orientation_applied,
        was_downconverted_to_8bit,
    })
}

/// Detects the image container strictly from its leading magic bytes (not file extension).
pub fn detect_format_from_bytes(bytes: &[u8]) -> ImageResult<ImageFormat> {
    if bytes.is_empty() {
        return Err(ImageError::CorruptedImage {
            detail: "input image byte stream is empty".to_owned(),
        });
    }
    let guessed = image::guess_format(bytes).map_err(|err| ImageError::UnsupportedFormat {
        detail: format!("could not recognize supported image header (PNG/JPEG/WebP): {err}"),
    })?;
    ImageFormat::from_image_rs(guessed)
}

fn reject_if_animated(format: ImageFormat, bytes: &[u8]) -> ImageResult<()> {
    match format {
        ImageFormat::Png => {
            if png_has_actl_chunk(bytes) {
                return Err(ImageError::UnsupportedAnimatedImage { format: "APNG" });
            }
        }
        ImageFormat::Webp => {
            if webp_is_animated(bytes) {
                return Err(ImageError::UnsupportedAnimatedImage {
                    format: "Animated WebP",
                });
            }
        }
        ImageFormat::Jpeg => {}
    }
    Ok(())
}

/// Scans PNG chunks before `IDAT` for the `acTL` (APNG Animation Control) chunk.
fn png_has_actl_chunk(bytes: &[u8]) -> bool {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 8 || &bytes[..8] != PNG_SIG {
        return false;
    }
    let mut pos = 8_usize;
    while pos + 12 <= bytes.len() {
        let chunk_len =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        if chunk_type == b"acTL" {
            return true;
        }
        if chunk_type == b"IDAT" || chunk_type == b"IEND" {
            return false;
        }
        let Some(next) = pos.checked_add(12).and_then(|v| v.checked_add(chunk_len)) else {
            return false;
        };
        pos = next;
    }
    false
}

/// Checks WebP RIFF container for the `VP8X` Animation flag bit (`0x02`) or an `ANIM` chunk.
fn webp_is_animated(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let mut pos = 12_usize;
    while pos + 8 <= bytes.len() {
        let fourcc = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if fourcc == b"VP8X" && pos + 9 <= bytes.len() {
            let flags = bytes[pos + 8];
            if (flags & 0x02) != 0 {
                return true;
            }
        }
        if fourcc == b"ANIM" {
            return true;
        }
        let padded = chunk_size.saturating_add(chunk_size & 1);
        let Some(next) = pos.checked_add(8).and_then(|v| v.checked_add(padded)) else {
            return false;
        };
        pos = next;
    }
    false
}

fn apply_orientation_to_dims(raw: ImageSize, orientation: Orientation) -> (u32, u32) {
    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (raw.height(), raw.width()),
        _ => (raw.width(), raw.height()),
    }
}

fn classify_color_type(color: ColorType) -> (PixelFormat, bool, u8, bool) {
    match color {
        ColorType::L8 => (PixelFormat::Grayscale8, false, 8, false),
        ColorType::La8 => (PixelFormat::Rgba8, true, 8, false),
        ColorType::Rgb8 => (PixelFormat::Rgb8, false, 8, false),
        ColorType::Rgba8 => (PixelFormat::Rgba8, true, 8, false),
        ColorType::L16 => (PixelFormat::Grayscale8, false, 16, true),
        ColorType::La16 => (PixelFormat::Rgba8, true, 16, true),
        ColorType::Rgb16 => (PixelFormat::Rgb8, false, 16, true),
        ColorType::Rgba16 => (PixelFormat::Rgba8, true, 16, true),
        ColorType::Rgb32F => (PixelFormat::Rgb8, false, 32, true),
        ColorType::Rgba32F => (PixelFormat::Rgba8, true, 32, true),
        _ => (PixelFormat::Rgba8, true, 8, false),
    }
}

fn validate_source_file(path: &Path) -> ImageResult<()> {
    if !path.exists() {
        return Err(ImageError::FileNotFound {
            path: path.to_path_buf(),
        });
    }
    if !path.is_file() {
        return Err(ImageError::CorruptedImage {
            detail: format!("path `{}` is not a regular file", path.display()),
        });
    }
    Ok(())
}

fn map_image_decode_error(err: image::ImageError, limits: &ImageLimits) -> ImageError {
    match err {
        image::ImageError::Limits(limit_err) => ImageError::LimitExceeded {
            limit: match limit_err.kind() {
                image::error::LimitErrorKind::DimensionError => "decoder_dimension_limit",
                image::error::LimitErrorKind::InsufficientMemory => "decoder_memory_limit",
                _ => "decoder_limit",
            },
            actual: limits.max_decoded_bytes.saturating_add(1),
            max: limits.max_decoded_bytes,
        },
        image::ImageError::Unsupported(u) => ImageError::UnsupportedFormat {
            detail: u.to_string(),
        },
        other => ImageError::CorruptedImage {
            detail: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_apng_and_animated_webp_headers() {
        // Minimal PNG signature + acTL chunk
        let mut apng = Vec::new();
        apng.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        apng.extend_from_slice(&8_u32.to_be_bytes());
        apng.extend_from_slice(b"acTL");
        apng.extend_from_slice(&[0_u8; 12]);
        assert!(png_has_actl_chunk(&apng));

        // Minimal WebP RIFF + VP8X with animation flag (0x02)
        let mut awebp = Vec::new();
        awebp.extend_from_slice(b"RIFF");
        awebp.extend_from_slice(&22_u32.to_le_bytes());
        awebp.extend_from_slice(b"WEBP");
        awebp.extend_from_slice(b"VP8X");
        awebp.extend_from_slice(&10_u32.to_le_bytes());
        awebp.push(0x02);
        awebp.extend_from_slice(&[0_u8; 9]);
        assert!(webp_is_animated(&awebp));
    }
}
