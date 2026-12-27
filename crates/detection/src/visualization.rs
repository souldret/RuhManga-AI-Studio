//! Lightweight pure-Rust debug overlay renderer for detection results.
//!
//! Never mutates the original source image; renders onto a freshly cloned RGB8 buffer
//! with zero external font or GUI dependencies.
//!
//! Color coding:
//! - `Bubble`: Green `[0, 200, 60]`
//! - `TextInBubble`: Blue `[30, 120, 255]`
//! - `FreeText`: Orange `[255, 140, 0]`
//! - `review_required`: Red `[235, 35, 35]`

use ruhmanga_image::{ImageBuffer, ImageSize};

use crate::config::OverlayConfig;
use crate::error::DetectionResultError;
use crate::types::{DetectionClass, DetectionResult};

const COLOR_BUBBLE: [u8; 3] = [0, 200, 60];
const COLOR_TEXT_BUBBLE: [u8; 3] = [30, 120, 255];
const COLOR_FREE_TEXT: [u8; 3] = [255, 140, 0];
const COLOR_REVIEW: [u8; 3] = [235, 35, 35];
const COLOR_TILE_GRID: [u8; 3] = [180, 0, 220];
const COLOR_LINK: [u8; 3] = [0, 210, 210];
const COLOR_WHITE: [u8; 3] = [255, 255, 255];

/// Renders bounding boxes, optional reading-order badges, tile seams, and parent links
/// onto a new RGB8 `ImageBuffer` matching `source`'s exact dimensions.
pub fn render_detection_overlay(
    source: &ImageBuffer,
    result: &DetectionResult,
    config: &OverlayConfig,
) -> DetectionResultError<ImageBuffer> {
    let mut canvas = source.to_rgb8(Some([255, 255, 255]))?;
    let size = canvas.size();

    if config.draw_tile_boundaries {
        for tile in &result.tiles {
            draw_rect_outline(
                &mut canvas,
                size,
                tile.x1,
                tile.y1,
                tile.x2,
                tile.y2,
                1,
                COLOR_TILE_GRID,
            );
        }
    }

    if config.draw_parent_links {
        for region in &result.regions {
            if let Some(ref parent_id) = region.parent_bubble_id
                && let Some(parent) = result.regions.iter().find(|r| r.id == *parent_id)
            {
                let (x0, y0) = region.bbox.center();
                let (x1, y1) = parent.bbox.center();
                draw_line(
                    &mut canvas,
                    size,
                    x0.round() as i32,
                    y0.round() as i32,
                    x1.round() as i32,
                    y1.round() as i32,
                    COLOR_LINK,
                );
            }
        }
    }

    let thickness = config.line_thickness.max(1);
    for region in &result.regions {
        let color = if region.review_required {
            COLOR_REVIEW
        } else {
            match region.class {
                DetectionClass::Bubble => COLOR_BUBBLE,
                DetectionClass::TextInBubble => COLOR_TEXT_BUBBLE,
                DetectionClass::FreeText => COLOR_FREE_TEXT,
            }
        };

        let x1 = (region.bbox.x1.floor().max(0.0) as u32).min(size.width().saturating_sub(1));
        let y1 = (region.bbox.y1.floor().max(0.0) as u32).min(size.height().saturating_sub(1));
        let x2 = (region.bbox.x2.ceil().max(1.0) as u32).min(size.width());
        let y2 = (region.bbox.y2.ceil().max(1.0) as u32).min(size.height());

        if config.draw_boxes {
            draw_rect_outline(&mut canvas, size, x1, y1, x2, y2, thickness, color);
        }

        if config.draw_order_badges
            && let Some(order_idx) = region.reading_order_index
        {
            draw_order_badge(&mut canvas, size, x1, y1, order_idx + 1, color);
        }
    }

    Ok(canvas)
}

#[allow(clippy::too_many_arguments)]
fn draw_rect_outline(
    canvas: &mut ImageBuffer,
    size: ImageSize,
    x1: u32,
    y1: u32,
    x2: u32,
    y2: u32,
    thickness: u32,
    color: [u8; 3],
) {
    if x2 <= x1 || y2 <= y1 {
        return;
    }
    let w = size.width();
    let h = size.height();
    let max_x = x2.min(w);
    let max_y = y2.min(h);

    for t in 0..thickness {
        let top = y1.saturating_add(t);
        let bottom = max_y.saturating_sub(1 + t);
        let left = x1.saturating_add(t);
        let right = max_x.saturating_sub(1 + t);

        if top < max_y {
            for x in x1..max_x {
                set_pixel(canvas, w, h, x, top, color);
            }
        }
        if bottom >= y1 && bottom < max_y {
            for x in x1..max_x {
                set_pixel(canvas, w, h, x, bottom, color);
            }
        }
        if left < max_x {
            for y in y1..max_y {
                set_pixel(canvas, w, h, left, y, color);
            }
        }
        if right >= x1 && right < max_x {
            for y in y1..max_y {
                set_pixel(canvas, w, h, right, y, color);
            }
        }
    }
}

fn draw_order_badge(
    canvas: &mut ImageBuffer,
    size: ImageSize,
    x: u32,
    y: u32,
    number: usize,
    bg_color: [u8; 3],
) {
    let text = number.to_string();
    let scale = 2_u32;
    let digit_w = 3 * scale;
    let digit_h = 5 * scale;
    let pad = 3_u32;
    let total_w = (text.len() as u32) * (digit_w + scale) + pad * 2;
    let total_h = digit_h + pad * 2;

    let bx0 = x.min(size.width().saturating_sub(total_w));
    let by0 = y.min(size.height().saturating_sub(total_h));

    for dy in 0..total_h {
        for dx in 0..total_w {
            set_pixel(
                canvas,
                size.width(),
                size.height(),
                bx0 + dx,
                by0 + dy,
                bg_color,
            );
        }
    }

    let mut cursor_x = bx0 + pad;
    let cursor_y = by0 + pad;
    for ch in text.bytes() {
        if let Some(glyph) = digit_3x5(ch) {
            for (row_idx, &row_bits) in glyph.iter().enumerate() {
                for col_idx in 0..3_u32 {
                    if (row_bits & (1 << (2 - col_idx))) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                set_pixel(
                                    canvas,
                                    size.width(),
                                    size.height(),
                                    cursor_x + col_idx * scale + sx,
                                    cursor_y + (row_idx as u32) * scale + sy,
                                    COLOR_WHITE,
                                );
                            }
                        }
                    }
                }
            }
        }
        cursor_x = cursor_x.saturating_add(digit_w + scale);
    }
}

fn digit_3x5(byte: u8) -> Option<[u8; 5]> {
    match byte {
        b'0' => Some([0b111, 0b101, 0b101, 0b101, 0b111]),
        b'1' => Some([0b010, 0b110, 0b010, 0b010, 0b111]),
        b'2' => Some([0b111, 0b001, 0b111, 0b100, 0b111]),
        b'3' => Some([0b111, 0b001, 0b111, 0b001, 0b111]),
        b'4' => Some([0b101, 0b101, 0b111, 0b001, 0b001]),
        b'5' => Some([0b111, 0b100, 0b111, 0b001, 0b111]),
        b'6' => Some([0b111, 0b100, 0b111, 0b101, 0b111]),
        b'7' => Some([0b111, 0b001, 0b001, 0b010, 0b010]),
        b'8' => Some([0b111, 0b101, 0b111, 0b101, 0b111]),
        b'9' => Some([0b111, 0b101, 0b111, 0b001, 0b111]),
        _ => None,
    }
}

fn draw_line(
    canvas: &mut ImageBuffer,
    size: ImageSize,
    mut x0: i32,
    mut y0: i32,
    x1: i32,
    y1: i32,
    color: [u8; 3],
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;

    loop {
        if x0 >= 0 && y0 >= 0 {
            set_pixel(
                canvas,
                size.width(),
                size.height(),
                x0 as u32,
                y0 as u32,
                color,
            );
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

fn set_pixel(canvas: &mut ImageBuffer, w: u32, h: u32, x: u32, y: u32, rgb: [u8; 3]) {
    if x >= w || y >= h {
        return;
    }
    let off = ((y as usize) * (w as usize) + (x as usize)) * 3;
    let bytes = canvas.as_bytes_mut();
    if off + 3 <= bytes.len() {
        bytes[off..off + 3].copy_from_slice(&rgb);
    }
}
