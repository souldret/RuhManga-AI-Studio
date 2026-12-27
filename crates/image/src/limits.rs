//! Configurable memory, dimension, and tile safety limits with checked arithmetic.
//!
//! Note: Buffer calculations represent logical pixel/tensor buffer sizes, **not**
//! OS process RSS guarantees. Decoder allocation limits in `image-rs` are applied
//! as best-effort defenses; hard process memory isolation belongs to future worker processes.

use serde::{Deserialize, Serialize};

use crate::error::{ImageError, ImageResult};
use crate::geometry::ImageSize;

/// Configurable resource and safety limits for image loading and processing.
///
/// Default values are calibrated for 16 GiB Windows x64 hosts and long manhwa/webtoon
/// strips (such as `1080 × 50,000` = 54 MP, ~162 MiB RGB8 / ~216 MiB RGBA8) while
/// blocking decompression bombs and runaway allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageLimits {
    /// Maximum encoded input file size in bytes (default: 256 MiB).
    pub max_input_file_bytes: u64,
    /// Maximum image width in pixels (default: 16,384).
    pub max_width: u32,
    /// Maximum image height in pixels (default: 100,000 — supports long webtoons).
    pub max_height: u32,
    /// Maximum total pixels `width * height` (default: 100,000,000 = 100 MP).
    pub max_total_pixels: u64,
    /// Maximum decoded pixel buffer size in bytes (default: 512 MiB).
    pub max_decoded_bytes: u64,
    /// Maximum estimated temporary working buffer bytes (default: 512 MiB).
    pub max_temporary_bytes: u64,
    /// Maximum tiles allowed in a single `TilePlan` (default: 512).
    pub max_tile_count: usize,
}

impl Default for ImageLimits {
    fn default() -> Self {
        Self {
            max_input_file_bytes: 256 * 1024 * 1024,
            max_width: 16_384,
            max_height: 100_000,
            max_total_pixels: 100_000_000,
            max_decoded_bytes: 512 * 1024 * 1024,
            max_temporary_bytes: 512 * 1024 * 1024,
            max_tile_count: 512,
        }
    }
}

impl ImageLimits {
    /// Validates an input file's byte length against `max_input_file_bytes`.
    pub fn validate_file_size(&self, file_bytes: u64) -> ImageResult<()> {
        if file_bytes > self.max_input_file_bytes {
            return Err(ImageError::LimitExceeded {
                limit: "max_input_file_bytes",
                actual: file_bytes,
                max: self.max_input_file_bytes,
            });
        }
        Ok(())
    }

    /// Validates image dimensions and decoded pixel buffer size before allocation.
    pub fn validate_dimensions(&self, size: ImageSize, bytes_per_pixel: u32) -> ImageResult<u64> {
        if size.width() > self.max_width {
            return Err(ImageError::LimitExceeded {
                limit: "max_width",
                actual: u64::from(size.width()),
                max: u64::from(self.max_width),
            });
        }
        if size.height() > self.max_height {
            return Err(ImageError::LimitExceeded {
                limit: "max_height",
                actual: u64::from(size.height()),
                max: u64::from(self.max_height),
            });
        }

        let total_pixels = size.pixel_count()?;
        if total_pixels > self.max_total_pixels {
            return Err(ImageError::LimitExceeded {
                limit: "max_total_pixels",
                actual: total_pixels,
                max: self.max_total_pixels,
            });
        }

        let decoded_bytes = checked_buffer_bytes(size, bytes_per_pixel)?;
        if decoded_bytes > self.max_decoded_bytes {
            return Err(ImageError::LimitExceeded {
                limit: "max_decoded_bytes",
                actual: decoded_bytes,
                max: self.max_decoded_bytes,
            });
        }

        Ok(decoded_bytes)
    }

    /// Validates an estimated temporary working allocation in bytes.
    pub fn validate_temporary_bytes(&self, temp_bytes: u64) -> ImageResult<()> {
        if temp_bytes > self.max_temporary_bytes {
            return Err(ImageError::LimitExceeded {
                limit: "max_temporary_bytes",
                actual: temp_bytes,
                max: self.max_temporary_bytes,
            });
        }
        Ok(())
    }

    /// Validates a planned tile count against `max_tile_count`.
    pub fn validate_tile_count(&self, tile_count: usize) -> ImageResult<()> {
        if tile_count > self.max_tile_count {
            return Err(ImageError::LimitExceeded {
                limit: "max_tile_count",
                actual: tile_count as u64,
                max: self.max_tile_count as u64,
            });
        }
        Ok(())
    }

    /// Converts these limits into best-effort `image::Limits` for the underlying decoder.
    #[must_use]
    pub fn to_image_rs_limits(&self) -> image::Limits {
        let mut limits = image::Limits::no_limits();
        limits.max_image_width = Some(self.max_width);
        limits.max_image_height = Some(self.max_height);
        // Allow decoder overhead headroom while still capping runaway decompression bombs.
        limits.max_alloc = Some(
            self.max_decoded_bytes
                .saturating_add(self.max_temporary_bytes),
        );
        limits
    }
}

/// Computes `width * height * bytes_per_pixel` with overflow protection.
pub fn checked_buffer_bytes(size: ImageSize, bytes_per_pixel: u32) -> ImageResult<u64> {
    if bytes_per_pixel == 0 {
        return Err(ImageError::InvalidConfig {
            detail: "bytes_per_pixel must be > 0".to_owned(),
        });
    }
    let pixels = size.pixel_count()?;
    pixels
        .checked_mul(u64::from(bytes_per_pixel))
        .ok_or(ImageError::ArithmeticOverflow {
            context: "width * height * bytes_per_pixel",
        })
}

/// Computes row stride (`width * bytes_per_pixel`) in bytes with overflow protection.
pub fn checked_row_stride(width: u32, bytes_per_pixel: u32) -> ImageResult<usize> {
    let w = usize::try_from(width).map_err(|_| ImageError::ArithmeticOverflow {
        context: "width to usize",
    })?;
    let bpp = usize::try_from(bytes_per_pixel).map_err(|_| ImageError::ArithmeticOverflow {
        context: "bytes_per_pixel to usize",
    })?;
    w.checked_mul(bpp).ok_or(ImageError::ArithmeticOverflow {
        context: "row stride calculation",
    })
}

/// Computes a checked byte offset for `(row, col)` in a tightly packed buffer.
pub fn checked_pixel_offset(
    row: u32,
    col: u32,
    width: u32,
    bytes_per_pixel: u32,
) -> ImageResult<usize> {
    let stride = checked_row_stride(width, bytes_per_pixel)?;
    let r = usize::try_from(row).map_err(|_| ImageError::ArithmeticOverflow {
        context: "row to usize",
    })?;
    let c = usize::try_from(col).map_err(|_| ImageError::ArithmeticOverflow {
        context: "col to usize",
    })?;
    let bpp = usize::try_from(bytes_per_pixel).map_err(|_| ImageError::ArithmeticOverflow {
        context: "bytes_per_pixel to usize",
    })?;
    let row_off = r
        .checked_mul(stride)
        .ok_or(ImageError::ArithmeticOverflow {
            context: "row * stride",
        })?;
    let col_off = c.checked_mul(bpp).ok_or(ImageError::ArithmeticOverflow {
        context: "col * bytes_per_pixel",
    })?;
    row_off
        .checked_add(col_off)
        .ok_or(ImageError::ArithmeticOverflow {
            context: "row_offset + col_offset",
        })
}

/// Calculated working-buffer estimates for a tiled pipeline stage.
///
/// Explicitly distinct from OS process RSS (which also includes allocator metadata,
/// stack frames, and decoder internal tables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEstimate {
    pub source_buffer_bytes: u64,
    pub estimated_single_tile_bytes: u64,
    pub estimated_temporary_bytes: u64,
    pub output_buffer_bytes: u64,
    pub estimated_total_working_bytes: u64,
}

impl MemoryEstimate {
    /// Computes checked working-buffer estimates for single-tile sequential processing.
    pub fn for_tiling(
        source_size: ImageSize,
        max_tile_size: ImageSize,
        bytes_per_pixel: u32,
        include_output_canvas: bool,
    ) -> ImageResult<Self> {
        let source_buffer_bytes = checked_buffer_bytes(source_size, bytes_per_pixel)?;
        let estimated_single_tile_bytes = checked_buffer_bytes(max_tile_size, bytes_per_pixel)?;
        // One extracted tile + one processed tile/tensor scratch estimate (2x single tile).
        let estimated_temporary_bytes =
            estimated_single_tile_bytes
                .checked_mul(2)
                .ok_or(ImageError::ArithmeticOverflow {
                    context: "estimated_temporary_bytes",
                })?;
        let output_buffer_bytes = if include_output_canvas {
            source_buffer_bytes
        } else {
            0
        };
        let estimated_total_working_bytes = source_buffer_bytes
            .checked_add(estimated_temporary_bytes)
            .and_then(|v| v.checked_add(output_buffer_bytes))
            .ok_or(ImageError::ArithmeticOverflow {
                context: "estimated_total_working_bytes",
            })?;

        Ok(Self {
            source_buffer_bytes,
            estimated_single_tile_bytes,
            estimated_temporary_bytes,
            output_buffer_bytes,
            estimated_total_working_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limits_allow_1080x50000_webtoon_and_reject_oversized() -> ImageResult<()> {
        let limits = ImageLimits::default();
        let webtoon = ImageSize::new(1080, 50_000)?;
        let rgb_bytes = limits.validate_dimensions(webtoon, 3)?;
        assert_eq!(rgb_bytes, 1080 * 50_000 * 3);

        let too_wide = ImageSize::new(20_000, 100)?;
        assert!(matches!(
            limits.validate_dimensions(too_wide, 3),
            Err(ImageError::LimitExceeded {
                limit: "max_width",
                ..
            })
        ));

        let bomb = ImageSize::new(16_000, 16_000)?; // 256 MP > 100 MP
        assert!(matches!(
            limits.validate_dimensions(bomb, 3),
            Err(ImageError::LimitExceeded {
                limit: "max_total_pixels",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn checked_arithmetic_detects_overflow() -> ImageResult<()> {
        let huge = ImageSize::new(u32::MAX, u32::MAX)?;
        assert!(matches!(
            checked_buffer_bytes(huge, 4),
            Err(ImageError::ArithmeticOverflow { .. })
        ));
        Ok(())
    }
}
