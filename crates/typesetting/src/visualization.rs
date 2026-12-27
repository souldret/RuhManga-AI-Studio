//! Optional visual review debug overlays for `ruhmanga typeset --debug`:
//! - `safe-layout-area.png`
//! - `bubble-shape-overlay.png`
//! - `line-layout-overlay.png`
//! - `rollback-overlay.png`
//! - `difference-map.png`

use ruhmanga_image::{ImageBuffer, PixelFormat};

use crate::error::TypesettingResultError;
use crate::types::{LayoutShape, TextLayer, TextLayerStatus, TsRect};

/// Draws safe layout rectangles (green) and bubble shapes (cyan) onto a non-destructive copy of `base`.
pub fn render_safe_area_and_shape_overlay(
    base: &ImageBuffer,
    layers: &[TextLayer],
) -> TypesettingResultError<ImageBuffer> {
    let rgb = base.to_rgb8(Some([255, 255, 255]))?;
    let mut out = rgb.as_bytes().to_vec();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;

    for layer in layers {
        if let Some(ref sa) = layer.safe_area {
            draw_rect_outline(&mut out, w, h, sa.bounds, [40, 200, 90], 2);
            if let LayoutShape::Ellipse { cx, cy, rx, ry } = sa.shape {
                draw_ellipse_outline(&mut out, w, h, (cx, cy, rx, ry), [0, 190, 235]);
            }
        }
    }
    Ok(ImageBuffer::from_raw(rgb.size(), PixelFormat::Rgb8, out)?)
}

/// Draws individual line layout boxes & baselines onto a copy of `base`.
pub fn render_line_layout_overlay(
    base: &ImageBuffer,
    layers: &[TextLayer],
) -> TypesettingResultError<ImageBuffer> {
    let rgb = base.to_rgb8(Some([255, 255, 255]))?;
    let mut out = rgb.as_bytes().to_vec();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;

    for layer in layers {
        if let Some(ref lay) = layer.layout {
            for line in &lay.lines {
                let top = (line.baseline_y_px - lay.font_size_px * 0.82).max(0.0) as u32;
                let r = TsRect {
                    x0: line.x_px.max(0.0) as u32,
                    y0: top,
                    x1: (line.x_px + line.advance_width_px).ceil().max(1.0) as u32,
                    y1: (top as f32 + line.line_height_px).ceil() as u32,
                };
                draw_rect_outline(&mut out, w, h, r, [220, 70, 220], 1);
            }
        }
    }
    Ok(ImageBuffer::from_raw(rgb.size(), PixelFormat::Rgb8, out)?)
}

/// Highlights rolled-back (red), collision/review (orange), and committed (green) regions.
pub fn render_rollback_and_review_overlay(
    base: &ImageBuffer,
    layers: &[TextLayer],
) -> TypesettingResultError<ImageBuffer> {
    let rgb = base.to_rgb8(Some([255, 255, 255]))?;
    let mut out = rgb.as_bytes().to_vec();
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;

    for layer in layers {
        let color = match layer.status {
            TextLayerStatus::RolledBack | TextLayerStatus::Failed => [235, 35, 35],
            TextLayerStatus::RenderedReviewRequired => [255, 145, 0],
            TextLayerStatus::Preserved => [140, 140, 140],
            TextLayerStatus::Rendered => [40, 200, 90],
        };
        if let Some(r) = layer
            .render_rect
            .or_else(|| layer.safe_area.as_ref().map(|s| s.bounds))
        {
            draw_rect_outline(&mut out, w, h, r, color, 3);
        }
    }
    Ok(ImageBuffer::from_raw(rgb.size(), PixelFormat::Rgb8, out)?)
}

/// Amplified absolute difference map (`|final - original| * 4`) showing zero changes outside allowed areas.
pub fn render_difference_map(
    original: &ImageBuffer,
    final_img: &ImageBuffer,
) -> TypesettingResultError<ImageBuffer> {
    let o = original.to_rgb8(Some([0, 0, 0]))?;
    let f = final_img.to_rgb8(Some([0, 0, 0]))?;
    let ob = o.as_bytes();
    let fb = f.as_bytes();
    let mut out = vec![0u8; ob.len()];
    for i in 0..ob.len() {
        out[i] = ob[i].abs_diff(fb[i]).saturating_mul(4);
    }
    Ok(ImageBuffer::from_raw(o.size(), PixelFormat::Rgb8, out)?)
}

fn draw_rect_outline(
    buf: &mut [u8],
    w: usize,
    h: usize,
    rect: TsRect,
    color: [u8; 3],
    thick: usize,
) {
    let x0 = (rect.x0 as usize).min(w.saturating_sub(1));
    let y0 = (rect.y0 as usize).min(h.saturating_sub(1));
    let x1 = (rect.x1 as usize).min(w);
    let y1 = (rect.y1 as usize).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            if x < x0 + thick || x + thick >= x1 || y < y0 + thick || y + thick >= y1 {
                let idx = (y * w + x) * 3;
                buf[idx] = color[0];
                buf[idx + 1] = color[1];
                buf[idx + 2] = color[2];
            }
        }
    }
}

fn draw_ellipse_outline(
    buf: &mut [u8],
    w: usize,
    h: usize,
    ellipse: (f32, f32, f32, f32),
    color: [u8; 3],
) {
    let (cx, cy, rx, ry) = ellipse;
    let steps = 180;
    for i in 0..steps {
        let a = (i as f32) * std::f32::consts::TAU / (steps as f32);
        let x = (cx + rx * a.cos()).round() as i32;
        let y = (cy + ry * a.sin()).round() as i32;
        if x >= 0 && x < w as i32 && y >= 0 && y < h as i32 {
            let idx = ((y as usize) * w + (x as usize)) * 3;
            buf[idx] = color[0];
            buf[idx + 1] = color[1];
            buf[idx + 2] = color[2];
        }
    }
}
