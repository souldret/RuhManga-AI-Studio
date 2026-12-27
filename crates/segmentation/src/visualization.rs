//! Non-destructive visual debug overlays and optional probability heatmaps.
//!
//! Original images are never mutated. Very tall webtoons may be downscaled solely for
//! preview overlays when `max_overlay_dimension` is exceeded, while real masks remain
//! at 100% original resolution.

use ruhmanga_image::{
    ImageBuffer, ImageSize, Interpolation, MaskBuffer, PixelFormat, resize_exact,
};

use crate::error::SegmentationResultError;
use crate::postprocessing::ProbabilityMap;

const COLOR_AUTO_CLEAN: [u8; 3] = [34, 197, 94]; // Green
const COLOR_REVIEW: [u8; 3] = [249, 115, 22]; // Orange
const COLOR_PROTECTED: [u8; 3] = [59, 130, 246]; // Blue

/// Renders a non-destructive RGB8 overlay blending automatic-cleaning (green),
/// review-required (orange), and optional protected-area (blue) masks onto `source`.
pub fn render_mask_overlay(
    source: &ImageBuffer,
    auto_clean_mask: &MaskBuffer,
    review_mask: &MaskBuffer,
    protected_mask: Option<&MaskBuffer>,
    alpha: f32,
    max_dimension: Option<u32>,
) -> SegmentationResultError<ImageBuffer> {
    let mut rgb = match source.format() {
        PixelFormat::Rgb8 => source.clone(),
        PixelFormat::Rgba8 | PixelFormat::Grayscale8 => source.to_rgb8(Some([255, 255, 255]))?,
    };
    let a = alpha.clamp(0.0, 1.0);
    let inv_a = 1.0 - a;

    let auto_b = auto_clean_mask.as_bytes();
    let rev_b = review_mask.as_bytes();
    let prot_b = protected_mask.map(MaskBuffer::as_bytes);
    let pixels = rgb.as_bytes_mut();
    let total = (source.width() as usize) * (source.height() as usize);

    for idx in 0..total {
        let color = if rev_b[idx] != 0 {
            Some(COLOR_REVIEW)
        } else if auto_b[idx] != 0 {
            Some(COLOR_AUTO_CLEAN)
        } else if prot_b.is_some_and(|pb| pb[idx] != 0) {
            Some(COLOR_PROTECTED)
        } else {
            None
        };

        if let Some([cr, cg, cb]) = color {
            let off = idx * 3;
            pixels[off] = (f32::from(pixels[off]) * inv_a + f32::from(cr) * a).round() as u8;
            pixels[off + 1] =
                (f32::from(pixels[off + 1]) * inv_a + f32::from(cg) * a).round() as u8;
            pixels[off + 2] =
                (f32::from(pixels[off + 2]) * inv_a + f32::from(cb) * a).round() as u8;
        }
    }

    if let Some(max_dim) = max_dimension {
        let longest = rgb.width().max(rgb.height());
        if longest > max_dim && max_dim > 0 {
            let scale = f64::from(max_dim) / f64::from(longest);
            let nw = ((f64::from(rgb.width()) * scale).round() as u32).max(1);
            let nh = ((f64::from(rgb.height()) * scale).round() as u32).max(1);
            let target = ImageSize::new(nw, nh)?;
            let resized = resize_exact(&rgb, target, Interpolation::Bilinear)?;
            return Ok(resized.image);
        }
    }

    Ok(rgb)
}

/// Renders a probability heatmap (`0.0` dark blue -> `0.5` green -> `1.0` bright red)
/// for optional `--debug` inspection.
pub fn render_probability_heatmap(
    prob_map: &ProbabilityMap,
) -> SegmentationResultError<ImageBuffer> {
    let size = ImageSize::new(prob_map.width, prob_map.height)?;
    let mut rgb = Vec::with_capacity((prob_map.width as usize) * (prob_map.height as usize) * 3);
    for &p in &prob_map.values {
        let v = p.clamp(0.0, 1.0);
        let (r, g, b) = if v < 0.5 {
            let t = v * 2.0;
            (0.0, t * 255.0, (1.0 - t) * 255.0)
        } else {
            let t = (v - 0.5) * 2.0;
            (t * 255.0, (1.0 - t) * 255.0, 0.0)
        };
        rgb.push(r.round() as u8);
        rgb.push(g.round() as u8);
        rgb.push(b.round() as u8);
    }
    Ok(ImageBuffer::from_raw(size, PixelFormat::Rgb8, rgb)?)
}
