//! Non-destructive Clone Stamp engine.
//!
//! Samples strictly from an immutable source buffer (either the immutable original image
//! or the pre-stroke committed composite snapshot) — NEVER feedback-sampling pixels written
//! during the same stroke. Enforces protected artwork pixels unless explicitly overridden.

use ruhmanga_image::{ImageBuffer, ImageSize, PixelFormat};
use serde::{Deserialize, Serialize};

use crate::coordinates::{ImageRect, Point2D};
use crate::error::{EditorError, EditorResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloneSourcePolicy {
    #[default]
    CommittedSnapshot,
    ImmutableOriginal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloneStampInput {
    pub source_point: Point2D,
    pub target_points: Vec<Point2D>,
    pub diameter_px: f64,
    pub opacity: f32,
    pub hardness: f32,
    pub aligned: bool,
    pub source_policy: CloneSourcePolicy,
    pub allow_protected_override: bool,
}

#[derive(Debug, Clone)]
pub struct CloneStampResult {
    pub rect: ImageRect,
    pub rgba_patch: ImageBuffer,
    pub support_mask: ImageBuffer,
    pub modified_pixels: u64,
    pub skipped_protected_pixels: u64,
}

/// Executes a single deterministic clone-stamp stroke into a compact region-local RGBA8 patch.
pub fn execute_clone_stamp(
    source_snapshot: &ImageBuffer,
    protected_page_mask: Option<&[u8]>,
    input: &CloneStampInput,
) -> EditorResult<CloneStampResult> {
    if !input.source_point.is_finite() {
        return Err(EditorError::InvalidGeometry {
            detail: "clone stamp source point is non-finite".to_owned(),
        });
    }
    if input.target_points.is_empty() {
        return Err(EditorError::InvalidGeometry {
            detail: "clone stamp requires at least one target point".to_owned(),
        });
    }
    if !input.diameter_px.is_finite() || input.diameter_px < 2.0 || input.diameter_px > 256.0 {
        return Err(EditorError::InvalidGeometry {
            detail: format!(
                "clone stamp diameter {:.1} out of range [2, 256]",
                input.diameter_px
            ),
        });
    }
    let opacity = input.opacity.clamp(0.05, 1.0);
    let hardness = input.hardness.clamp(0.0, 1.0);
    let img_w = source_snapshot.width();
    let img_h = source_snapshot.height();
    let radius = input.diameter_px * 0.5;

    // Compute tight bounding box around all target stroke points clamped to image bounds.
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for pt in &input.target_points {
        if !pt.is_finite() {
            return Err(EditorError::InvalidGeometry {
                detail: "clone stamp target point is non-finite".to_owned(),
            });
        }
        min_x = min_x.min(pt.x - radius - 1.0);
        min_y = min_y.min(pt.y - radius - 1.0);
        max_x = max_x.max(pt.x + radius + 1.0);
        max_y = max_y.max(pt.y + radius + 1.0);
    }

    let rect = ImageRect::from_float_clamped(min_x, min_y, max_x, max_y, img_w, img_h)?;
    let pw = rect.width() as usize;
    let ph = rect.height() as usize;

    let first_target = input.target_points[0];
    let offset_x = input.source_point.x - first_target.x;
    let offset_y = input.source_point.y - first_target.y;

    // Accumulate maximum stamp alpha per local pixel so overlapping stamps within one stroke
    // stay smooth without double-darkening.
    let mut alpha_map = vec![0.0f32; pw * ph];
    let step = (radius * 0.35).clamp(0.75, 2.5);

    let stamp_at = |alpha_buf: &mut [f32], center: Point2D| {
        let lx0 = (center.x - radius - f64::from(rect.x0)).floor().max(0.0) as usize;
        let lx1 = ((center.x + radius - f64::from(rect.x0)).ceil() as isize)
            .clamp(0, (pw as isize) - 1) as usize;
        let ly0 = (center.y - radius - f64::from(rect.y0)).floor().max(0.0) as usize;
        let ly1 = ((center.y + radius - f64::from(rect.y0)).ceil() as isize)
            .clamp(0, (ph as isize) - 1) as usize;
        for ly in ly0..=ly1 {
            let py = f64::from(rect.y0) + ly as f64 + 0.5;
            let dy = py - center.y;
            for lx in lx0..=lx1 {
                let px = f64::from(rect.x0) + lx as f64 + 0.5;
                let dx = px - center.x;
                let dist = dx.hypot(dy);
                if dist > radius {
                    continue;
                }
                let norm = (dist / radius) as f32;
                let falloff = if norm <= hardness {
                    1.0
                } else {
                    let span = (1.0 - hardness).max(1e-4);
                    (1.0 - ((norm - hardness) / span)).clamp(0.0, 1.0)
                };
                let a = opacity * falloff;
                let idx = ly * pw + lx;
                if a > alpha_buf[idx] {
                    alpha_buf[idx] = a;
                }
            }
        }
    };

    if input.target_points.len() == 1 {
        stamp_at(&mut alpha_map, input.target_points[0]);
    } else {
        for seg in input.target_points.windows(2) {
            let p0 = seg[0];
            let p1 = seg[1];
            let dist = (p1.x - p0.x).hypot(p1.y - p0.y);
            let steps = (dist / step).ceil().max(1.0) as usize;
            for s in 0..=steps {
                let t = (s as f64) / (steps as f64);
                stamp_at(
                    &mut alpha_map,
                    Point2D::new(p0.x + (p1.x - p0.x) * t, p0.y + (p1.y - p0.y) * t),
                );
            }
        }
    }

    let mut rgba = vec![0u8; pw * ph * 4];
    let mut mask = vec![0u8; pw * ph];
    let mut modified_pixels = 0u64;
    let mut skipped_protected_pixels = 0u64;

    let src_bytes = source_snapshot.as_bytes();
    let src_ch = usize::from(source_snapshot.format().channels());

    for ly in 0..ph {
        let py = rect.y0 + (ly as u32);
        for lx in 0..pw {
            let idx = ly * pw + lx;
            let a = alpha_map[idx];
            if a <= 0.004 {
                continue;
            }
            let px = rect.x0 + (lx as u32);

            if let Some(prot) = protected_page_mask {
                let page_idx = (py as usize) * (img_w as usize) + (px as usize);
                if page_idx < prot.len() && prot[page_idx] > 0 && !input.allow_protected_override {
                    skipped_protected_pixels += 1;
                    continue;
                }
            }

            // Sample strictly from immutable source snapshot clamped safely to image boundaries.
            let sx_f = if input.aligned {
                f64::from(px) + offset_x
            } else {
                input.source_point.x + (f64::from(px) - first_target.x)
            };
            let sy_f = if input.aligned {
                f64::from(py) + offset_y
            } else {
                input.source_point.y + (f64::from(py) - first_target.y)
            };
            let sx = sx_f.round().clamp(0.0, f64::from(img_w - 1)) as usize;
            let sy = sy_f.round().clamp(0.0, f64::from(img_h - 1)) as usize;
            let s_off = (sy * (img_w as usize) + sx) * src_ch;

            let (r, g, b) = match source_snapshot.format() {
                PixelFormat::Grayscale8 => {
                    let v = src_bytes[s_off];
                    (v, v, v)
                }
                PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
                    (src_bytes[s_off], src_bytes[s_off + 1], src_bytes[s_off + 2])
                }
            };

            let dst = idx * 4;
            rgba[dst] = r;
            rgba[dst + 1] = g;
            rgba[dst + 2] = b;
            rgba[dst + 3] = (a * 255.0).round().clamp(1.0, 255.0) as u8;
            mask[idx] = 255;
            modified_pixels += 1;
        }
    }

    if modified_pixels == 0 && skipped_protected_pixels > 0 {
        return Err(EditorError::ProtectedPixelsBlocked {
            detail: format!(
                "all {skipped_protected_pixels} target pixels lie inside a protected artwork mask; enable explicit protected override to clone here"
            ),
        });
    }

    let size =
        ImageSize::new(rect.width(), rect.height()).map_err(|e| EditorError::InvalidGeometry {
            detail: e.to_string(),
        })?;
    let rgba_patch = ImageBuffer::from_raw(size, PixelFormat::Rgba8, rgba).map_err(|e| {
        EditorError::InvalidGeometry {
            detail: e.to_string(),
        }
    })?;
    let support_mask = ImageBuffer::from_raw(size, PixelFormat::Grayscale8, mask).map_err(|e| {
        EditorError::InvalidGeometry {
            detail: e.to_string(),
        }
    })?;

    Ok(CloneStampResult {
        rect,
        rgba_patch,
        support_mask,
        modified_pixels,
        skipped_protected_pixels,
    })
}
