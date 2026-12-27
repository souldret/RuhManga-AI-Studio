//! Genuine `cosmic-text` text shaping, balanced DP & shape-aware line wrapping,
//! and automatic image-space pixel font size fitting.
//!
//! Never estimates width by character count; every word and line width comes directly from
//! `cosmic_text::Buffer` HarfBuzz/rustybuzz shaping metrics (kerning, advances, glyph IDs).

use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping, Wrap};

use crate::balloon::horizontal_interval_at_y;
use crate::config::{FontSizePolicy, LayoutMode, TextAlignment, TextStyle, VerticalAlignment};
use crate::error::{TypesettingError, TypesettingResultError};
use crate::fonts::FontManager;
use crate::turkish::{non_whitespace_content_matches, split_words_grapheme_safe};
use crate::types::{FontSelection, SafeTextArea, TextLayout, TextLineMetrics, TsRect};

/// Shapes a single line string using `cosmic-text` and returns `(advance_width_px, glyph_count, missing_glyphs)`.
pub fn measure_shaped_line(
    fonts: &mut FontManager,
    text: &str,
    font_sel: &FontSelection,
    style: &TextStyle,
    font_size_px: f32,
) -> (f32, usize, usize) {
    if text.is_empty() {
        return (0.0, 0, 0);
    }
    let line_height = (font_size_px * style.line_spacing_multiplier).max(font_size_px + 1.0);
    let metrics = Metrics::new(font_size_px, line_height);
    let fs = fonts.font_system_mut();
    let mut buffer = Buffer::new(fs, metrics);
    buffer.set_size(Some(100_000.0), None);
    buffer.set_wrap(Wrap::None);

    let attrs = build_cosmic_attrs(font_sel, style);
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fs, false);

    let mut width = 0.0f32;
    let mut glyph_count = 0usize;
    let mut missing_glyphs = 0usize;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w);
        for g in run.glyphs {
            glyph_count += 1;
            if g.glyph_id == 0 {
                missing_glyphs += 1;
            }
        }
    }
    if style.letter_spacing_px.abs() > 1e-4 && glyph_count > 1 {
        width += style.letter_spacing_px * ((glyph_count - 1) as f32);
    }
    (width.max(0.0), glyph_count, missing_glyphs)
}

/// Builds `cosmic_text::Attrs` honoring the resolved font family, weight, and slant.
#[must_use]
pub fn build_cosmic_attrs<'a>(font_sel: &'a FontSelection, style: &TextStyle) -> Attrs<'a> {
    let mut attrs = Attrs::new()
        .family(Family::Name(&font_sel.family))
        .weight(cosmic_text::Weight(font_sel.weight))
        .style(font_sel.slant.to_cosmic());
    if style.letter_spacing_px.abs() > 1e-4 {
        attrs = attrs.letter_spacing((style.letter_spacing_px / 16.0).clamp(-0.2, 0.8));
    }
    attrs
}

/// Automatically finds the most readable, visually balanced font size in `[min_font_size_px, max_font_size_px]`
/// for `display_text` inside `safe_area`, accounting for stroke, shadow, rotation, and shape intervals.
///
/// Guarantees:
/// - Never truncates or drops any word from `display_text`.
/// - Never accepts a font size below `policy.min_font_size_px` as clean (marks `overflow_detected = true`).
#[allow(clippy::too_many_arguments)]
pub fn fit_text_layout(
    fonts: &mut FontManager,
    display_text: &str,
    font_sel: &FontSelection,
    style: &TextStyle,
    safe_area: &SafeTextArea,
    layout_mode: LayoutMode,
    policy: &FontSizePolicy,
    explicit_font_size_px: Option<f32>,
) -> TypesettingResultError<TextLayout> {
    if display_text.trim().is_empty() {
        return Err(TypesettingError::LayoutFailed {
            detail: "cannot layout empty display text".to_owned(),
        });
    }
    if safe_area.bounds.width() < 8 || safe_area.bounds.height() < 8 {
        return Err(TypesettingError::LayoutFailed {
            detail: format!(
                "unsafe layout area {}x{} is too small",
                safe_area.bounds.width(),
                safe_area.bounds.height()
            ),
        });
    }

    // Reserve extra margin inside safe_area for stroke, shadow, and rotation so ink never clips!
    let extra_pad = compute_effect_inset(style);
    let inner_bounds = TsRect {
        x0: safe_area.bounds.x0.saturating_add(extra_pad),
        y0: safe_area.bounds.y0.saturating_add(extra_pad),
        x1: safe_area.bounds.x1.saturating_sub(extra_pad),
        y1: safe_area.bounds.y1.saturating_sub(extra_pad),
    };
    if inner_bounds.width() < 8 || inner_bounds.height() < 8 {
        return Err(TypesettingError::LayoutFailed {
            detail: "safe area collapses below 8x8 after accounting for stroke/shadow margins"
                .to_owned(),
        });
    }

    // If caller pinned an explicit font size (e.g. `update-layer --font-size 32`), evaluate it directly.
    if let Some(fixed_sz) = explicit_font_size_px {
        return evaluate_layout_at_size(
            fonts,
            display_text,
            font_sel,
            style,
            safe_area,
            inner_bounds,
            layout_mode,
            fixed_sz,
        );
    }

    // Candidate bounded search from max_font_size down to min_font_size (monotone wrapping is NOT assumed!).
    let step = policy.size_step_px.max(0.5);
    let max_sz = policy
        .max_font_size_px
        .min((inner_bounds.height() as f32) * 0.85)
        .max(policy.min_font_size_px);

    let mut best_fitting: Option<(f32, TextLayout)> = None;
    let mut smallest_attempt: Option<TextLayout> = None;

    let mut sz = max_sz;
    while sz >= policy.min_font_size_px - 1e-3 {
        let clamped_sz = sz.max(policy.min_font_size_px);
        let candidate = evaluate_layout_at_size(
            fonts,
            display_text,
            font_sel,
            style,
            safe_area,
            inner_bounds,
            layout_mode,
            clamped_sz,
        )?;

        if !candidate.overflow_detected && !candidate.shape_violation_detected {
            let score = score_layout_balance(&candidate, policy);
            if best_fitting
                .as_ref()
                .is_none_or(|(best_score, _)| score > *best_score)
            {
                best_fitting = Some((score, candidate.clone()));
            }
        }
        smallest_attempt = Some(candidate);

        if clamped_sz <= policy.min_font_size_px + 1e-3 {
            break;
        }
        sz -= step;
    }

    if let Some((_, best)) = best_fitting {
        Ok(best)
    } else if let Some(mut fallback) = smallest_attempt {
        fallback.overflow_detected = true;
        Ok(fallback)
    } else {
        Err(TypesettingError::LayoutFailed {
            detail: "no candidate font size could be evaluated".to_owned(),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_layout_at_size(
    fonts: &mut FontManager,
    display_text: &str,
    font_sel: &FontSelection,
    style: &TextStyle,
    safe_area: &SafeTextArea,
    inner_bounds: TsRect,
    layout_mode: LayoutMode,
    font_size_px: f32,
) -> TypesettingResultError<TextLayout> {
    let line_height = (font_size_px * style.line_spacing_multiplier).max(font_size_px + 1.0);
    let max_rect_w = inner_bounds.width() as f32;
    let max_rect_h = inner_bounds.height() as f32;

    // Preserve explicit line breaks as independent paragraphs.
    let raw_paragraphs: Vec<&str> = display_text.split('\n').collect();
    let mut wrapped_lines: Vec<String> = Vec::new();

    for para in &raw_paragraphs {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        if layout_mode == LayoutMode::PreserveExplicitBreaks {
            wrapped_lines.push(trimmed.to_owned());
            continue;
        }
        let words = split_words_grapheme_safe(trimmed);
        if words.is_empty() {
            continue;
        }
        // Measure each word and space advance with real `cosmic-text` shaping!
        let (space_w, _, _) = measure_shaped_line(fonts, " ", font_sel, style, font_size_px);
        let space_adv = space_w.max(font_size_px * 0.25);
        let word_widths: Vec<f32> = words
            .iter()
            .map(|w| measure_shaped_line(fonts, w, font_sel, style, font_size_px).0)
            .collect();

        // Determine target line width budget (for ShapeAware ellipse, use middle ~88% width for initial split).
        let wrap_budget = if layout_mode == LayoutMode::ShapeAware {
            let mid_y = (inner_bounds.y0 as f32 + inner_bounds.y1 as f32) * 0.5;
            horizontal_interval_at_y(&safe_area.shape, inner_bounds, mid_y)
                .map_or(max_rect_w, |(l, r)| (r - l).max(16.0))
        } else {
            max_rect_w
        };

        let para_lines = match layout_mode {
            LayoutMode::Greedy => greedy_wrap(&words, &word_widths, space_adv, wrap_budget),
            LayoutMode::Balanced | LayoutMode::ShapeAware => {
                balanced_dp_wrap(&words, &word_widths, space_adv, wrap_budget)
            }
            LayoutMode::PreserveExplicitBreaks => vec![trimmed.to_owned()],
        };
        wrapped_lines.extend(para_lines);
    }

    // Verify zero dropped text content!
    let joined = wrapped_lines.join("\n");
    if !non_whitespace_content_matches(display_text, &joined) {
        return Err(TypesettingError::LayoutFailed {
            detail: "wrapped lines lost source translation characters".to_owned(),
        });
    }

    let total_h = (wrapped_lines.len() as f32) * line_height;
    let start_y = match style.vertical_alignment {
        VerticalAlignment::Top => inner_bounds.y0 as f32,
        VerticalAlignment::Center => (inner_bounds.y0 as f32) + ((max_rect_h - total_h) * 0.5),
        VerticalAlignment::Bottom => (inner_bounds.y1 as f32) - total_h,
    };

    let mut lines_out = Vec::with_capacity(wrapped_lines.len());
    let mut max_line_w = 0.0f32;
    let mut total_missing_glyphs = 0usize;
    let mut overflow = total_h > max_rect_h + 0.5;
    let mut shape_violation = false;

    let mut ink_min_x = f32::INFINITY;
    let mut ink_max_x = f32::NEG_INFINITY;
    let mut ink_min_y = f32::INFINITY;
    let mut ink_max_y = f32::NEG_INFINITY;

    for (idx, line_text) in wrapped_lines.iter().enumerate() {
        let (adv_w, glyph_count, missing) =
            measure_shaped_line(fonts, line_text, font_sel, style, font_size_px);
        total_missing_glyphs += missing;
        max_line_w = max_line_w.max(adv_w);

        let line_top = start_y + (idx as f32) * line_height;
        let line_center_y = line_top + line_height * 0.5;
        let line_bot = line_top + font_size_px.max(1.0);
        let baseline_y = line_top + font_size_px * 0.82;

        let (iv_left, iv_right) = if layout_mode == LayoutMode::ShapeAware {
            // Check top, middle, and bottom of the line's ink box inside curved bubbles so
            // ascenders/descenders near top or bottom corners never touch the ellipse border!
            let iv_top = horizontal_interval_at_y(&safe_area.shape, inner_bounds, line_top + 1.0);
            let iv_mid = horizontal_interval_at_y(&safe_area.shape, inner_bounds, line_center_y);
            let iv_bot = horizontal_interval_at_y(&safe_area.shape, inner_bounds, line_bot - 1.0);
            match (iv_top, iv_mid, iv_bot) {
                (Some((l1, r1)), Some((l2, r2)), Some((l3, r3))) => {
                    let l = l1.max(l2).max(l3);
                    let r = r1.min(r2).min(r3);
                    if r > l {
                        (l, r)
                    } else {
                        shape_violation = true;
                        overflow = true;
                        (inner_bounds.x0 as f32, inner_bounds.x1 as f32)
                    }
                }
                _ => {
                    shape_violation = true;
                    overflow = true;
                    (inner_bounds.x0 as f32, inner_bounds.x1 as f32)
                }
            }
        } else {
            (inner_bounds.x0 as f32, inner_bounds.x1 as f32)
        };

        let avail_w = (iv_right - iv_left).max(0.0);
        if adv_w > avail_w + 1.0 {
            overflow = true;
            if layout_mode == LayoutMode::ShapeAware {
                shape_violation = true;
            }
        }

        let x_px = match style.horizontal_alignment {
            TextAlignment::Left => iv_left,
            TextAlignment::Center => iv_left + ((avail_w - adv_w) * 0.5),
            TextAlignment::Right => iv_right - adv_w,
        };

        ink_min_x = ink_min_x.min(x_px);
        ink_max_x = ink_max_x.max(x_px + adv_w);
        ink_min_y = ink_min_y.min(line_top);
        ink_max_y = ink_max_y.max(line_top + line_height);

        lines_out.push(TextLineMetrics {
            line_index: idx,
            text: line_text.clone(),
            x_px,
            baseline_y_px: baseline_y,
            advance_width_px: adv_w,
            available_width_px: avail_w,
            line_height_px: line_height,
            glyph_count,
        });
    }

    // Account for rotation bounding box expansion if rotation_degrees != 0!
    if style.rotation_degrees.abs() > 0.25 && ink_max_x > ink_min_x && ink_max_y > ink_min_y {
        let rad = style.rotation_degrees.to_radians();
        let c = rad.cos().abs();
        let s = rad.sin().abs();
        let rw = (ink_max_x - ink_min_x) * c + (ink_max_y - ink_min_y) * s;
        let rh = (ink_max_x - ink_min_x) * s + (ink_max_y - ink_min_y) * c;
        if rw > max_rect_w + 2.0 || rh > max_rect_h + 2.0 {
            overflow = true;
        }
    }

    let ink_bounds = if ink_min_x.is_finite() && ink_max_x > ink_min_x && ink_max_y > ink_min_y {
        TsRect {
            x0: ink_min_x.floor().max(0.0) as u32,
            y0: ink_min_y.floor().max(0.0) as u32,
            x1: ink_max_x.ceil().max(1.0) as u32,
            y1: ink_max_y.ceil().max(1.0) as u32,
        }
    } else {
        inner_bounds
    };

    let occupancy = ((max_line_w * total_h) / (max_rect_w * max_rect_h).max(1.0)).clamp(0.0, 2.0);

    Ok(TextLayout {
        layout_mode,
        font_size_px,
        line_spacing_multiplier: style.line_spacing_multiplier,
        letter_spacing_px: style.letter_spacing_px,
        horizontal_alignment: style.horizontal_alignment,
        vertical_alignment: style.vertical_alignment,
        lines: lines_out,
        content_width_px: max_line_w,
        content_height_px: total_h,
        ink_bounds,
        occupancy_ratio: occupancy,
        missing_glyph_count: total_missing_glyphs,
        overflow_detected: overflow,
        shape_violation_detected: shape_violation,
    })
}

/// Classic greedy line wrapper (never splits words mid-word).
fn greedy_wrap(words: &[String], widths: &[f32], space_w: f32, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut cur_w = 0.0f32;
    for (w, &ww) in words.iter().zip(widths.iter()) {
        if current.is_empty() {
            current.push_str(w);
            cur_w = ww;
        } else if cur_w + space_w + ww <= max_w {
            current.push(' ');
            current.push_str(w);
            cur_w += space_w + ww;
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(w);
            cur_w = ww;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Bounded dynamic-programming balanced wrapper minimizing raggedness & orphan short final lines
/// (O(N^2) capped safely for manga bubbles; falls back to greedy for huge > 120-word blocks).
fn balanced_dp_wrap(words: &[String], widths: &[f32], space_w: f32, max_w: f32) -> Vec<String> {
    let n = words.len();
    if n <= 1 || n > 120 {
        return greedy_wrap(words, widths, space_w, max_w);
    }

    // Compute prefix sums of word widths so any line span [i..j] width is O(1).
    let mut pref = vec![0.0f32; n + 1];
    for i in 0..n {
        pref[i + 1] = pref[i] + widths[i];
    }
    let line_w = |i: usize, j: usize| -> f32 {
        let count = j - i;
        (pref[j] - pref[i]) + space_w * (count.saturating_sub(1) as f32)
    };

    // Determine minimum achievable line count k via greedy first, then target ideal width = total / k.
    let greedy_lines = greedy_wrap(words, widths, space_w, max_w);
    let k = greedy_lines.len().max(1);
    if k == 1 {
        return greedy_lines;
    }
    let total_w = line_w(0, n);
    let ideal_w = (total_w / (k as f32)).min(max_w);

    let mut dp = vec![f64::INFINITY; n + 1];
    let mut next_break = vec![n; n + 1];
    dp[n] = 0.0;

    for i in (0..n).rev() {
        for j in (i + 1)..=n {
            let w = line_w(i, j);
            if w > max_w && j > i + 1 {
                break;
            }
            let diff = f64::from((w - ideal_w).abs());
            let mut cost = diff * diff;
            // Penalize single tiny orphan word on the last line when multiple lines exist.
            if j == n && j == i + 1 && w < ideal_w * 0.45 {
                cost += f64::from(ideal_w * ideal_w) * 0.65;
            }
            // Small per-line penalty to avoid gratuitous extra lines beyond k.
            cost += f64::from(ideal_w * ideal_w) * 0.08;
            let total_cost = cost + dp[j];
            if total_cost < dp[i] {
                dp[i] = total_cost;
                next_break[i] = j;
            }
        }
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        let j = next_break[i].max(i + 1).min(n);
        out.push(words[i..j].join(" "));
        i = j;
    }
    out
}

fn score_layout_balance(layout: &TextLayout, policy: &FontSizePolicy) -> f32 {
    // Reward comfortable readability near preferred_font_size & target_occupancy, penalize extreme raggedness.
    let size_score =
        (layout.font_size_px / policy.preferred_font_size_px.max(8.0)).min(1.35) * 40.0;
    let occ_pen = (layout.occupancy_ratio - policy.target_occupancy).abs() * 25.0;
    let ragged_pen = if layout.lines.len() >= 2 {
        let mean_w = layout.lines.iter().map(|l| l.advance_width_px).sum::<f32>()
            / (layout.lines.len() as f32);
        let var = layout
            .lines
            .iter()
            .map(|l| (l.advance_width_px - mean_w).abs())
            .sum::<f32>()
            / (layout.lines.len() as f32);
        (var / mean_w.max(1.0)) * 18.0
    } else {
        0.0
    };
    let miss_pen = (layout.missing_glyph_count as f32) * 200.0;
    size_score - occ_pen - ragged_pen - miss_pen
}

fn compute_effect_inset(style: &TextStyle) -> u32 {
    let stroke = if style.stroke.enabled {
        style.stroke.width_px.ceil().max(0.0) as u32
    } else {
        0
    };
    let shadow = if style.shadow.enabled {
        (style
            .shadow
            .offset_x_px
            .abs()
            .max(style.shadow.offset_y_px.abs())
            + style.shadow.blur_radius_px)
            .ceil()
            .max(0.0) as u32
    } else {
        0
    };
    stroke.saturating_add(shadow).min(24)
}
