//! Canonical coordinate transformations between original image space, region-local space,
//! mask-local space, preview space, tile-local space, viewport space, and CSS screen space.
//!
//! DPI Policy:
//! - Browser/Konva pointer events provide logical CSS pixels (`clientX / clientY`), NOT raw
//!   physical device pixels. Therefore `device_pixel_ratio` is used ONLY for canvas backing-store
//!   sharpness — NEVER applied a second time to logical coordinate transforms!
//! - All persistent document edits (regions, masks, strokes, clone offsets, text boxes) are
//!   stored strictly in **Original Image Pixel Coordinates** (`[0, image_width) × [0, image_height)`).

use serde::{Deserialize, Serialize};

use crate::error::{EditorError, EditorResult};

/// 2D floating-point coordinate in a well-defined coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point2D {
    pub x: f64,
    pub y: f64,
}

impl Point2D {
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    #[must_use]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// Half-open integer pixel rectangle `[x0, x1) × [y0, y1)` in original image coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl ImageRect {
    pub fn new(x0: u32, y0: u32, x1: u32, y1: u32) -> EditorResult<Self> {
        if x1 <= x0 || y1 <= y0 {
            return Err(EditorError::InvalidGeometry {
                detail: format!("rect [{x0}, {x1}) x [{y0}, {y1}) has zero or negative area"),
            });
        }
        Ok(Self { x0, y0, x1, y1 })
    }

    #[must_use]
    pub const fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    #[must_use]
    pub const fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    /// Clips a floating-point box `(fx0, fy0, fx1, fy1)` to `[0, img_w) × [0, img_h)` using
    /// deterministic `floor` on min-edges and `ceil` on max-edges so edge pixels are never lost.
    pub fn from_float_clamped(
        fx0: f64,
        fy0: f64,
        fx1: f64,
        fy1: f64,
        img_w: u32,
        img_h: u32,
    ) -> EditorResult<Self> {
        if !fx0.is_finite() || !fy0.is_finite() || !fx1.is_finite() || !fy1.is_finite() {
            return Err(EditorError::InvalidGeometry {
                detail: "non-finite rectangle coordinates".to_owned(),
            });
        }
        let min_x = fx0.min(fx1).floor().clamp(0.0, f64::from(img_w)) as u32;
        let min_y = fy0.min(fy1).floor().clamp(0.0, f64::from(img_h)) as u32;
        let max_x = fx0.max(fx1).ceil().clamp(0.0, f64::from(img_w)) as u32;
        let max_y = fy0.max(fy1).ceil().clamp(0.0, f64::from(img_h)) as u32;
        Self::new(min_x, min_y, max_x, max_y)
    }
}

/// Viewport transform mapping between Original Image coordinates and Viewport CSS coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewportTransform {
    /// Uniform scale factor (`viewport_px / original_image_px`).
    pub zoom: f64,
    /// Horizontal pan offset in viewport CSS pixels.
    pub pan_x: f64,
    /// Vertical pan offset in viewport CSS pixels.
    pub pan_y: f64,
    /// Backing-store DPI ratio (informational ONLY; never double-applied to CSS coordinates!).
    pub device_pixel_ratio: f64,
}

impl Default for ViewportTransform {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            device_pixel_ratio: 1.0,
        }
    }
}

impl ViewportTransform {
    pub fn validate(self) -> EditorResult<Self> {
        if !self.zoom.is_finite()
            || self.zoom <= 0.0
            || !self.pan_x.is_finite()
            || !self.pan_y.is_finite()
            || !self.device_pixel_ratio.is_finite()
            || self.device_pixel_ratio <= 0.0
        {
            return Err(EditorError::InvalidGeometry {
                detail: format!("invalid viewport transform: {self:?}"),
            });
        }
        Ok(self)
    }

    /// Original image coordinates -> Viewport CSS coordinates.
    #[must_use]
    pub fn image_to_viewport(self, pt: Point2D) -> Point2D {
        Point2D::new(pt.x * self.zoom + self.pan_x, pt.y * self.zoom + self.pan_y)
    }

    /// Viewport CSS coordinates -> Original image coordinates (exact inverse; DPI-independent).
    pub fn viewport_to_image(self, pt: Point2D) -> EditorResult<Point2D> {
        self.validate()?;
        Ok(Point2D::new(
            (pt.x - self.pan_x) / self.zoom,
            (pt.y - self.pan_y) / self.zoom,
        ))
    }

    /// Cursor-centered zoom keeping the original-image coordinate under `cursor_viewport` fixed!
    pub fn zoom_around_cursor(self, new_zoom: f64, cursor_viewport: Point2D) -> EditorResult<Self> {
        self.validate()?;
        let clamped = new_zoom.clamp(0.05, 16.0);
        let anchor_img = self.viewport_to_image(cursor_viewport)?;
        let pan_x = cursor_viewport.x - anchor_img.x * clamped;
        let pan_y = cursor_viewport.y - anchor_img.y * clamped;
        Ok(Self {
            zoom: clamped,
            pan_x,
            pan_y,
            device_pixel_ratio: self.device_pixel_ratio,
        })
    }

    /// Converts Viewport CSS coordinates to physical device backing-store pixels (display only).
    #[must_use]
    pub fn viewport_to_device_pixels(self, pt: Point2D) -> Point2D {
        Point2D::new(
            pt.x * self.device_pixel_ratio,
            pt.y * self.device_pixel_ratio,
        )
    }
}

/// Maps between Original Image space and a scaled Preview space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PreviewMapping {
    pub original_width: u32,
    pub original_height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
}

impl PreviewMapping {
    #[must_use]
    pub fn scale_x(self) -> f64 {
        f64::from(self.preview_width) / f64::from(self.original_width.max(1))
    }

    #[must_use]
    pub fn scale_y(self) -> f64 {
        f64::from(self.preview_height) / f64::from(self.original_height.max(1))
    }

    #[must_use]
    pub fn original_to_preview(self, pt: Point2D) -> Point2D {
        Point2D::new(pt.x * self.scale_x(), pt.y * self.scale_y())
    }

    #[must_use]
    pub fn preview_to_original(self, pt: Point2D) -> Point2D {
        Point2D::new(
            pt.x / self.scale_x().max(1e-9),
            pt.y / self.scale_y().max(1e-9),
        )
    }
}

/// Converts a point in Original Image space into Tile-Local or Region-Local coordinates.
#[must_use]
pub fn original_to_local(pt: Point2D, origin_x: u32, origin_y: u32) -> Point2D {
    Point2D::new(pt.x - f64::from(origin_x), pt.y - f64::from(origin_y))
}

/// Converts a point in Tile-Local or Region-Local coordinates back to Original Image space.
#[must_use]
pub fn local_to_original(pt: Point2D, origin_x: u32, origin_y: u32) -> Point2D {
    Point2D::new(pt.x + f64::from(origin_x), pt.y + f64::from(origin_y))
}

/// Rotates `pt` around `center` by `angle_degrees` (clockwise in screen/image top-left coordinates).
#[must_use]
pub fn rotate_point(pt: Point2D, center: Point2D, angle_degrees: f64) -> Point2D {
    let rad = angle_degrees.to_radians();
    let (s, c) = rad.sin_cos();
    let dx = pt.x - center.x;
    let dy = pt.y - center.y;
    Point2D::new(center.x + dx * c - dy * s, center.y + dx * s + dy * c)
}

/// Deterministic floating-point pixel rounding & image-boundary clipping for raster masks.
#[must_use]
pub fn round_and_clip_pixel(pt: Point2D, width: u32, height: u32) -> Option<(u32, u32)> {
    if !pt.is_finite() || width == 0 || height == 0 {
        return None;
    }
    let xi = pt.x.floor() as i64;
    let yi = pt.y.floor() as i64;
    if xi < 0 || yi < 0 || xi >= i64::from(width) || yi >= i64::from(height) {
        return None;
    }
    Some((xi as u32, yi as u32))
}

/// Validates a polygon has `>= 3` finite vertices, positive area, and no self-intersections.
pub fn validate_simple_polygon(vertices: &[Point2D], img_w: u32, img_h: u32) -> EditorResult<()> {
    if vertices.len() < 3 {
        return Err(EditorError::InvalidGeometry {
            detail: "polygon must contain at least 3 vertices".to_owned(),
        });
    }
    for (idx, v) in vertices.iter().enumerate() {
        if !v.is_finite() {
            return Err(EditorError::InvalidGeometry {
                detail: format!("polygon vertex {idx} is non-finite"),
            });
        }
        if v.x < -1.0 || v.y < -1.0 || v.x > f64::from(img_w) + 1.0 || v.y > f64::from(img_h) + 1.0
        {
            return Err(EditorError::InvalidGeometry {
                detail: format!(
                    "polygon vertex {idx} ({:.1}, {:.1}) is out of image bounds ({img_w}x{img_h})",
                    v.x, v.y
                ),
            });
        }
    }

    // Shoelace signed area check.
    let mut area2 = 0.0f64;
    let n = vertices.len();
    for i in 0..n {
        let a = vertices[i];
        let b = vertices[(i + 1) % n];
        area2 += a.x * b.y - b.x * a.y;
    }
    if area2.abs() < 2.0 {
        return Err(EditorError::InvalidGeometry {
            detail: "polygon area is degenerate (< 1 px^2)".to_owned(),
        });
    }

    // Check every pair of non-adjacent edges for proper segment intersection.
    for i in 0..n {
        let a1 = vertices[i];
        let a2 = vertices[(i + 1) % n];
        for j in (i + 2)..n {
            if i == 0 && j == n - 1 {
                continue; // adjacent closing edge
            }
            let b1 = vertices[j];
            let b2 = vertices[(j + 1) % n];
            if segments_properly_intersect(a1, a2, b1, b2) {
                return Err(EditorError::InvalidGeometry {
                    detail: format!("polygon edges {i} and {j} self-intersect"),
                });
            }
        }
    }
    Ok(())
}

fn orient(a: Point2D, b: Point2D, c: Point2D) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn segments_properly_intersect(a1: Point2D, a2: Point2D, b1: Point2D, b2: Point2D) -> bool {
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    ((o1 > 1e-6 && o2 < -1e-6) || (o1 < -1e-6 && o2 > 1e-6))
        && ((o3 > 1e-6 && o4 < -1e-6) || (o3 < -1e-6 && o4 > 1e-6))
}
