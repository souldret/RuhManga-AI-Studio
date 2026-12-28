//! Exact ground-truth and engineering metrics:
//! - Unicode NFC + extended grapheme CER (`(S + D + I) / N`, NOT clamped to 1.0, explicit empty-reference rules)
//! - Ground-truth binary mask IoU / Dice / Precision / Recall (ONLY when ground truth exists)
//! - Confusion matrix (`TP`, `FP`, `TN`, `FN`, `Precision`, `Recall`, `F1`)
//! - Connected-component analysis for missed-text & residual-stroke heuristics
//! - Local ink-surround WCAG contrast ratio helper

use ruhmanga_image::{ImageBuffer, MaskBuffer, PixelFormat, PixelRect};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// Exact Character Error Rate computed strictly against a verified ground-truth reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CerMeasurement {
    pub substitutions: usize,
    pub deletions: usize,
    pub insertions: usize,
    pub reference_units: usize,
    pub hypothesis_units: usize,
    /// `None` when reference is empty and hypothesis is non-empty (undefined division by 0);
    /// `Some(0.0)` when both reference and hypothesis are empty;
    /// otherwise `(S + D + I) / N` (may exceed `1.0` when hypothesis has many insertions).
    pub cer: Option<f64>,
    pub unit_policy: String,
    pub normalization_policy: String,
    pub empty_reference_policy: String,
}

/// Computes exact Character Error Rate over Unicode NFC extended grapheme clusters.
///
/// Empty-reference rules:
/// - Reference empty + hypothesis empty => `cer = Some(0.0)`.
/// - Reference empty + hypothesis non-empty => `cer = None` (`insertions = hyp.len()`, division by zero reported explicitly).
/// - Otherwise `cer = Some((S + D + I) / N)` (NOT artificially clamped to `1.0`).
#[must_use]
pub fn compute_cer(reference: &str, hypothesis: &str) -> CerMeasurement {
    let ref_nfc: String = reference.nfc().collect();
    let hyp_nfc: String = hypothesis.nfc().collect();
    let r: Vec<&str> = ref_nfc.graphemes(true).collect();
    let h: Vec<&str> = hyp_nfc.graphemes(true).collect();

    let rn = r.len();
    let hn = h.len();

    let unit_policy = "Unicode UAX #29 extended grapheme clusters".to_owned();
    let normalization_policy = "Unicode NFC (whitespace preserved)".to_owned();
    let empty_reference_policy =
        "empty ref + empty hyp => 0.0; empty ref + non-empty hyp => None (undefined); CER unclamped"
            .to_owned();

    if rn == 0 {
        return CerMeasurement {
            substitutions: 0,
            deletions: 0,
            insertions: hn,
            reference_units: 0,
            hypothesis_units: hn,
            cer: if hn == 0 { Some(0.0) } else { None },
            unit_policy,
            normalization_policy,
            empty_reference_policy,
        };
    }

    // Standard Wagner-Fischer DP with backtrace to count exact S, D, I.
    let cols = hn + 1;
    let mut dp = vec![0usize; (rn + 1) * cols];
    for i in 0..=rn {
        dp[i * cols] = i;
    }
    for (j, cell) in dp.iter_mut().enumerate().take(hn + 1) {
        *cell = j;
    }

    for i in 1..=rn {
        for j in 1..=hn {
            let cost = usize::from(r[i - 1] != h[j - 1]);
            let del = dp[(i - 1) * cols + j] + 1;
            let ins = dp[i * cols + (j - 1)] + 1;
            let sub = dp[(i - 1) * cols + (j - 1)] + cost;
            dp[i * cols + j] = del.min(ins).min(sub);
        }
    }

    let mut i = rn;
    let mut j = hn;
    let mut substitutions = 0usize;
    let mut deletions = 0usize;
    let mut insertions = 0usize;

    while i > 0 || j > 0 {
        if i > 0
            && j > 0
            && r[i - 1] == h[j - 1]
            && dp[i * cols + j] == dp[(i - 1) * cols + (j - 1)]
        {
            i -= 1;
            j -= 1;
        } else if i > 0 && j > 0 && dp[i * cols + j] == dp[(i - 1) * cols + (j - 1)] + 1 {
            substitutions += 1;
            i -= 1;
            j -= 1;
        } else if i > 0 && dp[i * cols + j] == dp[(i - 1) * cols + j] + 1 {
            deletions += 1;
            i -= 1;
        } else {
            insertions += 1;
            j = j.saturating_sub(1);
        }
    }

    let cer = (substitutions + deletions + insertions) as f64 / (rn as f64);
    CerMeasurement {
        substitutions,
        deletions,
        insertions,
        reference_units: rn,
        hypothesis_units: hn,
        cer: Some(cer),
        unit_policy,
        normalization_policy,
        empty_reference_policy,
    }
}

/// Ground-truth binary mask comparison metrics (ONLY computed when ground-truth mask exists).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskGroundTruthMetrics {
    pub true_positives: u64,
    pub false_positives: u64,
    pub false_negatives: u64,
    pub true_negatives: u64,
    pub iou: f64,
    pub dice: f64,
    pub precision: f64,
    pub recall: f64,
}

#[must_use]
pub fn compute_mask_ground_truth_metrics(
    predicted: &MaskBuffer,
    ground_truth: &MaskBuffer,
) -> Option<MaskGroundTruthMetrics> {
    if predicted.size() != ground_truth.size() {
        return None;
    }
    let mut tp = 0u64;
    let mut fp = 0u64;
    let mut fn_ = 0u64;
    let mut tn = 0u64;
    for (&p, &g) in predicted.as_bytes().iter().zip(ground_truth.as_bytes()) {
        let pb = p > 0;
        let gb = g > 0;
        match (pb, gb) {
            (true, true) => tp += 1,
            (true, false) => fp += 1,
            (false, true) => fn_ += 1,
            (false, false) => tn += 1,
        }
    }
    let union = tp + fp + fn_;
    let iou = if union == 0 {
        1.0
    } else {
        tp as f64 / union as f64
    };
    let dice_den = 2 * tp + fp + fn_;
    let dice = if dice_den == 0 {
        1.0
    } else {
        (2 * tp) as f64 / dice_den as f64
    };
    let precision = if tp + fp == 0 {
        if fn_ == 0 { 1.0 } else { 0.0 }
    } else {
        tp as f64 / (tp + fp) as f64
    };
    let recall = if tp + fn_ == 0 {
        1.0
    } else {
        tp as f64 / (tp + fn_) as f64
    };
    Some(MaskGroundTruthMetrics {
        true_positives: tp,
        false_positives: fp,
        false_negatives: fn_,
        true_negatives: tn,
        iou,
        dice,
        precision,
        recall,
    })
}

/// Confusion matrix for controlled defect benchmark evaluation (Phase AS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfusionMetrics {
    pub category: String,
    pub tp: usize,
    pub fp: usize,
    pub tn: usize,
    pub fn_count: usize,
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
}

impl ConfusionMetrics {
    #[must_use]
    pub fn from_counts(
        category: impl Into<String>,
        tp: usize,
        fp: usize,
        tn: usize,
        fn_count: usize,
    ) -> Self {
        let precision = if tp + fp == 0 {
            1.0
        } else {
            tp as f64 / (tp + fp) as f64
        };
        let recall = if tp + fn_count == 0 {
            1.0
        } else {
            tp as f64 / (tp + fn_count) as f64
        };
        let f1 = if precision + recall <= 0.0 {
            0.0
        } else {
            2.0 * precision * recall / (precision + recall)
        };
        Self {
            category: category.into(),
            tp,
            fp,
            tn,
            fn_count,
            precision,
            recall,
            f1,
        }
    }
}

/// Connected component summary returned by 4-connected labeling on binary maps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectedComponent {
    pub rect: PixelRect,
    pub pixel_count: u64,
}

/// Labels 4-connected foreground components in a binary slice (`0` = bg, nonzero = fg).
#[must_use]
pub fn find_connected_components(
    binary: &[u8],
    width: u32,
    height: u32,
    min_pixels: u64,
) -> Vec<ConnectedComponent> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || binary.len() < w * h {
        return Vec::new();
    }
    let mut visited = vec![false; w * h];
    let mut stack = Vec::new();
    let mut out = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let start = y * w + x;
            if binary[start] == 0 || visited[start] {
                continue;
            }
            visited[start] = true;
            stack.push((x, y));
            let mut min_x = x;
            let mut max_x = x;
            let mut min_y = y;
            let mut max_y = y;
            let mut count = 0u64;

            while let Some((cx, cy)) = stack.pop() {
                count += 1;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                let neighbors = [
                    (cx > 0).then(|| (cx - 1, cy)),
                    (cx + 1 < w).then(|| (cx + 1, cy)),
                    (cy > 0).then(|| (cx, cy - 1)),
                    (cy + 1 < h).then(|| (cx, cy + 1)),
                ];
                for (nx, ny) in neighbors.into_iter().flatten() {
                    let ni = ny * w + nx;
                    if binary[ni] != 0 && !visited[ni] {
                        visited[ni] = true;
                        stack.push((nx, ny));
                    }
                }
            }

            if count >= min_pixels
                && let Ok(rect) = PixelRect::from_edges(
                    min_x as u32,
                    min_y as u32,
                    (max_x + 1) as u32,
                    (max_y + 1) as u32,
                )
            {
                out.push(ConnectedComponent {
                    rect,
                    pixel_count: count,
                });
            }
        }
    }
    out
}

/// Computes local background RGB mean and luminance variation immediately surrounding `rect`
/// (expanded ring `[rect - margin] \ rect`) so we NEVER average the entire page as background!
#[must_use]
pub fn sample_local_surround_background(
    image: &ImageBuffer,
    rect: PixelRect,
    ring_margin_px: u32,
) -> Option<([u8; 3], f64)> {
    let w = image.width();
    let h = image.height();
    if w == 0 || h == 0 {
        return None;
    }
    let rx0 = rect.x0().min(w);
    let ry0 = rect.y0().min(h);
    let rx1 = rect.x1().min(w);
    let ry1 = rect.y1().min(h);
    if rx1 <= rx0 || ry1 <= ry0 {
        return None;
    }
    let ox0 = rx0.saturating_sub(ring_margin_px);
    let oy0 = ry0.saturating_sub(ring_margin_px);
    let ox1 = rx1.saturating_add(ring_margin_px).min(w);
    let oy1 = ry1.saturating_add(ring_margin_px).min(h);

    let bpp = usize::from(image.format().channels());
    let fmt = image.format();
    let bytes = image.as_bytes();
    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut lumas = Vec::new();

    for y in oy0..oy1 {
        for x in ox0..ox1 {
            let inside = x >= rx0 && x < rx1 && y >= ry0 && y < ry1;
            if inside {
                continue;
            }
            let idx = (y as usize * w as usize + x as usize) * bpp;
            let [r, g, b] = match fmt {
                PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
                    [bytes[idx], bytes[idx + 1], bytes[idx + 2]]
                }
                PixelFormat::Grayscale8 => {
                    let v = bytes[idx];
                    [v, v, v]
                }
            };
            sum_r += f64::from(r);
            sum_g += f64::from(g);
            sum_b += f64::from(b);
            lumas.push(0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b));
        }
    }

    if lumas.is_empty() {
        // Fallback: sample corners of the rect itself if rect covers the whole image.
        return None;
    }
    let n = lumas.len() as f64;
    let mean_rgb = [
        (sum_r / n).round().clamp(0.0, 255.0) as u8,
        (sum_g / n).round().clamp(0.0, 255.0) as u8,
        (sum_b / n).round().clamp(0.0, 255.0) as u8,
    ];
    let mean_luma = lumas.iter().sum::<f64>() / n;
    let var = lumas
        .iter()
        .map(|l| {
            let d = l - mean_luma;
            d * d
        })
        .sum::<f64>()
        / n;
    Some((mean_rgb, var.sqrt()))
}
