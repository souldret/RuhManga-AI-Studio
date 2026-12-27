//! Original-resolution region-local mask rasterization (Brush, Eraser, Rectangle & Polygon
//! Selection, Protected Mask, Effective Mask Composition, and RGBA Overlay Rendering).
//!
//! All rasterization executes deterministically in Rust over original image pixel coordinates.

use ruhmanga_image::{ImageBuffer, ImageSize, PixelFormat};
use serde::{Deserialize, Serialize};

use crate::coordinates::{ImageRect, Point2D, original_to_local, validate_simple_polygon};
use crate::error::{EditorError, EditorResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushShape {
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskStrokeMode {
    /// Add painted pixels to the removal mask (clears any matching user-removed bit).
    AddToRemoval,
    /// Erase painted pixels from the removal mask (marks user-removed).
    EraseFromRemoval,
    /// Add painted pixels to the protected artwork mask (subtracts from effective removal mask).
    AddToProtection,
    /// Erase painted pixels from the protected artwork mask.
    EraseFromProtection,
}

/// Complete brush/eraser stroke submitted as ONE atomic undoable transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskStrokeInput {
    pub region_id: String,
    pub mode: MaskStrokeMode,
    pub shape: BrushShape,
    /// Brush diameter in ORIGINAL image pixels (`>= 1.0`).
    pub diameter_px: f64,
    /// Polyline points in ORIGINAL image coordinates.
    pub points: Vec<Point2D>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskSelectionOperation {
    AddToMask,
    SubtractFromMask,
    ProtectArea,
    UnprotectArea,
    ReplaceMask,
    InvertWithinRegion,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaskSelectionShape {
    Rectangle { rect: ImageRect },
    Polygon { vertices: Vec<Point2D> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskSelectionInput {
    pub region_id: String,
    pub shape: MaskSelectionShape,
    pub operation: MaskSelectionOperation,
}

/// In-memory region-local 4-plane binary mask (`0` or `255`) at original image resolution.
#[derive(Debug, Clone)]
pub struct RegionMaskPlanes {
    pub rect: ImageRect,
    pub ai_candidate: Vec<u8>,
    pub user_added: Vec<u8>,
    pub user_removed: Vec<u8>,
    pub protected: Vec<u8>,
}

impl RegionMaskPlanes {
    #[must_use]
    pub fn empty(rect: ImageRect) -> Self {
        let len = (rect.width() as usize) * (rect.height() as usize);
        Self {
            rect,
            ai_candidate: vec![0u8; len],
            user_added: vec![0u8; len],
            user_removed: vec![0u8; len],
            protected: vec![0u8; len],
        }
    }

    /// Computes canonical effective mask: `((ai_candidate | user_added) \ user_removed) \ protected`.
    #[must_use]
    pub fn compute_effective(&self) -> Vec<u8> {
        let len = self.ai_candidate.len();
        let mut eff = vec![0u8; len];
        for (i, slot) in eff.iter_mut().enumerate().take(len) {
            let base = self.ai_candidate[i] > 0 || self.user_added[i] > 0;
            let removed = self.user_removed[i] > 0;
            let prot = self.protected[i] > 0;
            if base && !removed && !prot {
                *slot = 255;
            }
        }
        eff
    }

    #[must_use]
    pub fn count_nonzero(buf: &[u8]) -> u64 {
        buf.iter().filter(|&&v| v > 0).count() as u64
    }

    /// Applies an interpolated continuous brush/eraser stroke with exact boundary clipping.
    pub fn apply_stroke(&mut self, stroke: &MaskStrokeInput) -> EditorResult<u64> {
        if !stroke.diameter_px.is_finite() || stroke.diameter_px < 1.0 || stroke.diameter_px > 512.0
        {
            return Err(EditorError::InvalidMask {
                detail: format!(
                    "brush diameter {:.2} out of allowed bounds [1.0, 512.0]",
                    stroke.diameter_px
                ),
            });
        }
        if stroke.points.is_empty() {
            return Err(EditorError::InvalidMask {
                detail: "mask stroke contains zero points".to_owned(),
            });
        }
        for pt in &stroke.points {
            if !pt.is_finite() {
                return Err(EditorError::InvalidMask {
                    detail: "mask stroke contains non-finite coordinate".to_owned(),
                });
            }
        }

        let w = self.rect.width() as usize;
        let h = self.rect.height() as usize;
        let radius = (stroke.diameter_px * 0.5).max(0.5);
        // Dense interpolation step (<= 0.5 px or radius/3) prevents disjoint dots on fast moves!
        let step = (radius * 0.35).clamp(0.5, 2.0);
        let mut touched = vec![0u8; w * h];

        if stroke.points.len() == 1 {
            let local = original_to_local(stroke.points[0], self.rect.x0, self.rect.y0);
            stamp_brush(&mut touched, w, h, local, radius, stroke.shape);
        } else {
            for seg in stroke.points.windows(2) {
                let p0 = original_to_local(seg[0], self.rect.x0, self.rect.y0);
                let p1 = original_to_local(seg[1], self.rect.x0, self.rect.y0);
                let dist = ((p1.x - p0.x).hypot(p1.y - p0.y)).max(0.0);
                let steps = (dist / step).ceil().max(1.0) as usize;
                for s in 0..=steps {
                    let t = (s as f64) / (steps as f64);
                    let pt = Point2D::new(p0.x + (p1.x - p0.x) * t, p0.y + (p1.y - p0.y) * t);
                    stamp_brush(&mut touched, w, h, pt, radius, stroke.shape);
                }
            }
        }

        let mut modified = 0u64;
        for (i, &hit) in touched.iter().enumerate().take(w * h) {
            if hit == 0 {
                continue;
            }
            match stroke.mode {
                MaskStrokeMode::AddToRemoval => {
                    if self.user_added[i] != 255 || self.user_removed[i] != 0 {
                        modified += 1;
                    }
                    self.user_added[i] = 255;
                    self.user_removed[i] = 0;
                }
                MaskStrokeMode::EraseFromRemoval => {
                    if self.user_removed[i] != 255 || self.user_added[i] != 0 {
                        modified += 1;
                    }
                    self.user_added[i] = 0;
                    self.user_removed[i] = 255;
                }
                MaskStrokeMode::AddToProtection => {
                    if self.protected[i] != 255 {
                        modified += 1;
                    }
                    self.protected[i] = 255;
                }
                MaskStrokeMode::EraseFromProtection => {
                    if self.protected[i] != 0 {
                        modified += 1;
                    }
                    self.protected[i] = 0;
                }
            }
        }
        Ok(modified)
    }

    /// Rasterizes a bounded rectangle or polygon selection into this region mask!
    pub fn apply_selection(
        &mut self,
        sel: &MaskSelectionInput,
        img_w: u32,
        img_h: u32,
    ) -> EditorResult<u64> {
        let w = self.rect.width() as usize;
        let h = self.rect.height() as usize;
        let mut sel_mask = vec![0u8; w * h];

        match &sel.shape {
            MaskSelectionShape::Rectangle { rect } => {
                let x0 = rect.x0.max(self.rect.x0);
                let y0 = rect.y0.max(self.rect.y0);
                let x1 = rect.x1.min(self.rect.x1);
                let y1 = rect.y1.min(self.rect.y1);
                if x1 > x0 && y1 > y0 {
                    for y in y0..y1 {
                        let ly = (y - self.rect.y0) as usize;
                        for x in x0..x1 {
                            let lx = (x - self.rect.x0) as usize;
                            sel_mask[ly * w + lx] = 255;
                        }
                    }
                }
            }
            MaskSelectionShape::Polygon { vertices } => {
                validate_simple_polygon(vertices, img_w, img_h)?;
                let local_verts: Vec<Point2D> = vertices
                    .iter()
                    .map(|&v| original_to_local(v, self.rect.x0, self.rect.y0))
                    .collect();
                rasterize_polygon_scanline(&mut sel_mask, w, h, &local_verts);
            }
        }

        let mut modified = 0u64;
        match sel.operation {
            MaskSelectionOperation::AddToMask => {
                for (i, &hit) in sel_mask.iter().enumerate().take(w * h) {
                    if hit > 0 {
                        self.user_added[i] = 255;
                        self.user_removed[i] = 0;
                        modified += 1;
                    }
                }
            }
            MaskSelectionOperation::SubtractFromMask => {
                for (i, &hit) in sel_mask.iter().enumerate().take(w * h) {
                    if hit > 0 {
                        self.user_added[i] = 0;
                        self.user_removed[i] = 255;
                        modified += 1;
                    }
                }
            }
            MaskSelectionOperation::ProtectArea => {
                for (i, &hit) in sel_mask.iter().enumerate().take(w * h) {
                    if hit > 0 {
                        self.protected[i] = 255;
                        modified += 1;
                    }
                }
            }
            MaskSelectionOperation::UnprotectArea => {
                for (i, &hit) in sel_mask.iter().enumerate().take(w * h) {
                    if hit > 0 {
                        self.protected[i] = 0;
                        modified += 1;
                    }
                }
            }
            MaskSelectionOperation::ReplaceMask => {
                for (i, &hit) in sel_mask.iter().enumerate().take(w * h) {
                    if hit > 0 {
                        self.user_added[i] = 255;
                        self.user_removed[i] = 0;
                    } else {
                        self.user_added[i] = 0;
                        self.user_removed[i] = 255;
                    }
                    modified += 1;
                }
            }
            MaskSelectionOperation::InvertWithinRegion => {
                // Bounded strictly to THIS region's rectangle (never full 50,000px webtoon!).
                let current_eff = self.compute_effective();
                for (i, &eff_px) in current_eff.iter().enumerate().take(w * h) {
                    if self.protected[i] > 0 {
                        continue;
                    }
                    if eff_px > 0 {
                        self.user_added[i] = 0;
                        self.user_removed[i] = 255;
                    } else {
                        self.user_added[i] = 255;
                        self.user_removed[i] = 0;
                    }
                    modified += 1;
                }
            }
        }
        Ok(modified)
    }

    /// Renders a colored RGBA8 overlay PNG:
    /// - Red `(228, 76, 94, 150)`: effective removal pixels
    /// - Orange `(235, 162, 54, 155)`: review-required removal pixels
    /// - Green `(56, 189, 120, 165)`: protected artwork pixels
    pub fn render_overlay_rgba(&self, review_required: bool) -> EditorResult<ImageBuffer> {
        let w = self.rect.width();
        let h = self.rect.height();
        let eff = self.compute_effective();
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for (i, &eff_px) in eff.iter().enumerate() {
            let dst = i * 4;
            if self.protected[i] > 0 {
                rgba[dst] = 56;
                rgba[dst + 1] = 189;
                rgba[dst + 2] = 120;
                rgba[dst + 3] = 165;
            } else if eff_px > 0 {
                if review_required {
                    rgba[dst] = 235;
                    rgba[dst + 1] = 162;
                    rgba[dst + 2] = 54;
                    rgba[dst + 3] = 155;
                } else {
                    rgba[dst] = 228;
                    rgba[dst + 1] = 76;
                    rgba[dst + 2] = 94;
                    rgba[dst + 3] = 150;
                }
            }
        }
        let size = ImageSize::new(w, h).map_err(|e| EditorError::InvalidMask {
            detail: e.to_string(),
        })?;
        ImageBuffer::from_raw(size, PixelFormat::Rgba8, rgba).map_err(|e| {
            EditorError::InvalidMask {
                detail: e.to_string(),
            }
        })
    }
}

fn stamp_brush(
    dst: &mut [u8],
    w: usize,
    h: usize,
    center: Point2D,
    radius: f64,
    shape: BrushShape,
) {
    let min_x = (center.x - radius).floor().max(0.0) as usize;
    let max_x = ((center.x + radius).ceil() as isize).clamp(0, (w as isize) - 1) as usize;
    let min_y = (center.y - radius).floor().max(0.0) as usize;
    let max_y = ((center.y + radius).ceil() as isize).clamp(0, (h as isize) - 1) as usize;
    if min_x > max_x || min_y > max_y {
        return;
    }
    let r2 = radius * radius;
    for y in min_y..=max_y {
        let dy = (y as f64 + 0.5) - center.y;
        for x in min_x..=max_x {
            let dx = (x as f64 + 0.5) - center.x;
            let hit = match shape {
                BrushShape::Round => dx * dx + dy * dy <= r2,
                BrushShape::Square => dx.abs() <= radius && dy.abs() <= radius,
            };
            if hit {
                dst[y * w + x] = 255;
            }
        }
    }
}

/// Deterministic even-odd scanline polygon rasterizer (evaluates pixel centers `x + 0.5, y + 0.5`).
fn rasterize_polygon_scanline(dst: &mut [u8], w: usize, h: usize, verts: &[Point2D]) {
    let n = verts.len();
    if n < 3 {
        return;
    }
    let mut xs = Vec::with_capacity(n);
    for y in 0..h {
        let py = y as f64 + 0.5;
        xs.clear();
        for i in 0..n {
            let a = verts[i];
            let b = verts[(i + 1) % n];
            if (a.y <= py && b.y > py) || (b.y <= py && a.y > py) {
                let t = (py - a.y) / (b.y - a.y);
                xs.push(a.x + t * (b.x - a.x));
            }
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        for pair in xs.as_chunks::<2>().0 {
            let start = pair[0].floor().max(0.0) as usize;
            let end = pair[1].ceil().clamp(0.0, w as f64) as usize;
            for x in start..end.min(w) {
                dst[y * w + x] = 255;
            }
        }
    }
}

/// Encodes a binary `0`/`255` slice as a `Grayscale8` `ImageBuffer`.
pub fn binary_plane_to_image(width: u32, height: u32, data: Vec<u8>) -> EditorResult<ImageBuffer> {
    let size = ImageSize::new(width, height).map_err(|e| EditorError::InvalidMask {
        detail: e.to_string(),
    })?;
    ImageBuffer::from_raw(size, PixelFormat::Grayscale8, data).map_err(|e| {
        EditorError::InvalidMask {
            detail: e.to_string(),
        }
    })
}
