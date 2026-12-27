//! Model-free classical cleaning algorithms:
//! 1. `solid_fill_region`: robust sampled background color fill (never blind RGB 255,255,255).
//! 2. `gradient_reconstruct_region`: ordinary least-squares 2D planar linear gradient reconstruction
//!    `c(x, y) = a + b*x + c*y` per RGB channel from clean unmasked ring samples.
//! 3. `classical_inpaint_region`: deterministic **Boundary-Seeded Iterative Harmonic Diffusion**
//!    (explicitly named — NOT claimed to be OpenCV Telea or Navier-Stokes).
//!
//! Every function operates strictly inside `effective_mask == 255` and preserves all outside pixels
//! bit-for-bit, including RGBA alpha channels.

use std::sync::atomic::{AtomicBool, Ordering};

use ruhmanga_image::{ImageBuffer, MaskBuffer, PixelFormat};

use crate::error::{CleanerError, CleanerResultError};

/// Result of a planar linear gradient reconstruction, carrying fit residual RMSE for QC.
#[derive(Debug, Clone)]
pub struct GradientReconstructionOutput {
    pub crop: ImageBuffer,
    pub residual_rmse: f32,
}

/// Fills strictly pixels where `effective_mask == 255` with `fill_rgb` inside `crop`.
/// Outside-mask pixels and all alpha values remain bit-for-bit unchanged.
pub fn solid_fill_region(
    crop: &ImageBuffer,
    effective_mask: &MaskBuffer,
    fill_rgb: [u8; 3],
) -> CleanerResultError<ImageBuffer> {
    effective_mask.validate_alignment(crop.size())?;
    let mut out = crop.as_bytes().to_vec();
    let mask_bytes = effective_mask.as_bytes();
    let bpp = usize::from(crop.format().channels());

    for (idx, &m) in mask_bytes.iter().enumerate() {
        if m == 255 {
            let base = idx * bpp;
            match crop.format() {
                PixelFormat::Rgb8 => {
                    out[base] = fill_rgb[0];
                    out[base + 1] = fill_rgb[1];
                    out[base + 2] = fill_rgb[2];
                }
                PixelFormat::Rgba8 => {
                    out[base] = fill_rgb[0];
                    out[base + 1] = fill_rgb[1];
                    out[base + 2] = fill_rgb[2];
                    // Alpha channel out[base + 3] preserved verbatim!
                }
                PixelFormat::Grayscale8 => {
                    let luma = (0.299 * f32::from(fill_rgb[0])
                        + 0.587 * f32::from(fill_rgb[1])
                        + 0.114 * f32::from(fill_rgb[2]))
                    .round()
                    .clamp(0.0, 255.0) as u8;
                    out[base] = luma;
                }
            }
        }
    }

    Ok(ImageBuffer::from_raw(crop.size(), crop.format(), out)?)
}

/// Fits a 2D linear plane `c(x, y) = a + b*x + c*y` per RGB channel from clean background ring samples
/// (`sample_mask == 255` or unmasked pixels outside `exclusion_mask`) and reconstructs masked pixels.
///
/// Fails cleanly if fewer than 12 clean samples exist, the normal matrix is singular, or the
/// fit residual exceeds `max_allowed_rmse`.
pub fn gradient_reconstruct_region(
    crop: &ImageBuffer,
    effective_mask: &MaskBuffer,
    exclusion_mask: &MaskBuffer,
    max_allowed_rmse: f32,
) -> CleanerResultError<GradientReconstructionOutput> {
    effective_mask.validate_alignment(crop.size())?;
    exclusion_mask.validate_alignment(crop.size())?;

    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let bpp = usize::from(crop.format().channels());
    let src = crop.as_bytes();
    let eff = effective_mask.as_bytes();
    let excl = exclusion_mask.as_bytes();

    // Collect clean unmasked samples with normalized coordinates u, v in [-1, 1] for numerical stability.
    let mut samples: Vec<(f64, f64, [f64; 3])> = Vec::new();
    let wf = (w.max(1) as f64) * 0.5;
    let hf = (h.max(1) as f64) * 0.5;

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            if eff[idx] == 0 && excl[idx] == 0 {
                let u = (x as f64 - wf) / wf.max(1.0);
                let v = (y as f64 - hf) / hf.max(1.0);
                let rgb = read_pixel_rgb_f64(src, idx, crop.format(), bpp);
                samples.push((u, v, rgb));
            }
        }
    }

    if samples.len() < 12 {
        return Err(CleanerError::ClassicalFailed {
            method: "gradient_reconstruction",
            detail: format!(
                "insufficient clean background samples ({} < 12) for 2D planar gradient fit",
                samples.len()
            ),
        });
    }

    let Some((coeffs, rmse)) = fit_planar_rgb(&samples) else {
        return Err(CleanerError::ClassicalFailed {
            method: "gradient_reconstruction",
            detail: "singular normal equations (collinear background samples)".to_owned(),
        });
    };

    if !rmse.is_finite() || rmse > max_allowed_rmse {
        return Err(CleanerError::ClassicalFailed {
            method: "gradient_reconstruction",
            detail: format!(
                "planar gradient residual RMSE {rmse:.2} exceeds threshold {max_allowed_rmse:.2}"
            ),
        });
    }

    let mut out = src.to_vec();
    for y in 0..h {
        let row = y * w;
        let v = (y as f64 - hf) / hf.max(1.0);
        for x in 0..w {
            let idx = row + x;
            if eff[idx] == 255 {
                let u = (x as f64 - wf) / wf.max(1.0);
                let r = (coeffs[0][0] + coeffs[0][1] * u + coeffs[0][2] * v)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let g = (coeffs[1][0] + coeffs[1][1] * u + coeffs[1][2] * v)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let b = (coeffs[2][0] + coeffs[2][1] * u + coeffs[2][2] * v)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                write_pixel_rgb(&mut out, idx, crop.format(), bpp, [r, g, b]);
            }
        }
    }

    Ok(GradientReconstructionOutput {
        crop: ImageBuffer::from_raw(crop.size(), crop.format(), out)?,
        residual_rmse: rmse,
    })
}

/// Deterministic **Boundary-Seeded Iterative Harmonic Diffusion** for small masks on simple
/// backgrounds.
///
/// 1. Collects immediate 1-px exterior boundary pixels adjacent to `effective_mask == 255`
///    (excluding any pixels marked in `exclusion_mask` if non-excluded boundary pixels exist).
/// 2. Refuses fake reconstruction if zero valid boundary pixels exist (e.g. 100% masked crop).
/// 3. Initializes masked pixels via inverse-distance weighted interpolation from boundary pixels.
/// 4. Runs up to `max_iterations` deterministic Gauss-Seidel 4-neighbor harmonic relaxation steps
///    strictly inside `effective_mask == 255`, stopping early when max pixel delta < `0.25`.
pub fn classical_inpaint_region(
    crop: &ImageBuffer,
    effective_mask: &MaskBuffer,
    exclusion_mask: &MaskBuffer,
    max_iterations: usize,
    cancel_flag: Option<&AtomicBool>,
) -> CleanerResultError<ImageBuffer> {
    effective_mask.validate_alignment(crop.size())?;
    exclusion_mask.validate_alignment(crop.size())?;

    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let bpp = usize::from(crop.format().channels());
    let src = crop.as_bytes();
    let eff = effective_mask.as_bytes();
    let excl = exclusion_mask.as_bytes();

    // Locate all masked coordinates and boundary seeds.
    let mut masked_indices = Vec::new();
    let mut boundary_seeds: Vec<(i32, i32, [f32; 3])> = Vec::new();
    let mut fallback_boundary: Vec<(i32, i32, [f32; 3])> = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if eff[idx] == 255 {
                masked_indices.push((x, y, idx));
            } else if has_masked_neighbor(eff, w, h, x, y) {
                let rgb = read_pixel_rgb_f32(src, idx, crop.format(), bpp);
                if excl[idx] == 0 {
                    boundary_seeds.push((x as i32, y as i32, rgb));
                } else {
                    fallback_boundary.push((x as i32, y as i32, rgb));
                }
            }
        }
    }

    if masked_indices.is_empty() {
        return Ok(crop.clone());
    }

    if boundary_seeds.is_empty() {
        boundary_seeds = fallback_boundary;
    }
    if boundary_seeds.is_empty() {
        return Err(CleanerError::ClassicalFailed {
            method: "boundary_seeded_harmonic_diffusion",
            detail: "no valid unmasked boundary pixels exist around the masked region; refusing fake reconstruction".to_owned(),
        });
    }

    // Subsample boundary seeds deterministically if very large to keep initialization O(masked * 96).
    let step = (boundary_seeds.len() / 96).max(1);
    let sampled_seeds: Vec<(i32, i32, [f32; 3])> =
        boundary_seeds.iter().step_by(step).copied().collect();

    // Working float RGB grid initialized from source pixels.
    let mut grid = vec![[0.0f32; 3]; w * h];
    for (idx, cell) in grid.iter_mut().enumerate() {
        *cell = read_pixel_rgb_f32(src, idx, crop.format(), bpp);
    }

    // Step 1: Inverse-distance weighted boundary seed initialization inside mask.
    for &(x, y, idx) in &masked_indices {
        let mut sum = [0.0f32; 3];
        let mut w_sum = 0.0f32;
        for &(bx, by, brgb) in &sampled_seeds {
            let dx = (x as i32 - bx) as f32;
            let dy = (y as i32 - by) as f32;
            let dist2 = dx * dx + dy * dy + 1.0;
            let weight = 1.0 / dist2;
            sum[0] += brgb[0] * weight;
            sum[1] += brgb[1] * weight;
            sum[2] += brgb[2] * weight;
            w_sum += weight;
        }
        if w_sum > 0.0 {
            grid[idx] = [sum[0] / w_sum, sum[1] / w_sum, sum[2] / w_sum];
        }
    }

    // Step 2: Bounded deterministic Gauss-Seidel harmonic diffusion strictly inside mask.
    let iters = max_iterations.clamp(1, 200);
    for _iter in 0..iters {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            return Err(CleanerError::Cancelled);
        }
        let mut max_delta = 0.0f32;
        for &(x, y, idx) in &masked_indices {
            let mut acc = [0.0f32; 3];
            let mut count = 0.0f32;
            if x > 0 {
                let n = grid[idx - 1];
                acc[0] += n[0];
                acc[1] += n[1];
                acc[2] += n[2];
                count += 1.0;
            }
            if x + 1 < w {
                let n = grid[idx + 1];
                acc[0] += n[0];
                acc[1] += n[1];
                acc[2] += n[2];
                count += 1.0;
            }
            if y > 0 {
                let n = grid[idx - w];
                acc[0] += n[0];
                acc[1] += n[1];
                acc[2] += n[2];
                count += 1.0;
            }
            if y + 1 < h {
                let n = grid[idx + w];
                acc[0] += n[0];
                acc[1] += n[1];
                acc[2] += n[2];
                count += 1.0;
            }
            if count > 0.0 {
                let next = [acc[0] / count, acc[1] / count, acc[2] / count];
                let prev = grid[idx];
                let d = (next[0] - prev[0])
                    .abs()
                    .max((next[1] - prev[1]).abs())
                    .max((next[2] - prev[2]).abs());
                if d > max_delta {
                    max_delta = d;
                }
                grid[idx] = next;
            }
        }
        if max_delta < 0.25 {
            break;
        }
    }

    let mut out = src.to_vec();
    for &(_x, _y, idx) in &masked_indices {
        let px = grid[idx];
        let rgb = [
            px[0].round().clamp(0.0, 255.0) as u8,
            px[1].round().clamp(0.0, 255.0) as u8,
            px[2].round().clamp(0.0, 255.0) as u8,
        ];
        write_pixel_rgb(&mut out, idx, crop.format(), bpp, rgb);
    }

    Ok(ImageBuffer::from_raw(crop.size(), crop.format(), out)?)
}

/// Fits `c(u, v) = a + b*u + c*v` for R, G, B via 3x3 normal equations and returns `(coeffs, rmse)`.
pub(crate) fn fit_planar_rgb(samples: &[(f64, f64, [f64; 3])]) -> Option<([[f64; 3]; 3], f32)> {
    let n = samples.len() as f64;
    if n < 6.0 {
        return None;
    }

    let mut s_u = 0.0;
    let mut s_v = 0.0;
    let mut s_uu = 0.0;
    let mut s_uv = 0.0;
    let mut s_vv = 0.0;
    let mut rhs = [[0.0f64; 3]; 3]; // [channel][0:1, 1:u, 2:v]

    for &(u, v, rgb) in samples {
        s_u += u;
        s_v += v;
        s_uu += u * u;
        s_uv += u * v;
        s_vv += v * v;
        for ch in 0..3 {
            rhs[ch][0] += rgb[ch];
            rhs[ch][1] += rgb[ch] * u;
            rhs[ch][2] += rgb[ch] * v;
        }
    }

    let a = [[n, s_u, s_v], [s_u, s_uu, s_uv], [s_v, s_uv, s_vv]];
    let mut coeffs = [[0.0f64; 3]; 3];
    for ch in 0..3 {
        coeffs[ch] = solve_3x3(a, rhs[ch])?;
    }

    let mut sq_err = 0.0f64;
    for &(u, v, rgb) in samples {
        for ch in 0..3 {
            let pred = coeffs[ch][0] + coeffs[ch][1] * u + coeffs[ch][2] * v;
            let diff = pred - rgb[ch];
            sq_err += diff * diff;
        }
    }
    let rmse = (sq_err / (n * 3.0)).sqrt() as f32;
    Some((coeffs, rmse))
}

fn solve_3x3(m: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-8 || !det.is_finite() {
        return None;
    }

    let det_x = b[0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (b[1] * m[2][2] - m[1][2] * b[2])
        + m[0][2] * (b[1] * m[2][1] - m[1][1] * b[2]);
    let det_y = m[0][0] * (b[1] * m[2][2] - m[1][2] * b[2])
        - b[0] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * b[2] - b[1] * m[2][0]);
    let det_z = m[0][0] * (m[1][1] * b[2] - b[1] * m[2][1])
        - m[0][1] * (m[1][0] * b[2] - b[1] * m[2][0])
        + b[0] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);

    let res = [det_x / det, det_y / det, det_z / det];
    if res.iter().all(|v| v.is_finite()) {
        Some(res)
    } else {
        None
    }
}

fn has_masked_neighbor(eff: &[u8], w: usize, h: usize, x: usize, y: usize) -> bool {
    (x > 0 && eff[y * w + (x - 1)] == 255)
        || (x + 1 < w && eff[y * w + (x + 1)] == 255)
        || (y > 0 && eff[(y - 1) * w + x] == 255)
        || (y + 1 < h && eff[(y + 1) * w + x] == 255)
}

fn read_pixel_rgb_f64(src: &[u8], idx: usize, fmt: PixelFormat, bpp: usize) -> [f64; 3] {
    let base = idx * bpp;
    match fmt {
        PixelFormat::Rgb8 | PixelFormat::Rgba8 => [
            f64::from(src[base]),
            f64::from(src[base + 1]),
            f64::from(src[base + 2]),
        ],
        PixelFormat::Grayscale8 => {
            let v = f64::from(src[base]);
            [v, v, v]
        }
    }
}

fn read_pixel_rgb_f32(src: &[u8], idx: usize, fmt: PixelFormat, bpp: usize) -> [f32; 3] {
    let base = idx * bpp;
    match fmt {
        PixelFormat::Rgb8 | PixelFormat::Rgba8 => [
            f32::from(src[base]),
            f32::from(src[base + 1]),
            f32::from(src[base + 2]),
        ],
        PixelFormat::Grayscale8 => {
            let v = f32::from(src[base]);
            [v, v, v]
        }
    }
}

fn write_pixel_rgb(out: &mut [u8], idx: usize, fmt: PixelFormat, bpp: usize, rgb: [u8; 3]) {
    let base = idx * bpp;
    match fmt {
        PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
            out[base] = rgb[0];
            out[base + 1] = rgb[1];
            out[base + 2] = rgb[2];
        }
        PixelFormat::Grayscale8 => {
            let luma =
                (0.299 * f32::from(rgb[0]) + 0.587 * f32::from(rgb[1]) + 0.114 * f32::from(rgb[2]))
                    .round()
                    .clamp(0.0, 255.0) as u8;
            out[base] = luma;
        }
    }
}
