//! Measurable cleaner quality control and ground-truth reconstruction metrics.
//!
//! Heuristic quality metrics are NEVER misrepresented as human-verified visual accuracy.
//! Ground-truth metrics (`MAE`, `MSE`, `PSNR`, `SSIM`, `boundary_mae`) are computed strictly over
//! masked pixels (`mask == 255`) so large unchanged background areas never inflate scores.

use ruhmanga_image::{ImageBuffer, MaskBuffer, PixelFormat};

use crate::error::{CleanerError, CleanerResultError};
use crate::types::{
    BackgroundAnalysis, BackgroundClass, CleaningQualityReport, CleaningReviewReason,
    GroundTruthMetrics,
};

/// Evaluates measurable cleaning quality on a single crop comparing `original_crop` vs `cleaned_crop`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_region_cleaning_quality(
    original_crop: &ImageBuffer,
    cleaned_crop: &ImageBuffer,
    effective_mask: &MaskBuffer,
    bg: Option<&BackgroundAnalysis>,
    authorized_mask_pixels: u64,
    protected_subtracted_pixels: u64,
    gradient_residual_rmse: Option<f32>,
    manual_mode: bool,
) -> CleanerResultError<CleaningQualityReport> {
    effective_mask.validate_alignment(original_crop.size())?;
    effective_mask.validate_alignment(cleaned_crop.size())?;

    let w = original_crop.width() as usize;
    let h = original_crop.height() as usize;
    let bpp = usize::from(original_crop.format().channels());
    let fmt = original_crop.format();
    let orig = original_crop.as_bytes();
    let cln = cleaned_crop.as_bytes();
    let mask = effective_mask.as_bytes();

    let mut effective_pixels = 0u64;
    let mut changed_pixels = 0u64;
    let mut outside_changed = 0u64;

    // Boundary discontinuity: abs RGB diff across 4-connected mask <-> non-mask boundary pairs.
    let mut boundary_diff_sum = 0.0f64;
    let mut boundary_pairs = 0u64;

    // Internal color statistics inside cleaned mask + internal high-contrast edge/residual text signal.
    let mut in_rgb_sum = [0.0f64; 3];
    let mut residual_strong_edges = 0u64;
    let mut internal_pairs = 0u64;
    let mut outlier_pixels = 0u64;

    let ring_mean = bg.map(|b| b.mean_rgb);
    let ring_std = bg.map_or(15.0f32, |b| b.color_std_dev.max(4.0));

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            let base = idx * bpp;
            let diff = (0..bpp).any(|c| orig[base + c] != cln[base + c]);

            if mask[idx] == 255 {
                effective_pixels += 1;
                if diff {
                    changed_pixels += 1;
                }
                let px = read_rgb(cln, idx, fmt, bpp);
                in_rgb_sum[0] += f64::from(px[0]);
                in_rgb_sum[1] += f64::from(px[1]);
                in_rgb_sum[2] += f64::from(px[2]);

                if let Some(rm) = ring_mean {
                    let delta = ((f32::from(px[0]) - rm[0]).abs()
                        + (f32::from(px[1]) - rm[1]).abs()
                        + (f32::from(px[2]) - rm[2]).abs())
                        / 3.0;
                    if delta > (ring_std * 4.5).max(48.0) {
                        outlier_pixels += 1;
                    }
                }

                // Check 4-neighbors: if outside mask -> boundary discontinuity; if inside -> internal edge.
                let neighbors = [
                    (x > 0).then(|| idx - 1),
                    (x + 1 < w).then(|| idx + 1),
                    (y > 0).then(|| idx - w),
                    (y + 1 < h).then(|| idx + w),
                ];
                for n_idx in neighbors.into_iter().flatten() {
                    let nb = read_rgb(cln, n_idx, fmt, bpp);
                    let rgb_jump = ((f64::from(px[0]) - f64::from(nb[0])).abs()
                        + (f64::from(px[1]) - f64::from(nb[1])).abs()
                        + (f64::from(px[2]) - f64::from(nb[2])).abs())
                        / 3.0;
                    if mask[n_idx] == 0 {
                        boundary_diff_sum += rgb_jump;
                        boundary_pairs += 1;
                    } else {
                        internal_pairs += 1;
                        if rgb_jump > 40.0 {
                            residual_strong_edges += 1;
                        }
                    }
                }
            } else if diff {
                outside_changed += 1;
            }
        }
    }

    let boundary_discontinuity = if boundary_pairs > 0 {
        (boundary_diff_sum / (boundary_pairs as f64)) as f32
    } else {
        0.0
    };

    let color_shift_from_ring = if effective_pixels > 0
        && let Some(rm) = ring_mean
    {
        let mr = (in_rgb_sum[0] / effective_pixels as f64) as f32;
        let mg = (in_rgb_sum[1] / effective_pixels as f64) as f32;
        let mb = (in_rgb_sum[2] / effective_pixels as f64) as f32;
        ((mr - rm[0]).abs() + (mg - rm[1]).abs() + (mb - rm[2]).abs()) / 3.0
    } else {
        0.0
    };

    // Residual text evidence: only meaningful on low-edge/solid/gradient backgrounds
    // (never treat normal line art / screentone edges inside complex artwork as residual text!).
    let bg_is_simple = bg.is_some_and(|b| {
        matches!(
            b.background_class,
            BackgroundClass::WhiteSolid
                | BackgroundClass::BlackSolid
                | BackgroundClass::ColoredSolid
                | BackgroundClass::SmoothGradient
        )
    });
    let internal_edge_ratio = if internal_pairs > 0 {
        (residual_strong_edges as f32) / (internal_pairs as f32)
    } else {
        0.0
    };
    let outlier_ratio = if effective_pixels > 0 {
        (outlier_pixels as f32) / (effective_pixels as f32)
    } else {
        0.0
    };
    let residual_text_evidence = if bg_is_simple {
        internal_edge_ratio.max(outlier_ratio)
    } else {
        0.0
    };

    let mut reasons = Vec::new();
    if manual_mode {
        reasons.push(CleaningReviewReason::ManualModeUnverified);
    }
    if outside_changed > 0 {
        reasons.push(CleaningReviewReason::UnexpectedOutput);
    }
    if protected_subtracted_pixels > 0 {
        let ratio = (protected_subtracted_pixels as f32) / (authorized_mask_pixels.max(1) as f32);
        if ratio > 0.10 {
            reasons.push(CleaningReviewReason::ProtectedRegionConflict);
        }
    }

    // Thresholds calibrated by background complexity so complex artwork doesn't false-alarm.
    let boundary_limit = if bg_is_simple {
        (ring_std * 3.0).max(26.0)
    } else {
        (ring_std * 3.5).max(58.0)
    };
    if boundary_discontinuity > boundary_limit {
        reasons.push(CleaningReviewReason::BoundaryArtefact);
    }

    if bg_is_simple && color_shift_from_ring > (ring_std * 3.0).max(24.0) {
        reasons.push(CleaningReviewReason::ColorMismatch);
    }

    if bg_is_simple && residual_text_evidence > 0.12 {
        reasons.push(CleaningReviewReason::ResidualText);
    }

    if let Some(rmse) = gradient_residual_rmse
        && rmse > 10.0
    {
        reasons.push(CleaningReviewReason::ColorMismatch);
    }

    reasons.sort();
    reasons.dedup();
    let requires_review = !reasons.is_empty();
    let blocking = reasons.iter().any(|r| {
        matches!(
            r,
            CleaningReviewReason::UnexpectedOutput
                | CleaningReviewReason::InferenceFailed
                | CleaningReviewReason::OutOfMemory
                | CleaningReviewReason::ResidualText
                | CleaningReviewReason::ColorMismatch
                | CleaningReviewReason::BoundaryArtefact
        )
    });

    Ok(CleaningQualityReport {
        authorized_mask_pixels,
        effective_mask_pixels: effective_pixels,
        protected_subtracted_pixels,
        changed_pixels,
        outside_mask_changed_pixels: outside_changed,
        boundary_discontinuity,
        color_shift_from_ring,
        residual_text_evidence,
        gradient_residual_rmse,
        seam_score: boundary_discontinuity,
        invalid_pixel_values_detected: false,
        requires_review,
        review_reasons: reasons,
        ready_for_typesetting: !blocking && outside_changed == 0 && effective_pixels > 0,
    })
}

/// Evaluates ground-truth background reconstruction accuracy strictly over masked pixels (`mask == 255`)
/// plus boundary MAE and global outside-mask pixel-difference count.
pub fn evaluate_ground_truth_metrics(
    ground_truth: &ImageBuffer,
    cleaned: &ImageBuffer,
    mask: &MaskBuffer,
) -> CleanerResultError<GroundTruthMetrics> {
    if ground_truth.size() != cleaned.size() || ground_truth.format() != cleaned.format() {
        return Err(CleanerError::PixelIntegrityViolation {
            detail: "ground truth and cleaned image dimensions or formats do not match".to_owned(),
        });
    }
    mask.validate_alignment(ground_truth.size())?;

    let w = ground_truth.width() as usize;
    let h = ground_truth.height() as usize;
    let fmt = ground_truth.format();
    let bpp = usize::from(fmt.channels());
    let gt = ground_truth.as_bytes();
    let cln = cleaned.as_bytes();
    let m = mask.as_bytes();

    let mut masked_pixels = 0u64;
    let mut abs_sum = 0.0f64;
    let mut sq_sum = 0.0f64;
    let mut outside_diff = 0u64;
    let mut gt_luma = Vec::new();
    let mut cln_luma = Vec::new();
    let mut boundary_abs_sum = 0.0f64;
    let mut boundary_count = 0u64;

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            let base = idx * bpp;
            if m[idx] == 255 {
                masked_pixels += 1;
                let g = read_rgb(gt, idx, fmt, bpp);
                let c = read_rgb(cln, idx, fmt, bpp);
                let dr = (f64::from(g[0]) - f64::from(c[0])).abs();
                let dg = (f64::from(g[1]) - f64::from(c[1])).abs();
                let db = (f64::from(g[2]) - f64::from(c[2])).abs();
                abs_sum += (dr + dg + db) / 3.0;
                sq_sum += (dr * dr + dg * dg + db * db) / 3.0;
                gt_luma.push(
                    0.299 * f64::from(g[0]) + 0.587 * f64::from(g[1]) + 0.114 * f64::from(g[2]),
                );
                cln_luma.push(
                    0.299 * f64::from(c[0]) + 0.587 * f64::from(c[1]) + 0.114 * f64::from(c[2]),
                );

                let on_boundary = (x > 0 && m[idx - 1] == 0)
                    || (x + 1 < w && m[idx + 1] == 0)
                    || (y > 0 && m[idx - w] == 0)
                    || (y + 1 < h && m[idx + w] == 0);
                if on_boundary {
                    boundary_abs_sum += (dr + dg + db) / 3.0;
                    boundary_count += 1;
                }
            } else if (0..bpp).any(|c| gt[base + c] != cln[base + c]) {
                outside_diff += 1;
            }
        }
    }

    if masked_pixels == 0 {
        return Ok(GroundTruthMetrics {
            masked_pixels: 0,
            masked_mae: 0.0,
            masked_mse: 0.0,
            masked_psnr_db: f64::INFINITY,
            masked_ssim: 1.0,
            boundary_mae: 0.0,
            outside_mask_changed_pixels: outside_diff,
        });
    }

    let n = masked_pixels as f64;
    let mae = abs_sum / n;
    let mse = sq_sum / n;
    let psnr = if mse <= 1e-12 {
        99.99
    } else {
        10.0 * ((255.0 * 255.0) / mse).log10()
    };
    let ssim = compute_global_ssim(&gt_luma, &cln_luma);
    let boundary_mae = if boundary_count > 0 {
        boundary_abs_sum / (boundary_count as f64)
    } else {
        0.0
    };

    Ok(GroundTruthMetrics {
        masked_pixels,
        masked_mae: mae,
        masked_mse: mse,
        masked_psnr_db: psnr,
        masked_ssim: ssim,
        boundary_mae,
        outside_mask_changed_pixels: outside_diff,
    })
}

fn compute_global_ssim(x: &[f64], y: &[f64]) -> f64 {
    if x.is_empty() || x.len() != y.len() {
        return 0.0;
    }
    let n = x.len() as f64;
    let mu_x = x.iter().sum::<f64>() / n;
    let mu_y = y.iter().sum::<f64>() / n;
    let mut var_x = 0.0;
    let mut var_y = 0.0;
    let mut cov_xy = 0.0;
    for (&a, &b) in x.iter().zip(y.iter()) {
        let da = a - mu_x;
        let db = b - mu_y;
        var_x += da * da;
        var_y += db * db;
        cov_xy += da * db;
    }
    var_x /= n;
    var_y /= n;
    cov_xy /= n;
    let c1 = (0.01 * 255.0_f64).powi(2);
    let c2 = (0.03 * 255.0_f64).powi(2);
    let num = (2.0 * mu_x * mu_y + c1) * (2.0 * cov_xy + c2);
    let den = (mu_x * mu_x + mu_y * mu_y + c1) * (var_x + var_y + c2);
    if den <= 0.0 {
        1.0
    } else {
        (num / den).clamp(-1.0, 1.0)
    }
}

fn read_rgb(buf: &[u8], idx: usize, fmt: PixelFormat, bpp: usize) -> [u8; 3] {
    let base = idx * bpp;
    match fmt {
        PixelFormat::Rgb8 | PixelFormat::Rgba8 => [buf[base], buf[base + 1], buf[base + 2]],
        PixelFormat::Grayscale8 => {
            let v = buf[base];
            [v, v, v]
        }
    }
}
