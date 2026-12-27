//! Canonical 2D spatial coordinate types and half-open pixel rectangles.
//!
//! # Coordinate System Conventions
//! - Origin `(0, 0)` is at the **top-left** corner of the image.
//! - `+X` increases from left to right.
//! - `+Y` increases from top to bottom.
//! - `PixelRect` uses **half-open** intervals `[x0, x1) × [y0, y1)` where `x0 < x1` and `y0 < y1`.
//! - All dimensions (`ImageSize`) are strictly positive (`width > 0 && height > 0`).

use serde::{Deserialize, Serialize};

use crate::error::{ImageError, ImageResult};

/// Strictly positive 2D image dimensions in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ImageSize {
    width: u32,
    height: u32,
}

impl ImageSize {
    /// Creates a validated positive `ImageSize`.
    pub fn new(width: u32, height: u32) -> ImageResult<Self> {
        if width == 0 || height == 0 {
            return Err(ImageError::InvalidDimensions {
                detail: format!("width ({width}) and height ({height}) must both be > 0"),
            });
        }
        Ok(Self { width, height })
    }

    /// Returns the width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Returns the height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Computes total pixel count (`width * height`) using checked `u64` arithmetic.
    pub fn pixel_count(self) -> ImageResult<u64> {
        u64::from(self.width)
            .checked_mul(u64::from(self.height))
            .ok_or(ImageError::ArithmeticOverflow {
                context: "ImageSize::pixel_count",
            })
    }

    /// Returns the full-image bounding rectangle `[0, width) × [0, height)`.
    #[must_use]
    pub const fn full_rect(self) -> PixelRect {
        PixelRect {
            x0: 0,
            y0: 0,
            x1: self.width,
            y1: self.height,
        }
    }
}

/// Floating-point 2D coordinate used prior to rasterization to avoid premature rounding.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FloatPoint {
    pub x: f64,
    pub y: f64,
}

impl FloatPoint {
    /// Constructs a new finite `FloatPoint`.
    pub fn new(x: f64, y: f64) -> ImageResult<Self> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ImageError::InvalidConfig {
                detail: format!("non-finite coordinate ({x}, {y})"),
            });
        }
        Ok(Self { x, y })
    }
}

/// Floating-point half-open axis-aligned rectangle `[x0, x1) × [y0, y1)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FloatRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl FloatRect {
    /// Creates a validated floating-point rectangle with `x0 < x1` and `y0 < y1`.
    pub fn from_edges(x0: f64, y0: f64, x1: f64, y1: f64) -> ImageResult<Self> {
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return Err(ImageError::InvalidRect {
                detail: format!("rectangle edges must be finite: ({x0}, {y0}, {x1}, {y1})"),
            });
        }
        if x1 <= x0 || y1 <= y0 {
            return Err(ImageError::InvalidRect {
                detail: format!(
                    "rectangle must have positive area (x0 < x1, y0 < y1), got [{x0}, {x1}) x [{y0}, {y1})"
                ),
            });
        }
        Ok(Self { x0, y0, x1, y1 })
    }

    /// Returns rectangle width (`x1 - x0`).
    #[must_use]
    pub fn width(self) -> f64 {
        self.x1 - self.x0
    }

    /// Returns rectangle height (`y1 - y0`).
    #[must_use]
    pub fn height(self) -> f64 {
        self.y1 - self.y0
    }
}

/// Policy for handling crop rectangles that extend past image boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CropBoundsPolicy {
    /// Reject any rectangle that is not fully contained within image bounds.
    Strict,
    /// Intersect the rectangle with image bounds; fails if the intersection is empty.
    Clamped,
}

/// Half-open integer pixel rectangle `[x0, x1) × [y0, y1)` with guaranteed `x0 < x1` and `y0 < y1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PixelRect {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl PixelRect {
    /// Constructs a validated half-open rectangle from exclusive upper bounds `[x0, x1) × [y0, y1)`.
    pub fn from_edges(x0: u32, y0: u32, x1: u32, y1: u32) -> ImageResult<Self> {
        if x1 <= x0 || y1 <= y0 {
            return Err(ImageError::InvalidRect {
                detail: format!(
                    "half-open pixel rect requires x0 < x1 and y0 < y1, got [{x0}, {x1}) x [{y0}, {y1})"
                ),
            });
        }
        Ok(Self { x0, y0, x1, y1 })
    }

    /// Constructs a validated rectangle from top-left origin `(x, y)` and positive `(width, height)`.
    pub fn from_xywh(x: u32, y: u32, width: u32, height: u32) -> ImageResult<Self> {
        if width == 0 || height == 0 {
            return Err(ImageError::InvalidRect {
                detail: format!("width ({width}) and height ({height}) must be > 0"),
            });
        }
        let x1 = x.checked_add(width).ok_or(ImageError::ArithmeticOverflow {
            context: "PixelRect::from_xywh x + width",
        })?;
        let y1 = y
            .checked_add(height)
            .ok_or(ImageError::ArithmeticOverflow {
                context: "PixelRect::from_xywh y + height",
            })?;
        Ok(Self {
            x0: x,
            y0: y,
            x1,
            y1,
        })
    }

    /// Left inclusive coordinate (`x0`).
    #[must_use]
    pub const fn x0(self) -> u32 {
        self.x0
    }

    /// Top inclusive coordinate (`y0`).
    #[must_use]
    pub const fn y0(self) -> u32 {
        self.y0
    }

    /// Right exclusive coordinate (`x1`).
    #[must_use]
    pub const fn x1(self) -> u32 {
        self.x1
    }

    /// Bottom exclusive coordinate (`y1`).
    #[must_use]
    pub const fn y1(self) -> u32 {
        self.y1
    }

    /// Width (`x1 - x0`), always `> 0`.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.x1 - self.x0
    }

    /// Height (`y1 - y0`), always `> 0`.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.y1 - self.y0
    }

    /// Returns the rectangle dimensions as an `ImageSize`.
    #[must_use]
    pub const fn size(self) -> ImageSize {
        ImageSize {
            width: self.x1 - self.x0,
            height: self.y1 - self.y0,
        }
    }

    /// Computes rectangle area (`width * height`) in `u64` pixels.
    #[must_use]
    pub const fn area(self) -> u64 {
        (self.width() as u64) * (self.height() as u64)
    }

    /// Converts this pixel rectangle to an exact `FloatRect`.
    #[must_use]
    pub const fn to_float_rect(self) -> FloatRect {
        FloatRect {
            x0: self.x0 as f64,
            y0: self.y0 as f64,
            x1: self.x1 as f64,
            y1: self.y1 as f64,
        }
    }

    /// Returns `true` if this rectangle lies completely inside `bounds`.
    #[must_use]
    pub const fn is_within(self, bounds: ImageSize) -> bool {
        self.x1 <= bounds.width && self.y1 <= bounds.height
    }

    /// Validates this rectangle against `bounds` using either `Strict` or `Clamped` semantics.
    pub fn resolve_within(self, bounds: ImageSize, policy: CropBoundsPolicy) -> ImageResult<Self> {
        match policy {
            CropBoundsPolicy::Strict => {
                if !self.is_within(bounds) {
                    return Err(ImageError::OutOfBounds {
                        detail: format!(
                            "rect [{}, {}) x [{}, {}) exceeds image bounds {}x{}",
                            self.x0, self.x1, self.y0, self.y1, bounds.width, bounds.height
                        ),
                    });
                }
                Ok(self)
            }
            CropBoundsPolicy::Clamped => {
                self.clip_to(bounds).ok_or_else(|| ImageError::OutOfBounds {
                    detail: format!(
                        "rect [{}, {}) x [{}, {}) has empty intersection with image bounds {}x{}",
                        self.x0, self.x1, self.y0, self.y1, bounds.width, bounds.height
                    ),
                })
            }
        }
    }

    /// Computes the intersection with another rectangle, returning `None` if disjoint.
    #[must_use]
    pub fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        if x0 < x1 && y0 < y1 {
            Some(Self { x0, y0, x1, y1 })
        } else {
            None
        }
    }

    /// Clips this rectangle to `[0, bounds.width) × [0, bounds.height)`.
    #[must_use]
    pub fn clip_to(self, bounds: ImageSize) -> Option<Self> {
        self.intersect(bounds.full_rect())
    }

    /// Computes the smallest enclosing bounding box containing both rectangles.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Expands this rectangle symmetrically by `(pad_x, pad_y)` clamped to `bounds`.
    pub fn expand_clamped(self, pad_x: u32, pad_y: u32, bounds: ImageSize) -> ImageResult<Self> {
        let x0 = self.x0.saturating_sub(pad_x);
        let y0 = self.y0.saturating_sub(pad_y);
        let x1 = self.x1.saturating_add(pad_x).min(bounds.width);
        let y1 = self.y1.saturating_add(pad_y).min(bounds.height);
        Self::from_edges(x0, y0, x1, y1)
    }

    /// Translates this rectangle by signed delta `(dx, dy)` with overflow and negative checks.
    pub fn translate(self, dx: i64, dy: i64) -> ImageResult<Self> {
        let map_coord = |c: u32, d: i64, ctx: &'static str| -> ImageResult<u32> {
            let sum = i64::from(c)
                .checked_add(d)
                .ok_or(ImageError::ArithmeticOverflow { context: ctx })?;
            u32::try_from(sum).map_err(|_| ImageError::OutOfBounds {
                detail: format!("translated coordinate {sum} is negative or exceeds u32::MAX"),
            })
        };

        let x0 = map_coord(self.x0, dx, "PixelRect::translate x0")?;
        let y0 = map_coord(self.y0, dy, "PixelRect::translate y0")?;
        let x1 = map_coord(self.x1, dx, "PixelRect::translate x1")?;
        let y1 = map_coord(self.y1, dy, "PixelRect::translate y1")?;
        Self::from_edges(x0, y0, x1, y1)
    }

    /// Converts signed `(x, y, width, height)` (e.g. from external detections or CLI)
    /// into a `PixelRect` using `CropBoundsPolicy`.
    pub fn from_signed_xywh(
        x: i64,
        y: i64,
        width: u32,
        height: u32,
        bounds: ImageSize,
        policy: CropBoundsPolicy,
    ) -> ImageResult<Self> {
        if width == 0 || height == 0 {
            return Err(ImageError::InvalidRect {
                detail: format!("width ({width}) and height ({height}) must be > 0"),
            });
        }
        let x1 = x
            .checked_add(i64::from(width))
            .ok_or(ImageError::ArithmeticOverflow {
                context: "PixelRect::from_signed_xywh x1",
            })?;
        let y1 = y
            .checked_add(i64::from(height))
            .ok_or(ImageError::ArithmeticOverflow {
                context: "PixelRect::from_signed_xywh y1",
            })?;

        match policy {
            CropBoundsPolicy::Strict => {
                if x < 0 || y < 0 || x1 > i64::from(bounds.width) || y1 > i64::from(bounds.height) {
                    return Err(ImageError::OutOfBounds {
                        detail: format!(
                            "signed rect [{x}, {x1}) x [{y}, {y1}) exceeds image bounds {}x{}",
                            bounds.width, bounds.height
                        ),
                    });
                }
                Self::from_edges(x as u32, y as u32, x1 as u32, y1 as u32)
            }
            CropBoundsPolicy::Clamped => {
                let cx0 = x.max(0).min(i64::from(bounds.width));
                let cy0 = y.max(0).min(i64::from(bounds.height));
                let cx1 = x1.max(0).min(i64::from(bounds.width));
                let cy1 = y1.max(0).min(i64::from(bounds.height));
                if cx1 <= cx0 || cy1 <= cy0 {
                    return Err(ImageError::OutOfBounds {
                        detail: format!(
                            "signed rect [{x}, {x1}) x [{y}, {y1}) does not intersect image bounds {}x{}",
                            bounds.width, bounds.height
                        ),
                    });
                }
                Self::from_edges(cx0 as u32, cy0 as u32, cx1 as u32, cy1 as u32)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_dimensions_and_empty_rects() {
        assert!(ImageSize::new(0, 100).is_err());
        assert!(ImageSize::new(100, 0).is_err());
        assert!(PixelRect::from_edges(10, 10, 10, 20).is_err());
        assert!(PixelRect::from_edges(15, 10, 10, 20).is_err());
        assert!(PixelRect::from_xywh(u32::MAX, 0, 2, 2).is_err());
    }

    #[test]
    fn intersection_union_clip_and_translate_work_correctly() -> ImageResult<()> {
        let a = PixelRect::from_xywh(10, 20, 100, 50)?;
        let b = PixelRect::from_xywh(50, 40, 100, 60)?;

        let inter = a.intersect(b);
        assert_eq!(inter, Some(PixelRect::from_edges(50, 40, 110, 70)?));
        assert_eq!(a.union(b), PixelRect::from_edges(10, 20, 150, 100)?);

        let translated = a.translate(-10, 30)?;
        assert_eq!(translated, PixelRect::from_edges(0, 50, 100, 100)?);
        assert!(a.translate(-11, 0).is_err());

        let bounds = ImageSize::new(80, 60)?;
        assert!(a.resolve_within(bounds, CropBoundsPolicy::Strict).is_err());
        let clamped = a.resolve_within(bounds, CropBoundsPolicy::Clamped)?;
        assert_eq!(clamped, PixelRect::from_edges(10, 20, 80, 60)?);

        let negative_clamped =
            PixelRect::from_signed_xywh(-20, -10, 50, 30, bounds, CropBoundsPolicy::Clamped)?;
        assert_eq!(negative_clamped, PixelRect::from_edges(0, 0, 30, 20)?);
        assert!(
            PixelRect::from_signed_xywh(-20, -10, 50, 30, bounds, CropBoundsPolicy::Strict)
                .is_err()
        );
        Ok(())
    }
}
