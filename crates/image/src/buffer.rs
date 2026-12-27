//! Core pixel format and owned/borrowed image buffer types.
//!
//! # Pixel Format Conventions
//! - `Rgb8`: 3 channels (`R, G, B`), 1 byte per channel, tightly packed row-major (`stride = width * 3`).
//! - `Rgba8`: 4 channels (`R, G, B, A`), straight (non-premultiplied) alpha, `stride = width * 4`.
//! - `Grayscale8`: 1 channel (`L`), 1 byte per pixel, `stride = width`.

use serde::{Deserialize, Serialize};

use crate::error::{ImageError, ImageResult};
use crate::geometry::{CropBoundsPolicy, ImageSize, PixelRect};
use crate::limits::{checked_buffer_bytes, checked_pixel_offset, checked_row_stride};

/// Supported 8-bit canonical pixel layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    /// 3-channel RGB (`[R, G, B]`), 8 bits per channel.
    Rgb8,
    /// 4-channel RGBA (`[R, G, B, A]`), 8 bits per channel, straight alpha.
    Rgba8,
    /// 1-channel Grayscale (`[L]`), 8 bits per pixel.
    Grayscale8,
}

impl PixelFormat {
    /// Number of channels per pixel.
    #[must_use]
    pub const fn channels(self) -> u8 {
        match self {
            Self::Grayscale8 => 1,
            Self::Rgb8 => 3,
            Self::Rgba8 => 4,
        }
    }

    /// Bytes per pixel (always equal to `channels()` for 8-bit formats).
    #[must_use]
    pub const fn bytes_per_pixel(self) -> u32 {
        self.channels() as u32
    }

    /// Returns `true` if this pixel format carries an alpha channel.
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        matches!(self, Self::Rgba8)
    }

    /// Human-readable channel ordering specification.
    #[must_use]
    pub const fn channel_order(self) -> &'static str {
        match self {
            Self::Rgb8 => "RGB",
            Self::Rgba8 => "RGBA (straight alpha)",
            Self::Grayscale8 => "L (grayscale)",
        }
    }
}

/// Owned, tightly packed 2D image buffer with validated dimensions and length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBuffer {
    size: ImageSize,
    format: PixelFormat,
    row_stride: usize,
    data: Vec<u8>,
}

impl ImageBuffer {
    /// Wraps an existing byte buffer after verifying `data.len() == width * height * bpp`.
    pub fn from_raw(size: ImageSize, format: PixelFormat, data: Vec<u8>) -> ImageResult<Self> {
        let expected_u64 = checked_buffer_bytes(size, format.bytes_per_pixel())?;
        let expected =
            usize::try_from(expected_u64).map_err(|_| ImageError::ArithmeticOverflow {
                context: "ImageBuffer byte length to usize",
            })?;
        if data.len() != expected {
            return Err(ImageError::BufferLengthMismatch {
                expected,
                actual: data.len(),
            });
        }
        let row_stride = checked_row_stride(size.width(), format.bytes_per_pixel())?;
        Ok(Self {
            size,
            format,
            row_stride,
            data,
        })
    }

    /// Allocates a new buffer filled with a repeated pixel value.
    pub fn filled(size: ImageSize, format: PixelFormat, pixel: &[u8]) -> ImageResult<Self> {
        let bpp = usize::from(format.channels());
        if pixel.len() != bpp {
            return Err(ImageError::InvalidConfig {
                detail: format!(
                    "fill pixel length ({}) does not match {:?} channel count ({bpp})",
                    pixel.len(),
                    format
                ),
            });
        }
        let expected_u64 = checked_buffer_bytes(size, format.bytes_per_pixel())?;
        let expected =
            usize::try_from(expected_u64).map_err(|_| ImageError::ArithmeticOverflow {
                context: "ImageBuffer::filled byte length",
            })?;
        let mut data = Vec::new();
        data.try_reserve_exact(expected)
            .map_err(|_| ImageError::LimitExceeded {
                limit: "allocation_capacity",
                actual: expected_u64,
                max: 0,
            })?;
        let pixel_count = expected / bpp;
        for _ in 0..pixel_count {
            data.extend_from_slice(pixel);
        }
        let row_stride = checked_row_stride(size.width(), format.bytes_per_pixel())?;
        Ok(Self {
            size,
            format,
            row_stride,
            data,
        })
    }

    /// Allocates a zero-initialized buffer.
    pub fn zeros(size: ImageSize, format: PixelFormat) -> ImageResult<Self> {
        let expected_u64 = checked_buffer_bytes(size, format.bytes_per_pixel())?;
        let expected =
            usize::try_from(expected_u64).map_err(|_| ImageError::ArithmeticOverflow {
                context: "ImageBuffer::zeros byte length",
            })?;
        let mut data = Vec::new();
        data.try_reserve_exact(expected)
            .map_err(|_| ImageError::LimitExceeded {
                limit: "allocation_capacity",
                actual: expected_u64,
                max: 0,
            })?;
        data.resize(expected, 0);
        let row_stride = checked_row_stride(size.width(), format.bytes_per_pixel())?;
        Ok(Self {
            size,
            format,
            row_stride,
            data,
        })
    }

    /// Image dimensions.
    #[must_use]
    pub const fn size(&self) -> ImageSize {
        self.size
    }

    /// Image width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.size.width()
    }

    /// Image height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.size.height()
    }

    /// Pixel format.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.format
    }

    /// Bytes per row (`width * bytes_per_pixel`).
    #[must_use]
    pub const fn row_stride(&self) -> usize {
        self.row_stride
    }

    /// Total pixel count (`width * height`).
    pub fn pixel_count(&self) -> ImageResult<u64> {
        self.size.pixel_count()
    }

    /// Total backing buffer size in bytes.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.data.len()
    }

    /// Immutable slice over tightly packed pixel bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Mutable slice over tightly packed pixel bytes.
    #[must_use]
    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Consumes the buffer and returns its underlying `Vec<u8>`.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    /// Returns an immutable slice for pixel `(x, y)` or `None` if out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<&[u8]> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let bpp = usize::from(self.format.channels());
        let off = checked_pixel_offset(y, x, self.width(), self.format.bytes_per_pixel()).ok()?;
        self.data.get(off..off + bpp)
    }

    /// Returns a zero-copy borrowed view over `rect` using the given bounds policy.
    pub fn view_rect(
        &self,
        rect: PixelRect,
        policy: CropBoundsPolicy,
    ) -> ImageResult<ImageView<'_>> {
        let resolved = rect.resolve_within(self.size, policy)?;
        Ok(ImageView {
            source: self,
            rect: resolved,
        })
    }

    /// Copies only the requested pixel region into a new contiguous `ImageBuffer`.
    pub fn crop(&self, rect: PixelRect, policy: CropBoundsPolicy) -> ImageResult<Self> {
        let view = self.view_rect(rect, policy)?;
        view.to_owned_buffer()
    }

    /// Copies a contiguous source buffer into `dst_rect` inside `self`.
    pub fn blit_from(
        &mut self,
        src: &Self,
        src_rect: PixelRect,
        dst_x: u32,
        dst_y: u32,
    ) -> ImageResult<()> {
        if self.format != src.format {
            return Err(ImageError::InvalidConfig {
                detail: format!(
                    "cannot blit {:?} into {:?} without explicit format conversion",
                    src.format, self.format
                ),
            });
        }
        let src_rect = src_rect.resolve_within(src.size, CropBoundsPolicy::Strict)?;
        let dst_rect = PixelRect::from_xywh(dst_x, dst_y, src_rect.width(), src_rect.height())?;
        let dst_rect = dst_rect.resolve_within(self.size, CropBoundsPolicy::Strict)?;

        let bpp = usize::from(self.format.channels());
        let copy_row_bytes =
            (src_rect.width() as usize)
                .checked_mul(bpp)
                .ok_or(ImageError::ArithmeticOverflow {
                    context: "blit copy_row_bytes",
                })?;

        for row in 0..src_rect.height() {
            let src_off = checked_pixel_offset(
                src_rect.y0() + row,
                src_rect.x0(),
                src.width(),
                src.format.bytes_per_pixel(),
            )?;
            let dst_off = checked_pixel_offset(
                dst_rect.y0() + row,
                dst_rect.x0(),
                self.width(),
                self.format.bytes_per_pixel(),
            )?;
            self.data[dst_off..dst_off + copy_row_bytes]
                .copy_from_slice(&src.data[src_off..src_off + copy_row_bytes]);
        }

        Ok(())
    }

    /// Converts to `Rgb8`. When `self` is `Rgba8`, straight alpha is composited over
    /// `alpha_background` (if `Some`) or dropped explicitly (if `None`).
    pub fn to_rgb8(&self, alpha_background: Option<[u8; 3]>) -> ImageResult<Self> {
        match self.format {
            PixelFormat::Rgb8 => Ok(self.clone()),
            PixelFormat::Grayscale8 => {
                let mut out = Vec::with_capacity(self.data.len() * 3);
                for &g in &self.data {
                    out.extend_from_slice(&[g, g, g]);
                }
                Self::from_raw(self.size, PixelFormat::Rgb8, out)
            }
            PixelFormat::Rgba8 => {
                let pixel_count = self.data.len() / 4;
                let mut out = Vec::with_capacity(pixel_count * 3);
                for px in self.data.as_chunks::<4>().0 {
                    match alpha_background {
                        Some([bg_r, bg_g, bg_b]) => {
                            let a = u16::from(px[3]);
                            let inv = 255 - a;
                            let r =
                                ((u16::from(px[0]) * a + u16::from(bg_r) * inv + 127) / 255) as u8;
                            let g =
                                ((u16::from(px[1]) * a + u16::from(bg_g) * inv + 127) / 255) as u8;
                            let b =
                                ((u16::from(px[2]) * a + u16::from(bg_b) * inv + 127) / 255) as u8;
                            out.extend_from_slice(&[r, g, b]);
                        }
                        None => out.extend_from_slice(&[px[0], px[1], px[2]]),
                    }
                }
                Self::from_raw(self.size, PixelFormat::Rgb8, out)
            }
        }
    }

    /// Converts to `Rgba8`, setting alpha to `255` (opaque) for `Rgb8`/`Grayscale8`.
    pub fn to_rgba8(&self) -> ImageResult<Self> {
        match self.format {
            PixelFormat::Rgba8 => Ok(self.clone()),
            PixelFormat::Rgb8 => {
                let pixel_count = self.data.len() / 3;
                let mut out = Vec::with_capacity(pixel_count * 4);
                for px in self.data.as_chunks::<3>().0 {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                Self::from_raw(self.size, PixelFormat::Rgba8, out)
            }
            PixelFormat::Grayscale8 => {
                let mut out = Vec::with_capacity(self.data.len() * 4);
                for &g in &self.data {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                Self::from_raw(self.size, PixelFormat::Rgba8, out)
            }
        }
    }

    /// Converts to `Grayscale8` using ITU-R BT.601 luminance (`0.299 R + 0.587 G + 0.114 B`).
    /// For `Rgba8`, alpha is composited over `alpha_background` (default white `[255, 255, 255]` if `Some`).
    pub fn to_grayscale8(&self, alpha_background: Option<[u8; 3]>) -> ImageResult<Self> {
        match self.format {
            PixelFormat::Grayscale8 => Ok(self.clone()),
            PixelFormat::Rgb8 => {
                let mut out = Vec::with_capacity(self.data.len() / 3);
                for px in self.data.as_chunks::<3>().0 {
                    out.push(rgb_to_luma(px[0], px[1], px[2]));
                }
                Self::from_raw(self.size, PixelFormat::Grayscale8, out)
            }
            PixelFormat::Rgba8 => {
                let rgb = self.to_rgb8(alpha_background)?;
                rgb.to_grayscale8(None)
            }
        }
    }

    /// Counts how many pixels differ between two same-size, same-format buffers.
    pub fn diff_pixel_count(&self, other: &Self) -> ImageResult<u64> {
        if self.size != other.size || self.format != other.format {
            return Err(ImageError::DimensionMismatch {
                detail: format!(
                    "cannot diff {}x{} {:?} with {}x{} {:?}",
                    self.width(),
                    self.height(),
                    self.format,
                    other.width(),
                    other.height(),
                    other.format
                ),
            });
        }
        let bpp = usize::from(self.format.channels());
        let mut diffs = 0_u64;
        for (a, b) in self
            .data
            .chunks_exact(bpp)
            .zip(other.data.chunks_exact(bpp))
        {
            if a != b {
                diffs += 1;
            }
        }
        Ok(diffs)
    }

    /// Converts from an `image::DynamicImage` into canonical 8-bit `ImageBuffer`,
    /// preserving alpha when present and reporting whether >8-bit downconversion occurred.
    pub(crate) fn from_dynamic_image(dynamic: image::DynamicImage) -> ImageResult<(Self, bool)> {
        let downconverted = matches!(
            dynamic,
            image::DynamicImage::ImageLuma16(_)
                | image::DynamicImage::ImageLumaA16(_)
                | image::DynamicImage::ImageRgb16(_)
                | image::DynamicImage::ImageRgba16(_)
                | image::DynamicImage::ImageRgb32F(_)
                | image::DynamicImage::ImageRgba32F(_)
        );

        let (format, size, raw) = match dynamic {
            image::DynamicImage::ImageLuma8(img) => {
                let sz = ImageSize::new(img.width(), img.height())?;
                (PixelFormat::Grayscale8, sz, img.into_raw())
            }
            image::DynamicImage::ImageRgb8(img) => {
                let sz = ImageSize::new(img.width(), img.height())?;
                (PixelFormat::Rgb8, sz, img.into_raw())
            }
            image::DynamicImage::ImageRgba8(img) => {
                let sz = ImageSize::new(img.width(), img.height())?;
                (PixelFormat::Rgba8, sz, img.into_raw())
            }
            image::DynamicImage::ImageLumaA8(_)
            | image::DynamicImage::ImageLumaA16(_)
            | image::DynamicImage::ImageRgba16(_)
            | image::DynamicImage::ImageRgba32F(_) => {
                let rgba = dynamic.into_rgba8();
                let sz = ImageSize::new(rgba.width(), rgba.height())?;
                (PixelFormat::Rgba8, sz, rgba.into_raw())
            }
            image::DynamicImage::ImageLuma16(_) => {
                let gray = dynamic.into_luma8();
                let sz = ImageSize::new(gray.width(), gray.height())?;
                (PixelFormat::Grayscale8, sz, gray.into_raw())
            }
            image::DynamicImage::ImageRgb16(_) | image::DynamicImage::ImageRgb32F(_) => {
                let rgb = dynamic.into_rgb8();
                let sz = ImageSize::new(rgb.width(), rgb.height())?;
                (PixelFormat::Rgb8, sz, rgb.into_raw())
            }
            other => {
                let rgba = other.into_rgba8();
                let sz = ImageSize::new(rgba.width(), rgba.height())?;
                (PixelFormat::Rgba8, sz, rgba.into_raw())
            }
        };

        Ok((Self::from_raw(size, format, raw)?, downconverted))
    }
}

/// Zero-copy borrowed rectangular sub-view into an `ImageBuffer`.
#[derive(Debug, Clone, Copy)]
pub struct ImageView<'a> {
    source: &'a ImageBuffer,
    rect: PixelRect,
}

impl<'a> ImageView<'a> {
    /// Rectangle in source image coordinates.
    #[must_use]
    pub const fn rect(&self) -> PixelRect {
        self.rect
    }

    /// Dimensions of the sub-view.
    #[must_use]
    pub const fn size(&self) -> ImageSize {
        self.rect.size()
    }

    /// Pixel format of the underlying source buffer.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.source.format()
    }

    /// Borrows a single contiguous row slice (`0 <= local_y < height`) without allocation.
    #[must_use]
    pub fn row(&self, local_y: u32) -> Option<&'a [u8]> {
        if local_y >= self.rect.height() {
            return None;
        }
        let bpp = usize::from(self.source.format.channels());
        let row_bytes = (self.rect.width() as usize).checked_mul(bpp)?;
        let off = checked_pixel_offset(
            self.rect.y0() + local_y,
            self.rect.x0(),
            self.source.width(),
            self.source.format.bytes_per_pixel(),
        )
        .ok()?;
        self.source.data.get(off..off + row_bytes)
    }

    /// Materializes only this rectangular region into a tightly packed owned `ImageBuffer`.
    pub fn to_owned_buffer(&self) -> ImageResult<ImageBuffer> {
        let out_size = self.rect.size();
        let bpp = self.source.format.bytes_per_pixel();
        let expected_u64 = checked_buffer_bytes(out_size, bpp)?;
        let expected =
            usize::try_from(expected_u64).map_err(|_| ImageError::ArithmeticOverflow {
                context: "ImageView::to_owned_buffer",
            })?;

        let mut out = Vec::new();
        out.try_reserve_exact(expected)
            .map_err(|_| ImageError::LimitExceeded {
                limit: "allocation_capacity",
                actual: expected_u64,
                max: 0,
            })?;

        for y in 0..self.rect.height() {
            let row = self.row(y).ok_or_else(|| ImageError::OutOfBounds {
                detail: format!("row {y} out of bounds in view"),
            })?;
            out.extend_from_slice(row);
        }

        ImageBuffer::from_raw(out_size, self.source.format, out)
    }
}

fn rgb_to_luma(r: u8, g: u8, b: u8) -> u8 {
    // Integer fixed-point ITU-R BT.601: (77*R + 150*G + 29*B + 128) >> 8
    let y = (77_u32 * u32::from(r) + 150_u32 * u32::from(g) + 29_u32 * u32::from(b) + 128) >> 8;
    y.min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_buffer_length_and_supports_borrowed_crop() -> ImageResult<()> {
        let size = ImageSize::new(4, 3)?;
        assert!(matches!(
            ImageBuffer::from_raw(size, PixelFormat::Rgb8, vec![0; 10]),
            Err(ImageError::BufferLengthMismatch {
                expected: 36,
                actual: 10
            })
        ));

        let mut data = Vec::with_capacity(36);
        for y in 0..3_u8 {
            for x in 0..4_u8 {
                data.extend_from_slice(&[x * 10, y * 20, x + y]);
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, data)?;
        let rect = PixelRect::from_xywh(1, 1, 2, 2)?;
        let view = img.view_rect(rect, CropBoundsPolicy::Strict)?;
        assert_eq!(view.row(0), Some(&[10, 20, 2, 20, 20, 3][..]));

        let cropped = view.to_owned_buffer()?;
        assert_eq!(cropped.size(), ImageSize::new(2, 2)?);
        assert_eq!(cropped.pixel(0, 0), Some(&[10, 20, 2][..]));
        assert_eq!(cropped.pixel(1, 1), Some(&[20, 40, 4][..]));
        Ok(())
    }

    #[test]
    fn alpha_flattening_and_conversion_preserve_expected_values() -> ImageResult<()> {
        let size = ImageSize::new(1, 1)?;
        let rgba = ImageBuffer::from_raw(size, PixelFormat::Rgba8, vec![255, 0, 0, 128])?;
        let flat = rgba.to_rgb8(Some([0, 0, 0]))?;
        assert_eq!(flat.pixel(0, 0), Some(&[128, 0, 0][..]));
        let dropped = rgba.to_rgb8(None)?;
        assert_eq!(dropped.pixel(0, 0), Some(&[255, 0, 0][..]));
        Ok(())
    }
}
