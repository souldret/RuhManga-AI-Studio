//! Associates `TextInBubble` regions with their parent `Bubble` regions.
//!
//! Scoring combines center containment, text containment ratio, intersection area,
//! relative bubble-to-text size penalty (preventing giant false bubbles from claiming
//! unrelated text), and bubble confidence.
//! - FreeText regions are NEVER forced into a bubble.
//! - Unmatched TextInBubble regions are preserved as orphan text (`parent_bubble_id = None`).
//! - Competing bubble candidates with close scores flag `review_required = true`.

use crate::types::{DetectionClass, DetectionRegion};

/// Metrics summarizing bubble-text association.
#[derive(Debug, Clone, Copy, Default)]
pub struct AssociationStats {
    pub associated_count: usize,
    pub orphan_count: usize,
    pub ambiguous_count: usize,
}

/// Associates each `DetectionClass::TextInBubble` region in `regions` with at most one
/// parent `DetectionClass::Bubble`.
pub fn associate_text_to_bubbles(regions: &mut [DetectionRegion]) -> AssociationStats {
    let bubbles: Vec<(String, crate::types::DetectionBBox, f32)> = regions
        .iter()
        .filter(|r| r.class == DetectionClass::Bubble)
        .map(|r| (r.id.clone(), r.bbox, r.confidence))
        .collect();

    let mut stats = AssociationStats::default();

    for region in regions.iter_mut() {
        if region.class != DetectionClass::TextInBubble {
            continue;
        }

        let (tcx, tcy) = region.bbox.center();
        let text_area = region.bbox.area();
        let mut scored: Vec<(&str, f64)> = Vec::new();

        for (bubble_id, bubble_box, bubble_conf) in &bubbles {
            let inter = region.bbox.intersection_area(*bubble_box);
            if inter <= 0.0 {
                continue;
            }
            let containment = region.bbox.containment_in(*bubble_box);
            let center_inside = bubble_box.contains_point(tcx, tcy);

            if !center_inside && containment < 0.35 {
                continue;
            }

            let bubble_area = bubble_box.area();
            // Reject giant degenerate bubbles (> 40x the text area) unless containment is near 100%
            // and still penalize oversized boxes relative to tightly fitting bubbles.
            let area_ratio = if text_area > 0.0 {
                bubble_area / text_area
            } else {
                f64::INFINITY
            };
            if area_ratio > 60.0 {
                continue;
            }
            let tightness = 1.0 / (1.0 + (area_ratio.max(1.0) - 1.0) * 0.08);

            let score = containment * 0.55
                + if center_inside { 0.25 } else { 0.0 }
                + tightness * 0.15
                + f64::from(*bubble_conf) * 0.05;

            scored.push((bubble_id.as_str(), score));
        }

        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

        if let Some(&(best_id, best_score)) = scored.first() {
            region.parent_bubble_id = Some(best_id.to_owned());
            region.association_confidence = Some(best_score.clamp(0.0, 1.0) as f32);
            stats.associated_count += 1;

            if let Some(&(second_id, second_score)) = scored.get(1)
                && (best_score - second_score) < 0.08
            {
                region.review_required = true;
                region.review_reasons.push(format!(
                    "ambiguous parent bubble: `{best_id}` ({best_score:.3}) vs `{second_id}` ({second_score:.3})"
                ));
                stats.ambiguous_count += 1;
            }
        } else {
            // Preserve orphan text; never delete valid detected text!
            region.parent_bubble_id = None;
            region.association_confidence = None;
            stats.orphan_count += 1;
        }
    }

    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DetectionBBox;

    fn make_region(id: &str, class: DetectionClass, b: [f64; 4], conf: f32) -> DetectionRegion {
        DetectionRegion {
            id: id.to_owned(),
            class,
            raw_class_id: class.rtdetr_id(),
            confidence: conf,
            bbox: DetectionBBox {
                x1: b[0],
                y1: b[1],
                x2: b[2],
                y2: b[3],
            },
            source_tile_id: None,
            model_id: "test".to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: None,
            review_required: false,
            review_reasons: Vec::new(),
        }
    }

    #[test]
    fn associates_text_preferring_tight_bubble_preserves_orphan_and_ignores_free_text() {
        let mut regions = vec![
            // Tight bubble
            make_region(
                "b1",
                DetectionClass::Bubble,
                [100.0, 100.0, 220.0, 220.0],
                0.90,
            ),
            // Giant outer false bubble encompassing everything
            make_region(
                "b_giant",
                DetectionClass::Bubble,
                [0.0, 0.0, 1000.0, 1000.0],
                0.95,
            ),
            // Text inside b1
            make_region(
                "t1",
                DetectionClass::TextInBubble,
                [120.0, 120.0, 200.0, 200.0],
                0.88,
            ),
            // Orphan TextInBubble outside b1 (giant bubble rejected by ratio > 60)
            make_region(
                "t_orphan",
                DetectionClass::TextInBubble,
                [700.0, 700.0, 740.0, 740.0],
                0.82,
            ),
            // FreeText inside b1 coordinates -> must NEVER be forced into a bubble
            make_region(
                "f1",
                DetectionClass::FreeText,
                [130.0, 130.0, 180.0, 180.0],
                0.85,
            ),
        ];

        let stats = associate_text_to_bubbles(&mut regions);
        assert_eq!(stats.associated_count, 1);
        assert_eq!(stats.orphan_count, 1);
        assert_eq!(regions[2].parent_bubble_id.as_deref(), Some("b1"));
        assert_eq!(regions[3].parent_bubble_id, None);
        assert_eq!(regions[4].parent_bubble_id, None);
    }
}
