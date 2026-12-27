//! Basic geometric reading order assignment for text regions (`TextInBubble` and `FreeText`).
//!
//! Limitation: Purely geometric row-band ordering cannot perfectly resolve complex multi-column
//! manga panel layouts without a dedicated panel segmentation model. Ordering is deterministic
//! and designed to be overridable by future manual editors.

use crate::config::ReadingOrderMode;
use crate::types::{DetectionClass, DetectionRegion};

/// Assigns deterministic `reading_order_index` (`0..N`) to all text regions (`TextInBubble`
/// and `FreeText`). Empty `Bubble` containers do not receive text reading indices.
pub fn assign_reading_order(
    regions: &mut [DetectionRegion],
    mode: ReadingOrderMode,
    row_grouping_factor: f64,
) {
    let text_indices: Vec<usize> = regions
        .iter()
        .enumerate()
        .filter_map(|(idx, r)| {
            matches!(
                r.class,
                DetectionClass::TextInBubble | DetectionClass::FreeText
            )
            .then_some(idx)
        })
        .collect();

    if text_indices.is_empty() {
        return;
    }

    let ordered = match mode {
        ReadingOrderMode::TopToBottom => sort_simple(regions, &text_indices, |a, b| {
            a.bbox
                .y1
                .total_cmp(&b.bbox.y1)
                .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
                .then_with(|| a.id.cmp(&b.id))
        }),
        ReadingOrderMode::LeftToRight => sort_simple(regions, &text_indices, |a, b| {
            a.bbox
                .x1
                .total_cmp(&b.bbox.x1)
                .then_with(|| a.bbox.y1.total_cmp(&b.bbox.y1))
                .then_with(|| a.id.cmp(&b.id))
        }),
        ReadingOrderMode::RightToLeft => sort_simple(regions, &text_indices, |a, b| {
            b.bbox
                .x2
                .total_cmp(&a.bbox.x2)
                .then_with(|| a.bbox.y1.total_cmp(&b.bbox.y1))
                .then_with(|| a.id.cmp(&b.id))
        }),
        ReadingOrderMode::Webtoon | ReadingOrderMode::ComicLtr => {
            sort_row_grouped(regions, &text_indices, false, row_grouping_factor)
        }
        ReadingOrderMode::MangaRtl => {
            sort_row_grouped(regions, &text_indices, true, row_grouping_factor)
        }
    };

    for (order_idx, &region_idx) in ordered.iter().enumerate() {
        regions[region_idx].reading_order_index = Some(order_idx);
    }
}

fn sort_simple<F>(regions: &[DetectionRegion], indices: &[usize], cmp: F) -> Vec<usize>
where
    F: Fn(&DetectionRegion, &DetectionRegion) -> std::cmp::Ordering,
{
    let mut out = indices.to_vec();
    out.sort_by(|&a, &b| cmp(&regions[a], &regions[b]));
    out
}

/// Groups regions into horizontal bands using center-Y proximity tolerant to slight jitter,
/// then sorts each band left-to-right (`rtl = false`) or right-to-left (`rtl = true`).
fn sort_row_grouped(
    regions: &[DetectionRegion],
    indices: &[usize],
    rtl: bool,
    row_grouping_factor: f64,
) -> Vec<usize> {
    let mut by_y = indices.to_vec();
    by_y.sort_by(|&a, &b| {
        let (_, ay) = regions[a].bbox.center();
        let (_, by) = regions[b].bbox.center();
        ay.total_cmp(&by)
            .then_with(|| regions[a].bbox.x1.total_cmp(&regions[b].bbox.x1))
            .then_with(|| regions[a].id.cmp(&regions[b].id))
    });

    let factor = row_grouping_factor.clamp(0.1, 1.5);
    let mut bands: Vec<Vec<usize>> = Vec::new();
    let mut band_anchor_y: Vec<(f64, f64)> = Vec::new(); // (mean_cy, mean_height)

    for idx in by_y {
        let (_, cy) = regions[idx].bbox.center();
        let h = regions[idx].bbox.height();

        let belongs_to_last = if let Some(&(anchor_cy, anchor_h)) = band_anchor_y.last() {
            let tol = ((anchor_h + h) * 0.5) * factor;
            (cy - anchor_cy).abs() <= tol
        } else {
            false
        };

        if belongs_to_last {
            if let (Some(last_band), Some(anchor)) = (bands.last_mut(), band_anchor_y.last_mut()) {
                let n = last_band.len() as f64;
                anchor.0 = (anchor.0 * n + cy) / (n + 1.0);
                anchor.1 = (anchor.1 * n + h) / (n + 1.0);
                last_band.push(idx);
            }
        } else {
            bands.push(vec![idx]);
            band_anchor_y.push((cy, h));
        }
    }

    let mut ordered = Vec::with_capacity(indices.len());
    for mut band in bands {
        if rtl {
            band.sort_by(|&a, &b| {
                let (ax, ay) = regions[a].bbox.center();
                let (bx, by) = regions[b].bbox.center();
                bx.total_cmp(&ax)
                    .then_with(|| ay.total_cmp(&by))
                    .then_with(|| regions[a].id.cmp(&regions[b].id))
            });
        } else {
            band.sort_by(|&a, &b| {
                let (ax, ay) = regions[a].bbox.center();
                let (bx, by) = regions[b].bbox.center();
                ax.total_cmp(&bx)
                    .then_with(|| ay.total_cmp(&by))
                    .then_with(|| regions[a].id.cmp(&regions[b].id))
            });
        }
        ordered.extend(band);
    }

    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DetectionBBox;

    fn text_region(id: &str, x1: f64, y1: f64, x2: f64, y2: f64) -> DetectionRegion {
        DetectionRegion {
            id: id.to_owned(),
            class: DetectionClass::TextInBubble,
            raw_class_id: 1,
            confidence: 0.9,
            bbox: DetectionBBox { x1, y1, x2, y2 },
            source_tile_id: None,
            model_id: "m".to_owned(),
            model_revision: "r".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: None,
            review_required: false,
            review_reasons: Vec::new(),
        }
    }

    #[test]
    fn orders_manga_rtl_and_comic_ltr_with_y_jitter_tolerance() {
        // Two boxes on roughly the same top row (10px Y jitter) + one box below
        let base = vec![
            text_region("left_top", 50.0, 100.0, 200.0, 180.0),
            text_region("right_top", 400.0, 110.0, 550.0, 190.0),
            text_region("bottom", 200.0, 400.0, 350.0, 480.0),
        ];

        let mut manga = base.clone();
        assign_reading_order(&mut manga, ReadingOrderMode::MangaRtl, 0.55);
        assert_eq!(manga[1].reading_order_index, Some(0)); // right_top first
        assert_eq!(manga[0].reading_order_index, Some(1)); // left_top second
        assert_eq!(manga[2].reading_order_index, Some(2)); // bottom third

        let mut comic = base;
        assign_reading_order(&mut comic, ReadingOrderMode::ComicLtr, 0.55);
        assert_eq!(comic[0].reading_order_index, Some(0)); // left_top first
        assert_eq!(comic[1].reading_order_index, Some(1)); // right_top second
        assert_eq!(comic[2].reading_order_index, Some(2)); // bottom third
    }
}
