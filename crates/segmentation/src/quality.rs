//! Heuristic mask quality evaluation, review reason classification, and
//! automatic-cleaning eligibility gating.

use ruhmanga_detection::{DetectionClass, DetectionRegion};
use ruhmanga_image::MaskBuffer;

use crate::config::{FreeTextPolicy, QualityThresholds, RefinementConfig};
use crate::postprocessing::ProbabilityMap;
use crate::protection::ProtectionOutcome;
use crate::refinement::{RefinementOutcome, analyze_connected_components, count_foreground_pixels};
use crate::types::{MaskQualityReport, MaskReviewReason, SerializedRect};

/// Evaluates measurable heuristic quality metrics and determines whether a segmented region
/// requires manual review or is eligible for automatic cleaning.
///
/// NOTE: `automatic_cleaning_eligible` indicates passing automated heuristic policy gates only;
/// it NEVER implies human approval or guaranteed artwork safety.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn evaluate_mask_quality(
    detection: &DetectionRegion,
    prob_map: &ProbabilityMap,
    final_mask: &MaskBuffer,
    refinement: &RefinementOutcome,
    protection: &ProtectionOutcome,
    extreme_aspect_ratio: bool,
    free_text_policy: FreeTextPolicy,
    refinement_cfg: &RefinementConfig,
    thresholds: &QualityThresholds,
) -> (MaskQualityReport, bool) {
    let w = final_mask.width() as usize;
    let h = final_mask.height() as usize;
    let crop_total_pixels = (w as u64) * (h as u64);
    let final_fg = count_foreground_pixels(final_mask);
    let final_components = analyze_connected_components(final_mask);

    let coverage = if crop_total_pixels > 0 {
        (final_fg as f32) / (crop_total_pixels as f32)
    } else {
        0.0
    };

    let expansion_ratio = if refinement.raw_pixel_count > 0 {
        (final_fg as f32) / (refinement.raw_pixel_count as f32)
    } else if final_fg == 0 {
        1.0
    } else {
        f32::INFINITY
    };

    // Count mask pixels touching the outer 1-pixel perimeter of the expanded crop.
    let bytes = final_mask.as_bytes();
    let mut boundary_contact_pixels = 0u64;
    let perimeter_pixels = if w <= 1 || h <= 1 {
        crop_total_pixels
    } else {
        2 * (w as u64) + 2 * (h as u64).saturating_sub(2)
    };
    for y in 0..h {
        for x in 0..w {
            if (x == 0 || y == 0 || x + 1 == w || y + 1 == h) && bytes[y * w + x] != 0 {
                boundary_contact_pixels += 1;
            }
        }
    }
    let boundary_contact_ratio = if perimeter_pixels > 0 {
        (boundary_contact_pixels as f32) / (perimeter_pixels as f32)
    } else {
        0.0
    };

    // Probability statistics over the crop (uncertain band + mean foreground probability).
    let mut fg_prob_sum = 0.0_f64;
    let mut fg_prob_count = 0u64;
    let mut uncertain_pixels = 0u64;
    for (idx, &p) in prob_map.values.iter().enumerate() {
        if bytes[idx] != 0 {
            fg_prob_sum += f64::from(p);
            fg_prob_count += 1;
        }
        if p >= thresholds.uncertain_prob_low && p <= thresholds.uncertain_prob_high {
            uncertain_pixels += 1;
        }
    }
    let mean_foreground_probability = if fg_prob_count > 0 {
        Some((fg_prob_sum / (fg_prob_count as f64)) as f32)
    } else {
        None
    };
    let uncertain_pixel_ratio = if crop_total_pixels > 0 {
        (uncertain_pixels as f32) / (crop_total_pixels as f32)
    } else {
        0.0
    };

    let mut reasons = Vec::new();

    if final_fg == 0 || coverage < thresholds.min_coverage_ratio {
        reasons.push(MaskReviewReason::EmptyMask);
    }
    if coverage >= thresholds.near_full_region_ratio {
        reasons.push(MaskReviewReason::NearFullRegionMask);
    }
    let max_cov = match detection.class {
        DetectionClass::FreeText => thresholds.max_coverage_free_text,
        DetectionClass::TextInBubble | DetectionClass::Bubble => {
            thresholds.max_coverage_text_in_bubble
        }
    };
    if coverage > max_cov {
        reasons.push(MaskReviewReason::ExcessiveCoverage);
    }
    if expansion_ratio > refinement_cfg.max_expansion_ratio && final_fg > 0 {
        reasons.push(MaskReviewReason::ExcessiveRefinementExpansion);
    }
    if boundary_contact_ratio > thresholds.boundary_contact_warn_ratio {
        reasons.push(MaskReviewReason::BoundaryContact);
    }
    if extreme_aspect_ratio {
        reasons.push(MaskReviewReason::ExtremeAspectRatio);
    }
    let det_short = detection.bbox.width().min(detection.bbox.height());
    if det_short < f64::from(thresholds.min_short_side_px) {
        reasons.push(MaskReviewReason::SmallTextRegion);
    }
    if detection.confidence < thresholds.low_detection_confidence {
        reasons.push(MaskReviewReason::LowDetectionConfidence);
    }
    if uncertain_pixel_ratio > thresholds.max_uncertain_pixel_ratio {
        reasons.push(MaskReviewReason::UncertainSegmentation);
    }
    if protection.high_gradient_overlap_ratio >= thresholds.high_gradient_overlap_warn_ratio {
        reasons.push(MaskReviewReason::PotentialArtworkOverlap);
    }
    if detection.class == DetectionClass::TextInBubble && detection.parent_bubble_id.is_none() {
        reasons.push(MaskReviewReason::OrphanTextInBubble);
    }
    if detection
        .review_reasons
        .iter()
        .any(|r| r.contains("ambiguous"))
    {
        reasons.push(MaskReviewReason::AmbiguousBubbleAssociation);
    }
    if detection.review_required {
        reasons.push(MaskReviewReason::UpstreamDetectionReviewRequired);
    }
    if detection.class == DetectionClass::FreeText
        && free_text_policy == FreeTextPolicy::SegmentForReview
    {
        reasons.push(MaskReviewReason::FreeTextReviewRequired);
    }
    if !protection.bubble_contour_verified && detection.class == DetectionClass::FreeText {
        reasons.push(MaskReviewReason::UnverifiedBubbleContour);
    }

    reasons.sort();
    reasons.dedup();

    let requires_review = !reasons.is_empty();
    let automatic_cleaning_eligible = !requires_review && final_fg > 0;

    // Simple transparent heuristic indicator in [0.0, 1.0] (explicitly NOT measured accuracy).
    let penalty = (reasons.len() as f32) * 0.18 + (uncertain_pixel_ratio * 0.5).min(0.3);
    let heuristic_quality_score = (1.0 - penalty).clamp(0.0, 1.0);

    let report = MaskQualityReport {
        mask_pixel_count: final_fg,
        raw_pixel_count: refinement.raw_pixel_count,
        refined_pixel_count: final_fg,
        crop_total_pixels,
        mask_coverage_ratio: coverage,
        raw_vs_refined_expansion_ratio: if expansion_ratio.is_finite() {
            expansion_ratio
        } else {
            0.0
        },
        mask_bbox_local: final_components.mask_bbox_local.map(|r| SerializedRect {
            x0: r.x0(),
            y0: r.y0(),
            x1: r.x1(),
            y1: r.y1(),
        }),
        connected_component_count: final_components.component_count,
        small_component_count: final_components.small_component_count,
        boundary_contact_pixels,
        boundary_contact_ratio,
        mean_foreground_probability,
        uncertain_pixel_ratio,
        outside_allowed_clipped_pixels: refinement.outside_allowed_clipped_pixels,
        protected_excluded_pixels: protection.excluded_pixels,
        high_gradient_overlap_ratio: protection.high_gradient_overlap_ratio,
        bubble_contour_verified: protection.bubble_contour_verified,
        heuristic_quality_score,
        requires_review,
        review_reasons: reasons,
    };

    (report, automatic_cleaning_eligible)
}
