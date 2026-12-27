//! Composable 2D affine coordinate transforms between image, tile, crop, resized,
//! letterboxed, and normalized model coordinate spaces.
//!
//! Coordinates are kept in `f64` across composed transforms to avoid premature
//! integer rounding drift. Conversion back to integer `PixelRect` uses an explicit
//! `RoundingPolicy`.

use serde::{Deserialize, Serialize};

use crate::error::{ImageError, ImageResult};
use crate::geometry::{CropBoundsPolicy, FloatPoint, FloatRect, ImageSize, PixelRect};

/// Rounding rule applied when converting floating-point rectangles into raster `PixelRect`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundingPolicy {
    /// Round every edge to the nearest integer (`f64::round`).
    Round,
    /// Floor every edge (`f64::floor`).
    Floor,
    /// Ceil every edge (`f64::ceil`).
    Ceil,
    /// Expand outward (`floor` on `x0/y0`, `ceil` on `x1/y1`) so no detected pixel is clipped.
    Outward,
}

/// Composable separable 2D affine transform:
/// `x' = x * scale_x + offset_x`
/// `y' = y * scale_y + offset_y`
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialTransform {
    pub scale_x: f64,
    pub scale_y: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

impl SpatialTransform {
    /// Identity transform (`scale = 1`, `offset = 0`).
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }

    /// Creates a validated transform with finite, non-zero scales.
    pub fn new(scale_x: f64, scale_y: f64, offset_x: f64, offset_y: f64) -> ImageResult<Self> {
        if !scale_x.is_finite()
            || !scale_y.is_finite()
            || !offset_x.is_finite()
            || !offset_y.is_finite()
        {
            return Err(ImageError::InvalidConfig {
                detail: "SpatialTransform parameters must be finite".to_owned(),
            });
        }
        if scale_x == 0.0 || scale_y == 0.0 {
            return Err(ImageError::InvalidConfig {
                detail: "SpatialTransform scales must be non-zero for invertibility".to_owned(),
            });
        }
        Ok(Self {
            scale_x,
            scale_y,
            offset_x,
            offset_y,
        })
    }

    /// Translation-only transform (`x' = x + dx`, `y' = y + dy`).
    pub fn translation(dx: f64, dy: f64) -> ImageResult<Self> {
        Self::new(1.0, 1.0, dx, dy)
    }

    /// Transform mapping source image coordinates into a cropped/tile-local coordinate space
    /// whose origin is `(origin_x, origin_y)` in the parent space.
    pub fn into_crop_local(origin_x: u32, origin_y: u32) -> ImageResult<Self> {
        Self::translation(-(f64::from(origin_x)), -(f64::from(origin_y)))
    }

    /// Transform mapping from `from_size` to `to_size` (exact scale without padding).
    pub fn resize(from_size: ImageSize, to_size: ImageSize) -> ImageResult<Self> {
        let sx = f64::from(to_size.width()) / f64::from(from_size.width());
        let sy = f64::from(to_size.height()) / f64::from(from_size.height());
        Self::new(sx, sy, 0.0, 0.0)
    }

    /// Transform mapping from `original_size` into a letterboxed target with explicit
    /// actual scales and top-left padding offsets.
    pub fn letterbox(
        actual_scale_x: f64,
        actual_scale_y: f64,
        pad_left: u32,
        pad_top: u32,
    ) -> ImageResult<Self> {
        Self::new(
            actual_scale_x,
            actual_scale_y,
            f64::from(pad_left),
            f64::from(pad_top),
        )
    }

    /// Transform normalizing pixel coordinates `[0, W) × [0, H)` into `[0.0, 1.0]`.
    pub fn normalize(size: ImageSize) -> ImageResult<Self> {
        Self::new(
            1.0 / f64::from(size.width()),
            1.0 / f64::from(size.height()),
            0.0,
            0.0,
        )
    }

    /// Composes `self` followed by `next`: `result(p) = next(self(p))`.
    pub fn then(self, next: Self) -> ImageResult<Self> {
        let scale_x = self.scale_x * next.scale_x;
        let scale_y = self.scale_y * next.scale_y;
        let offset_x = self.offset_x * next.scale_x + next.offset_x;
        let offset_y = self.offset_y * next.scale_y + next.offset_y;
        Self::new(scale_x, scale_y, offset_x, offset_y)
    }

    /// Computes the exact algebraic inverse transform such that `t.then(t.inverse()) == identity`.
    pub fn inverse(self) -> ImageResult<Self> {
        if self.scale_x == 0.0 || self.scale_y == 0.0 {
            return Err(ImageError::InvalidConfig {
                detail: "cannot invert transform with zero scale".to_owned(),
            });
        }
        let inv_sx = 1.0 / self.scale_x;
        let inv_sy = 1.0 / self.scale_y;
        let inv_ox = -self.offset_x * inv_sx;
        let inv_oy = -self.offset_y * inv_sy;
        Self::new(inv_sx, inv_sy, inv_ox, inv_oy)
    }

    /// Maps a point forward through this transform.
    #[must_use]
    pub fn map_point(self, pt: FloatPoint) -> FloatPoint {
        FloatPoint {
            x: pt.x * self.scale_x + self.offset_x,
            y: pt.y * self.scale_y + self.offset_y,
        }
    }

    /// Maps a floating-point rectangle forward through this transform.
    pub fn map_rect(self, rect: FloatRect) -> ImageResult<FloatRect> {
        let p0 = self.map_point(FloatPoint {
            x: rect.x0,
            y: rect.y0,
        });
        let p1 = self.map_point(FloatPoint {
            x: rect.x1,
            y: rect.y1,
        });
        FloatRect::from_edges(
            p0.x.min(p1.x),
            p0.y.min(p1.y),
            p0.x.max(p1.x),
            p0.y.max(p1.y),
        )
    }

    /// Maps an integer `PixelRect` forward into floating-point target coordinates.
    pub fn map_pixel_rect(self, rect: PixelRect) -> ImageResult<FloatRect> {
        self.map_rect(rect.to_float_rect())
    }
}

/// Converts a floating-point rectangle into a raster `PixelRect` according to `rounding`
/// and validates or clamps it against `bounds`.
pub fn rasterize_float_rect(
    rect: FloatRect,
    rounding: RoundingPolicy,
    bounds: ImageSize,
    policy: CropBoundsPolicy,
) -> ImageResult<PixelRect> {
    let (fx0, fy0, fx1, fy1) = match rounding {
        RoundingPolicy::Round => (
            rect.x0.round(),
            rect.y0.round(),
            rect.x1.round(),
            rect.y1.round(),
        ),
        RoundingPolicy::Floor => (
            rect.x0.floor(),
            rect.y0.floor(),
            rect.x1.floor(),
            rect.y1.floor(),
        ),
        RoundingPolicy::Ceil => (
            rect.x0.ceil(),
            rect.y0.ceil(),
            rect.x1.ceil(),
            rect.y1.ceil(),
        ),
        RoundingPolicy::Outward => (
            rect.x0.floor(),
            rect.y0.floor(),
            rect.x1.ceil(),
            rect.y1.ceil(),
        ),
    };

    let ix0 = fx0 as i64;
    let iy0 = fy0 as i64;
    let ix1 = fx1 as i64;
    let iy1 = fy1 as i64;

    if ix1 <= ix0 || iy1 <= iy0 {
        return Err(ImageError::InvalidRect {
            detail: format!(
                "rasterized rectangle collapsed to empty area: [{ix0}, {ix1}) x [{iy0}, {iy1})"
            ),
        });
    }

    let w = u32::try_from(ix1 - ix0).map_err(|_| ImageError::ArithmeticOverflow {
        context: "rasterize_float_rect width",
    })?;
    let h = u32::try_from(iy1 - iy0).map_err(|_| ImageError::ArithmeticOverflow {
        context: "rasterize_float_rect height",
    })?;

    PixelRect::from_signed_xywh(ix0, iy0, w, h, bounds, policy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_tile_resize_letterbox_chain_inverts_precisely() -> ImageResult<()> {
        // Original image -> Tile at (0, 4096) -> Resize 1080x1920 -> Letterbox 640x640 (360x640, pad_x=140)
        let orig_to_tile = SpatialTransform::into_crop_local(0, 4096)?;
        let tile_to_model = SpatialTransform::letterbox(360.0 / 1080.0, 640.0 / 1920.0, 140, 0)?;
        let forward = orig_to_tile.then(tile_to_model)?;
        let inverse = forward.inverse()?;

        let orig_box = FloatRect::from_edges(120.0, 4336.0, 420.0, 4936.0)?;
        let model_box = forward.map_rect(orig_box)?;
        // In tile local: x=[120,420], y=[240,840] -> scaled by 1/3 + pad_x=140 -> x=[180,280], y=[80,280]
        assert!((model_box.x0 - 180.0).abs() < 1e-9);
        assert!((model_box.x1 - 280.0).abs() < 1e-9);
        assert!((model_box.y0 - 80.0).abs() < 1e-9);
        assert!((model_box.y1 - 280.0).abs() < 1e-9);

        let restored = inverse.map_rect(model_box)?;
        assert!((restored.x0 - orig_box.x0).abs() < 1e-9);
        assert!((restored.y0 - orig_box.y0).abs() < 1e-9);
        assert!((restored.x1 - orig_box.x1).abs() < 1e-9);
        assert!((restored.y1 - orig_box.y1).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn normalized_coordinates_round_trip_cleanly() -> ImageResult<()> {
        let model_size = ImageSize::new(640, 640)?;
        let norm = SpatialTransform::normalize(model_size)?;
        let denorm = norm.inverse()?;

        let pt = FloatPoint::new(160.0, 320.0)?;
        let npt = norm.map_point(pt);
        assert!((npt.x - 0.25).abs() < 1e-12);
        assert!((npt.y - 0.5).abs() < 1e-12);

        let back = denorm.map_point(npt);
        assert!((back.x - pt.x).abs() < 1e-9);
        assert!((back.y - pt.y).abs() < 1e-9);
        Ok(())
    }
}
