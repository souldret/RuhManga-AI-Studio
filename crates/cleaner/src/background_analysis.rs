//! Heuristic background analysis & adaptive cleaning strategy selection.
//!
//! Samples clean unmasked pixels strictly outside a dilated exclusion zone around ALL page text
//! masks (and clamped to `parent_bubble_bbox` when present so character artwork outside a speech
//! bubble does not contaminate bubble background statistics).
//!
//! NOTE: This classifier is explicitly heuristic — NEVER presented as AI-verified ground truth.

use ruhmanga_image::{CropBoundsPolicy, ImageBuffer, MaskBuffer, MaskKind, PixelFormat, PixelRect};

use crate::classical::fit_planar_rgb;
use crate::config::{CleanerConfig, CleaningMode, CleaningStrategy};
use crate::error::CleanerResultError;
use crate::types::{BackgroundAnalysis, BackgroundClass};

/// Analyzes the local background around an authorized mask region and recommends a cleaning strategy.
///
/// - `crop`: source image crop containing the region + surrounding context.
/// - `effective_mask`: binary mask (`255 = clean`) aligned to `crop`.
/// - `all_text_mask_crop`: binary mask of ALL text regions inside `crop` (prevents neighboring-text contamination).
/// - `parent_bubble_local`: optional parent speech-bubble rectangle in `crop`-local coordinates.
pub fn analyze_region_background(
    crop: &ImageBuffer,
    effective_mask: &MaskBuffer,
    all_text_mask_crop: &MaskBuffer,
    parent_bubble_local: Option<PixelRect>,
    config: &CleanerConfig,
) -> CleanerResultError<BackgroundAnalysis> {
    effective_mask.validate_alignment(crop.size())?;
    all_text_mask_crop.validate_alignment(crop.size())?;

    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let bpp = usize::from(crop.format().channels());
    let src = crop.as_bytes();

    // Exclusion zone: dilate ALL text masks by 2 px to exclude anti-aliasing fringes & text halos.
    let halo_exclusion = all_text_mask_crop.dilate(2)?;
    // Sampling ring: dilate active effective mask by 16 px, subtract halo_exclusion.
    let outer_ring = effective_mask.dilate(16)?;

    let excl_bytes = halo_exclusion.as_bytes();
    let outer_bytes = outer_ring.as_bytes();
    let eff_bytes = effective_mask.as_bytes();

    let mask_pixels = eff_bytes.iter().filter(|&&v| v == 255).count() as u64;
    let total_pixels = (w * h).max(1) as u64;
    let mask_coverage_ratio = (mask_pixels as f32) / (total_pixels as f32);

    // Optional bubble constraint (inset by 2 px when bubble is large enough so bubble border lines aren't sampled).
    let bubble_sample_rect = parent_bubble_local.and_then(|r| {
        if r.width() > 8 && r.height() > 8 {
            PixelRect::from_edges(r.x0() + 2, r.y0() + 2, r.x1() - 2, r.y1() - 2).ok()
        } else {
            Some(r)
        }
    });

    let mut samples_rgb: Vec<[u8; 3]> = Vec::new();
    let mut samples_planar: Vec<(f64, f64, [f64; 3])> = Vec::new();
    let mut edge_hits = 0u64;
    let mut grad_sum = 0.0f64;
    let mut screentone_hits = 0u64;
    let mut transparent_hits = 0u64;

    let wf = (w.max(1) as f64) * 0.5;
    let hf = (h.max(1) as f64) * 0.5;

    let mut collect_ring = |restrict_to_bubble: bool| -> usize {
        samples_rgb.clear();
        samples_planar.clear();
        edge_hits = 0;
        grad_sum = 0.0;
        screentone_hits = 0;
        transparent_hits = 0;

        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let idx = row + x;
                if outer_bytes[idx] != 255 || excl_bytes[idx] != 0 || eff_bytes[idx] != 0 {
                    continue;
                }
                if restrict_to_bubble
                    && let Some(b) = bubble_sample_rect
                    && ((x as u32) < b.x0()
                        || (x as u32) >= b.x1()
                        || (y as u32) < b.y0()
                        || (y as u32) >= b.y1())
                {
                    continue;
                }
                let (rgb, alpha) = read_rgba(src, idx, crop.format(), bpp);
                if alpha < 250 {
                    transparent_hits += 1;
                }
                samples_rgb.push(rgb);
                let u = (x as f64 - wf) / wf.max(1.0);
                let v = (y as f64 - hf) / hf.max(1.0);
                samples_planar.push((
                    u,
                    v,
                    [f64::from(rgb[0]), f64::from(rgb[1]), f64::from(rgb[2])],
                ));

                // Local gradient & high-frequency alternating screentone estimate against clean neighbors.
                if x + 1 < w && y + 1 < h && excl_bytes[idx + 1] == 0 && excl_bytes[idx + w] == 0 {
                    let (rx, _) = read_rgba(src, idx + 1, crop.format(), bpp);
                    let (ry, _) = read_rgba(src, idx + w, crop.format(), bpp);
                    let dx = luma(rx) - luma(rgb);
                    let dy = luma(ry) - luma(rgb);
                    let mag = (dx * dx + dy * dy).sqrt();
                    grad_sum += mag;
                    if mag > 24.0 {
                        edge_hits += 1;
                    }
                    // High-frequency dot/screen pattern check (2-px alternating sign change in luma).
                    if x >= 1 && excl_bytes[idx - 1] == 0 {
                        let (lx, _) = read_rgba(src, idx - 1, crop.format(), bpp);
                        let dl = luma(rgb) - luma(lx);
                        let dr = luma(rx) - luma(rgb);
                        if dl.abs() > 18.0 && dr.abs() > 18.0 && dl * dr < 0.0 {
                            screentone_hits += 1;
                        }
                    }
                }
            }
        }
        samples_rgb.len()
    };

    let inside_parent_bubble = bubble_sample_rect.is_some();
    let count_first = collect_ring(inside_parent_bubble);
    // If bubble-constrained ring was too sparse, fall back to unconstrained ring (flagging higher uncertainty).
    if count_first < 24 && inside_parent_bubble {
        collect_ring(false);
    }
    drop(collect_ring);

    let sample_count = samples_rgb.len() as u64;
    if sample_count < 20 {
        return Ok(BackgroundAnalysis {
            background_class: BackgroundClass::Unknown,
            sample_count,
            median_rgb: [255, 255, 255],
            mean_rgb: [255.0, 255.0, 255.0],
            color_std_dev: 0.0,
            luminance_std_dev: 0.0,
            gradient_fit_rmse: 999.0,
            gradient_span: 0.0,
            edge_density: 0.0,
            mean_gradient_magnitude: 0.0,
            screentone_score: 0.0,
            transparent_ratio: 0.0,
            mask_coverage_ratio,
            inside_parent_bubble,
            uncertainty: 1.0,
            recommended_strategy: select_strategy_for_mode(
                BackgroundClass::Unknown,
                mask_pixels,
                config,
            )
            .0,
            reason: format!("insufficient clean unmasked background samples ({sample_count} < 20)"),
        });
    }

    let transparent_ratio = (transparent_hits as f32) / (sample_count as f32);
    let edge_density = (edge_hits as f32) / (sample_count as f32);
    let mean_gradient_magnitude = (grad_sum / (sample_count as f64)) as f32;
    let screentone_score = (screentone_hits as f32) / (sample_count as f32);

    // Robust per-channel median & MAD-derived standard deviation (immune to stray outline pixels).
    let mut ch_vals = [
        Vec::with_capacity(samples_rgb.len()),
        Vec::with_capacity(samples_rgb.len()),
        Vec::with_capacity(samples_rgb.len()),
    ];
    let mut sum = [0.0f64; 3];
    let mut lumas = Vec::with_capacity(samples_rgb.len());
    for rgb in &samples_rgb {
        for c in 0..3 {
            ch_vals[c].push(rgb[c]);
            sum[c] += f64::from(rgb[c]);
        }
        lumas.push(luma(*rgb));
    }
    let mean_rgb = [
        (sum[0] / sample_count as f64) as f32,
        (sum[1] / sample_count as f64) as f32,
        (sum[2] / sample_count as f64) as f32,
    ];

    let mut median_rgb = [0u8; 3];
    let mut robust_std_sum = 0.0f32;
    for c in 0..3 {
        ch_vals[c].sort_unstable();
        let med = ch_vals[c][ch_vals[c].len() / 2];
        median_rgb[c] = med;
        let mut devs: Vec<u8> = ch_vals[c].iter().map(|&v| v.abs_diff(med)).collect();
        devs.sort_unstable();
        let mad = f32::from(devs[devs.len() / 2]);
        // Combine MAD-based robust spread with 85th-percentile spread so non-uniform regions aren't fooled.
        let p85 = f32::from(devs[(devs.len() * 85) / 100]);
        robust_std_sum += (mad * 1.4826).max(p85 * 0.75);
    }
    let color_std_dev = robust_std_sum / 3.0;

    let mean_luma = lumas.iter().sum::<f64>() / (lumas.len() as f64);
    let luma_var = lumas
        .iter()
        .map(|&l| (l - mean_luma) * (l - mean_luma))
        .sum::<f64>()
        / (lumas.len() as f64);
    let luminance_std_dev = luma_var.sqrt() as f32;

    // 2D planar gradient fit to separate smooth gradients from flat solids and complex artwork.
    let (gradient_fit_rmse, gradient_span) =
        if let Some((coeffs, rmse)) = fit_planar_rgb(&samples_planar) {
            // Spatial RGB span across u, v in [-1, 1]: 2*(|b| + |c|)
            let mut max_span = 0.0f64;
            for ch in coeffs {
                let span = 2.0 * (ch[1].abs() + ch[2].abs());
                if span > max_span {
                    max_span = span;
                }
            }
            (rmse, max_span as f32)
        } else {
            (999.0, 0.0)
        };

    // Heuristic classification calibrated for manga/manhwa/system windows.
    let (background_class, uncertainty) = classify_background(
        median_rgb,
        color_std_dev,
        luminance_std_dev,
        gradient_fit_rmse,
        gradient_span,
        edge_density,
        mean_gradient_magnitude,
        screentone_score,
        transparent_ratio,
        sample_count,
        inside_parent_bubble,
    );

    let (recommended_strategy, reason) =
        select_strategy_for_mode(background_class, mask_pixels, config);

    Ok(BackgroundAnalysis {
        background_class,
        sample_count,
        median_rgb,
        mean_rgb,
        color_std_dev,
        luminance_std_dev,
        gradient_fit_rmse,
        gradient_span,
        edge_density,
        mean_gradient_magnitude,
        screentone_score,
        transparent_ratio,
        mask_coverage_ratio,
        inside_parent_bubble,
        uncertainty,
        recommended_strategy,
        reason,
    })
}

#[allow(clippy::too_many_arguments)]
fn classify_background(
    median_rgb: [u8; 3],
    color_std_dev: f32,
    luminance_std_dev: f32,
    gradient_fit_rmse: f32,
    gradient_span: f32,
    edge_density: f32,
    mean_gradient_magnitude: f32,
    screentone_score: f32,
    transparent_ratio: f32,
    sample_count: u64,
    inside_parent_bubble: bool,
) -> (BackgroundClass, f32) {
    if transparent_ratio > 0.15 {
        return (BackgroundClass::Transparent, 0.45);
    }

    let r = median_rgb[0];
    let g = median_rgb[1];
    let b = median_rgb[2];
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let chroma = max_c - min_c;

    // 1a. Fast-path flat white speech bubble (tolerates mild WebP/JPEG ringing inside parent bubble
    // while strictly rejecting dark bubbles, gradients, screentones, and outside-bubble artwork).
    if inside_parent_bubble
        && min_c >= 238
        && chroma <= 14
        && color_std_dev <= 11.0
        && edge_density <= 0.08
        && screentone_score <= 0.05
        && sample_count >= 32
    {
        let unc = (color_std_dev / 16.0).clamp(0.02, 0.35);
        return (BackgroundClass::WhiteSolid, unc);
    }

    // 1b. Reliable Solid Background (white, off-white, black, gray, or colored bubble / system panel).
    if color_std_dev <= 6.5
        && luminance_std_dev <= 8.5
        && edge_density <= 0.04
        && mean_gradient_magnitude <= 5.5
        && sample_count >= 32
    {
        let cls = if min_c >= 228 && chroma <= 18 {
            BackgroundClass::WhiteSolid
        } else if max_c <= 36 && chroma <= 18 {
            BackgroundClass::BlackSolid
        } else {
            BackgroundClass::ColoredSolid
        };
        let unc = (color_std_dev / 12.0).clamp(0.02, 0.35);
        return (cls, unc);
    }

    // 2. Smooth Linear Gradient (system windows, manhwa tinted bubbles, sky bands).
    if gradient_span >= 12.0
        && gradient_fit_rmse <= 7.5
        && edge_density <= 0.06
        && screentone_score <= 0.04
        && sample_count >= 40
    {
        let unc = (gradient_fit_rmse / 12.0).clamp(0.05, 0.45);
        return (BackgroundClass::SmoothGradient, unc);
    }

    // 3. Screentone (manga halftone dots / hatching).
    if screentone_score >= 0.14 {
        return (BackgroundClass::Screentone, 0.35);
    }

    // 4. Line Art (strong crisp edges on mostly uniform light/dark background).
    if edge_density >= 0.12 && color_std_dev <= 48.0 {
        return (BackgroundClass::LineArt, 0.35);
    }

    // 5. Mildly textured background vs full ComplexArtwork.
    if color_std_dev <= 16.0
        && luminance_std_dev <= 18.0
        && edge_density <= 0.08
        && mean_gradient_magnitude <= 12.0
    {
        return (BackgroundClass::SimpleTexture, 0.40);
    }

    (BackgroundClass::ComplexArtwork, 0.30)
}

/// Maps `BackgroundClass` + active `CleaningMode` + mask area to a concrete `CleaningStrategy`
/// and human-readable justification string.
#[must_use]
pub fn select_strategy_for_mode(
    bg: BackgroundClass,
    mask_pixels: u64,
    config: &CleanerConfig,
) -> (CleaningStrategy, String) {
    match config.mode {
        CleaningMode::AiOnly => (
            CleaningStrategy::LaMaAi,
            format!("mode=ai_only forces LaMaAI for authorized region (background={bg:?})"),
        ),
        CleaningMode::ClassicalOnly => match bg {
            BackgroundClass::WhiteSolid
            | BackgroundClass::BlackSolid
            | BackgroundClass::ColoredSolid => (
                CleaningStrategy::SolidFill,
                format!("mode=classical_only selected SolidFill for low-variance {bg:?}"),
            ),
            BackgroundClass::SmoothGradient if config.enable_gradient_reconstruction => (
                CleaningStrategy::GradientReconstruction,
                "mode=classical_only selected GradientReconstruction for smooth planar gradient"
                    .to_owned(),
            ),
            BackgroundClass::SimpleTexture | BackgroundClass::SmoothGradient => (
                CleaningStrategy::ClassicalInpainting,
                format!("mode=classical_only selected ClassicalInpainting for {bg:?}"),
            ),
            _ => (
                CleaningStrategy::ManualReview,
                format!(
                    "mode=classical_only cannot reliably reconstruct {bg:?} without AI inpainting; flagged for ManualReview"
                ),
            ),
        },
        CleaningMode::Auto | CleaningMode::PreserveFreeText => match bg {
            BackgroundClass::WhiteSolid
            | BackgroundClass::BlackSolid
            | BackgroundClass::ColoredSolid => (
                CleaningStrategy::SolidFill,
                format!("low background variance and sufficient clean ring samples ({bg:?})"),
            ),
            BackgroundClass::SmoothGradient => {
                if config.enable_gradient_reconstruction {
                    (
                        CleaningStrategy::GradientReconstruction,
                        "smooth planar gradient with low linear fit RMSE".to_owned(),
                    )
                } else {
                    (
                        CleaningStrategy::LaMaAi,
                        "smooth gradient detected; gradient reconstruction disabled -> LaMaAI"
                            .to_owned(),
                    )
                }
            }
            BackgroundClass::SimpleTexture => {
                if config.enable_classical_inpainting
                    && mask_pixels <= config.classical_max_mask_pixels
                {
                    (
                        CleaningStrategy::ClassicalInpainting,
                        format!(
                            "small mask ({mask_pixels} px <= {} limit) on simple low-edge texture",
                            config.classical_max_mask_pixels
                        ),
                    )
                } else {
                    (
                        CleaningStrategy::LaMaAi,
                        format!(
                            "simple texture mask ({mask_pixels} px) exceeds classical size cap -> LaMaAI"
                        ),
                    )
                }
            }
            BackgroundClass::LineArt
            | BackgroundClass::Screentone
            | BackgroundClass::ComplexArtwork => (
                CleaningStrategy::LaMaAi,
                format!("complex/textured background ({bg:?}) requires LaMaAI reconstruction"),
            ),
            BackgroundClass::Transparent => (
                CleaningStrategy::LaMaAi,
                "transparent/alpha overlay background routed to LaMaAI with source alpha preservation"
                    .to_owned(),
            ),
            BackgroundClass::Unknown => (
                CleaningStrategy::LaMaAi,
                "insufficient clean ring samples for classical assumption -> conservative LaMaAI"
                    .to_owned(),
            ),
        },
    }
}

/// Computes a bounded context-aware crop rectangle around `mask_rect` within `page_size`.
pub fn compute_context_crop(
    mask_rect: PixelRect,
    page_size: ruhmanga_image::ImageSize,
    padding_px: u32,
) -> CleanerResultError<PixelRect> {
    let x0 = mask_rect.x0().saturating_sub(padding_px);
    let y0 = mask_rect.y0().saturating_sub(padding_px);
    let x1 = mask_rect
        .x1()
        .saturating_add(padding_px)
        .min(page_size.width());
    let y1 = mask_rect
        .y1()
        .saturating_add(padding_px)
        .min(page_size.height());
    Ok(PixelRect::from_edges(x0, y0, x1, y1)?)
}

/// Extracts a clean exclusion mask (`dilate(all_text_crop, 1)`) aligned to `crop_rect`.
pub fn build_crop_exclusion_mask(
    all_text_mask_page: &MaskBuffer,
    crop_rect: PixelRect,
) -> CleanerResultError<MaskBuffer> {
    let cropped = all_text_mask_page.crop(crop_rect, CropBoundsPolicy::Strict)?;
    Ok(cropped.dilate(1)?)
}

/// Helper to build a single-region binary mask aligned to `crop_rect` from a local mask at `mask_rect`.
pub fn project_local_mask_to_crop(
    mask_rect: PixelRect,
    local_mask: &MaskBuffer,
    crop_rect: PixelRect,
) -> CleanerResultError<MaskBuffer> {
    let cw = crop_rect.width() as usize;
    let ch = crop_rect.height() as usize;
    let mut out = vec![0u8; cw * ch];
    let lw = local_mask.width() as usize;
    let lbytes = local_mask.as_bytes();

    let ix0 = mask_rect.x0().max(crop_rect.x0());
    let iy0 = mask_rect.y0().max(crop_rect.y0());
    let ix1 = mask_rect.x1().min(crop_rect.x1());
    let iy1 = mask_rect.y1().min(crop_rect.y1());

    if ix1 > ix0 && iy1 > iy0 {
        for gy in iy0..iy1 {
            let cy = (gy - crop_rect.y0()) as usize;
            let ly = (gy - mask_rect.y0()) as usize;
            for gx in ix0..ix1 {
                let cx = (gx - crop_rect.x0()) as usize;
                let lx = (gx - mask_rect.x0()) as usize;
                if lbytes[ly * lw + lx] == 255 {
                    out[cy * cw + cx] = 255;
                }
            }
        }
    }

    Ok(MaskBuffer::from_raw(
        ruhmanga_image::ImageSize::new(crop_rect.width(), crop_rect.height())?,
        MaskKind::Binary,
        out,
    )?)
}

fn read_rgba(src: &[u8], idx: usize, fmt: PixelFormat, bpp: usize) -> ([u8; 3], u8) {
    let base = idx * bpp;
    match fmt {
        PixelFormat::Rgb8 => ([src[base], src[base + 1], src[base + 2]], 255),
        PixelFormat::Rgba8 => ([src[base], src[base + 1], src[base + 2]], src[base + 3]),
        PixelFormat::Grayscale8 => {
            let v = src[base];
            ([v, v, v], 255)
        }
    }
}

fn luma(rgb: [u8; 3]) -> f64 {
    0.299 * f64::from(rgb[0]) + 0.587 * f64::from(rgb[1]) + 0.114 * f64::from(rgb[2])
}
