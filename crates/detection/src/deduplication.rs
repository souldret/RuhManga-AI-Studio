//! Class-aware, tile-edge-aware cross-tile duplicate suppression.
//!
//! Key guarantees:
//! - Single-image RT-DETR outputs are NOT subjected to aggressive NMS (preserving nearby text).
//! - Cross-tile deduplication compares ONLY detections from different tiles of the same class.
//! - `Bubble` and `TextInBubble` are never treated as duplicates of each other.
//! - Complete interior detections are preferred over detections clipped against an internal tile edge,
//!   even if the clipped fragment has slightly higher raw confidence.
//! - Deterministic ordering ensures identical output on every run.

use crate::config::DeduplicationConfig;
use crate::postprocessing::CandidateDetection;

/// Outcome of cross-tile duplicate handling.
#[derive(Debug, Clone, Default)]
pub struct DeduplicationOutcome {
    pub kept: Vec<CandidateDetection>,
    pub duplicates_removed: usize,
    pub merged_partials: usize,
}

/// Suppresses duplicate detections produced across overlapping tiles while preserving
/// distinct neighboring bubbles, distinct text blocks inside the same bubble, and
/// different-class overlaps (`Bubble` vs `TextInBubble`).
#[must_use]
pub fn deduplicate_cross_tile(
    mut candidates: Vec<CandidateDetection>,
    is_tiled: bool,
    config: &DeduplicationConfig,
) -> DeduplicationOutcome {
    if candidates.is_empty() || !is_tiled {
        sort_candidates_deterministically(&mut candidates);
        return DeduplicationOutcome {
            kept: candidates,
            duplicates_removed: 0,
            merged_partials: 0,
        };
    }

    // Priority order:
    // 1. Complete interior detections beat tile-edge-clipped detections.
    // 2. Accepted detections beat review-band candidates.
    // 3. Higher confidence first.
    // 4. Larger area, then deterministic coordinate tie-break.
    candidates.sort_by(|a, b| {
        a.touches_internal_tile_edge
            .cmp(&b.touches_internal_tile_edge)
            .then_with(|| a.review_required.cmp(&b.review_required))
            .then_with(|| b.confidence.total_cmp(&a.confidence))
            .then_with(|| b.bbox.area().total_cmp(&a.bbox.area()))
            .then_with(|| a.bbox.y1.total_cmp(&b.bbox.y1))
            .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
            .then_with(|| a.class.cmp(&b.class))
    });

    let mut kept: Vec<CandidateDetection> = Vec::with_capacity(candidates.len());
    let mut duplicates_removed = 0_usize;
    let mut merged_partials = 0_usize;

    for cand in candidates {
        let mut handled = false;

        for existing in &mut kept {
            // Never deduplicate detections originating from the same tile (preserve RT-DETR outputs).
            if existing.source_tile_index == cand.source_tile_index {
                continue;
            }
            // Different classes (e.g., Bubble containing TextInBubble) are never duplicates.
            if existing.class != cand.class {
                continue;
            }

            let iou = existing.bbox.iou(cand.bbox);
            let ios = existing.bbox.ios(cand.bbox);

            if iou >= f64::from(config.same_class_iou_threshold)
                || ios >= f64::from(config.same_class_ios_threshold)
            {
                // If both were clipped at a seam and aligned, optionally merge into union.
                if config.merge_seam_partials
                    && existing.touches_internal_tile_edge
                    && cand.touches_internal_tile_edge
                {
                    existing.bbox = existing.bbox.union(cand.bbox);
                    existing.confidence = existing.confidence.max(cand.confidence);
                    existing.touches_internal_tile_edge = false;
                    merged_partials += 1;
                }
                duplicates_removed += 1;
                handled = true;
                break;
            }

            // Controlled merge for two seam-clipped partial boxes touching along a shared overlap edge
            // with strong perpendicular alignment (> 70% overlap on the non-split axis).
            if config.merge_seam_partials
                && existing.touches_internal_tile_edge
                && cand.touches_internal_tile_edge
                && boxes_are_seam_fragments(existing.bbox, cand.bbox, config.tile_edge_margin_px)
            {
                existing.bbox = existing.bbox.union(cand.bbox);
                existing.confidence = existing.confidence.max(cand.confidence);
                existing.touches_internal_tile_edge = false;
                merged_partials += 1;
                duplicates_removed += 1;
                handled = true;
                break;
            }
        }

        if !handled {
            kept.push(cand);
        }
    }

    sort_candidates_deterministically(&mut kept);

    DeduplicationOutcome {
        kept,
        duplicates_removed,
        merged_partials,
    }
}

fn boxes_are_seam_fragments(
    a: crate::types::DetectionBBox,
    b: crate::types::DetectionBBox,
    margin: f64,
) -> bool {
    let x_overlap = (a.x2.min(b.x2) - a.x1.max(b.x1)).max(0.0);
    let y_overlap = (a.y2.min(b.y2) - a.y1.max(b.y1)).max(0.0);
    let min_w = a.width().min(b.width());
    let min_h = a.height().min(b.height());

    // Vertical split (shared horizontal seam): strong X alignment + touching/overlapping in Y
    let vertical_seam = min_w > 0.0
        && (x_overlap / min_w) >= 0.70
        && (a.y1 <= b.y2 + margin && b.y1 <= a.y2 + margin)
        && y_overlap >= 0.0;

    // Horizontal split (shared vertical seam): strong Y alignment + touching/overlapping in X
    let horizontal_seam = min_h > 0.0
        && (y_overlap / min_h) >= 0.70
        && (a.x1 <= b.x2 + margin && b.x1 <= a.x2 + margin)
        && x_overlap >= 0.0;

    vertical_seam || horizontal_seam
}

fn sort_candidates_deterministically(candidates: &mut [CandidateDetection]) {
    candidates.sort_by(|a, b| {
        a.bbox
            .y1
            .total_cmp(&b.bbox.y1)
            .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
            .then_with(|| a.class.cmp(&b.class))
            .then_with(|| b.confidence.total_cmp(&a.confidence))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DetectionBBox, DetectionClass};

    fn make_cand(
        class: DetectionClass,
        conf: f32,
        box_xyxy: [f64; 4],
        tile_idx: usize,
        clipped: bool,
    ) -> CandidateDetection {
        CandidateDetection {
            class,
            raw_class_id: class.rtdetr_id(),
            confidence: conf,
            bbox: DetectionBBox {
                x1: box_xyxy[0],
                y1: box_xyxy[1],
                x2: box_xyxy[2],
                y2: box_xyxy[3],
            },
            source_tile_id: Some(format!("tile_{tile_idx:04}")),
            source_tile_index: Some(tile_idx),
            touches_internal_tile_edge: clipped,
            review_required: false,
            review_reasons: Vec::new(),
        }
    }

    #[test]
    fn prefers_complete_interior_over_higher_confidence_edge_clipped_and_keeps_distinct_classes() {
        let cfg = DeduplicationConfig::default();
        let cands = vec![
            // Clipped bubble in tile 0 (higher raw score 0.96)
            make_cand(
                DetectionClass::Bubble,
                0.96,
                [100.0, 1900.0, 300.0, 2048.0],
                0,
                true,
            ),
            // Complete bubble in tile 1 (slightly lower score 0.90) -> MUST win!
            make_cand(
                DetectionClass::Bubble,
                0.90,
                [100.0, 1900.0, 300.0, 2120.0],
                1,
                false,
            ),
            // TextInBubble inside that bubble -> different class, MUST be kept!
            make_cand(
                DetectionClass::TextInBubble,
                0.88,
                [130.0, 1930.0, 270.0, 2090.0],
                1,
                false,
            ),
            // Separate nearby bubble in same tile -> MUST be kept!
            make_cand(
                DetectionClass::Bubble,
                0.85,
                [320.0, 1900.0, 500.0, 2100.0],
                1,
                false,
            ),
        ];

        let res = deduplicate_cross_tile(cands, true, &cfg);
        assert_eq!(res.duplicates_removed, 1);
        assert_eq!(res.kept.len(), 3);
        let kept_bubble = res
            .kept
            .iter()
            .find(|c| c.class == DetectionClass::Bubble && (c.bbox.x1 - 100.0).abs() < 1.0);
        assert!(kept_bubble.is_some());
        if let Some(b) = kept_bubble {
            assert!((b.bbox.y2 - 2120.0).abs() < 1e-6);
            assert!(!b.touches_internal_tile_edge);
        }
    }
}
