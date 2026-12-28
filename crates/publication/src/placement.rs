//! Intelligent watermark placement, collision avoidance, distribution policies,
//! and manual image-space coordinate placement.
//!
//! Automatic placement uses protected regions (speech bubbles, text layers, detection boxes,
//! manual protection masks) plus heuristic edge-density and contrast scoring. It is explicitly
//! marked `heuristic_only = true` so callers never mistake it for semantic artwork understanding.

use std::collections::BTreeSet;

use ruhmanga_image::{ImageBuffer, PixelFormat, PixelRect};

use crate::config::{
    ManualWatermarkPlacement, WatermarkConfig, WatermarkDistribution, WatermarkPlacementConfig,
    WatermarkPosition,
};
use crate::types::{
    BrandingAssetRef, CoordinateTransform, ProtectedRegion, ProtectedRegionKind, WatermarkDecision,
};

/// Computes the tight axis-aligned bounding box dimensions of a `(w, h)` rectangle rotated by `degrees`.
#[must_use]
pub fn rotation_bounding_dims(w: u32, h: u32, degrees: f32) -> (u32, u32) {
    if degrees.abs() <= 0.01 {
        return (w.max(1), h.max(1));
    }
    let rad = f64::from(degrees).to_radians();
    let cos = rad.cos().abs();
    let sin = rad.sin().abs();
    let rw = (f64::from(w) * cos + f64::from(h) * sin).ceil().max(1.0) as u32;
    let rh = (f64::from(w) * sin + f64::from(h) * cos).ceil().max(1.0) as u32;
    (rw, rh)
}

/// Evaluates whether a 0-based source page index (`page_index` of `total_pages`) should receive a watermark.
///
/// Always evaluated on translated source pages (before webtoon slicing) so slices never double-watermark.
#[must_use]
pub fn should_apply_watermark_to_page(
    distribution: &WatermarkDistribution,
    page_index_0based: usize,
    total_pages: usize,
) -> bool {
    if total_pages == 0 || page_index_0based >= total_pages {
        return false;
    }
    let page_1based = (page_index_0based + 1) as u32;
    match distribution {
        WatermarkDistribution::Disabled => false,
        WatermarkDistribution::EveryPage => true,
        WatermarkDistribution::FirstPageOnly => page_index_0based == 0,
        WatermarkDistribution::LastPageOnly => page_index_0based + 1 == total_pages,
        WatermarkDistribution::FirstAndLast => {
            page_index_0based == 0 || page_index_0based + 1 == total_pages
        }
        WatermarkDistribution::EveryNthPage { every, offset } => {
            let step = (*every).max(1) as usize;
            let off = (*offset) as usize;
            if page_index_0based < off {
                false
            } else {
                (page_index_0based - off).is_multiple_of(step)
            }
        }
        WatermarkDistribution::SelectedPages { pages } => pages.contains(&page_1based),
        WatermarkDistribution::DeterministicRandom { seed, count } => {
            let selected = deterministic_random_pages(*seed, *count, total_pages);
            selected.contains(&page_index_0based)
        }
    }
}

/// Deterministic Fisher-Yates subset selection using SplitMix64 (persisted seed -> identical output).
#[must_use]
pub fn deterministic_random_pages(seed: u64, count: u32, total_pages: usize) -> BTreeSet<usize> {
    if total_pages == 0 || count == 0 {
        return BTreeSet::new();
    }
    let target = (count as usize).min(total_pages);
    let mut indices: Vec<usize> = (0..total_pages).collect();
    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    for i in (1..indices.len()).rev() {
        state = splitmix64_next(state);
        let j = (state as usize) % (i + 1);
        indices.swap(i, j);
    }
    indices.into_iter().take(target).collect()
}

#[inline]
fn splitmix64_next(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Resolves target watermark width (in processed page pixels) respecting min/max and page-ratio safety bounds.
#[must_use]
pub fn resolve_watermark_target_width(
    page_width: u32,
    page_height: u32,
    aspect_height_over_width: f64,
    placement: &WatermarkPlacementConfig,
) -> (u32, Vec<String>) {
    let mut warnings = Vec::new();
    let desired = match placement.absolute_width_px {
        Some(abs) => abs,
        None => ((f64::from(page_width) * f64::from(placement.relative_width)).round() as u32)
            .clamp(placement.min_width_px, placement.max_width_px),
    };
    let max_by_width = ((f64::from(page_width) * f64::from(placement.max_page_width_fraction))
        .floor()
        .max(16.0)) as u32;
    let margin_avail = page_width.saturating_sub(placement.horizontal_margin_px.saturating_mul(2));
    let mut width = desired.min(max_by_width);
    if margin_avail >= 16 {
        width = width.min(margin_avail);
    }
    let ratio = aspect_height_over_width.clamp(0.05, 8.0);
    let max_area = f64::from(page_width)
        * f64::from(page_height)
        * f64::from(placement.max_page_area_fraction);
    let max_by_area = (max_area / ratio).sqrt().floor().max(16.0) as u32;
    if width > max_by_area {
        warnings.push(format!(
            "watermark width clamped from {width}px to {max_by_area}px to respect max_page_area_fraction"
        ));
        width = max_by_area;
    }
    if width < desired && warnings.is_empty() {
        warnings.push(format!(
            "watermark width clamped from {desired}px to {width}px by page safety bounds"
        ));
    }
    (width.max(16).min(page_width.max(1)), warnings)
}

/// Computes anchor rectangle for a fixed `WatermarkPosition` within a `(page_w, page_h)` canvas.
#[must_use]
pub fn anchor_rect(
    page_w: u32,
    page_h: u32,
    wm_w: u32,
    wm_h: u32,
    pos: WatermarkPosition,
    margin_x: u32,
    margin_y: u32,
) -> Option<PixelRect> {
    if page_w == 0 || page_h == 0 || wm_w == 0 || wm_h == 0 {
        return None;
    }
    let w = wm_w.min(page_w);
    let h = wm_h.min(page_h);
    let max_x = page_w.saturating_sub(w);
    let max_y = page_h.saturating_sub(h);
    let mx = margin_x.min(max_x);
    let my = margin_y.min(max_y);
    let cx = max_x / 2;
    let cy = max_y / 2;
    let rx = max_x.saturating_sub(mx);
    let by = max_y.saturating_sub(my);

    let (x, y) = match pos {
        WatermarkPosition::TopLeft => (mx, my),
        WatermarkPosition::TopCenter => (cx, my),
        WatermarkPosition::TopRight => (rx, my),
        WatermarkPosition::MiddleLeft => (mx, cy),
        WatermarkPosition::Center => (cx, cy),
        WatermarkPosition::MiddleRight => (rx, cy),
        WatermarkPosition::BottomLeft => (mx, by),
        WatermarkPosition::BottomCenter => (cx, by),
        WatermarkPosition::BottomRight => (rx, by),
        WatermarkPosition::Automatic | WatermarkPosition::Custom => (rx, by),
    };
    PixelRect::from_xywh(x, y, w, h).ok()
}

/// Evaluates collision statistics between candidate watermark rect and protected regions.
#[must_use]
pub fn evaluate_collisions(
    candidate: PixelRect,
    protected: &[ProtectedRegion],
) -> (usize, usize, f32) {
    let cand_area = f64::from(candidate.width()) * f64::from(candidate.height());
    if cand_area <= 0.0 {
        return (0, 0, 0.0);
    }
    let mut total_collisions = 0usize;
    let mut text_collisions = 0usize;
    let mut overlap_area = 0.0f64;
    for region in protected {
        if let Some(inter) = candidate.intersect(region.rect) {
            let area = f64::from(inter.width()) * f64::from(inter.height());
            if area > 0.0 {
                total_collisions += 1;
                overlap_area += area;
                if matches!(
                    region.kind,
                    ProtectedRegionKind::TextLayer
                        | ProtectedRegionKind::DetectionText
                        | ProtectedRegionKind::Bubble
                        | ProtectedRegionKind::DetectionBubble
                        | ProtectedRegionKind::ManualProtection
                ) {
                    text_collisions += 1;
                }
            }
        }
    }
    let ratio = (overlap_area / cand_area).clamp(0.0, 1.0) as f32;
    (total_collisions, text_collisions, ratio)
}

/// Heuristic local edge-density and luminance variance inside `rect` (lower = calmer background).
fn region_visual_complexity(image: &ImageBuffer, rect: PixelRect) -> (f32, f32) {
    let w = image.width();
    let h = image.height();
    let x0 = rect.x0().min(w);
    let y0 = rect.y0().min(h);
    let x1 = rect.x1().min(w);
    let y1 = rect.y1().min(h);
    if x1 <= x0 + 1 || y1 <= y0 + 1 {
        return (0.0, 0.0);
    }
    let stride_x = ((x1 - x0) / 32).max(1);
    let stride_y = ((y1 - y0) / 32).max(1);
    let mut edge_sum = 0.0f64;
    let mut luma_sum = 0.0f64;
    let mut luma_sq = 0.0f64;
    let mut count = 0u64;

    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let l = sample_luma(image, x, y);
            luma_sum += l;
            luma_sq += l * l;
            if x + 1 < x1 {
                edge_sum += (sample_luma(image, x + 1, y) - l).abs();
            }
            if y + 1 < y1 {
                edge_sum += (sample_luma(image, x, y + 1) - l).abs();
            }
            count += 1;
            x = x.saturating_add(stride_x);
        }
        y = y.saturating_add(stride_y);
    }
    if count == 0 {
        return (0.0, 0.0);
    }
    let n = count as f64;
    let mean = luma_sum / n;
    let var = (luma_sq / n - mean * mean).max(0.0);
    let edge_density = (edge_sum / (n * 510.0)).clamp(0.0, 1.0) as f32;
    let std_norm = (var.sqrt() / 128.0).clamp(0.0, 1.0) as f32;
    (edge_density, std_norm)
}

#[inline]
fn sample_luma(image: &ImageBuffer, x: u32, y: u32) -> f64 {
    let Some(px) = image.pixel(x, y) else {
        return 0.0;
    };
    match image.format() {
        PixelFormat::Grayscale8 => f64::from(px[0]),
        PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
            0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2])
        }
    }
}

/// Computes automatic or configured watermark placement decision for a single processed page.
#[allow(clippy::too_many_arguments)]
pub fn plan_watermark_for_page(
    page_task_id: &str,
    page_index_0based: usize,
    total_pages: usize,
    page_w: u32,
    page_h: u32,
    layer_w: u32,
    layer_h: u32,
    page_image_for_heuristics: Option<&ImageBuffer>,
    protected_regions_processed: &[ProtectedRegion],
    master_to_processed: CoordinateTransform,
    config: &WatermarkConfig,
    asset_ref: Option<BrandingAssetRef>,
    source_summary: String,
) -> WatermarkDecision {
    let source_kind = crate::types::watermark_source_kind(&config.source).to_owned();
    if !config.enabled {
        return skipped_decision(
            "watermark disabled in profile",
            source_kind,
            source_summary,
            asset_ref,
        );
    }

    // Manual override for this page always takes precedence when present.
    if let Some(manual) = config.placement.manual_pages.get(page_task_id) {
        return plan_manual_placement(
            manual,
            page_w,
            page_h,
            layer_w,
            layer_h,
            protected_regions_processed,
            master_to_processed,
            source_kind,
            source_summary,
            asset_ref,
        );
    }

    if !should_apply_watermark_to_page(&config.distribution, page_index_0based, total_pages) {
        return skipped_decision(
            format!(
                "excluded by distribution policy `{}`",
                config.distribution.describe()
            ),
            source_kind,
            source_summary,
            asset_ref,
        );
    }

    let mut warnings = Vec::new();
    let eff_w = layer_w.min(page_w).max(1);
    let eff_h = layer_h.min(page_h).max(1);

    match config.placement.position {
        WatermarkPosition::Automatic => {
            // Prefer corner/margin positions with zero text/bubble collisions and lowest visual complexity.
            let candidate_positions = [
                (WatermarkPosition::BottomRight, 0.00f32),
                (WatermarkPosition::BottomLeft, 0.02),
                (WatermarkPosition::TopRight, 0.04),
                (WatermarkPosition::TopLeft, 0.06),
                (WatermarkPosition::BottomCenter, 0.08),
                (WatermarkPosition::TopCenter, 0.10),
                (WatermarkPosition::MiddleRight, 0.14),
                (WatermarkPosition::MiddleLeft, 0.16),
                (WatermarkPosition::Center, 0.25),
            ];
            let mut best: Option<(WatermarkPosition, PixelRect, usize, usize, f32, f32)> = None;
            for (pos, pos_bias) in candidate_positions {
                let Some(rect) = anchor_rect(
                    page_w,
                    page_h,
                    eff_w,
                    eff_h,
                    pos,
                    config.placement.horizontal_margin_px,
                    config.placement.vertical_margin_px,
                ) else {
                    continue;
                };
                let (all_coll, text_coll, overlap_ratio) =
                    evaluate_collisions(rect, protected_regions_processed);
                let (edge_density, std_norm) = page_image_for_heuristics
                    .map(|img| region_visual_complexity(img, rect))
                    .unwrap_or((0.0, 0.0));
                // Lower score is better; text collisions carry massive penalty.
                let score = (text_coll as f32) * 100.0
                    + (all_coll as f32) * 15.0
                    + overlap_ratio * 50.0
                    + edge_density * 2.0
                    + std_norm * 0.5
                    + pos_bias;
                let better = match best {
                    None => true,
                    Some((_, _, _, _, _, best_score)) => score < best_score,
                };
                if better {
                    best = Some((pos, rect, all_coll, text_coll, overlap_ratio, score));
                }
            }

            match best {
                Some((pos, rect, all_coll, text_coll, overlap_ratio, score)) => {
                    if text_coll > 0 {
                        // Safe default: NEVER silently stamp over protected speech text in Automatic mode.
                        warnings.push(format!(
                            "automatic watermark skipped: all candidate positions collided with protected text/bubble regions (best `{}` had {} collision(s), {:.1}% overlap)",
                            pos.as_str(),
                            text_coll,
                            overlap_ratio * 100.0
                        ));
                        return WatermarkDecision {
                            applied: false,
                            reason: "no_safe_automatic_placement_available".to_owned(),
                            source_kind,
                            source_summary,
                            asset_ref,
                            rect_processed: None,
                            rect_master: None,
                            width_px: None,
                            height_px: None,
                            opacity: Some(config.placement.opacity),
                            rotation_degrees: Some(config.placement.rotation_degrees),
                            position_used: Some(pos),
                            manual: false,
                            collision_count: all_coll,
                            overlap_ratio,
                            heuristic_score: Some(score),
                            heuristic_only: true,
                            warnings,
                        };
                    }
                    if all_coll > 0 {
                        warnings.push(format!(
                            "automatic watermark overlaps {} non-text protected artwork region(s) ({:.1}% overlap)",
                            all_coll,
                            overlap_ratio * 100.0
                        ));
                    }
                    let rect_master = map_processed_to_master(rect, master_to_processed);
                    WatermarkDecision {
                        applied: true,
                        reason: format!("automatic_heuristic_selected:{}", pos.as_str()),
                        source_kind,
                        source_summary,
                        asset_ref,
                        rect_processed: Some(rect),
                        rect_master,
                        width_px: Some(rect.width()),
                        height_px: Some(rect.height()),
                        opacity: Some(config.placement.opacity),
                        rotation_degrees: Some(config.placement.rotation_degrees),
                        position_used: Some(pos),
                        manual: false,
                        collision_count: all_coll,
                        overlap_ratio,
                        heuristic_score: Some(score),
                        heuristic_only: true,
                        warnings,
                    }
                }
                None => skipped_decision(
                    "page too small for watermark placement",
                    source_kind,
                    source_summary,
                    asset_ref,
                ),
            }
        }
        fixed_pos => {
            let Some(rect) = anchor_rect(
                page_w,
                page_h,
                eff_w,
                eff_h,
                fixed_pos,
                config.placement.horizontal_margin_px,
                config.placement.vertical_margin_px,
            ) else {
                return skipped_decision(
                    "unable to compute fixed anchor rect",
                    source_kind,
                    source_summary,
                    asset_ref,
                );
            };
            let (all_coll, text_coll, overlap_ratio) =
                evaluate_collisions(rect, protected_regions_processed);
            if text_coll > 0 {
                warnings.push(format!(
                    "fixed watermark position `{}` overlaps {} protected text/bubble region(s) ({:.1}%)",
                    fixed_pos.as_str(),
                    text_coll,
                    overlap_ratio * 100.0
                ));
            } else if all_coll > 0 {
                warnings.push(format!(
                    "fixed watermark position `{}` overlaps {} protected region(s) ({:.1}%)",
                    fixed_pos.as_str(),
                    all_coll,
                    overlap_ratio * 100.0
                ));
            }
            let rect_master = map_processed_to_master(rect, master_to_processed);
            WatermarkDecision {
                applied: true,
                reason: format!("fixed_anchor:{}", fixed_pos.as_str()),
                source_kind,
                source_summary,
                asset_ref,
                rect_processed: Some(rect),
                rect_master,
                width_px: Some(rect.width()),
                height_px: Some(rect.height()),
                opacity: Some(config.placement.opacity),
                rotation_degrees: Some(config.placement.rotation_degrees),
                position_used: Some(fixed_pos),
                manual: false,
                collision_count: all_coll,
                overlap_ratio,
                heuristic_score: None,
                heuristic_only: false,
                warnings,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_manual_placement(
    manual: &ManualWatermarkPlacement,
    page_w: u32,
    page_h: u32,
    layer_w: u32,
    layer_h: u32,
    protected_regions_processed: &[ProtectedRegion],
    master_to_processed: CoordinateTransform,
    source_kind: String,
    source_summary: String,
    asset_ref: Option<BrandingAssetRef>,
) -> WatermarkDecision {
    let mut warnings = Vec::new();
    let eff_w = layer_w.min(page_w).max(1);
    let eff_h = layer_h.min(page_h).max(1);
    let mapped_x = (master_to_processed
        .map_x(f64::from(manual.x_px))
        .round()
        .max(0.0) as u32)
        .min(page_w.saturating_sub(eff_w));
    let mapped_y = (master_to_processed
        .map_y(f64::from(manual.y_px))
        .round()
        .max(0.0) as u32)
        .min(page_h.saturating_sub(eff_h));
    let Some(rect) = PixelRect::from_xywh(mapped_x, mapped_y, eff_w, eff_h).ok() else {
        return skipped_decision(
            "manual watermark coordinates out of bounds",
            source_kind,
            source_summary,
            asset_ref,
        );
    };
    let (all_coll, text_coll, overlap_ratio) =
        evaluate_collisions(rect, protected_regions_processed);
    if text_coll > 0 {
        warnings.push(format!(
            "manual watermark placement overlaps {} protected text/bubble region(s) ({:.1}%)",
            text_coll,
            overlap_ratio * 100.0
        ));
    }
    let rect_master = map_processed_to_master(rect, master_to_processed);
    WatermarkDecision {
        applied: true,
        reason: "manual_image_space_placement".to_owned(),
        source_kind,
        source_summary,
        asset_ref,
        rect_processed: Some(rect),
        rect_master,
        width_px: Some(rect.width()),
        height_px: Some(rect.height()),
        opacity: Some(manual.opacity),
        rotation_degrees: Some(manual.rotation_degrees),
        position_used: Some(WatermarkPosition::Custom),
        manual: true,
        collision_count: all_coll,
        overlap_ratio,
        heuristic_score: None,
        heuristic_only: false,
        warnings,
    }
}

/// Computes repeated vertical Y offsets for tall webtoons (always in processed page image-space before slicing).
#[must_use]
pub fn compute_repeated_vertical_rects(
    base_rect: PixelRect,
    page_h: u32,
    interval_px: Option<u32>,
    margin_y: u32,
    protected: &[ProtectedRegion],
) -> Vec<PixelRect> {
    let mut rects = vec![base_rect];
    let Some(interval) = interval_px else {
        return rects;
    };
    if interval < base_rect.height().saturating_mul(2) || page_h <= interval {
        return rects;
    }
    let mut y = margin_y;
    while y.saturating_add(base_rect.height()) <= page_h.saturating_sub(margin_y) {
        if let Ok(cand) =
            PixelRect::from_xywh(base_rect.x0(), y, base_rect.width(), base_rect.height())
        {
            let overlaps_existing = rects.iter().any(|r| r.intersect(cand).is_some());
            let (_, text_coll, _) = evaluate_collisions(cand, protected);
            if !overlaps_existing && text_coll == 0 {
                rects.push(cand);
            }
        }
        y = y.saturating_add(interval);
    }
    rects.sort_by_key(|r| r.y0());
    rects
}

fn map_processed_to_master(rect: PixelRect, m2p: CoordinateTransform) -> Option<PixelRect> {
    if m2p.scale_x.abs() < f64::EPSILON || m2p.scale_y.abs() < f64::EPSILON {
        return Some(rect);
    }
    let x0 = ((f64::from(rect.x0()) - m2p.offset_x) / m2p.scale_x)
        .floor()
        .max(0.0) as u32;
    let y0 = ((f64::from(rect.y0()) - m2p.offset_y) / m2p.scale_y)
        .floor()
        .max(0.0) as u32;
    let x1 = ((f64::from(rect.x1()) - m2p.offset_x) / m2p.scale_x)
        .ceil()
        .max(f64::from(x0 + 1)) as u32;
    let y1 = ((f64::from(rect.y1()) - m2p.offset_y) / m2p.scale_y)
        .ceil()
        .max(f64::from(y0 + 1)) as u32;
    PixelRect::from_edges(x0, y0, x1, y1).ok()
}

fn skipped_decision(
    reason: impl Into<String>,
    source_kind: String,
    source_summary: String,
    asset_ref: Option<BrandingAssetRef>,
) -> WatermarkDecision {
    WatermarkDecision {
        applied: false,
        reason: reason.into(),
        source_kind,
        source_summary,
        asset_ref,
        rect_processed: None,
        rect_master: None,
        width_px: None,
        height_px: None,
        opacity: None,
        rotation_degrees: None,
        position_used: None,
        manual: false,
        collision_count: 0,
        overlap_ratio: 0.0,
        heuristic_score: None,
        heuristic_only: false,
        warnings: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_policies_are_deterministic() {
        assert!(should_apply_watermark_to_page(
            &WatermarkDistribution::FirstPageOnly,
            0,
            5
        ));
        assert!(!should_apply_watermark_to_page(
            &WatermarkDistribution::FirstPageOnly,
            1,
            5
        ));
        assert!(should_apply_watermark_to_page(
            &WatermarkDistribution::LastPageOnly,
            4,
            5
        ));
        assert!(should_apply_watermark_to_page(
            &WatermarkDistribution::FirstAndLast,
            0,
            5
        ));
        assert!(should_apply_watermark_to_page(
            &WatermarkDistribution::FirstAndLast,
            4,
            5
        ));
        assert!(!should_apply_watermark_to_page(
            &WatermarkDistribution::FirstAndLast,
            2,
            5
        ));
        let nth = WatermarkDistribution::EveryNthPage {
            every: 2,
            offset: 0,
        };
        assert!(should_apply_watermark_to_page(&nth, 0, 6));
        assert!(!should_apply_watermark_to_page(&nth, 1, 6));
        assert!(should_apply_watermark_to_page(&nth, 2, 6));
        let sel = WatermarkDistribution::SelectedPages { pages: vec![2, 5] };
        assert!(!should_apply_watermark_to_page(&sel, 0, 6));
        assert!(should_apply_watermark_to_page(&sel, 1, 6));
        assert!(should_apply_watermark_to_page(&sel, 4, 6));
        let a = deterministic_random_pages(42, 3, 10);
        let b = deterministic_random_pages(42, 3, 10);
        assert_eq!(a, b);
        assert_eq!(a.len(), 3);
    }

    #[test]
    fn automatic_placement_avoids_protected_text_regions() -> Result<(), Box<dyn std::error::Error>>
    {
        let protected = vec![ProtectedRegion {
            kind: ProtectedRegionKind::TextLayer,
            rect: PixelRect::from_xywh(700, 1200, 360, 260)?,
            label: Some("bottom-right-bubble".to_owned()),
        }];
        let cfg = WatermarkConfig::default();
        let dec = plan_watermark_for_page(
            "t1",
            0,
            1,
            1080,
            1500,
            200,
            50,
            None,
            &protected,
            CoordinateTransform::identity(),
            &cfg,
            None,
            "ruhmanga.net".to_owned(),
        );
        assert!(dec.applied);
        assert_eq!(dec.collision_count, 0);
        assert_ne!(dec.position_used, Some(WatermarkPosition::BottomRight));
        Ok(())
    }

    #[test]
    fn automatic_placement_skips_when_entire_page_is_protected()
    -> Result<(), Box<dyn std::error::Error>> {
        let protected = vec![ProtectedRegion {
            kind: ProtectedRegionKind::TextLayer,
            rect: PixelRect::from_xywh(0, 0, 400, 400)?,
            label: Some("full-page-text".to_owned()),
        }];
        let cfg = WatermarkConfig::default();
        let dec = plan_watermark_for_page(
            "t1",
            0,
            1,
            400,
            400,
            100,
            30,
            None,
            &protected,
            CoordinateTransform::identity(),
            &cfg,
            None,
            "ruhmanga.net".to_owned(),
        );
        assert!(!dec.applied);
        assert!(!dec.warnings.is_empty());
        Ok(())
    }
}
