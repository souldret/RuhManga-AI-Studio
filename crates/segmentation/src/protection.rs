//! Artwork and speech-bubble boundary protection heuristics.
//!
//! Explicitly separates verified constraints from unverified contours: a parent bubble
//! bounding box is NEVER treated as an exact pixel-level bubble outline.

use ruhmanga_detection::DetectionClass;
use ruhmanga_image::{ImageBuffer, MaskBuffer, MaskKind, PixelFormat, PixelRect};

use crate::error::SegmentationResultError;

/// Output of the artwork & bubble protection analysis for a single region crop.
#[derive(Debug, Clone)]
pub struct ProtectionOutcome {
    pub protected_mask: MaskBuffer,
    /// Pixels explicitly removed from the dilated fringe by protection rules.
    pub excluded_pixels: u64,
    /// Optional mask of pixels marked as protected artwork/border (for debug overlay).
    pub protected_area_mask: MaskBuffer,
    /// Fraction of refined-fringe pixels falling over high-gradient artwork outside raw strokes.
    pub high_gradient_overlap_ratio: f32,
    /// Whether the local background inside the crop appeared uniform enough to trust boundary safety.
    /// `false` whenever no parent bubble exists or background shows strong color/texture variation.
    pub bubble_contour_verified: bool,
}

/// Applies conservative artwork & speech-bubble protection on top of a refined mask.
///
/// Design rules:
/// - Never suppresses pixels that were directly predicted in `raw_mask` with high confidence
///   unless they violate hard parent-bubble bounding constraints.
/// - Protects dilated fringe pixels (`refined && !raw`) that land on strong high-gradient
///   contours (e.g., speech bubble outlines or character linework) in non-uniform areas.
/// - Does NOT assume all bubbles are white: measures local border variance in RGB space so
///   black, colored, or gradient bubbles are handled without white-only assumptions.
pub fn apply_artwork_protection(
    crop: &ImageBuffer,
    raw_mask: &MaskBuffer,
    refined_mask: &MaskBuffer,
    source_class: DetectionClass,
    parent_bubble_local_rect: Option<PixelRect>,
    enable_protection: bool,
) -> SegmentationResultError<ProtectionOutcome> {
    let size = refined_mask.size();
    let w = size.width() as usize;
    let h = size.height() as usize;
    let empty_prot = MaskBuffer::zeros(size, MaskKind::Binary)?;

    if !enable_protection {
        return Ok(ProtectionOutcome {
            protected_mask: refined_mask.clone(),
            excluded_pixels: 0,
            protected_area_mask: empty_prot,
            high_gradient_overlap_ratio: 0.0,
            bubble_contour_verified: false,
        });
    }

    let rgb = match crop.format() {
        PixelFormat::Rgb8 => crop.clone(),
        PixelFormat::Rgba8 | PixelFormat::Grayscale8 => crop.to_rgb8(Some([255, 255, 255]))?,
    };
    let rgb_bytes = rgb.as_bytes();
    let raw_bytes = raw_mask.as_bytes();
    let mut ref_bytes = refined_mask.as_bytes().to_vec();
    let mut prot_area = vec![0u8; w * h];

    // 1. Estimate local background uniformity along non-mask pixels near crop interior.
    let mut bg_luma_sum = 0.0_f64;
    let mut bg_luma_sq = 0.0_f64;
    let mut bg_count = 0u64;
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if raw_bytes[idx] == 0 && ref_bytes[idx] == 0 {
                let l = luma_at(rgb_bytes, idx);
                bg_luma_sum += l;
                bg_luma_sq += l * l;
                bg_count += 1;
            }
        }
    }
    let bg_std = if bg_count >= 16 {
        let mean = bg_luma_sum / (bg_count as f64);
        (bg_luma_sq / (bg_count as f64) - mean * mean)
            .max(0.0)
            .sqrt()
    } else {
        999.0
    };

    // Even with a parent bubble bbox, a rectangular bbox is NOT an exact bubble contour.
    // We only treat contour protection as low-risk when a parent bubble exists AND background
    // luminance standard deviation is low (uniform flat bubble fill, whether white, black, or colored).
    let bubble_contour_verified = source_class == DetectionClass::TextInBubble
        && parent_bubble_local_rect.is_some()
        && bg_std <= 18.0;

    let mut excluded_pixels = 0u64;
    let mut fringe_total = 0u64;
    let mut fringe_high_grad = 0u64;

    // 2. Hard parent-bubble outer-rect exclusion for TextInBubble when parent bubble is known.
    if source_class == DetectionClass::TextInBubble
        && let Some(pb) = parent_bubble_local_rect
    {
        for y in 0..h {
            let in_y = (y as u32) >= pb.y0() && (y as u32) < pb.y1();
            for x in 0..w {
                let in_pb = in_y && (x as u32) >= pb.x0() && (x as u32) < pb.x1();
                if !in_pb {
                    let idx = y * w + x;
                    prot_area[idx] = 255;
                    if ref_bytes[idx] != 0 {
                        ref_bytes[idx] = 0;
                        excluded_pixels += 1;
                    }
                }
            }
        }
    }

    // 3. Evaluate gradient magnitude on dilated fringe pixels (refined && !raw).
    // High-gradient pixels outside raw predictions in textured/FreeText areas are protected
    // so dilation never chews into bubble outlines or character linework.
    let grad_threshold = if source_class == DetectionClass::FreeText {
        48.0
    } else {
        72.0
    };

    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let idx = y * w + x;
            if ref_bytes[idx] != 0 && raw_bytes[idx] == 0 {
                fringe_total += 1;
                let g = gradient_magnitude(rgb_bytes, w, x, y);
                if g >= grad_threshold {
                    fringe_high_grad += 1;
                    // On non-uniform artwork or FreeText, refuse to expand dilated fringe over sharp edges.
                    if !bubble_contour_verified || source_class == DetectionClass::FreeText {
                        ref_bytes[idx] = 0;
                        prot_area[idx] = 255;
                        excluded_pixels += 1;
                    }
                }
            }
        }
    }

    // Only measure high-gradient artwork overlap when the local background is NOT a verified
    // uniform bubble interior — inside a flat bubble, high gradient immediately bordering tight
    // glyph strokes comes from the lettering itself, not underlying artwork.
    let high_gradient_overlap_ratio = if bubble_contour_verified {
        0.0
    } else if fringe_total > 0 {
        (fringe_high_grad as f32) / (fringe_total as f32)
    } else {
        // Sample background edge density immediately surrounding raw mask (1-px ring)
        let mut ring_total = 0u64;
        let mut ring_high = 0u64;
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let idx = y * w + x;
                if raw_bytes[idx] == 0
                    && (raw_bytes[idx - 1] != 0
                        || raw_bytes[idx + 1] != 0
                        || raw_bytes[idx - w] != 0
                        || raw_bytes[idx + w] != 0)
                {
                    ring_total += 1;
                    if gradient_magnitude(rgb_bytes, w, x, y) >= 64.0 {
                        ring_high += 1;
                    }
                }
            }
        }
        if ring_total > 0 {
            (ring_high as f32) / (ring_total as f32)
        } else {
            0.0
        }
    };

    Ok(ProtectionOutcome {
        protected_mask: MaskBuffer::from_raw(size, MaskKind::Binary, ref_bytes)?,
        excluded_pixels,
        protected_area_mask: MaskBuffer::from_raw(size, MaskKind::Binary, prot_area)?,
        high_gradient_overlap_ratio,
        bubble_contour_verified,
    })
}

fn luma_at(rgb: &[u8], pixel_idx: usize) -> f64 {
    let off = pixel_idx * 3;
    0.299 * f64::from(rgb[off]) + 0.587 * f64::from(rgb[off + 1]) + 0.114 * f64::from(rgb[off + 2])
}

fn gradient_magnitude(rgb: &[u8], w: usize, x: usize, y: usize) -> f64 {
    let l_left = luma_at(rgb, y * w + (x - 1));
    let l_right = luma_at(rgb, y * w + (x + 1));
    let l_up = luma_at(rgb, (y - 1) * w + x);
    let l_down = luma_at(rgb, (y + 1) * w + x);
    let gx = l_right - l_left;
    let gy = l_down - l_up;
    (gx * gx + gy * gy).sqrt()
}
