//! Speech bubble geometry extraction, shape-aware scanline interval computation,
//! multi-region bubble partitioning, and background/text color contrast analysis.
//!
//! Explicitly distinguishes `bubble_bbox`, `text_bbox`, `safe_text_area`, and heuristic
//! interior shapes (`Ellipse`, `RoundedRectangle`, `Rectangle`, `Polygon`).

use std::collections::VecDeque;

use ruhmanga_image::{ImageBuffer, PixelFormat};

use crate::config::{FontSizePolicy, StylePreset, TextStyle, TypesettingConfig};
use crate::types::{LayoutShape, SafeTextArea, TsBBox, TsRect};

/// Result of analyzing cleaned background luminance & contrast for text color selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionColorAnalysis {
    pub background_rgb: [u8; 3],
    pub background_luma: f32,
    pub background_std: f32,
    pub recommended_fill_rgb: [u8; 3],
    pub contrast_ratio: f32,
    pub recommend_contrast_stroke: bool,
    pub recommended_stroke_rgb: [u8; 3],
}

/// Converts a floating-point `TsBBox` to a clamped integer `TsRect` inside `(img_w, img_h)`.
#[must_use]
pub fn bbox_to_clamped_ts_rect(bbox: TsBBox, img_w: u32, img_h: u32) -> Option<TsRect> {
    if img_w == 0 || img_h == 0 || !bbox.x1.is_finite() || !bbox.y1.is_finite() {
        return None;
    }
    let x0 = (bbox.x1.floor().max(0.0) as u32).min(img_w.saturating_sub(1));
    let y0 = (bbox.y1.floor().max(0.0) as u32).min(img_h.saturating_sub(1));
    let x1 = (bbox.x2.ceil().max(f64::from(x0 + 1)) as u32).min(img_w);
    let y1 = (bbox.y2.ceil().max(f64::from(y0 + 1)) as u32).min(img_h);
    if x1 > x0 && y1 > y0 {
        Some(TsRect { x0, y0, x1, y1 })
    } else {
        None
    }
}

/// Estimates a safe typesetting area & layout shape for one text region.
///
/// - When `parent_bubble_rect` is present (speech bubble):
///   1. Runs a bounded flood-fill inside `parent_bubble_rect` seeded at the text center on the
///      cleaned image, stopping at strong color/border jumps so the fill never leaks outside the bubble.
///   2. Trims narrow tail rows (< 45% of peak interior row width) so speech-bubble tails are excluded.
///   3. Fits a conservative inner `Ellipse` (with safe margin) if the interior has curved corners,
///      or `RoundedRectangle` for rectangular boxes; falls back conservatively to inset `Rectangle`
///      whenever interior estimation is uncertain or sparse.
/// - When `parent_bubble_rect` is absent (FreeText / Narration / System box):
///   Uses the detection/text bounding box with conservative padding as a `Rectangle`.
#[must_use]
pub fn estimate_safe_text_area(
    cleaned_image: &ImageBuffer,
    text_rect: TsRect,
    parent_bubble_rect: Option<TsRect>,
    policy: &FontSizePolicy,
    is_system_or_narration: bool,
) -> SafeTextArea {
    let Some(bubble) = parent_bubble_rect else {
        // FreeText or unassociated text: conservative padded rectangle around text_rect.
        let pad = compute_padding(text_rect.width(), text_rect.height(), policy) / 2;
        let inner = inset_rect(text_rect, pad);
        return SafeTextArea {
            bounds: inner,
            shape: LayoutShape::Rectangle { rect: inner },
            padding_px: pad,
            is_heuristic: true,
            source_kind: "text_bbox_rectangle".to_owned(),
        };
    };

    // Attempt bounded color-similarity flood-fill strictly inside `bubble` to estimate clean interior
    // and trim out speech-bubble tails without ever leaking outside `bubble`.
    if let Some((interior_rect, looks_elliptical)) =
        estimate_clamped_bubble_interior(cleaned_image, bubble, text_rect)
    {
        let pad = compute_padding(interior_rect.width(), interior_rect.height(), policy);
        let safe = inset_rect(interior_rect, pad);
        if safe.width() >= 20 && safe.height() >= 16 {
            let shape = if looks_elliptical {
                LayoutShape::Ellipse {
                    cx: (safe.x0 as f32 + safe.x1 as f32) * 0.5,
                    cy: (safe.y0 as f32 + safe.y1 as f32) * 0.5,
                    rx: (safe.width() as f32) * 0.5,
                    ry: (safe.height() as f32) * 0.5,
                }
            } else {
                let radius = if is_system_or_narration {
                    (safe.width().min(safe.height()) as f32 * 0.06).clamp(2.0, 12.0)
                } else {
                    (safe.width().min(safe.height()) as f32 * 0.12).clamp(3.0, 18.0)
                };
                LayoutShape::RoundedRectangle {
                    rect: safe,
                    corner_radius_px: radius,
                }
            };
            return SafeTextArea {
                bounds: safe,
                shape,
                padding_px: pad,
                is_heuristic: true,
                source_kind: if looks_elliptical {
                    "flood_fill_ellipse_tail_trimmed".to_owned()
                } else {
                    "flood_fill_rounded_rect".to_owned()
                },
            };
        }
    }

    if is_system_or_narration {
        let pad = compute_padding(bubble.width(), bubble.height(), policy);
        let inner = inset_rect(bubble, pad);
        let radius = (inner.width().min(inner.height()) as f32 * 0.08).clamp(2.0, 14.0);
        return SafeTextArea {
            bounds: inner,
            shape: LayoutShape::RoundedRectangle {
                rect: inner,
                corner_radius_px: radius,
            },
            padding_px: pad,
            is_heuristic: true,
            source_kind: "bubble_bbox_rounded_rect".to_owned(),
        };
    }

    // Conservative fallback: inset parent bubble rectangle.
    let pad = compute_padding(bubble.width(), bubble.height(), policy);
    let safe = inset_rect(bubble, pad);
    SafeTextArea {
        bounds: safe,
        shape: LayoutShape::Rectangle { rect: safe },
        padding_px: pad,
        is_heuristic: true,
        source_kind: "conservative_bubble_rectangle_fallback".to_owned(),
    }
}

/// Partitions a shared bubble's `SafeTextArea` vertically among `count` ordered regions
/// so multiple `TextInBubble` regions inside one bubble never render on top of each other.
#[must_use]
pub fn partition_shared_bubble_area(
    base: &SafeTextArea,
    index: usize,
    count: usize,
) -> SafeTextArea {
    if count <= 1 {
        return base.clone();
    }
    let h = base.bounds.height();
    let gap = 4u32;
    let total_gap = gap.saturating_mul((count as u32).saturating_sub(1));
    let slice_h = h.saturating_sub(total_gap) / (count as u32);
    if slice_h < 14 {
        return base.clone();
    }
    let y0 = base.bounds.y0 + (index as u32) * (slice_h + gap);
    let y1 = if index + 1 == count {
        base.bounds.y1
    } else {
        (y0 + slice_h).min(base.bounds.y1)
    };
    let sub_rect = TsRect {
        x0: base.bounds.x0,
        y0,
        x1: base.bounds.x1,
        y1: y1.max(y0 + 1),
    };
    let sub_shape = match &base.shape {
        LayoutShape::Ellipse { cx, cy, rx, ry } => {
            // Keep parent ellipse geometry so top/bottom partitions still narrow along the curve!
            LayoutShape::Ellipse {
                cx: *cx,
                cy: *cy,
                rx: *rx,
                ry: *ry,
            }
        }
        _ => LayoutShape::Rectangle { rect: sub_rect },
    };
    SafeTextArea {
        bounds: sub_rect,
        shape: sub_shape,
        padding_px: base.padding_px,
        is_heuristic: true,
        source_kind: format!("{}_partition_{}_of_{}", base.source_kind, index + 1, count),
    }
}

/// Computes the longest continuous usable horizontal interval `[left_x, right_x]` inside `shape`
/// at vertical coordinate `y_center` (clamped by `bounds`).
#[must_use]
pub fn horizontal_interval_at_y(
    shape: &LayoutShape,
    bounds: TsRect,
    y_center: f32,
) -> Option<(f32, f32)> {
    let bx0 = bounds.x0 as f32;
    let bx1 = bounds.x1 as f32;
    if y_center < (bounds.y0 as f32) || y_center > (bounds.y1 as f32) {
        return None;
    }

    let raw = match shape {
        LayoutShape::Rectangle { rect } => Some((rect.x0 as f32, rect.x1 as f32)),
        LayoutShape::Ellipse { cx, cy, rx, ry } => {
            if *rx <= 1.0 || *ry <= 1.0 {
                None
            } else {
                let dy = (y_center - *cy) / *ry;
                let rem = 1.0 - dy * dy;
                if rem <= 0.02 {
                    None
                } else {
                    let half = *rx * rem.sqrt();
                    Some((*cx - half, *cx + half))
                }
            }
        }
        LayoutShape::RoundedRectangle {
            rect,
            corner_radius_px,
        } => {
            let r = corner_radius_px
                .min((rect.width() as f32) * 0.45)
                .min((rect.height() as f32) * 0.45);
            let top = rect.y0 as f32;
            let bot = rect.y1 as f32;
            let inset = if y_center < top + r {
                let dy = (top + r) - y_center;
                r - (r * r - dy * dy).max(0.0).sqrt()
            } else if y_center > bot - r {
                let dy = y_center - (bot - r);
                r - (r * r - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            Some((rect.x0 as f32 + inset, rect.x1 as f32 - inset))
        }
        LayoutShape::Polygon { vertices } => {
            if vertices.len() < 3 {
                None
            } else {
                // Scanline polygon intersection -> pick longest continuous interior interval!
                let mut xs = Vec::new();
                for i in 0..vertices.len() {
                    let (x1, y1) = vertices[i];
                    let (x2, y2) = vertices[(i + 1) % vertices.len()];
                    if (y1 <= y_center && y2 > y_center) || (y2 <= y_center && y1 > y_center) {
                        let t = (y_center - y1) / (y2 - y1);
                        xs.push(x1 + t * (x2 - x1));
                    }
                }
                xs.sort_by(f32::total_cmp);
                let mut best: Option<(f32, f32)> = None;
                for pair in xs.as_chunks::<2>().0 {
                    let span = pair[1] - pair[0];
                    if best.is_none_or(|(a, b)| span > (b - a)) {
                        best = Some((pair[0], pair[1]));
                    }
                }
                best
            }
        }
    }?;

    let left = raw.0.max(bx0);
    let right = raw.1.min(bx1);
    if right > left + 4.0 {
        Some((left, right))
    } else {
        None
    }
}

/// Samples cleaned background colors inside `area` and computes WCAG relative luminance contrast
/// + recommended fill color + optional contrast stroke.
#[must_use]
pub fn analyze_region_colors(
    cleaned_image: &ImageBuffer,
    area: TsRect,
    explicit_fill: Option<[u8; 3]>,
    min_contrast: f32,
) -> RegionColorAnalysis {
    let w = cleaned_image.width() as usize;
    let bpp = usize::from(cleaned_image.format().channels());
    let src = cleaned_image.as_bytes();
    let fmt = cleaned_image.format();

    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;
    let mut lumas = Vec::new();
    let step_x = ((area.width() / 24).max(1)) as usize;
    let step_y = ((area.height() / 24).max(1)) as usize;

    let mut y = area.y0 as usize;
    while y < area.y1 as usize {
        let mut x = area.x0 as usize;
        while x < area.x1 as usize {
            let idx = y * w + x;
            let base = idx * bpp;
            let rgb = match fmt {
                PixelFormat::Rgb8 | PixelFormat::Rgba8 => [src[base], src[base + 1], src[base + 2]],
                PixelFormat::Grayscale8 => {
                    let v = src[base];
                    [v, v, v]
                }
            };
            r_sum += f64::from(rgb[0]);
            g_sum += f64::from(rgb[1]);
            b_sum += f64::from(rgb[2]);
            lumas.push(
                0.299 * f32::from(rgb[0]) + 0.587 * f32::from(rgb[1]) + 0.114 * f32::from(rgb[2]),
            );
            x += step_x;
        }
        y += step_y;
    }

    let n = lumas.len().max(1) as f64;
    let bg_rgb = [
        (r_sum / n).round().clamp(0.0, 255.0) as u8,
        (g_sum / n).round().clamp(0.0, 255.0) as u8,
        (b_sum / n).round().clamp(0.0, 255.0) as u8,
    ];
    let mean_luma = lumas.iter().sum::<f32>() / (lumas.len().max(1) as f32);
    let var = lumas
        .iter()
        .map(|&l| (l - mean_luma) * (l - mean_luma))
        .sum::<f32>()
        / (lumas.len().max(1) as f32);
    let bg_std = var.sqrt();

    let fill = explicit_fill.unwrap_or(if mean_luma >= 128.0 {
        [18, 18, 22] // Crisp dark ink on light bubbles
    } else {
        [248, 248, 250] // Crisp off-white ink on dark bubbles / system windows
    });
    let contrast = wcag_contrast_ratio(fill, bg_rgb);
    let stroke_rgb = if relative_luminance(fill) < 0.35 {
        [255, 255, 255]
    } else {
        [16, 16, 20]
    };
    let recommend_stroke = bg_std > 28.0 || contrast < min_contrast;

    RegionColorAnalysis {
        background_rgb: bg_rgb,
        background_luma: mean_luma,
        background_std: bg_std,
        recommended_fill_rgb: fill,
        contrast_ratio: contrast,
        recommend_contrast_stroke: recommend_stroke,
        recommended_stroke_rgb: stroke_rgb,
    }
}

/// Heuristic style selector (explicitly reported as heuristic in `TextLayer.style_heuristic_note`).
#[must_use]
pub fn choose_region_style(
    translation: &str,
    source_class: &str,
    config: &TypesettingConfig,
) -> (TextStyle, Option<String>) {
    if !config.auto_style_heuristics || config.default_style.preset != StylePreset::Dialogue {
        return (config.default_style.clone(), None);
    }
    let trimmed = translation.trim();
    if trimmed.contains('[') && trimmed.contains(']')
        || trimmed.contains("HP")
        || trimmed.contains("MP")
        || trimmed.contains("SEVİYE")
        || trimmed.contains("Seviye")
        || (trimmed.contains('\n') && trimmed.contains('+'))
    {
        return (
            TextStyle::for_preset(StylePreset::System),
            Some("heuristic: system UI brackets/stat tokens detected -> System preset".to_owned()),
        );
    }
    let excl = trimmed.chars().filter(|&c| c == '!').count();
    let is_all_upper = trimmed
        .chars()
        .filter(|c| c.is_alphabetic())
        .all(char::is_uppercase);
    if (excl >= 2 || (excl >= 1 && is_all_upper && trimmed.chars().count() <= 32))
        && source_class != "free_text"
    {
        return (
            TextStyle::for_preset(StylePreset::Shout),
            Some("heuristic: emphatic exclamation / uppercase dialogue -> Shout preset".to_owned()),
        );
    }
    (config.default_style.clone(), None)
}

/// WCAG 2.1 relative contrast ratio in `[1.0, 21.0]`.
#[must_use]
pub fn wcag_contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let lin = |c: u8| {
        let s = f32::from(c) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

fn compute_padding(w: u32, h: u32, policy: &FontSizePolicy) -> u32 {
    let min_side = w.min(h) as f32;
    let rel = (min_side * policy.safe_padding_ratio).round() as u32;
    rel.max(policy.min_safe_padding_px).min(w / 4).min(h / 4)
}

fn inset_rect(r: TsRect, pad: u32) -> TsRect {
    let px = pad.min(r.width().saturating_sub(8) / 2);
    let py = pad.min(r.height().saturating_sub(8) / 2);
    TsRect {
        x0: r.x0 + px,
        y0: r.y0 + py,
        x1: r.x1.saturating_sub(px).max(r.x0 + 1),
        y1: r.y1.saturating_sub(py).max(r.y0 + 1),
    }
}

/// Clamped BFS flood-fill inside `bubble` seeded at `text_rect` center to find clean bubble interior
/// and trim speech-bubble tail rows cleanly.
fn estimate_clamped_bubble_interior(
    img: &ImageBuffer,
    bubble: TsRect,
    text_rect: TsRect,
) -> Option<(TsRect, bool)> {
    let bw = bubble.width() as usize;
    let bh = bubble.height() as usize;
    if bw < 24 || bh < 20 || bw * bh > 4_000_000 {
        return None;
    }

    let seed_x =
        (((text_rect.x0 + text_rect.x1) / 2).clamp(bubble.x0, bubble.x1 - 1) - bubble.x0) as usize;
    let seed_y =
        (((text_rect.y0 + text_rect.y1) / 2).clamp(bubble.y0, bubble.y1 - 1) - bubble.y0) as usize;

    let img_w = img.width() as usize;
    let bpp = usize::from(img.format().channels());
    let src = img.as_bytes();
    let fmt = img.format();

    let sample_at = |lx: usize, ly: usize| -> [i32; 3] {
        let gx = (bubble.x0 as usize) + lx;
        let gy = (bubble.y0 as usize) + ly;
        let base = (gy * img_w + gx) * bpp;
        match fmt {
            PixelFormat::Rgb8 | PixelFormat::Rgba8 => [
                i32::from(src[base]),
                i32::from(src[base + 1]),
                i32::from(src[base + 2]),
            ],
            PixelFormat::Grayscale8 => {
                let v = i32::from(src[base]);
                [v, v, v]
            }
        }
    };

    let seed_rgb = sample_at(seed_x, seed_y);
    let tol = 38i32;
    let mut visited = vec![false; bw * bh];
    let mut queue = VecDeque::new();
    visited[seed_y * bw + seed_x] = true;
    queue.push_back((seed_x, seed_y));

    let mut row_min = vec![usize::MAX; bh];
    let mut row_max = vec![0usize; bh];
    let mut filled = 0usize;

    while let Some((x, y)) = queue.pop_front() {
        filled += 1;
        row_min[y] = row_min[y].min(x);
        row_max[y] = row_max[y].max(x);

        let neighbors = [
            (x > 0).then(|| (x - 1, y)),
            (x + 1 < bw).then(|| (x + 1, y)),
            (y > 0).then(|| (x, y - 1)),
            (y + 1 < bh).then(|| (x, y + 1)),
        ];
        for (nx, ny) in neighbors.into_iter().flatten() {
            let nidx = ny * bw + nx;
            if visited[nidx] {
                continue;
            }
            let c = sample_at(nx, ny);
            let d = (c[0] - seed_rgb[0])
                .abs()
                .max((c[1] - seed_rgb[1]).abs())
                .max((c[2] - seed_rgb[2]).abs());
            if d <= tol {
                visited[nidx] = true;
                queue.push_back((nx, ny));
            }
        }
    }

    // Require at least 25% of bubble bbox to belong to the coherent interior; else fall back.
    if filled * 4 < bw * bh {
        return None;
    }

    // Track untrimmed full flood-fill bounding box for accurate shape classification (ellipse vs rect)
    // because trimming curved top/bottom caps inflates `filled / trimmed_box`!
    let mut full_y0 = bh;
    let mut full_y1 = 0usize;
    let mut full_x0 = bw;
    let mut full_x1 = 0usize;
    let mut max_span = 0usize;
    for y in 0..bh {
        if row_min[y] <= row_max[y] {
            full_y0 = full_y0.min(y);
            full_y1 = full_y1.max(y + 1);
            full_x0 = full_x0.min(row_min[y]);
            full_x1 = full_x1.max(row_max[y] + 1);
            max_span = max_span.max(row_max[y] - row_min[y] + 1);
        }
    }

    // Trim narrow tail rows whose horizontal span is < 35% of peak interior row width.
    let min_keep_span = (max_span * 35) / 100;

    let mut y0 = bh;
    let mut y1 = 0usize;
    let mut x0 = bw;
    let mut x1 = 0usize;
    let mut valid_rows = 0usize;
    for y in 0..bh {
        if row_min[y] <= row_max[y] && (row_max[y] - row_min[y] + 1) >= min_keep_span {
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
            x0 = x0.min(row_min[y]);
            x1 = x1.max(row_max[y] + 1);
            valid_rows += 1;
        }
    }
    if valid_rows < 10 || x1 <= x0 + 16 || y1 <= y0 + 12 {
        return None;
    }

    // Accurate ellipse vs rounded-rectangle check on the UNTRIMMED interior bbox:
    // ellipse fill ratio ~ pi/4 = 0.785; rectangle ~ 0.96+.
    let full_bbox_area = (full_x1.saturating_sub(full_x0)) * (full_y1.saturating_sub(full_y0));
    let fill_ratio = (filled as f32) / (full_bbox_area.max(1) as f32);
    let looks_elliptical = fill_ratio < 0.88;

    Some((
        TsRect {
            x0: bubble.x0 + x0 as u32,
            y0: bubble.y0 + y0 as u32,
            x1: bubble.x0 + x1 as u32,
            y1: bubble.y0 + y1 as u32,
        },
        looks_elliptical,
    ))
}
