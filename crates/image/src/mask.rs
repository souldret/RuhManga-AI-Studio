//! Text mask buffer operations, morphological dilation/erosion (`imageproc`),
//! and mask-restricted compositing.
//!
//! # Mask Value Convention
//! - `0`: preserve original source pixel untouched.
//! - `255`: replace/process pixel (full weight).
//! - Intermediate values (`1..=254`): allowed only in `MaskKind::Soft` (linear alpha blend).

use image::GrayImage;
use imageproc::distance_transform::Norm;
use imageproc::morphology::{dilate, erode};
use serde::{Deserialize, Serialize};

use crate::buffer::{ImageBuffer, PixelFormat};
use crate::error::{ImageError, ImageResult};
use crate::geometry::{CropBoundsPolicy, ImageSize, PixelRect};
use crate::limits::checked_buffer_bytes;
use crate::resize::{Interpolation, resize_exact};

/// Distinguishes strict binary masks from soft/grayscale masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskKind {
    /// Strict `{0, 255}` mask; guarantees bit-exact preservation of outside pixels.
    Binary,
    /// Grayscale `0..=255` alpha-weighted mask for feathered blending.
    Soft,
}

/// Single-channel 8-bit mask buffer aligned to image pixel coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskBuffer {
    size: ImageSize,
    kind: MaskKind,
    data: Vec<u8>,
}

impl MaskBuffer {
    /// Wraps raw single-channel bytes, validating length and (for `Binary`) `{0, 255}` values.
    pub fn from_raw(size: ImageSize, kind: MaskKind, data: Vec<u8>) -> ImageResult<Self> {
        let expected_u64 = checked_buffer_bytes(size, 1)?;
        let expected =
            usize::try_from(expected_u64).map_err(|_| ImageError::ArithmeticOverflow {
                context: "MaskBuffer length",
            })?;
        if data.len() != expected {
            return Err(ImageError::BufferLengthMismatch {
                expected,
                actual: data.len(),
            });
        }
        if kind == MaskKind::Binary
            && let Some(&bad) = data.iter().find(|&&v| v != 0 && v != 255)
        {
            return Err(ImageError::InvalidConfig {
                detail: format!(
                    "binary mask only allows values 0 or 255, found {bad}; use threshold() or MaskKind::Soft"
                ),
            });
        }
        Ok(Self { size, kind, data })
    }

    /// Creates an empty (all-zero = preserve all) mask.
    pub fn zeros(size: ImageSize, kind: MaskKind) -> ImageResult<Self> {
        let expected_u64 = checked_buffer_bytes(size, 1)?;
        let expected =
            usize::try_from(expected_u64).map_err(|_| ImageError::ArithmeticOverflow {
                context: "MaskBuffer::zeros length",
            })?;
        Ok(Self {
            size,
            kind,
            data: vec![0; expected],
        })
    }

    /// Creates a `MaskKind::Binary` mask with `255` inside `rect` and `0` elsewhere.
    pub fn from_rect(
        size: ImageSize,
        rect: PixelRect,
        policy: CropBoundsPolicy,
    ) -> ImageResult<Self> {
        let resolved = rect.resolve_within(size, policy)?;
        let mut mask = Self::zeros(size, MaskKind::Binary)?;
        let w = size.width() as usize;
        for y in resolved.y0()..resolved.y1() {
            let row_start = (y as usize) * w;
            for x in resolved.x0()..resolved.x1() {
                mask.data[row_start + (x as usize)] = 255;
            }
        }
        Ok(mask)
    }

    /// Creates a `MaskKind::Binary` mask by thresholding a grayscale image (`v >= threshold => 255`).
    pub fn from_image_threshold(source: &ImageBuffer, threshold: u8) -> ImageResult<Self> {
        let gray = source.to_grayscale8(Some([0, 0, 0]))?;
        let binary: Vec<u8> = gray
            .as_bytes()
            .iter()
            .map(|&v| if v >= threshold { 255 } else { 0 })
            .collect();
        Self::from_raw(source.size(), MaskKind::Binary, binary)
    }

    /// Dimensions of the mask.
    #[must_use]
    pub const fn size(&self) -> ImageSize {
        self.size
    }

    /// Width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.size.width()
    }

    /// Height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.size.height()
    }

    /// Mask kind (`Binary` or `Soft`).
    #[must_use]
    pub const fn kind(&self) -> MaskKind {
        self.kind
    }

    /// Underlying single-channel byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Returns mask value at `(x, y)` or `None` if out of bounds.
    #[must_use]
    pub fn get(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let idx = (y as usize) * (self.width() as usize) + (x as usize);
        self.data.get(idx).copied()
    }

    /// Validates that this mask matches `image_size` exactly (no silent resizing).
    pub fn validate_alignment(&self, image_size: ImageSize) -> ImageResult<()> {
        if self.size != image_size {
            return Err(ImageError::DimensionMismatch {
                detail: format!(
                    "mask {}x{} does not match image {}x{}; refusing to silently resize mask",
                    self.width(),
                    self.height(),
                    image_size.width(),
                    image_size.height()
                ),
            });
        }
        Ok(())
    }

    /// Thresholds this mask into a `MaskKind::Binary` mask (`v >= threshold => 255`, else `0`).
    pub fn threshold(&self, threshold: u8) -> ImageResult<Self> {
        let out: Vec<u8> = self
            .data
            .iter()
            .map(|&v| if v >= threshold { 255 } else { 0 })
            .collect();
        Self::from_raw(self.size, MaskKind::Binary, out)
    }

    /// Inverts mask values (`255 - v`), preserving `MaskKind`.
    pub fn invert(&self) -> ImageResult<Self> {
        let out: Vec<u8> = self.data.iter().map(|&v| 255 - v).collect();
        Self::from_raw(self.size, self.kind, out)
    }

    /// Crops a rectangular region from the mask.
    pub fn crop(&self, rect: PixelRect, policy: CropBoundsPolicy) -> ImageResult<Self> {
        let as_img = ImageBuffer::from_raw(self.size, PixelFormat::Grayscale8, self.data.clone())?;
        let cropped = as_img.crop(rect, policy)?;
        Self::from_raw(cropped.size(), self.kind, cropped.into_bytes())
    }

    /// Pixel-wise union (`max(a, b)`). Preserves `Binary` if both inputs are `Binary`.
    pub fn union(&self, other: &Self) -> ImageResult<Self> {
        self.validate_alignment(other.size)?;
        let kind = if self.kind == MaskKind::Binary && other.kind == MaskKind::Binary {
            MaskKind::Binary
        } else {
            MaskKind::Soft
        };
        let out: Vec<u8> = self
            .data
            .iter()
            .zip(other.data.iter())
            .map(|(&a, &b)| a.max(b))
            .collect();
        Self::from_raw(self.size, kind, out)
    }

    /// Pixel-wise intersection (`min(a, b)`). Preserves `Binary` if both inputs are `Binary`.
    pub fn intersection(&self, other: &Self) -> ImageResult<Self> {
        self.validate_alignment(other.size)?;
        let kind = if self.kind == MaskKind::Binary && other.kind == MaskKind::Binary {
            MaskKind::Binary
        } else {
            MaskKind::Soft
        };
        let out: Vec<u8> = self
            .data
            .iter()
            .zip(other.data.iter())
            .map(|(&a, &b)| a.min(b))
            .collect();
        Self::from_raw(self.size, kind, out)
    }

    /// Morphological dilation with `LInf` square structuring element of radius `radius` via `imageproc`.
    pub fn dilate(&self, radius: u8) -> ImageResult<Self> {
        if radius == 0 {
            return Ok(self.clone());
        }
        let gray = GrayImage::from_raw(self.width(), self.height(), self.data.clone()).ok_or_else(
            || ImageError::InvalidDimensions {
                detail: "failed to construct GrayImage for dilation".to_owned(),
            },
        )?;
        let dilated = dilate(&gray, Norm::LInf, radius);
        Self::from_raw(self.size, self.kind, dilated.into_raw())
    }

    /// Morphological erosion with `LInf` square structuring element of radius `radius` via `imageproc`.
    pub fn erode(&self, radius: u8) -> ImageResult<Self> {
        if radius == 0 {
            return Ok(self.clone());
        }
        let gray = GrayImage::from_raw(self.width(), self.height(), self.data.clone()).ok_or_else(
            || ImageError::InvalidDimensions {
                detail: "failed to construct GrayImage for erosion".to_owned(),
            },
        )?;
        let eroded = erode(&gray, Norm::LInf, radius);
        Self::from_raw(self.size, self.kind, eroded.into_raw())
    }

    /// Explicitly resizes the mask to `target`.
    ///
    /// For `MaskKind::Binary`, rejects non-`Nearest` interpolation to prevent accidental
    /// intermediate gray values; convert to `Soft` or threshold afterward if soft resampling is desired.
    pub fn resize(&self, target: ImageSize, interpolation: Interpolation) -> ImageResult<Self> {
        if self.kind == MaskKind::Binary && interpolation != Interpolation::Nearest {
            return Err(ImageError::InvalidConfig {
                detail: format!(
                    "binary masks require Interpolation::Nearest to preserve strict {{0, 255}} values; got {interpolation:?}"
                ),
            });
        }
        let img = ImageBuffer::from_raw(self.size, PixelFormat::Grayscale8, self.data.clone())?;
        let resized = resize_exact(&img, target, interpolation)?;
        Self::from_raw(target, self.kind, resized.image.into_bytes())
    }

    /// Computes mask coverage fraction in `[0.0, 1.0]`.
    ///
    /// For `Binary`, equals `(count(v == 255) / total_pixels)`.
    /// For `Soft`, equals `(sum(v) / (255 * total_pixels))`.
    #[must_use]
    pub fn coverage_ratio(&self) -> f64 {
        if self.data.is_empty() {
            return 0.0;
        }
        let sum: u64 = self.data.iter().map(|&v| u64::from(v)).sum();
        (sum as f64) / (255.0 * (self.data.len() as f64))
    }
}

/// Composites `processed` onto `original` restricted by `mask`.
///
/// - **Binary mask (`MaskKind::Binary`)**:
///   - `mask == 0` -> exact original pixel bytes copied verbatim (zero distortion).
///   - `mask == 255` -> processed pixel bytes copied.
/// - **Soft mask (`MaskKind::Soft`)**:
///   - Linear per-channel blend: `((processed * m + original * (255 - m) + 127) / 255)`.
///   - `mask == 0` still reproduces `original` exactly; `mask == 255` reproduces `processed` exactly.
pub fn composite_with_mask(
    original: &ImageBuffer,
    processed: &ImageBuffer,
    mask: &MaskBuffer,
) -> ImageResult<ImageBuffer> {
    if original.size() != processed.size() {
        return Err(ImageError::DimensionMismatch {
            detail: format!(
                "original {}x{} does not match processed {}x{}",
                original.width(),
                original.height(),
                processed.width(),
                processed.height()
            ),
        });
    }
    if original.format() != processed.format() {
        return Err(ImageError::InvalidConfig {
            detail: format!(
                "original format {:?} does not match processed format {:?}",
                original.format(),
                processed.format()
            ),
        });
    }
    mask.validate_alignment(original.size())?;

    let bpp = usize::from(original.format().channels());
    let mut out = Vec::with_capacity(original.byte_len());
    let orig_bytes = original.as_bytes();
    let proc_bytes = processed.as_bytes();
    let mask_bytes = mask.as_bytes();

    match mask.kind() {
        MaskKind::Binary => {
            for (idx, &m) in mask_bytes.iter().enumerate() {
                let off = idx * bpp;
                if m == 0 {
                    out.extend_from_slice(&orig_bytes[off..off + bpp]);
                } else {
                    out.extend_from_slice(&proc_bytes[off..off + bpp]);
                }
            }
        }
        MaskKind::Soft => {
            for (idx, &m) in mask_bytes.iter().enumerate() {
                let off = idx * bpp;
                if m == 0 {
                    out.extend_from_slice(&orig_bytes[off..off + bpp]);
                } else if m == 255 {
                    out.extend_from_slice(&proc_bytes[off..off + bpp]);
                } else {
                    let mw = u16::from(m);
                    let inv = 255 - mw;
                    for ch in 0..bpp {
                        let blended = (u16::from(proc_bytes[off + ch]) * mw
                            + u16::from(orig_bytes[off + ch]) * inv
                            + 127)
                            / 255;
                        out.push(blended as u8);
                    }
                }
            }
        }
    }

    ImageBuffer::from_raw(original.size(), original.format(), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_mask_ops_and_compositing_preserve_outside_pixels_exactly() -> ImageResult<()> {
        let size = ImageSize::new(5, 5)?;
        let center = PixelRect::from_xywh(2, 2, 1, 1)?;
        let m1 = MaskBuffer::from_rect(size, center, CropBoundsPolicy::Strict)?;
        assert!((m1.coverage_ratio() - (1.0 / 25.0)).abs() < 1e-12);

        let dilated = m1.dilate(1)?;
        assert!((dilated.coverage_ratio() - (9.0 / 25.0)).abs() < 1e-12);

        let eroded = dilated.erode(1)?;
        assert_eq!(eroded, m1);

        let orig = ImageBuffer::filled(size, PixelFormat::Rgb8, &[10, 20, 30])?;
        let proc = ImageBuffer::filled(size, PixelFormat::Rgb8, &[200, 210, 220])?;
        let comp = composite_with_mask(&orig, &proc, &m1)?;

        assert_eq!(comp.pixel(2, 2), Some(&[200, 210, 220][..]));
        assert_eq!(comp.pixel(0, 0), Some(&[10, 20, 30][..]));
        assert_eq!(comp.pixel(1, 2), Some(&[10, 20, 30][..]));
        assert!(
            m1.resize(ImageSize::new(10, 10)?, Interpolation::Bilinear)
                .is_err()
        );
        assert!(
            m1.resize(ImageSize::new(10, 10)?, Interpolation::Nearest)
                .is_ok()
        );
        Ok(())
    }

    #[test]
    fn soft_mask_blends_linearly_and_preserves_zero_pixels() -> ImageResult<()> {
        let size = ImageSize::new(3, 1)?;
        let mask = MaskBuffer::from_raw(size, MaskKind::Soft, vec![0, 128, 255])?;
        let orig = ImageBuffer::filled(size, PixelFormat::Rgb8, &[0, 0, 0])?;
        let proc = ImageBuffer::filled(size, PixelFormat::Rgb8, &[255, 100, 50])?;
        let comp = composite_with_mask(&orig, &proc, &mask)?;

        assert_eq!(comp.pixel(0, 0), Some(&[0, 0, 0][..]));
        assert_eq!(comp.pixel(1, 0), Some(&[128, 50, 25][..]));
        assert_eq!(comp.pixel(2, 0), Some(&[255, 100, 50][..]));
        Ok(())
    }
}
