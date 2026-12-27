//! Image resizing, aspect-preserving fit, padding, and letterbox preprocessing
//! with exact forward and inverse coordinate transforms.

use image::imageops::FilterType;
use serde::{Deserialize, Serialize};

use crate::buffer::{ImageBuffer, PixelFormat};
use crate::error::{ImageError, ImageResult};
use crate::geometry::ImageSize;
use crate::transform::SpatialTransform;

/// Configurable resampling interpolation kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    Nearest,
    #[default]
    Bilinear,
    Bicubic,
    Lanczos3,
}

impl Interpolation {
    #[must_use]
    pub(crate) const fn to_image_rs(self) -> FilterType {
        match self {
            Self::Nearest => FilterType::Nearest,
            Self::Bilinear => FilterType::Triangle,
            Self::Bicubic => FilterType::CatmullRom,
            Self::Lanczos3 => FilterType::Lanczos3,
        }
    }
}

/// Supported high-level resize behaviors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResizeMode {
    /// Stretch/scale to exact target width and height without padding.
    Exact,
    /// Preserve aspect ratio so the resized image fits within target bounds (no padding added).
    FitAspect,
    /// Preserve aspect ratio and pad to exact target width and height.
    Letterbox,
}

/// Alignment of resized content inside a letterboxed canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LetterboxAlignment {
    /// Center-aligned padding (symmetric, extra pixel placed on right/bottom when odd).
    #[default]
    Center,
    /// Top-left aligned padding (`left = 0`, `top = 0`; all padding on right and bottom).
    TopLeft,
}

/// Padding sizes applied around an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Padding {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

/// Result of a resize or letterbox operation, carrying exact actual scales and
/// forward/inverse coordinate transforms to prevent rounding drift.
#[derive(Debug, Clone)]
pub struct ResizeResult {
    pub image: ImageBuffer,
    pub original_size: ImageSize,
    pub resized_size: ImageSize,
    pub target_size: ImageSize,
    pub actual_scale_x: f64,
    pub actual_scale_y: f64,
    pub padding: Padding,
    pub forward_transform: SpatialTransform,
    pub inverse_transform: SpatialTransform,
}

/// Computes the aspect-ratio-preserving dimensions fitting inside `target` (minimum 1x1).
pub fn fit_aspect_size(original: ImageSize, target: ImageSize) -> ImageResult<ImageSize> {
    let sx = f64::from(target.width()) / f64::from(original.width());
    let sy = f64::from(target.height()) / f64::from(original.height());
    let scale = sx.min(sy);

    let resized_w = ((f64::from(original.width()) * scale).round() as u32).clamp(1, target.width());
    let resized_h =
        ((f64::from(original.height()) * scale).round() as u32).clamp(1, target.height());
    ImageSize::new(resized_w, resized_h)
}

/// Resizes `source` to exact `target` dimensions using the chosen interpolation kernel.
pub fn resize_exact(
    source: &ImageBuffer,
    target: ImageSize,
    interpolation: Interpolation,
) -> ImageResult<ResizeResult> {
    let resized = if source.size() == target {
        source.clone()
    } else {
        resize_buffer_impl(source, target, interpolation)?
    };

    let actual_scale_x = f64::from(target.width()) / f64::from(source.width());
    let actual_scale_y = f64::from(target.height()) / f64::from(source.height());
    let forward = SpatialTransform::new(actual_scale_x, actual_scale_y, 0.0, 0.0)?;
    let inverse = forward.inverse()?;

    Ok(ResizeResult {
        image: resized,
        original_size: source.size(),
        resized_size: target,
        target_size: target,
        actual_scale_x,
        actual_scale_y,
        padding: Padding::default(),
        forward_transform: forward,
        inverse_transform: inverse,
    })
}

/// Resizes `source` preserving aspect ratio to fit within `max_target` (no padding added).
pub fn resize_fit_aspect(
    source: &ImageBuffer,
    max_target: ImageSize,
    interpolation: Interpolation,
) -> ImageResult<ResizeResult> {
    let fitted = fit_aspect_size(source.size(), max_target)?;
    let mut result = resize_exact(source, fitted, interpolation)?;
    result.target_size = max_target;
    Ok(result)
}

/// Pads `source` with `padding` using `pad_color` (RGBA; channels sliced to match format).
pub fn pad_image(
    source: &ImageBuffer,
    padding: Padding,
    pad_color: [u8; 4],
) -> ImageResult<ImageBuffer> {
    let new_w = source
        .width()
        .checked_add(padding.left)
        .and_then(|v| v.checked_add(padding.right))
        .ok_or(ImageError::ArithmeticOverflow {
            context: "pad_image width",
        })?;
    let new_h = source
        .height()
        .checked_add(padding.top)
        .and_then(|v| v.checked_add(padding.bottom))
        .ok_or(ImageError::ArithmeticOverflow {
            context: "pad_image height",
        })?;
    let new_size = ImageSize::new(new_w, new_h)?;

    let fill_pixel: &[u8] = match source.format() {
        PixelFormat::Grayscale8 => &pad_color[..1],
        PixelFormat::Rgb8 => &pad_color[..3],
        PixelFormat::Rgba8 => &pad_color[..4],
    };

    let mut canvas = ImageBuffer::filled(new_size, source.format(), fill_pixel)?;
    canvas.blit_from(source, source.size().full_rect(), padding.left, padding.top)?;
    Ok(canvas)
}

/// Performs aspect-preserving center-aligned letterbox resize into exact `target` dimensions.
///
/// Computes exact `actual_scale_x` and `actual_scale_y` from integer `resized_size`
/// so inverse coordinate transforms remain accurate even for odd dimensions and
/// asymmetric padding.
pub fn letterbox_resize(
    source: &ImageBuffer,
    target: ImageSize,
    interpolation: Interpolation,
    pad_color: [u8; 4],
) -> ImageResult<ResizeResult> {
    letterbox_resize_aligned(
        source,
        target,
        interpolation,
        pad_color,
        LetterboxAlignment::Center,
    )
}

/// Performs aspect-preserving letterbox resize into exact `target` dimensions using
/// the requested `LetterboxAlignment` (`Center` or `TopLeft`).
pub fn letterbox_resize_aligned(
    source: &ImageBuffer,
    target: ImageSize,
    interpolation: Interpolation,
    pad_color: [u8; 4],
    alignment: LetterboxAlignment,
) -> ImageResult<ResizeResult> {
    let resized_size = fit_aspect_size(source.size(), target)?;
    let resized = if source.size() == resized_size {
        source.clone()
    } else {
        resize_buffer_impl(source, resized_size, interpolation)?
    };

    let rem_x = target.width() - resized_size.width();
    let rem_y = target.height() - resized_size.height();
    let (pad_left, pad_right, pad_top, pad_bottom) = match alignment {
        LetterboxAlignment::Center => {
            let pl = rem_x / 2;
            let pt = rem_y / 2;
            (pl, rem_x - pl, pt, rem_y - pt)
        }
        LetterboxAlignment::TopLeft => (0, rem_x, 0, rem_y),
    };

    let padding = Padding {
        left: pad_left,
        right: pad_right,
        top: pad_top,
        bottom: pad_bottom,
    };

    let final_image = if rem_x == 0 && rem_y == 0 {
        resized
    } else {
        pad_image(&resized, padding, pad_color)?
    };

    let actual_scale_x = f64::from(resized_size.width()) / f64::from(source.width());
    let actual_scale_y = f64::from(resized_size.height()) / f64::from(source.height());
    let forward = SpatialTransform::letterbox(actual_scale_x, actual_scale_y, pad_left, pad_top)?;
    let inverse = forward.inverse()?;

    Ok(ResizeResult {
        image: final_image,
        original_size: source.size(),
        resized_size,
        target_size: target,
        actual_scale_x,
        actual_scale_y,
        padding,
        forward_transform: forward,
        inverse_transform: inverse,
    })
}

/// Dispatches resize according to `ResizeMode`.
pub fn resize_with_mode(
    source: &ImageBuffer,
    target: ImageSize,
    mode: ResizeMode,
    interpolation: Interpolation,
    pad_color: [u8; 4],
) -> ImageResult<ResizeResult> {
    match mode {
        ResizeMode::Exact => resize_exact(source, target, interpolation),
        ResizeMode::FitAspect => resize_fit_aspect(source, target, interpolation),
        ResizeMode::Letterbox => letterbox_resize(source, target, interpolation, pad_color),
    }
}

fn resize_buffer_impl(
    source: &ImageBuffer,
    target: ImageSize,
    interpolation: Interpolation,
) -> ImageResult<ImageBuffer> {
    let filter = interpolation.to_image_rs();
    let w = target.width();
    let h = target.height();

    let raw = match source.format() {
        PixelFormat::Rgb8 => {
            let img = image::ImageBuffer::<image::Rgb<u8>, _>::from_raw(
                source.width(),
                source.height(),
                source.as_bytes(),
            )
            .ok_or_else(|| ImageError::InvalidDimensions {
                detail: "failed to borrow Rgb8 buffer for resize".to_owned(),
            })?;
            image::imageops::resize(&img, w, h, filter).into_raw()
        }
        PixelFormat::Rgba8 => {
            let img = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
                source.width(),
                source.height(),
                source.as_bytes(),
            )
            .ok_or_else(|| ImageError::InvalidDimensions {
                detail: "failed to borrow Rgba8 buffer for resize".to_owned(),
            })?;
            image::imageops::resize(&img, w, h, filter).into_raw()
        }
        PixelFormat::Grayscale8 => {
            let img = image::ImageBuffer::<image::Luma<u8>, _>::from_raw(
                source.width(),
                source.height(),
                source.as_bytes(),
            )
            .ok_or_else(|| ImageError::InvalidDimensions {
                detail: "failed to borrow Grayscale8 buffer for resize".to_owned(),
            })?;
            image::imageops::resize(&img, w, h, filter).into_raw()
        }
    };

    ImageBuffer::from_raw(target, source.format(), raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::FloatRect;

    #[test]
    fn letterbox_1080x1920_to_640x640_matches_exact_geometry() -> ImageResult<()> {
        let src = ImageBuffer::zeros(ImageSize::new(1080, 1920)?, PixelFormat::Rgb8)?;
        let res = letterbox_resize(
            &src,
            ImageSize::new(640, 640)?,
            Interpolation::Bilinear,
            [114, 114, 114, 255],
        )?;

        assert_eq!(res.original_size, ImageSize::new(1080, 1920)?);
        assert_eq!(res.resized_size, ImageSize::new(360, 640)?);
        assert_eq!(res.target_size, ImageSize::new(640, 640)?);
        assert_eq!(res.padding.left, 140);
        assert_eq!(res.padding.right, 140);
        assert_eq!(res.padding.top, 0);
        assert_eq!(res.padding.bottom, 0);
        assert_eq!(res.image.pixel(0, 0), Some(&[114, 114, 114][..]));

        // Map a detection box in model coordinates back to original 1080x1920 coordinates
        let model_box = FloatRect::from_edges(140.0, 0.0, 500.0, 640.0)?;
        let orig_box = res.inverse_transform.map_rect(model_box)?;
        assert!((orig_box.x0 - 0.0).abs() < 1e-9);
        assert!((orig_box.y0 - 0.0).abs() < 1e-9);
        assert!((orig_box.x1 - 1080.0).abs() < 1e-9);
        assert!((orig_box.y1 - 1920.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn letterbox_handles_odd_dimensions_and_asymmetric_padding() -> ImageResult<()> {
        let src = ImageBuffer::zeros(ImageSize::new(333, 501)?, PixelFormat::Rgb8)?;
        let res = letterbox_resize(
            &src,
            ImageSize::new(256, 256)?,
            Interpolation::Bilinear,
            [0, 0, 0, 255],
        )?;
        assert_eq!(
            res.padding.left + res.resized_size.width() + res.padding.right,
            256
        );
        assert_eq!(
            res.padding.top + res.resized_size.height() + res.padding.bottom,
            256
        );

        let orig = FloatRect::from_edges(10.0, 25.0, 300.0, 480.0)?;
        let fwd = res.forward_transform.map_rect(orig)?;
        let back = res.inverse_transform.map_rect(fwd)?;
        assert!((back.x0 - orig.x0).abs() < 1e-9);
        assert!((back.y0 - orig.y0).abs() < 1e-9);
        assert!((back.x1 - orig.x1).abs() < 1e-9);
        assert!((back.y1 - orig.y1).abs() < 1e-9);
        Ok(())
    }
}
