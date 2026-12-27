//! Verified RT-DETR-v2 output decoding, filtering, clipping, and coordinate restoration.
//!
//! Verified contract:
//! - `labels`: Int64 `[batch, num_queries]`
//! - `boxes`: Float32 `[batch, num_queries, 4]` already in `xyxy` coordinates scaled to `orig_target_sizes`
//! - `scores`: Float32 `[batch, num_queries]` already in `[0.0, 1.0]`
//!
//! Important: Because the ONNX graph already scales boxes to `orig_target_sizes`, this module
//! does NOT rescale boxes again (preventing double-scaling). For tiled runs, it only translates
//! tile-local boxes into global image coordinates via the tile's `SpatialTransform`.

use ruhmanga_image::{ImageSize, SpatialTransform};
use tracing::warn;

use crate::config::DetectionConfig;
use crate::error::{DetectionError, DetectionResultError};
use crate::types::{DetectionBBox, DetectionClass};

/// Maximum query count of RT-DETR-v2 (`config.json`: `num_queries = 300`).
pub const RTDETR_MAX_QUERIES: usize = 300;

/// Intermediate detection record prior to global deduplication and final ID assignment.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateDetection {
    pub class: DetectionClass,
    pub raw_class_id: i64,
    pub confidence: f32,
    pub bbox: DetectionBBox,
    pub source_tile_id: Option<String>,
    pub source_tile_index: Option<usize>,
    /// True if this box touches an internal tile boundary (candidate for edge-aware dedup/merge).
    pub touches_internal_tile_edge: bool,
    pub review_required: bool,
    pub review_reasons: Vec<String>,
}

/// Summary produced when decoding a single model call's outputs.
#[derive(Debug, Clone, Default)]
pub struct DecodedTileBatch {
    pub candidates: Vec<CandidateDetection>,
    pub raw_count: usize,
    pub rejected_count: usize,
    pub unknown_class_count: usize,
    pub review_candidate_count: usize,
    pub query_saturation_warning: bool,
}

/// Flags indicating which edges of a tile border another neighboring tile (internal seams).
#[derive(Debug, Clone, Copy, Default)]
pub struct InternalTileEdges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// Decodes raw `(labels, boxes, scores)` arrays for batch index 0, validates shapes/values,
/// clips to `local_size`, optionally maps to global coordinates via `tile_to_source`, and applies
/// class-specific thresholds.
#[allow(clippy::too_many_arguments)]
pub fn decode_rtdetr_outputs(
    labels_shape: &[usize],
    labels: &[i64],
    boxes_shape: &[usize],
    boxes: &[f32],
    scores_shape: &[usize],
    scores: &[f32],
    local_size: ImageSize,
    global_size: ImageSize,
    tile_to_source: Option<SpatialTransform>,
    source_tile_id: Option<&str>,
    source_tile_index: Option<usize>,
    internal_edges: InternalTileEdges,
    config: &DetectionConfig,
) -> DetectionResultError<DecodedTileBatch> {
    let query_count = validate_output_shapes(
        labels_shape,
        labels.len(),
        boxes_shape,
        boxes.len(),
        scores_shape,
        scores.len(),
    )?;

    let mut batch = DecodedTileBatch {
        raw_count: query_count,
        ..DecodedTileBatch::default()
    };

    let mut above_threshold_count = 0_usize;

    for i in 0..query_count {
        let raw_label = labels[i];
        let score = scores[i];

        if !score.is_finite() || !(0.0..=1.0).contains(&score) {
            batch.rejected_count += 1;
            continue;
        }

        let Some(class) = DetectionClass::from_rtdetr_id(raw_label) else {
            batch.rejected_count += 1;
            batch.unknown_class_count += 1;
            continue;
        };

        let class_threshold = match class {
            DetectionClass::Bubble => config.thresholds.bubble,
            DetectionClass::TextInBubble => config.thresholds.text_in_bubble,
            DetectionClass::FreeText => config.thresholds.free_text,
        };

        let (accepted, is_review) = if score >= class_threshold {
            above_threshold_count += 1;
            (true, false)
        } else if let Some(floor) = config.thresholds.review_floor
            && score >= floor
        {
            (true, true)
        } else {
            (false, false)
        };

        if !accepted {
            batch.rejected_count += 1;
            continue;
        }

        let b_off = i * 4;
        let rx1 = f64::from(boxes[b_off]);
        let ry1 = f64::from(boxes[b_off + 1]);
        let rx2 = f64::from(boxes[b_off + 2]);
        let ry2 = f64::from(boxes[b_off + 3]);

        if !rx1.is_finite() || !ry1.is_finite() || !rx2.is_finite() || !ry2.is_finite() {
            batch.rejected_count += 1;
            continue;
        }

        // Normalize ordering if a noisy regression output inverted endpoints slightly,
        // then clip strictly inside local_size.
        let (lx1, lx2) = if rx1 <= rx2 { (rx1, rx2) } else { (rx2, rx1) };
        let (ly1, ly2) = if ry1 <= ry2 { (ry1, ry2) } else { (ry2, ry1) };

        let Ok(raw_local) = DetectionBBox::new(lx1, ly1, lx2, ly2) else {
            batch.rejected_count += 1;
            continue;
        };

        let Some(clipped_local) = raw_local.clip_to_size(local_size) else {
            batch.rejected_count += 1;
            continue;
        };

        let touches_internal_tile_edge = is_touching_internal_edge(
            clipped_local,
            local_size,
            internal_edges,
            config.deduplication.tile_edge_margin_px,
        );

        let global_box = match tile_to_source {
            Some(tf) => {
                let Ok(fr) = clipped_local.to_float_rect() else {
                    batch.rejected_count += 1;
                    continue;
                };
                let Ok(mapped) = tf.map_rect(fr) else {
                    batch.rejected_count += 1;
                    continue;
                };
                let Ok(b) = DetectionBBox::new(mapped.x0, mapped.y0, mapped.x1, mapped.y1) else {
                    batch.rejected_count += 1;
                    continue;
                };
                match b.clip_to_size(global_size) {
                    Some(c) => c,
                    None => {
                        batch.rejected_count += 1;
                        continue;
                    }
                }
            }
            None => clipped_local,
        };

        if global_box.width() < config.min_region_width_px
            || global_box.height() < config.min_region_height_px
        {
            batch.rejected_count += 1;
            continue;
        }

        let mut review_reasons = Vec::new();
        if is_review {
            batch.review_candidate_count += 1;
            review_reasons.push(format!(
                "confidence {score:.3} below class threshold {class_threshold:.3}"
            ));
        }

        batch.candidates.push(CandidateDetection {
            class,
            raw_class_id: raw_label,
            confidence: score,
            bbox: global_box,
            source_tile_id: source_tile_id.map(ToOwned::to_owned),
            source_tile_index,
            touches_internal_tile_edge,
            review_required: is_review,
            review_reasons,
        });
    }

    // Warn when detections approach RT-DETR's 300-query ceiling (dense pages should be tiled).
    if query_count >= RTDETR_MAX_QUERIES && above_threshold_count >= (query_count * 85) / 100 {
        batch.query_saturation_warning = true;
        warn!(
            above_threshold_count,
            query_count,
            "RT-DETR detection count approached model query limit; consider smaller tiles"
        );
    }

    Ok(batch)
}

fn validate_output_shapes(
    labels_shape: &[usize],
    labels_len: usize,
    boxes_shape: &[usize],
    boxes_len: usize,
    scores_shape: &[usize],
    scores_len: usize,
) -> DetectionResultError<usize> {
    if labels_shape.len() != 2 || labels_shape[0] != 1 {
        return Err(DetectionError::InvalidModelOutput {
            detail: format!("expected `labels` shape [1, Q], got {labels_shape:?}"),
        });
    }
    let q = labels_shape[1];
    if scores_shape != [1, q] {
        return Err(DetectionError::InvalidModelOutput {
            detail: format!("expected `scores` shape [1, {q}], got {scores_shape:?}"),
        });
    }
    if boxes_shape != [1, q, 4] {
        return Err(DetectionError::InvalidModelOutput {
            detail: format!("expected `boxes` shape [1, {q}, 4], got {boxes_shape:?}"),
        });
    }
    if labels_len != q || scores_len != q || boxes_len != q.saturating_mul(4) {
        return Err(DetectionError::InvalidModelOutput {
            detail: format!(
                "output element counts inconsistent with Q={q}: labels={labels_len}, scores={scores_len}, boxes={boxes_len}"
            ),
        });
    }
    Ok(q)
}

fn is_touching_internal_edge(
    local_box: DetectionBBox,
    local_size: ImageSize,
    edges: InternalTileEdges,
    margin: f64,
) -> bool {
    let w = f64::from(local_size.width());
    let h = f64::from(local_size.height());
    (edges.left && local_box.x1 <= margin)
        || (edges.right && (w - local_box.x2) <= margin)
        || (edges.top && local_box.y1 <= margin)
        || (edges.bottom && (h - local_box.y2) <= margin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_invalid_nan_unknown_class_and_applies_tile_translation_without_double_scaling()
    -> DetectionResultError<()> {
        let cfg = DetectionConfig::default();
        let local_size = ImageSize::new(1080, 2048)?;
        let global_size = ImageSize::new(1080, 6000)?;
        let tf = SpatialTransform::translation(0.0, 4096.0)?;

        let labels = [0_i64, 99, 1, 2, 0];
        let scores = [0.91_f32, 0.99, 0.25, 0.85, 0.80];
        let boxes = [
            100.0_f32,
            150.0,
            400.0,
            300.0, // valid bubble
            10.0,
            10.0,
            50.0,
            50.0, // unknown class 99 -> rejected
            120.0,
            170.0,
            380.0,
            280.0, // review band (0.25 in [0.20, 0.30))
            f32::NAN,
            10.0,
            50.0,
            50.0, // NaN -> rejected
            -20.0,
            -10.0,
            100.0,
            100.0, // negative clipped to [0, 100)
        ];

        let decoded = decode_rtdetr_outputs(
            &[1, 5],
            &labels,
            &[1, 5, 4],
            &boxes,
            &[1, 5],
            &scores,
            local_size,
            global_size,
            Some(tf),
            Some("tile_0002"),
            Some(2),
            InternalTileEdges::default(),
            &cfg,
        )?;

        assert_eq!(decoded.raw_count, 5);
        assert_eq!(decoded.unknown_class_count, 1);
        assert_eq!(decoded.candidates.len(), 3);
        assert_eq!(decoded.review_candidate_count, 1);

        // Tile origin (0, 4096) + local [100, 150, 400, 300] -> global [100, 4246, 400, 4396]
        let b0 = decoded.candidates[0].bbox;
        assert!((b0.x1 - 100.0).abs() < 1e-6);
        assert!((b0.y1 - 4246.0).abs() < 1e-6);
        assert!((b0.x2 - 400.0).abs() < 1e-6);
        assert!((b0.y2 - 4396.0).abs() < 1e-6);
        Ok(())
    }
}
