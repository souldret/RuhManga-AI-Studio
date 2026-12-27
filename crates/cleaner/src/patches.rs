//! Non-destructive region-local cleaning patches & strict bit-exact pixel-integrity composition.
//!
//! Hard Invariant (Phase S):
//! - For every pixel `(x, y)` where `effective_mask(x, y) == 0`:
//!   `output(x, y) == original(x, y)` bit-for-bit across EVERY channel (including RGBA alpha!).
//! - Original source files are NEVER modified.
//! - Recomposition from saved patches supports deterministic ordering, overlap precedence,
//!   single-patch removal, and exact original restoration without full-page patch copies.

use std::collections::HashSet;
use std::path::Path;

use ruhmanga_detection::compute_image_fingerprint;
use ruhmanga_image::{
    ImageBuffer, ImageLimits, MaskBuffer, MaskKind, OutputFormat, PixelFormat, PixelRect,
    PngCompression, SaveOptions, decode_image_file, save_image_file,
};

use crate::error::{CleanerError, CleanerResultError};
use crate::types::{
    CleaningPatchMetadata, PixelIntegrityReport, validate_safe_relative_asset_path,
};

/// Composites `cleaned_crop` into `canvas` at `origin` strictly where `crop_mask == 255`.
///
/// Outside `crop_mask == 255`, `canvas` pixels (and all RGBA alpha values) remain untouched.
pub fn compose_patch_into_canvas(
    canvas: &mut ImageBuffer,
    origin_x: u32,
    origin_y: u32,
    cleaned_crop: &ImageBuffer,
    crop_mask: &MaskBuffer,
) -> CleanerResultError<u64> {
    crop_mask.validate_alignment(cleaned_crop.size())?;
    if canvas.format() != cleaned_crop.format() {
        return Err(CleanerError::PixelIntegrityViolation {
            detail: format!(
                "canvas format {:?} != patch crop format {:?}",
                canvas.format(),
                cleaned_crop.format()
            ),
        });
    }
    let end_x =
        origin_x
            .checked_add(cleaned_crop.width())
            .ok_or_else(|| CleanerError::InvalidConfig {
                detail: "patch end_x overflow".to_owned(),
            })?;
    let end_y =
        origin_y
            .checked_add(cleaned_crop.height())
            .ok_or_else(|| CleanerError::InvalidConfig {
                detail: "patch end_y overflow".to_owned(),
            })?;
    if end_x > canvas.width() || end_y > canvas.height() {
        return Err(CleanerError::InvalidConfig {
            detail: format!(
                "patch rect [{origin_x}, {end_x})x[{origin_y}, {end_y}) exceeds canvas {}x{}",
                canvas.width(),
                canvas.height()
            ),
        });
    }

    let cw = canvas.width() as usize;
    let pw = cleaned_crop.width() as usize;
    let ph = cleaned_crop.height() as usize;
    let bpp = usize::from(canvas.format().channels());
    let fmt = canvas.format();

    let mut dst = canvas.as_bytes().to_vec();
    let src = cleaned_crop.as_bytes();
    let mask = crop_mask.as_bytes();
    let mut changed = 0u64;

    for ly in 0..ph {
        let gy = (origin_y as usize) + ly;
        let dst_row = gy * cw + (origin_x as usize);
        let src_row = ly * pw;
        for lx in 0..pw {
            let s_idx = src_row + lx;
            if mask[s_idx] != 255 {
                continue;
            }
            let d_idx = dst_row + lx;
            let db = d_idx * bpp;
            let sb = s_idx * bpp;
            match fmt {
                PixelFormat::Rgb8 => {
                    if dst[db] != src[sb]
                        || dst[db + 1] != src[sb + 1]
                        || dst[db + 2] != src[sb + 2]
                    {
                        changed += 1;
                    }
                    dst[db] = src[sb];
                    dst[db + 1] = src[sb + 1];
                    dst[db + 2] = src[sb + 2];
                }
                PixelFormat::Rgba8 => {
                    if dst[db] != src[sb]
                        || dst[db + 1] != src[sb + 1]
                        || dst[db + 2] != src[sb + 2]
                    {
                        changed += 1;
                    }
                    dst[db] = src[sb];
                    dst[db + 1] = src[sb + 1];
                    dst[db + 2] = src[sb + 2];
                    // Alpha dst[db + 3] preserved verbatim!
                }
                PixelFormat::Grayscale8 => {
                    if dst[db] != src[sb] {
                        changed += 1;
                    }
                    dst[db] = src[sb];
                }
            }
        }
    }

    *canvas = ImageBuffer::from_raw(canvas.size(), fmt, dst)?;
    Ok(changed)
}

/// Verifies page-wide bit-exact pixel integrity between `original` and `cleaned` against
/// `effective_mask` and optional `protected_mask`.
pub fn verify_pixel_integrity(
    original: &ImageBuffer,
    cleaned: &ImageBuffer,
    effective_mask: &MaskBuffer,
    protected_mask: Option<&MaskBuffer>,
) -> CleanerResultError<PixelIntegrityReport> {
    if original.size() != cleaned.size() || original.format() != cleaned.format() {
        return Err(CleanerError::PixelIntegrityViolation {
            detail: format!(
                "original ({}x{} {:?}) != cleaned ({}x{} {:?})",
                original.width(),
                original.height(),
                original.format(),
                cleaned.width(),
                cleaned.height(),
                cleaned.format()
            ),
        });
    }
    effective_mask.validate_alignment(original.size())?;
    if let Some(pm) = protected_mask {
        pm.validate_alignment(original.size())?;
    }

    let orig = original.as_bytes();
    let cln = cleaned.as_bytes();
    let eff = effective_mask.as_bytes();
    let prot = protected_mask.map(MaskBuffer::as_bytes);
    let bpp = usize::from(original.format().channels());
    let is_rgba = original.format() == PixelFormat::Rgba8;
    let total_pixels = (original.width() as u64) * (original.height() as u64);

    let mut effective_mask_pixels = 0u64;
    let mut protected_mask_pixels = 0u64;
    let mut changed_inside = 0u64;
    let mut changed_outside = 0u64;
    let mut protected_changed = 0u64;
    let mut alpha_changed_outside = 0u64;

    for idx in 0..(total_pixels as usize) {
        let base = idx * bpp;
        let pixel_diff = (0..bpp).any(|c| orig[base + c] != cln[base + c]);
        let is_eff = eff[idx] == 255;
        let is_prot = prot.is_some_and(|p| p[idx] == 255);

        if is_eff {
            effective_mask_pixels += 1;
            if pixel_diff {
                changed_inside += 1;
            }
        } else if pixel_diff {
            changed_outside += 1;
            if is_rgba && orig[base + 3] != cln[base + 3] {
                alpha_changed_outside += 1;
            }
        }
        if is_prot {
            protected_mask_pixels += 1;
            if pixel_diff {
                protected_changed += 1;
            }
        }
    }

    Ok(PixelIntegrityReport {
        total_pixels,
        effective_mask_pixels,
        protected_mask_pixels,
        changed_pixels_inside_mask: changed_inside,
        outside_mask_changed_pixels: changed_outside,
        protected_pixels_changed: protected_changed,
        alpha_pixels_changed_outside_mask: alpha_changed_outside,
        integrity_passed: changed_outside == 0
            && protected_changed == 0
            && alpha_changed_outside == 0,
    })
}

/// Saves a region-local cleaned crop PNG and binary mask PNG inside `output_dir`.
pub fn save_patch_assets(
    output_dir: &Path,
    patch: &CleaningPatchMetadata,
    cleaned_crop: &ImageBuffer,
    crop_mask: &MaskBuffer,
    overwrite: bool,
) -> CleanerResultError<()> {
    validate_safe_relative_asset_path(&patch.cleaned_pixel_asset)?;
    validate_safe_relative_asset_path(&patch.mask_asset)?;

    let pixel_path = output_dir.join(&patch.cleaned_pixel_asset);
    let mask_path = output_dir.join(&patch.mask_asset);
    if let Some(parent) = pixel_path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| CleanerError::io(parent, err))?;
    }
    if let Some(parent) = mask_path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| CleanerError::io(parent, err))?;
    }

    let save_opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Default,
    })
    .with_overwrite(overwrite);
    let limits = ImageLimits::default();
    save_image_file(cleaned_crop, &pixel_path, None, &save_opts, &limits)?;

    let mask_img = ImageBuffer::from_raw(
        crop_mask.size(),
        PixelFormat::Grayscale8,
        crop_mask.as_bytes().to_vec(),
    )?;
    save_image_file(&mask_img, &mask_path, None, &save_opts, &limits)?;
    Ok(())
}

/// Recomposes a cleaned page from `original` plus an ordered list of saved `CleaningPatchMetadata`,
/// excluding any `patch_id` present in `excluded_patch_ids`.
///
/// Removing a patch restores the exact original pixels under that patch without disturbing
/// non-overlapping patches (and preserves earlier overlapping patches cleanly!).
pub fn recompose_from_saved_patches(
    original: &ImageBuffer,
    base_dir: &Path,
    patches: &[CleaningPatchMetadata],
    excluded_patch_ids: &HashSet<String>,
) -> CleanerResultError<(ImageBuffer, MaskBuffer)> {
    let orig_fp = compute_image_fingerprint(original);
    let mut canvas = original.clone();
    let mut applied_mask = MaskBuffer::zeros(original.size(), MaskKind::Binary)?;
    let canon_base =
        std::fs::canonicalize(base_dir).map_err(|err| CleanerError::io(base_dir, err))?;

    for patch in patches {
        if excluded_patch_ids.contains(&patch.patch_id) {
            continue;
        }
        if patch.source_image_fingerprint != orig_fp {
            return Err(CleanerError::SourceMismatch {
                artifact: "cleaning_patch",
                detail: format!(
                    "patch `{}` source_image_fingerprint `{}` != target image `{orig_fp}`",
                    patch.patch_id, patch.source_image_fingerprint
                ),
            });
        }
        validate_safe_relative_asset_path(&patch.cleaned_pixel_asset)?;
        validate_safe_relative_asset_path(&patch.mask_asset)?;

        let px_path = base_dir.join(&patch.cleaned_pixel_asset);
        let mk_path = base_dir.join(&patch.mask_asset);
        let canon_px =
            std::fs::canonicalize(&px_path).map_err(|err| CleanerError::io(&px_path, err))?;
        let canon_mk =
            std::fs::canonicalize(&mk_path).map_err(|err| CleanerError::io(&mk_path, err))?;
        if !canon_px.starts_with(&canon_base) || !canon_mk.starts_with(&canon_base) {
            return Err(CleanerError::UnsafeAssetPath {
                path: patch.cleaned_pixel_asset.clone(),
                detail: "patch asset resolves outside base directory".to_owned(),
            });
        }

        let px_loaded = decode_image_file(&canon_px, &ImageLimits::default())?;
        let mk_loaded = decode_image_file(&canon_mk, &ImageLimits::default())?;
        let mask = MaskBuffer::from_image_threshold(&mk_loaded.buffer, 128)?;

        if px_loaded.buffer.width() != patch.width
            || px_loaded.buffer.height() != patch.height
            || mask.width() != patch.width
            || mask.height() != patch.height
        {
            return Err(CleanerError::InvalidUpstreamInput {
                artifact: "cleaning_patch",
                detail: format!(
                    "patch `{}` asset dimensions do not match metadata {}x{}",
                    patch.patch_id, patch.width, patch.height
                ),
            });
        }

        // Convert loaded patch image to canvas format cleanly if PNG stripped/added alpha.
        let aligned_patch = match canvas.format() {
            PixelFormat::Rgb8 => px_loaded.buffer.to_rgb8(None)?,
            PixelFormat::Rgba8 => px_loaded.buffer.to_rgba8()?,
            PixelFormat::Grayscale8 => px_loaded.buffer.to_grayscale8(None)?,
        };

        compose_patch_into_canvas(
            &mut canvas,
            patch.origin_x,
            patch.origin_y,
            &aligned_patch,
            &mask,
        )?;
        let rect = PixelRect::from_edges(
            patch.origin_x,
            patch.origin_y,
            patch.origin_x + patch.width,
            patch.origin_y + patch.height,
        )?;
        crate::authorization::blit_mask_or(&mut applied_mask, rect, &mask)?;
    }

    Ok((canvas, applied_mask))
}
