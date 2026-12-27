//! Optional debug visual review artifacts:
//! - Strategy overlay (SolidFill=Green, Gradient=Cyan, Classical=Blue, LaMaAI=Purple, Preserve=Gray, Review/Failed=Orange/Red)
//! - Amplified pixel difference map (`cleaned` vs `original`; pure black everywhere outside effective mask!)
//! - Review overlay highlighting preserved, review-required, and failed regions.

use ruhmanga_image::{ImageBuffer, PixelFormat, PixelRect};

use crate::config::CleaningStrategy;
use crate::error::CleanerResultError;
use crate::types::{CleaningRegionRecord, CleaningRegionStatus};

/// Renders a non-destructive RGB8 strategy overlay onto a clone of `base`.
pub fn render_strategy_overlay(
    base: &ImageBuffer,
    regions: &[CleaningRegionRecord],
) -> CleanerResultError<ImageBuffer> {
    let rgb = base.to_rgb8(Some([255, 255, 255]))?;
    let mut out = rgb.as_bytes().to_vec();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;

    for r in regions {
        let color = if r.status == CleaningRegionStatus::Failed {
            [235u8, 40, 40] // Red
        } else if r.requires_review || r.status == CleaningRegionStatus::CleanedReviewRequired {
            [255u8, 145, 0] // Orange
        } else {
            match r.selected_strategy {
                CleaningStrategy::SolidFill => [40u8, 200, 80], // Green
                CleaningStrategy::GradientReconstruction => [0u8, 200, 220], // Cyan
                CleaningStrategy::ClassicalInpainting => [50u8, 120, 240], // Blue
                CleaningStrategy::LaMaAi => [175u8, 60, 235],   // Purple
                CleaningStrategy::Preserve => [140u8, 140, 140], // Gray
                CleaningStrategy::ManualReview => [255u8, 130, 0], // Orange
            }
        };

        let rect = if let Some(m) = r.mask_bbox {
            PixelRect::from_edges(m.x0, m.y0, m.x1.min(rgb.width()), m.y1.min(rgb.height())).ok()
        } else {
            crate::authorization::bbox_to_clamped_pixel_rect(r.original_bbox, rgb.size()).ok()
        };
        if let Some(rect) = rect {
            draw_tinted_box(&mut out, w, h, rect, color, 2);
        }
    }

    Ok(ImageBuffer::from_raw(rgb.size(), PixelFormat::Rgb8, out)?)
}

/// Renders an amplified RGB8 absolute difference map (`|cleaned - original| * 4`) so any
/// outside-mask alteration would show up glaringly against pure black `(0, 0, 0)`.
pub fn render_difference_map(
    original: &ImageBuffer,
    cleaned: &ImageBuffer,
) -> CleanerResultError<ImageBuffer> {
    let orig = original.to_rgb8(Some([0, 0, 0]))?;
    let cln = cleaned.to_rgb8(Some([0, 0, 0]))?;
    let ob = orig.as_bytes();
    let cb = cln.as_bytes();
    let mut out = vec![0u8; ob.len()];
    for i in 0..ob.len() {
        let diff = ob[i].abs_diff(cb[i]);
        out[i] = diff.saturating_mul(4);
    }
    Ok(ImageBuffer::from_raw(orig.size(), PixelFormat::Rgb8, out)?)
}

/// Renders a review overlay showing only `Preserved`, `CleanedReviewRequired`, and `Failed` regions.
pub fn render_review_overlay(
    base: &ImageBuffer,
    regions: &[CleaningRegionRecord],
) -> CleanerResultError<ImageBuffer> {
    let rgb = base.to_rgb8(Some([255, 255, 255]))?;
    let mut out = rgb.as_bytes().to_vec();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;

    for r in regions {
        let color = match r.status {
            CleaningRegionStatus::Failed => [235u8, 30, 30],
            CleaningRegionStatus::CleanedReviewRequired => [255u8, 145, 0],
            CleaningRegionStatus::Preserved if r.requires_review => [255u8, 190, 0],
            CleaningRegionStatus::Preserved => [130u8, 130, 130],
            _ => continue,
        };
        if let Ok(rect) =
            crate::authorization::bbox_to_clamped_pixel_rect(r.original_bbox, rgb.size())
        {
            draw_tinted_box(&mut out, w, h, rect, color, 3);
        }
    }

    Ok(ImageBuffer::from_raw(rgb.size(), PixelFormat::Rgb8, out)?)
}

fn draw_tinted_box(
    buf: &mut [u8],
    w: usize,
    h: usize,
    rect: PixelRect,
    color: [u8; 3],
    thick: usize,
) {
    let x0 = (rect.x0() as usize).min(w.saturating_sub(1));
    let y0 = (rect.y0() as usize).min(h.saturating_sub(1));
    let x1 = (rect.x1() as usize).min(w);
    let y1 = (rect.y1() as usize).min(h);

    for y in y0..y1 {
        for x in x0..x1 {
            let on_border = x < x0 + thick || x + thick >= x1 || y < y0 + thick || y + thick >= y1;
            let idx = (y * w + x) * 3;
            if on_border {
                buf[idx] = color[0];
                buf[idx + 1] = color[1];
                buf[idx + 2] = color[2];
            } else {
                // Soft 18% interior tint
                buf[idx] = ((u16::from(buf[idx]) * 82 + u16::from(color[0]) * 18) / 100) as u8;
                buf[idx + 1] =
                    ((u16::from(buf[idx + 1]) * 82 + u16::from(color[1]) * 18) / 100) as u8;
                buf[idx + 2] =
                    ((u16::from(buf[idx + 2]) * 82 + u16::from(color[2]) * 18) / 100) as u8;
            }
        }
    }
}
