//! Measured image quality validation (PSNR, windowed SSIM, text-region and high-edge metrics,
//! lossless pixel equality, alpha/format verification).
//!
//! PSNR/SSIM are engineering metrics; they do not guarantee perceived visual quality or
//! Turkish text readability. Text-region metrics are evaluated separately from the full page.

use ruhmanga_image::{ImageBuffer, ImageFormat, PixelFormat, PixelRect};

use crate::config::OutputImageFormat;
use crate::types::ImageQualityReport;

pub const QUALITY_SSIM_WINDOW: u32 = 8;

/// Default review thresholds for lossy outputs (engineering heuristics, not hard truth).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityThresholds {
    pub full_psnr_min_db: f64,
    pub full_ssim_min: f64,
    pub text_region_psnr_min_db: f64,
    pub text_region_ssim_min: f64,
    pub high_edge_ssim_min: f64,
}

impl Default for QualityThresholds {
    fn default() -> Self {
        Self {
            full_psnr_min_db: 30.0,
            full_ssim_min: 0.92,
            text_region_psnr_min_db: 26.0,
            text_region_ssim_min: 0.88,
            high_edge_ssim_min: 0.82,
        }
    }
}

enum RgbSource<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
}

impl RgbSource<'_> {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Borrowed(b) => b,
            Self::Owned(v) => v.as_slice(),
        }
    }
}

fn rgb_source(buffer: &ImageBuffer, background: [u8; 3]) -> RgbSource<'_> {
    match buffer.format() {
        PixelFormat::Rgb8 => RgbSource::Borrowed(buffer.as_bytes()),
        PixelFormat::Grayscale8 => {
            let mut out = Vec::with_capacity(buffer.as_bytes().len() * 3);
            for &g in buffer.as_bytes() {
                out.extend_from_slice(&[g, g, g]);
            }
            RgbSource::Owned(out)
        }
        PixelFormat::Rgba8 => {
            let bytes = buffer.as_bytes();
            let count = bytes.len() / 4;
            let mut out = Vec::with_capacity(count * 3);
            for px in bytes.as_chunks::<4>().0 {
                let a = f64::from(px[3]) / 255.0;
                let inv = 1.0 - a;
                let r = (f64::from(px[0]) * a + f64::from(background[0]) * inv).round();
                let g = (f64::from(px[1]) * a + f64::from(background[1]) * inv).round();
                let b = (f64::from(px[2]) * a + f64::from(background[2]) * inv).round();
                out.push(r.clamp(0.0, 255.0) as u8);
                out.push(g.clamp(0.0, 255.0) as u8);
                out.push(b.clamp(0.0, 255.0) as u8);
            }
            RgbSource::Owned(out)
        }
    }
}

#[inline]
fn luma_at(rgb: &[u8], width: u32, x: u32, y: u32) -> f64 {
    let idx = ((y as usize) * (width as usize) + (x as usize)) * 3;
    match rgb.get(idx..idx + 3) {
        Some(px) => 0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2]),
        None => 0.0,
    }
}

#[inline]
fn pixel_rgb(rgb: &[u8], width: u32, x: u32, y: u32) -> (u8, u8, u8) {
    let idx = ((y as usize) * (width as usize) + (x as usize)) * 3;
    match rgb.get(idx..idx + 3) {
        Some(px) => (px[0], px[1], px[2]),
        None => (0, 0, 0),
    }
}

fn compute_full_metrics(orig: &[u8], dec: &[u8], width: u32, height: u32) -> (f64, f64, u8) {
    let mut sum_sq = 0.0f64;
    let mut max_diff = 0u8;
    let mut samples = 0u64;
    for (a, b) in orig.as_chunks::<3>().0.iter().zip(dec.as_chunks::<3>().0) {
        for ch in 0..3 {
            let d = i16::from(a[ch]) - i16::from(b[ch]);
            let ad = d.unsigned_abs() as u8;
            if ad > max_diff {
                max_diff = ad;
            }
            let df = f64::from(d);
            sum_sq += df * df;
            samples += 1;
        }
    }
    let psnr = if samples == 0 {
        0.0
    } else {
        let mse = sum_sq / (samples as f64);
        if mse <= f64::EPSILON {
            100.0
        } else {
            (10.0 * (255.0f64 * 255.0 / mse).log10()).min(100.0)
        }
    };
    let ssim = ssim_region(orig, dec, width, 0, 0, width, height);
    (psnr, ssim, max_diff)
}

/// Computes mean SSIM over non-overlapping `8x8` luma windows clipped to `[rx0, rx1) x [ry0, ry1)`.
fn ssim_region(orig: &[u8], dec: &[u8], width: u32, rx0: u32, ry0: u32, rx1: u32, ry1: u32) -> f64 {
    if rx1 <= rx0 || ry1 <= ry0 {
        return 0.0;
    }
    let c1 = 6.5025f64;
    let c2 = 58.5225f64;
    let mut weighted_sum = 0.0f64;
    let mut total_weight = 0.0f64;
    let mut y = ry0;
    while y < ry1 {
        let wy = (y + QUALITY_SSIM_WINDOW).min(ry1) - y;
        let mut x = rx0;
        while x < rx1 {
            let wx = (x + QUALITY_SSIM_WINDOW).min(rx1) - x;
            let mut sum_x = 0.0;
            let mut sum_y = 0.0;
            let mut sum_xx = 0.0;
            let mut sum_yy = 0.0;
            let mut sum_xy = 0.0;
            let n = f64::from(wx * wy);
            for py in y..y + wy {
                for px in x..x + wx {
                    let a = luma_at(orig, width, px, py);
                    let b = luma_at(dec, width, px, py);
                    sum_x += a;
                    sum_y += b;
                    sum_xx += a * a;
                    sum_yy += b * b;
                    sum_xy += a * b;
                }
            }
            let mean_x = sum_x / n;
            let mean_y = sum_y / n;
            let var_x = (sum_xx / n - mean_x * mean_x).max(0.0);
            let var_y = (sum_yy / n - mean_y * mean_y).max(0.0);
            let cov = sum_xy / n - mean_x * mean_y;
            let numerator = (2.0 * mean_x * mean_y + c1) * (2.0 * cov + c2);
            let denominator = (mean_x * mean_x + mean_y * mean_y + c1) * (var_x + var_y + c2);
            let ssim = if denominator.abs() < f64::EPSILON {
                1.0
            } else {
                numerator / denominator
            };
            weighted_sum += ssim.clamp(-1.0, 1.0) * n;
            total_weight += n;
            x += QUALITY_SSIM_WINDOW;
        }
        y += QUALITY_SSIM_WINDOW;
    }
    if total_weight <= 0.0 {
        0.0
    } else {
        weighted_sum / total_weight
    }
}

fn compute_rect_metrics(
    orig: &[u8],
    dec: &[u8],
    width: u32,
    height: u32,
    rects: &[PixelRect],
) -> (Option<f64>, Option<f64>, usize) {
    let mut psnr_sum_sq = 0.0f64;
    let mut psnr_samples = 0u64;
    let mut ssim_weighted = 0.0f64;
    let mut ssim_weight = 0.0f64;
    let mut used_rects = 0usize;
    for rect in rects {
        let x0 = rect.x0().min(width);
        let y0 = rect.y0().min(height);
        let x1 = rect.x1().min(width);
        let y1 = rect.y1().min(height);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        used_rects += 1;
        for y in y0..y1 {
            for x in x0..x1 {
                let (a_r, a_g, a_b) = pixel_rgb(orig, width, x, y);
                let (b_r, b_g, b_b) = pixel_rgb(dec, width, x, y);
                let d_r = f64::from(i16::from(a_r) - i16::from(b_r));
                let d_g = f64::from(i16::from(a_g) - i16::from(b_g));
                let d_b = f64::from(i16::from(a_b) - i16::from(b_b));
                psnr_sum_sq += d_r * d_r + d_g * d_g + d_b * d_b;
                psnr_samples += 3;
            }
        }
        let region_ssim = ssim_region(orig, dec, width, x0, y0, x1, y1);
        let area = f64::from((x1 - x0) * (y1 - y0));
        ssim_weighted += region_ssim * area;
        ssim_weight += area;
    }
    let psnr = if psnr_samples == 0 {
        None
    } else {
        let mse = psnr_sum_sq / (psnr_samples as f64);
        Some(if mse <= f64::EPSILON {
            100.0
        } else {
            (10.0 * (255.0f64 * 255.0 / mse).log10()).min(100.0)
        })
    };
    let ssim = if ssim_weight <= 0.0 {
        None
    } else {
        Some(ssim_weighted / ssim_weight)
    };
    (psnr, ssim, used_rects)
}

fn compute_high_edge_metrics(
    orig: &[u8],
    dec: &[u8],
    width: u32,
    height: u32,
) -> (Option<f64>, Option<f64>) {
    if width < 3 || height < 3 {
        return (None, None);
    }
    let mut sum_sq = 0.0f64;
    let mut samples = 0u64;
    let mut ssim_weighted = 0.0f64;
    let mut ssim_weight = 0.0f64;

    for y in 0..height {
        for x in 0..width {
            let gx = if x + 1 < width {
                (luma_at(orig, width, x + 1, y) - luma_at(orig, width, x, y)).abs()
            } else {
                0.0
            };
            let gy = if y + 1 < height {
                (luma_at(orig, width, x, y + 1) - luma_at(orig, width, x, y)).abs()
            } else {
                0.0
            };
            if gx + gy >= 32.0 {
                let (a_r, a_g, a_b) = pixel_rgb(orig, width, x, y);
                let (b_r, b_g, b_b) = pixel_rgb(dec, width, x, y);
                let d_r = f64::from(i16::from(a_r) - i16::from(b_r));
                let d_g = f64::from(i16::from(a_g) - i16::from(b_g));
                let d_b = f64::from(i16::from(a_b) - i16::from(b_b));
                sum_sq += d_r * d_r + d_g * d_g + d_b * d_b;
                samples += 3;
            }
        }
    }

    let block = QUALITY_SSIM_WINDOW;
    let mut by = 0;
    while by < height {
        let wy = (by + block).min(height) - by;
        let mut bx = 0;
        while bx < width {
            let wx = (bx + block).min(width) - bx;
            let mut edge_energy = 0.0;
            for py in by..by + wy {
                for px in bx..bx + wx {
                    let gx = if px + 1 < width {
                        (luma_at(orig, width, px + 1, py) - luma_at(orig, width, px, py)).abs()
                    } else {
                        0.0
                    };
                    let gy = if py + 1 < height {
                        (luma_at(orig, width, px, py + 1) - luma_at(orig, width, px, py)).abs()
                    } else {
                        0.0
                    };
                    edge_energy += gx + gy;
                }
            }
            let pixel_count = f64::from(wx * wy);
            if edge_energy / pixel_count >= 16.0 {
                let s = ssim_region(orig, dec, width, bx, by, bx + wx, by + wy);
                ssim_weighted += s * pixel_count;
                ssim_weight += pixel_count;
            }
            bx += block;
        }
        by += block;
    }

    let psnr = if samples == 0 {
        None
    } else {
        let mse = sum_sq / (samples as f64);
        Some(if mse <= f64::EPSILON {
            100.0
        } else {
            (10.0 * (255.0f64 * 255.0 / mse).log10()).min(100.0)
        })
    };
    let ssim = if ssim_weight <= 0.0 {
        None
    } else {
        Some(ssim_weighted / ssim_weight)
    };
    (psnr, ssim)
}

fn lossless_pixel_comparison(
    original: &ImageBuffer,
    decoded: &ImageBuffer,
) -> (bool, Option<bool>) {
    if original.width() != decoded.width() || original.height() != decoded.height() {
        return (false, None);
    }
    let ow = original.width();
    let oh = original.height();
    let total = (ow as usize) * (oh as usize);

    match (original.format(), decoded.format()) {
        (PixelFormat::Rgba8, PixelFormat::Rgba8) => {
            let a = original.as_bytes();
            let b = decoded.as_bytes();
            let mut exact = true;
            let mut transparent_rgb_same = true;
            for i in 0..total {
                let o = i * 4;
                let Some(opa) = a.get(o..o + 4) else {
                    return (false, None);
                };
                let Some(dpa) = b.get(o..o + 4) else {
                    return (false, None);
                };
                if opa[3] != dpa[3] {
                    exact = false;
                }
                if opa[3] == 0 && dpa[3] == 0 {
                    if opa[0..3] != dpa[0..3] {
                        transparent_rgb_same = false;
                    }
                } else if opa != dpa {
                    exact = false;
                }
            }
            (exact, Some(transparent_rgb_same))
        }
        (PixelFormat::Rgb8, PixelFormat::Rgb8) => (original.as_bytes() == decoded.as_bytes(), None),
        (PixelFormat::Grayscale8, PixelFormat::Grayscale8) => {
            (original.as_bytes() == decoded.as_bytes(), None)
        }
        _ => {
            // Cross-format lossless promotion (e.g. Grayscale8 -> Rgb8 for WebP): compare RGBA values.
            let o = rgb_source(original, [0, 0, 0]);
            let d = rgb_source(decoded, [0, 0, 0]);
            let exact = o.as_slice() == d.as_slice();
            let (alpha_ok, transparent) = match (original.format(), decoded.format()) {
                (PixelFormat::Rgba8, PixelFormat::Rgba8) => {
                    let ok = original
                        .as_bytes()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(decoded.as_bytes().as_chunks::<4>().0)
                        .all(|(x, y)| x[3] == y[3]);
                    (ok, None)
                }
                _ => (true, None),
            };
            (exact && alpha_ok, transparent)
        }
    }
}

fn alpha_preserved(original: &ImageBuffer, decoded: &ImageBuffer) -> bool {
    if original.width() != decoded.width() || original.height() != decoded.height() {
        return false;
    }
    match (original.format(), decoded.format()) {
        (PixelFormat::Rgba8, PixelFormat::Rgba8) => original
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(decoded.as_bytes().as_chunks::<4>().0)
            .all(|(a, b)| a[3] == b[3]),
        (PixelFormat::Rgba8, _) | (_, PixelFormat::Rgba8) => false,
        _ => true,
    }
}

/// Evaluates decoded output quality against the pre-encode buffer.
pub fn evaluate_quality(
    original: &ImageBuffer,
    decoded: &ImageBuffer,
    expected_format: OutputImageFormat,
    verified_format: ImageFormat,
    lossless: bool,
    text_regions: &[PixelRect],
    thresholds: &QualityThresholds,
) -> ImageQualityReport {
    let expected_label = expected_format.format_label().to_owned();
    let verified_label = verified_format.as_str().to_owned();
    let format_matches = matches!(
        (expected_format, verified_format),
        (OutputImageFormat::Webp, ImageFormat::Webp)
            | (OutputImageFormat::Png, ImageFormat::Png)
            | (OutputImageFormat::Jpeg, ImageFormat::Jpeg)
    );
    let dimensions_preserved =
        original.width() == decoded.width() && original.height() == decoded.height();
    let alpha_ok = alpha_preserved(original, decoded);

    let mut warnings = Vec::new();
    let mut requires_review = false;
    if !format_matches {
        warnings.push(format!(
            "encoded container format `{verified_label}` does not match requested `{expected_label}`"
        ));
        requires_review = true;
    }
    if !dimensions_preserved {
        warnings.push("decoded output dimensions differ from pre-encode dimensions".to_owned());
        requires_review = true;
        return ImageQualityReport {
            expected_format: expected_label,
            verified_format: verified_label,
            format_matches,
            dimensions_preserved,
            alpha_preserved: alpha_ok,
            lossless_exact: lossless.then_some(false),
            fully_transparent_rgb_preserved: None,
            full_psnr_db: 0.0,
            full_ssim: 0.0,
            text_region_psnr_db: None,
            text_region_ssim: None,
            high_edge_psnr_db: None,
            high_edge_ssim: None,
            max_abs_channel_diff: 255,
            text_region_count: text_regions.len(),
            warnings,
            requires_review,
            metric_notes: vec![
                "PSNR and SSIM are engineering metrics; they do not guarantee perceived visual quality or text readability.".to_owned(),
            ],
        };
    }

    let (mut lossless_exact, mut transparent_rgb) = (None, None);
    if lossless {
        let (exact, transparent) = lossless_pixel_comparison(original, decoded);
        lossless_exact = Some(exact);
        transparent_rgb = transparent;
        if !exact {
            warnings.push("lossless pixel equality verification failed".to_owned());
            requires_review = true;
        }
    }
    if !alpha_ok {
        warnings.push("alpha channel values changed during encoding".to_owned());
        requires_review = true;
    }

    let orig_rgb = rgb_source(original, [255, 255, 255]);
    let dec_rgb = rgb_source(decoded, [255, 255, 255]);
    let (full_psnr, full_ssim, max_diff) = compute_full_metrics(
        orig_rgb.as_slice(),
        dec_rgb.as_slice(),
        original.width(),
        original.height(),
    );
    let (text_psnr, text_ssim, text_rects_used) = compute_rect_metrics(
        orig_rgb.as_slice(),
        dec_rgb.as_slice(),
        original.width(),
        original.height(),
        text_regions,
    );
    let (edge_psnr, edge_ssim) = compute_high_edge_metrics(
        orig_rgb.as_slice(),
        dec_rgb.as_slice(),
        original.width(),
        original.height(),
    );

    if !lossless {
        if full_ssim < thresholds.full_ssim_min || full_psnr < thresholds.full_psnr_min_db {
            warnings.push(format!(
                "full-page quality below review threshold (SSIM {:.4}, PSNR {:.2} dB)",
                full_ssim, full_psnr
            ));
            requires_review = true;
        }
        if let Some(ts) = text_ssim
            && ts < thresholds.text_region_ssim_min
        {
            warnings.push(format!(
                "text-region quality below threshold (SSIM {:.4} < {:.2})",
                ts, thresholds.text_region_ssim_min
            ));
            requires_review = true;
        }
        if let Some(tp) = text_psnr
            && tp < thresholds.text_region_psnr_min_db
        {
            warnings.push(format!(
                "text-region PSNR below threshold ({:.2} dB < {:.2} dB)",
                tp, thresholds.text_region_psnr_min_db
            ));
            requires_review = true;
        }
        if let Some(es) = edge_ssim
            && es < thresholds.high_edge_ssim_min
        {
            warnings.push(format!(
                "high-edge-density artwork SSIM below threshold ({:.4} < {:.2})",
                es, thresholds.high_edge_ssim_min
            ));
            requires_review = true;
        }
        if text_rects_used == 0 {
            warnings.push(
                "no protected text regions were available; full-page metrics cannot guarantee text readability"
                    .to_owned(),
            );
        }
    }

    ImageQualityReport {
        expected_format: expected_label,
        verified_format: verified_label,
        format_matches,
        dimensions_preserved,
        alpha_preserved: alpha_ok,
        lossless_exact,
        fully_transparent_rgb_preserved: transparent_rgb,
        full_psnr_db: full_psnr,
        full_ssim,
        text_region_psnr_db: text_psnr,
        text_region_ssim: text_ssim,
        high_edge_psnr_db: edge_psnr,
        high_edge_ssim: edge_ssim,
        max_abs_channel_diff: max_diff,
        text_region_count: text_rects_used,
        warnings,
        requires_review,
        metric_notes: vec![
            "PSNR and SSIM are engineering metrics; they do not guarantee perceived visual quality or Turkish text readability."
                .to_owned(),
            format!(
                "SSIM is computed over non-overlapping {}x{} luma windows; text-region metrics evaluate protected text rectangles separately.",
                QUALITY_SSIM_WINDOW, QUALITY_SSIM_WINDOW
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::{ImageSize, generate_deterministic_pattern};

    #[test]
    fn identical_images_report_exact_metrics() -> Result<(), Box<dyn std::error::Error>> {
        let img = generate_deterministic_pattern(ImageSize::new(64, 64)?, PixelFormat::Rgb8)?;
        let report = evaluate_quality(
            &img,
            &img,
            OutputImageFormat::Png,
            ImageFormat::Png,
            true,
            &[PixelRect::from_xywh(4, 4, 16, 16)?],
            &QualityThresholds::default(),
        );
        assert!(report.format_matches);
        assert!(report.dimensions_preserved);
        assert_eq!(report.lossless_exact, Some(true));
        assert!((report.full_ssim - 1.0).abs() < 1e-9);
        assert!(report.full_psnr_db >= 99.0);
        assert!(!report.requires_review);
        Ok(())
    }

    #[test]
    fn perturbed_image_reports_lower_ssim_and_diff() -> Result<(), Box<dyn std::error::Error>> {
        let img = generate_deterministic_pattern(ImageSize::new(64, 64)?, PixelFormat::Rgb8)?;
        let mut other = img.clone();
        for b in other.as_bytes_mut() {
            *b = b.saturating_add(12);
        }
        let report = evaluate_quality(
            &img,
            &other,
            OutputImageFormat::Webp,
            ImageFormat::Webp,
            false,
            &[],
            &QualityThresholds::default(),
        );
        assert!(report.full_ssim < 0.999);
        assert!(report.max_abs_channel_diff <= 12);
        assert!(report.text_region_ssim.is_none());
        assert!(report.requires_review);
        Ok(())
    }

    #[test]
    fn format_mismatch_is_flagged() -> Result<(), Box<dyn std::error::Error>> {
        let img = generate_deterministic_pattern(ImageSize::new(16, 16)?, PixelFormat::Rgb8)?;
        let report = evaluate_quality(
            &img,
            &img,
            OutputImageFormat::Webp,
            ImageFormat::Png,
            false,
            &[],
            &QualityThresholds::default(),
        );
        assert!(!report.format_matches);
        assert!(report.warnings.iter().any(|w| w.contains("does not match")));
        Ok(())
    }
}
