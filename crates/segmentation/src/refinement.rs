//! Pure-Rust morphological mask refinement and connected component analysis
//! designed to preserve punctuation, dakuten, and thin strokes.

use std::collections::VecDeque;

use ruhmanga_detection::DetectionClass;
use ruhmanga_image::{ImageSize, MaskBuffer, MaskKind, PixelRect};

use crate::config::{MaskPreset, RefinementConfig};
use crate::error::SegmentationResultError;

/// Summary of connected components in a binary mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedComponentStats {
    pub component_count: usize,
    /// Number of small components (area `<= 24` px, e.g. periods, commas, dakuten, accents).
    pub small_component_count: usize,
    pub largest_component_area: u64,
    pub mask_bbox_local: Option<PixelRect>,
}

/// Result of applying mask refinement before/after artwork protection.
#[derive(Debug, Clone)]
pub struct RefinementOutcome {
    pub refined_mask: MaskBuffer,
    pub applied_dilation_px: u8,
    pub raw_pixel_count: u64,
    pub refined_pixel_count: u64,
    pub outside_allowed_clipped_pixels: u64,
    pub components_before: ConnectedComponentStats,
    pub components_after: ConnectedComponentStats,
}

/// Computes 8-connected component statistics on a binary `MaskBuffer` (`0` / `255`).
///
/// Uses iterative BFS so arbitrarily large masks never risk stack overflow.
#[must_use]
pub fn analyze_connected_components(mask: &MaskBuffer) -> ConnectedComponentStats {
    let w = mask.width() as usize;
    let h = mask.height() as usize;
    let bytes = mask.as_bytes();
    let mut visited = vec![false; w * h];
    let mut queue = VecDeque::new();

    let mut component_count = 0usize;
    let mut small_component_count = 0usize;
    let mut largest_component_area = 0u64;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any_fg = false;

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if bytes[idx] == 0 || visited[idx] {
                continue;
            }
            component_count += 1;
            visited[idx] = true;
            queue.push_back((x, y));
            let mut area = 0u64;

            while let Some((cx, cy)) = queue.pop_front() {
                area += 1;
                any_fg = true;
                min_x = min_x.min(cx as u32);
                min_y = min_y.min(cy as u32);
                max_x = max_x.max(cx as u32);
                max_y = max_y.max(cy as u32);

                let y_lo = cy.saturating_sub(1);
                let y_hi = (cy + 1).min(h - 1);
                let x_lo = cx.saturating_sub(1);
                let x_hi = (cx + 1).min(w - 1);
                for ny in y_lo..=y_hi {
                    let row = ny * w;
                    for nx in x_lo..=x_hi {
                        let nidx = row + nx;
                        if bytes[nidx] != 0 && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            if area <= 24 {
                small_component_count += 1;
            }
            if area > largest_component_area {
                largest_component_area = area;
            }
        }
    }

    let mask_bbox_local = if any_fg {
        PixelRect::from_edges(min_x, min_y, max_x + 1, max_y + 1).ok()
    } else {
        None
    };

    ConnectedComponentStats {
        component_count,
        small_component_count,
        largest_component_area,
        mask_bbox_local,
    }
}

/// Counts foreground (`255`) pixels in a binary mask.
#[must_use]
pub fn count_foreground_pixels(mask: &MaskBuffer) -> u64 {
    mask.as_bytes().iter().filter(|&&b| b != 0).count() as u64
}

/// Refines a raw binary mask according to preset, region class, crop dimensions, and allowed rect.
///
/// Key safety invariants:
/// - `MaskPreset::Raw` returns the exact raw mask untouched (only counting stats).
/// - `FreeText` is never aggressively dilated (at most conservative behavior).
/// - Small connected components (punctuation, periods, commas, Japanese dakuten) are preserved
///   even if erosion or opening is explicitly configured.
/// - No aggressive hole filling is performed (preserves letter counters like `o`, `a`, `日`, `口`).
pub fn refine_binary_mask(
    raw_mask: &MaskBuffer,
    source_class: DetectionClass,
    preset: MaskPreset,
    allowed_local_rect: PixelRect,
    cfg: &RefinementConfig,
) -> SegmentationResultError<RefinementOutcome> {
    let raw_pixel_count = count_foreground_pixels(raw_mask);
    let components_before = analyze_connected_components(raw_mask);

    if preset == MaskPreset::Raw || raw_pixel_count == 0 {
        return Ok(RefinementOutcome {
            refined_mask: raw_mask.clone(),
            applied_dilation_px: 0,
            raw_pixel_count,
            refined_pixel_count: raw_pixel_count,
            outside_allowed_clipped_pixels: 0,
            components_before: components_before.clone(),
            components_after: components_before,
        });
    }

    // Effective preset: FreeText is clamped to Conservative unless user asked for Raw.
    let effective_preset = match source_class {
        DetectionClass::FreeText => MaskPreset::Conservative,
        DetectionClass::TextInBubble | DetectionClass::Bubble => preset,
    };

    let short_side = raw_mask.width().min(raw_mask.height());
    let dilation_px = match cfg.dilation_px_override {
        Some(explicit) => {
            // Even with explicit override, cap FreeText to <= 1 px to protect complex artwork.
            if source_class == DetectionClass::FreeText {
                explicit.min(1)
            } else {
                explicit.min(3)
            }
        }
        None => match effective_preset {
            MaskPreset::Raw | MaskPreset::Conservative => 0,
            MaskPreset::Balanced => {
                // Adaptive dilation: avoid over-inflating tiny crops (< 32 px short side).
                if short_side < 32 { 0 } else { 1 }
            }
        },
    };

    // Snapshot small components (<= 24 px, punctuation/dakuten) before any destructive op.
    let preserved_small_mask =
        if cfg.preserve_small_components && (cfg.erosion_px > 0 || cfg.opening_px > 0) {
            Some(extract_small_components_mask(raw_mask, 24)?)
        } else {
            None
        };

    let mut current = raw_mask.clone();

    if cfg.opening_px > 0 {
        current = current.erode(cfg.opening_px)?.dilate(cfg.opening_px)?;
    }
    if cfg.closing_px > 0 {
        current = current.dilate(cfg.closing_px)?.erode(cfg.closing_px)?;
    }
    if cfg.erosion_px > 0 {
        current = current.erode(cfg.erosion_px)?;
    }
    if let Some(small_mask) = preserved_small_mask {
        current = current.union(&small_mask)?;
    }
    if dilation_px > 0 {
        current = current.dilate(dilation_px)?;
    }

    let mut outside_allowed_clipped_pixels = 0u64;
    if cfg.clip_to_allowed_region {
        let (clipped, clipped_count) = clip_mask_to_rect(&current, allowed_local_rect)?;
        current = clipped;
        outside_allowed_clipped_pixels = clipped_count;
    }

    let refined_pixel_count = count_foreground_pixels(&current);
    let components_after = analyze_connected_components(&current);

    Ok(RefinementOutcome {
        refined_mask: current,
        applied_dilation_px: dilation_px,
        raw_pixel_count,
        refined_pixel_count,
        outside_allowed_clipped_pixels,
        components_before,
        components_after,
    })
}

/// Extracts all connected components with pixel area `<= max_area` into a binary mask
/// so punctuation and dakuten survive optional erosion/opening passes.
fn extract_small_components_mask(
    mask: &MaskBuffer,
    max_area: usize,
) -> SegmentationResultError<MaskBuffer> {
    let w = mask.width() as usize;
    let h = mask.height() as usize;
    let bytes = mask.as_bytes();
    let mut visited = vec![false; w * h];
    let mut out = vec![0u8; w * h];
    let mut queue = VecDeque::new();
    let mut pixels = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if bytes[idx] == 0 || visited[idx] {
                continue;
            }
            visited[idx] = true;
            queue.push_back((x, y));
            pixels.clear();

            while let Some((cx, cy)) = queue.pop_front() {
                pixels.push((cx, cy));
                let y_lo = cy.saturating_sub(1);
                let y_hi = (cy + 1).min(h - 1);
                let x_lo = cx.saturating_sub(1);
                let x_hi = (cx + 1).min(w - 1);
                for ny in y_lo..=y_hi {
                    let row = ny * w;
                    for nx in x_lo..=x_hi {
                        let nidx = row + nx;
                        if bytes[nidx] != 0 && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            if pixels.len() <= max_area {
                for &(px, py) in &pixels {
                    out[py * w + px] = 255;
                }
            }
        }
    }

    Ok(MaskBuffer::from_raw(
        ImageSize::new(mask.width(), mask.height())?,
        MaskKind::Binary,
        out,
    )?)
}

/// Clears any foreground pixel lying outside `allowed_rect`, returning the clipped mask
/// and the number of clipped pixels.
pub fn clip_mask_to_rect(
    mask: &MaskBuffer,
    allowed_rect: PixelRect,
) -> SegmentationResultError<(MaskBuffer, u64)> {
    let w = mask.width();
    let h = mask.height();
    let mut data = mask.as_bytes().to_vec();
    let mut clipped = 0u64;

    for y in 0..h {
        let in_y = y >= allowed_rect.y0() && y < allowed_rect.y1();
        let row = (y as usize) * (w as usize);
        for x in 0..w {
            let idx = row + (x as usize);
            if data[idx] != 0 && !(in_y && x >= allowed_rect.x0() && x < allowed_rect.x1()) {
                data[idx] = 0;
                clipped += 1;
            }
        }
    }

    let out = MaskBuffer::from_raw(mask.size(), mask.kind(), data)?;
    Ok((out, clipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_punctuation_and_dakuten_survive_opening_and_raw_is_noop()
    -> Result<(), Box<dyn std::error::Error>> {
        let size = ImageSize::new(64, 64)?;
        let mut data = vec![0u8; 64 * 64];
        // Main glyph stroke (20x10)
        for y in 20..30 {
            for x in 10..30 {
                data[y * 64 + x] = 255;
            }
        }
        // Tiny punctuation dot (2x2 = 4 px)
        for y in 28..30 {
            for x in 36..38 {
                data[y * 64 + x] = 255;
            }
        }
        let raw = MaskBuffer::from_raw(size, MaskKind::Binary, data)?;

        // Raw preset must be exact no-op
        let raw_out = refine_binary_mask(
            &raw,
            DetectionClass::TextInBubble,
            MaskPreset::Raw,
            size.full_rect(),
            &RefinementConfig::default(),
        )?;
        assert_eq!(raw_out.refined_mask, raw);
        assert_eq!(raw_out.components_before.component_count, 2);
        assert_eq!(raw_out.components_before.small_component_count, 1);

        // Opening with preserve_small_components=true must keep the 2x2 punctuation dot!
        let open_cfg = RefinementConfig {
            opening_px: 1,
            preserve_small_components: true,
            ..RefinementConfig::default()
        };
        let open_out = refine_binary_mask(
            &raw,
            DetectionClass::TextInBubble,
            MaskPreset::Conservative,
            size.full_rect(),
            &open_cfg,
        )?;
        assert_eq!(open_out.refined_mask.as_bytes()[28 * 64 + 36], 255);
        assert_eq!(open_out.components_after.component_count, 2);
        Ok(())
    }
}
