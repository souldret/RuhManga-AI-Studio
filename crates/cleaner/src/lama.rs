//! Real LaMa Manga Dynamic ONNX inpainting engine:
//! - Verified model contract (`ogkalu/lama-manga-onnx-dynamic`, rev `ee4ed4a8447b`, opset 18):
//!   - Input `image`: `Float32`, `NCHW`, `[1, 3, H_pad, W_pad]`, RGB in `[0.0, 1.0]`
//!   - Input `mask`:  `Float32`, `NCHW`, `[1, 1, H_pad, W_pad]`, binary (`0.0 = preserve`, `1.0 = inpaint`)
//!   - Output `inpainted`: `Float32`, `NCHW`, `[1, 3, H_pad, W_pad]`, RGB in `[0.0, 1.0]`
//! - Bottom/right symmetric padding to a multiple of `8` (min `8x8`), matching upstream `comic-translate`.
//! - Reusable single ONNX session, strict `NaN`/`Inf` rejection, bounded tiled inpainting for huge regions,
//!   and guaranteed bit-exact preservation of outside-mask pixels + RGBA alpha channels.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ruhmanga_image::{
    CropBoundsPolicy, ImageBuffer, ImageSize, MaskBuffer, MaskKind, PixelFormat, PixelRect,
};
use ruhmanga_inference::{
    InferenceSession, OwnedTensorOutput, RuntimeConfig, SessionConfig, TensorDataType, TensorInput,
    initialize_runtime,
};
use ruhmanga_models::{ModelManifest, ModelStorage};
use tracing::info;

use crate::config::{InpaintingConfig, LamaPaddingMode};
use crate::error::{CleanerError, CleanerResultError};
use crate::types::CleanerModelSummary;

/// Padding geometry recorded during LaMa preprocessing so unpadding is exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LamaPaddingMetadata {
    pub original_width: u32,
    pub original_height: u32,
    pub pad_left: u32,
    pub pad_top: u32,
    pub pad_right: u32,
    pub pad_bottom: u32,
    pub padded_width: u32,
    pub padded_height: u32,
}

/// Prepared LaMa ONNX input tensors (`image` & `mask`) with exact padding metadata.
#[derive(Debug, Clone)]
pub struct PreparedLamaInput {
    pub image_nchw: Vec<f32>,
    pub mask_nchw: Vec<f32>,
    pub padding: LamaPaddingMetadata,
}

/// Output of one LaMa region (single crop or bounded tiled pass).
#[derive(Debug, Clone)]
pub struct LamaInpaintOutput {
    pub reconstructed_crop: ImageBuffer,
    pub tile_count: usize,
    pub inference_ms: f64,
    pub raw_min: f32,
    pub raw_max: f32,
}

/// Computes `ceil(x / m) * m` with minimum `min_dim` using checked arithmetic.
pub fn ceil_to_multiple(dim: u32, multiple: u32, min_dim: u32) -> CleanerResultError<u32> {
    if multiple == 0 {
        return Err(CleanerError::InvalidConfig {
            detail: "pad_multiple cannot be 0".to_owned(),
        });
    }
    let effective = dim.max(min_dim);
    let rem = effective % multiple;
    if rem == 0 {
        Ok(effective)
    } else {
        effective
            .checked_add(multiple - rem)
            .ok_or_else(|| CleanerError::InvalidConfig {
                detail: format!("dimension overflow padding {dim} to multiple of {multiple}"),
            })
    }
}

/// Maps a 1D index `idx >= len` back into `[0, len)` under `Symmetric` (`np.pad(..., mode="symmetric")`)
/// or `Edge` replication.
#[must_use]
pub fn map_padded_coord(idx: usize, len: usize, mode: LamaPaddingMode) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if idx < len {
        return Some(idx);
    }
    match mode {
        LamaPaddingMode::Zero => None,
        LamaPaddingMode::Edge => Some(len - 1),
        LamaPaddingMode::Symmetric => {
            if len == 1 {
                return Some(0);
            }
            // Symmetric period is 2*len: [0, 1, ..., len-1, len-1, ..., 1, 0, ...]
            let period = 2 * len;
            let p = idx % period;
            if p < len {
                Some(p)
            } else {
                Some(period - 1 - p)
            }
        }
    }
}

/// Prepares verified `image` (`[1, 3, H_pad, W_pad]`, RGB `[0.0, 1.0]`) and `mask`
/// (`[1, 1, H_pad, W_pad]`, `0.0 = preserve`, `1.0 = inpaint`) NCHW tensors for LaMa ONNX.
pub fn preprocess_lama_tensors(
    crop: &ImageBuffer,
    mask: &MaskBuffer,
    pad_multiple: u32,
    min_dim: u32,
    padding_mode: LamaPaddingMode,
) -> CleanerResultError<PreparedLamaInput> {
    mask.validate_alignment(crop.size())?;
    let orig_w = crop.width();
    let orig_h = crop.height();
    let pad_w = ceil_to_multiple(orig_w, pad_multiple, min_dim)?;
    let pad_h = ceil_to_multiple(orig_h, pad_multiple, min_dim)?;

    let pw = pad_w as usize;
    let ph = pad_h as usize;
    let plane = pw
        .checked_mul(ph)
        .ok_or_else(|| CleanerError::InvalidConfig {
            detail: "LaMa padded tensor plane overflow".to_owned(),
        })?;
    let img_len = plane
        .checked_mul(3)
        .ok_or_else(|| CleanerError::InvalidConfig {
            detail: "LaMa padded image tensor length overflow".to_owned(),
        })?;

    let mut image_nchw = vec![0.0f32; img_len];
    let mut mask_nchw = vec![0.0f32; plane];

    let src_bytes = crop.as_bytes();
    let mask_bytes = mask.as_bytes();
    let src_w = orig_w as usize;
    let src_h = orig_h as usize;
    let bpp = usize::from(crop.format().channels());

    for y in 0..ph {
        let sy_opt = map_padded_coord(y, src_h, padding_mode);
        let row_dst = y * pw;
        for x in 0..pw {
            let sx_opt = map_padded_coord(x, src_w, padding_mode);
            let dst_idx = row_dst + x;
            if let (Some(sx), Some(sy)) = (sx_opt, sy_opt) {
                let s_idx = sy * src_w + sx;
                let base = s_idx * bpp;
                let (r, g, b) = match crop.format() {
                    PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
                        (src_bytes[base], src_bytes[base + 1], src_bytes[base + 2])
                    }
                    PixelFormat::Grayscale8 => {
                        let v = src_bytes[base];
                        (v, v, v)
                    }
                };
                image_nchw[dst_idx] = f32::from(r) / 255.0;
                image_nchw[plane + dst_idx] = f32::from(g) / 255.0;
                image_nchw[2 * plane + dst_idx] = f32::from(b) / 255.0;

                // Mask polarity: 0 -> 0.0 (preserve), >0 (255) -> 1.0 (inpaint).
                mask_nchw[dst_idx] = if mask_bytes[s_idx] > 0 { 1.0 } else { 0.0 };
            }
        }
    }

    Ok(PreparedLamaInput {
        image_nchw,
        mask_nchw,
        padding: LamaPaddingMetadata {
            original_width: orig_w,
            original_height: orig_h,
            pad_left: 0,
            pad_top: 0,
            pad_right: pad_w - orig_w,
            pad_bottom: pad_h - orig_h,
            padded_width: pad_w,
            padded_height: pad_h,
        },
    })
}

/// Postprocesses raw LaMa ONNX output `[1, 3, H_pad, W_pad]` -> original crop dimensions,
/// rejecting any `NaN`/`Inf` or shape mismatch, converting `[0.0, 1.0]` -> `[0..=255]`,
/// stripping padding, and compositing strictly inside `effective_mask == 255` (preserving
/// outside-mask pixels and RGBA alpha channel bit-for-bit).
pub fn postprocess_lama_output(
    raw_shape: &[usize],
    raw_data: &[f32],
    padding: LamaPaddingMetadata,
    original_crop: &ImageBuffer,
    effective_mask: &MaskBuffer,
) -> CleanerResultError<(ImageBuffer, f32, f32)> {
    effective_mask.validate_alignment(original_crop.size())?;
    let expected_shape = [
        1usize,
        3,
        padding.padded_height as usize,
        padding.padded_width as usize,
    ];
    if raw_shape != expected_shape {
        return Err(CleanerError::InvalidModelOutput {
            detail: format!(
                "LaMa output shape {raw_shape:?} does not match expected {expected_shape:?}"
            ),
        });
    }
    let plane = (padding.padded_height as usize)
        .checked_mul(padding.padded_width as usize)
        .ok_or_else(|| CleanerError::InvalidModelOutput {
            detail: "LaMa output plane overflow".to_owned(),
        })?;
    let expected_len = plane
        .checked_mul(3)
        .ok_or_else(|| CleanerError::InvalidModelOutput {
            detail: "LaMa output buffer length overflow".to_owned(),
        })?;
    if raw_data.len() != expected_len {
        return Err(CleanerError::InvalidModelOutput {
            detail: format!(
                "LaMa output length {} does not match expected {expected_len}",
                raw_data.len()
            ),
        });
    }

    // Strict finite-value guard: NEVER silence NaN or Infinity into 0!
    let mut raw_min = f32::INFINITY;
    let mut raw_max = f32::NEG_INFINITY;
    for &v in raw_data {
        if !v.is_finite() {
            return Err(CleanerError::InvalidModelOutput {
                detail:
                    "LaMa output tensor contains NaN or Infinity; rejecting corrupted inference"
                        .to_owned(),
            });
        }
        if v < raw_min {
            raw_min = v;
        }
        if v > raw_max {
            raw_max = v;
        }
    }

    // Verified ogkalu/lama-manga-dynamic outputs [0.0, 1.0]. Guard cleanly against out-of-contract
    // 0..255 alternate exports only if max > 2.0 (never silently double-multiply by 255).
    let scale_255 = if raw_max > 2.0 { 1.0f32 } else { 255.0f32 };

    let mut out = original_crop.as_bytes().to_vec();
    let mask_bytes = effective_mask.as_bytes();
    let orig_w = padding.original_width as usize;
    let orig_h = padding.original_height as usize;
    let pad_w = padding.padded_width as usize;
    let bpp = usize::from(original_crop.format().channels());

    for y in 0..orig_h {
        let dst_row = y * orig_w;
        let src_row = (y + padding.pad_top as usize) * pad_w + padding.pad_left as usize;
        for x in 0..orig_w {
            let dst_idx = dst_row + x;
            // Hard invariant: NEVER modify any pixel where effective_mask == 0!
            if mask_bytes[dst_idx] == 255 {
                let s_idx = src_row + x;
                let r = (raw_data[s_idx] * scale_255).round().clamp(0.0, 255.0) as u8;
                let g = (raw_data[plane + s_idx] * scale_255)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let b = (raw_data[2 * plane + s_idx] * scale_255)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let base = dst_idx * bpp;
                match original_crop.format() {
                    PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
                        out[base] = r;
                        out[base + 1] = g;
                        out[base + 2] = b;
                        // RGBA alpha channel out[base + 3] preserved verbatim!
                    }
                    PixelFormat::Grayscale8 => {
                        let luma =
                            (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b))
                                .round()
                                .clamp(0.0, 255.0) as u8;
                        out[base] = luma;
                    }
                }
            }
        }
    }

    Ok((
        ImageBuffer::from_raw(original_crop.size(), original_crop.format(), out)?,
        raw_min,
        raw_max,
    ))
}

/// Reusable ONNX Runtime session wrapper for `lama-manga-dynamic-fp32`.
pub struct LamaInpainter {
    session: InferenceSession,
    manifest: ModelManifest,
    config: InpaintingConfig,
    image_input_name: String,
    mask_input_name: String,
    output_name: String,
    load_ms: f64,
}

impl std::fmt::Debug for LamaInpainter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LamaInpainter")
            .field("model_id", &self.manifest.model_id)
            .field("effective_provider", &self.session.effective_provider())
            .field("image_input", &self.image_input_name)
            .field("mask_input", &self.mask_input_name)
            .field("output", &self.output_name)
            .finish()
    }
}

impl LamaInpainter {
    /// Verifies the local LaMa ONNX file via `ModelStorage` (never auto-downloads!) and
    /// initializes a single reusable ONNX Runtime session.
    pub fn load(
        manifest: &ModelManifest,
        storage: &ModelStorage,
        config: InpaintingConfig,
        runtime_path: Option<&Path>,
    ) -> CleanerResultError<Self> {
        let started = Instant::now();
        let model_path = storage
            .resolve_verified_primary_path(manifest)
            .map_err(|err| CleanerError::ModelUnavailable {
                model_id: manifest.model_id.clone(),
                detail: err.to_string(),
            })?;

        let rt_cfg = match runtime_path {
            Some(p) => RuntimeConfig::with_library_path(p),
            None => RuntimeConfig::discover(),
        };
        let rt = initialize_runtime(&rt_cfg)?;

        let mut sess_cfg = SessionConfig::for_device(config.device);
        sess_cfg.cuda_device_id = config.cuda_device_id as i32;
        sess_cfg.intra_threads = config.intra_op_threads;

        let session = InferenceSession::from_file(&rt, &model_path, &sess_cfg)?;

        // Inspect actual ONNX input/output metadata by name (never assume blind index order!).
        let meta = session.metadata();
        let image_input = meta
            .inputs
            .iter()
            .find(|t| t.name == "image" || t.name.to_ascii_lowercase().contains("image"))
            .ok_or_else(|| CleanerError::InvalidModelOutput {
                detail: format!(
                    "LaMa model missing `image` input tensor (found: {:?})",
                    meta.inputs.iter().map(|i| &i.name).collect::<Vec<_>>()
                ),
            })?;
        let mask_input = meta
            .inputs
            .iter()
            .find(|t| t.name == "mask" || t.name.to_ascii_lowercase().contains("mask"))
            .ok_or_else(|| CleanerError::InvalidModelOutput {
                detail: format!(
                    "LaMa model missing `mask` input tensor (found: {:?})",
                    meta.inputs.iter().map(|i| &i.name).collect::<Vec<_>>()
                ),
            })?;
        if image_input.data_type != Some(TensorDataType::Float32)
            || mask_input.data_type != Some(TensorDataType::Float32)
        {
            return Err(CleanerError::InvalidModelOutput {
                detail: format!(
                    "LaMa inputs must be Float32 (got image={:?}, mask={:?})",
                    image_input.data_type, mask_input.data_type
                ),
            });
        }
        let output = meta
            .outputs
            .iter()
            .find(|o| o.name == "inpainted" || o.name == "output")
            .or_else(|| meta.outputs.first())
            .ok_or_else(|| CleanerError::InvalidModelOutput {
                detail: "LaMa model declares zero outputs".to_owned(),
            })?;

        let image_input_name = image_input.name.clone();
        let mask_input_name = mask_input.name.clone();
        let output_name = output.name.clone();
        let load_ms = started.elapsed().as_secs_f64() * 1000.0;

        info!(
            model_id = %manifest.model_id,
            provider = ?session.effective_provider(),
            image_input = %image_input_name,
            mask_input = %mask_input_name,
            output = %output_name,
            load_ms,
            "Initialized reusable LaMa ONNX inpainting session"
        );

        Ok(Self {
            session,
            manifest: manifest.clone(),
            config,
            image_input_name,
            mask_input_name,
            output_name,
            load_ms,
        })
    }

    #[must_use]
    pub fn load_ms(&self) -> f64 {
        self.load_ms
    }

    #[must_use]
    pub fn model_summary(&self) -> CleanerModelSummary {
        CleanerModelSummary {
            model_id: self.manifest.model_id.clone(),
            revision: self.manifest.revision.clone(),
            sha256: self.manifest.sha256.clone(),
            license: self.manifest.license.clone(),
            requested_device: format!("{:?}", self.config.device).to_lowercase(),
            effective_provider: format!("{:?}", self.session.effective_provider()),
            fallback_reason: self.session.fallback_reason().map(str::to_owned),
            loaded: true,
        }
    }

    /// Runs a single-pass LaMa inference on a bounded crop (`<= max_tile_size`), returning
    /// the unpadded crop composited strictly inside `effective_mask == 255`.
    pub fn inpaint_single_crop(
        &mut self,
        crop: &ImageBuffer,
        effective_mask: &MaskBuffer,
    ) -> CleanerResultError<LamaInpaintOutput> {
        let prepared = preprocess_lama_tensors(
            crop,
            effective_mask,
            self.config.pad_multiple,
            self.config.min_inference_dim,
            self.config.padding_mode,
        )?;
        let ph = prepared.padding.padded_height as usize;
        let pw = prepared.padding.padded_width as usize;
        let img_shape = [1usize, 3, ph, pw];
        let mask_shape = [1usize, 1, ph, pw];

        let started = Instant::now();
        let named = self.session.run_named(&[
            (
                self.image_input_name.as_str(),
                TensorInput::Float32 {
                    shape: &img_shape,
                    data: &prepared.image_nchw,
                },
            ),
            (
                self.mask_input_name.as_str(),
                TensorInput::Float32 {
                    shape: &mask_shape,
                    data: &prepared.mask_nchw,
                },
            ),
        ])?;
        let inference_ms = started.elapsed().as_secs_f64() * 1000.0;

        let out_tensor = named
            .outputs
            .iter()
            .find(|o| o.name() == self.output_name)
            .or_else(|| named.outputs.first())
            .ok_or_else(|| CleanerError::InvalidModelOutput {
                detail: "ONNX session returned zero outputs".to_owned(),
            })?;

        let (out_shape, out_data) = match out_tensor {
            OwnedTensorOutput::Float32 { shape, data, .. } => (shape.as_slice(), data.as_slice()),
            other => {
                return Err(CleanerError::InvalidModelOutput {
                    detail: format!("expected Float32 LaMa output tensor, got {other:?}"),
                });
            }
        };

        let (reconstructed_crop, raw_min, raw_max) =
            postprocess_lama_output(out_shape, out_data, prepared.padding, crop, effective_mask)?;

        Ok(LamaInpaintOutput {
            reconstructed_crop,
            tile_count: 1,
            inference_ms,
            raw_min,
            raw_max,
        })
    }

    /// Runs LaMa on an arbitrarily sized crop using bounded tile-based inpainting when dimensions
    /// exceed `max_tile_size` or `max_tile_pixels`.
    ///
    /// - Skips tiles containing zero masked pixels.
    /// - Processes strictly one tile at a time (bounded RAM/VRAM).
    /// - Blends overlapping tiles linearly ONLY inside `effective_mask == 255`.
    /// - Outside-mask pixels remain bit-for-bit identical to `crop`.
    pub fn inpaint_crop_bounded(
        &mut self,
        crop: &ImageBuffer,
        effective_mask: &MaskBuffer,
        cancel_flag: Option<&AtomicBool>,
    ) -> CleanerResultError<LamaInpaintOutput> {
        effective_mask.validate_alignment(crop.size())?;
        let w = crop.width();
        let h = crop.height();
        let pixels = u64::from(w) * u64::from(h);

        // Empty mask short-circuit: never run ONNX inference on a mask with 0 foreground pixels!
        if !effective_mask.as_bytes().contains(&255) {
            return Ok(LamaInpaintOutput {
                reconstructed_crop: crop.clone(),
                tile_count: 0,
                inference_ms: 0.0,
                raw_min: 0.0,
                raw_max: 0.0,
            });
        }

        if w <= self.config.max_tile_size
            && h <= self.config.max_tile_size
            && pixels <= self.config.max_tile_pixels
        {
            return self.inpaint_single_crop(crop, effective_mask);
        }

        let tile_side = self.config.max_tile_size;
        let overlap = self.config.tile_overlap.min(tile_side / 3);
        let xs = plan_1d_tile_starts(w, tile_side, overlap);
        let ys = plan_1d_tile_starts(h, tile_side, overlap);

        let total_px = (w as usize) * (h as usize);
        let mut accum_rgb = vec![[0.0f64; 3]; total_px];
        let mut accum_w = vec![0.0f64; total_px];
        let mut tile_count = 0usize;
        let mut total_inf_ms = 0.0f64;
        let mut raw_min = f32::INFINITY;
        let mut raw_max = f32::NEG_INFINITY;

        let crop_w = w as usize;
        let mask_bytes = effective_mask.as_bytes();

        for &ty in &ys {
            let ty1 = (ty + tile_side).min(h);
            for &tx in &xs {
                if let Some(flag) = cancel_flag
                    && flag.load(Ordering::Relaxed)
                {
                    return Err(CleanerError::Cancelled);
                }
                let tx1 = (tx + tile_side).min(w);
                let rect = PixelRect::from_edges(tx, ty, tx1, ty1)?;
                let tile_mask = effective_mask.crop(rect, CropBoundsPolicy::Strict)?;
                // Skip empty-mask tiles completely!
                if !tile_mask.as_bytes().contains(&255) {
                    continue;
                }
                let tile_img = crop.crop(rect, CropBoundsPolicy::Strict)?;
                let tile_out = self.inpaint_single_crop(&tile_img, &tile_mask)?;
                tile_count += 1;
                total_inf_ms += tile_out.inference_ms;
                raw_min = raw_min.min(tile_out.raw_min);
                raw_max = raw_max.max(tile_out.raw_max);

                let tw = (tx1 - tx) as usize;
                let th = (ty1 - ty) as usize;
                let tbpp = usize::from(tile_out.reconstructed_crop.format().channels());
                let tbytes = tile_out.reconstructed_crop.as_bytes();
                let tmask = tile_mask.as_bytes();
                let ov = overlap.max(1) as f64;

                for ly in 0..th {
                    let wy = edge_ramp_weight(ly, th, ty > 0, ty1 < h, ov);
                    let gy = (ty as usize) + ly;
                    for lx in 0..tw {
                        let l_idx = ly * tw + lx;
                        if tmask[l_idx] != 255 {
                            continue;
                        }
                        let wx = edge_ramp_weight(lx, tw, tx > 0, tx1 < w, ov);
                        let weight = (wx * wy).max(1e-4);
                        let g_idx = gy * crop_w + (tx as usize) + lx;
                        let base = l_idx * tbpp;
                        let (r, g, b) = match tile_out.reconstructed_crop.format() {
                            PixelFormat::Rgb8 | PixelFormat::Rgba8 => (
                                f64::from(tbytes[base]),
                                f64::from(tbytes[base + 1]),
                                f64::from(tbytes[base + 2]),
                            ),
                            PixelFormat::Grayscale8 => {
                                let v = f64::from(tbytes[base]);
                                (v, v, v)
                            }
                        };
                        accum_rgb[g_idx][0] += r * weight;
                        accum_rgb[g_idx][1] += g * weight;
                        accum_rgb[g_idx][2] += b * weight;
                        accum_w[g_idx] += weight;
                    }
                }
            }
        }

        let mut out = crop.as_bytes().to_vec();
        let bpp = usize::from(crop.format().channels());
        for idx in 0..total_px {
            if mask_bytes[idx] == 255 && accum_w[idx] > 0.0 {
                let r = (accum_rgb[idx][0] / accum_w[idx]).round().clamp(0.0, 255.0) as u8;
                let g = (accum_rgb[idx][1] / accum_w[idx]).round().clamp(0.0, 255.0) as u8;
                let b = (accum_rgb[idx][2] / accum_w[idx]).round().clamp(0.0, 255.0) as u8;
                let base = idx * bpp;
                match crop.format() {
                    PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
                        out[base] = r;
                        out[base + 1] = g;
                        out[base + 2] = b;
                    }
                    PixelFormat::Grayscale8 => {
                        let luma =
                            (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b))
                                .round()
                                .clamp(0.0, 255.0) as u8;
                        out[base] = luma;
                    }
                }
            }
        }

        Ok(LamaInpaintOutput {
            reconstructed_crop: ImageBuffer::from_raw(crop.size(), crop.format(), out)?,
            tile_count,
            inference_ms: total_inf_ms,
            raw_min: if raw_min.is_finite() { raw_min } else { 0.0 },
            raw_max: if raw_max.is_finite() { raw_max } else { 0.0 },
        })
    }
}

/// Computes deterministic 1D tile start coordinates covering `[0, total)` with `tile_len` & `overlap`.
#[must_use]
pub fn plan_1d_tile_starts(total: u32, tile_len: u32, overlap: u32) -> Vec<u32> {
    if total <= tile_len {
        return vec![0];
    }
    let stride = tile_len.saturating_sub(overlap).max(1);
    let mut starts = Vec::new();
    let mut cur = 0u32;
    loop {
        if cur + tile_len >= total {
            let last = total.saturating_sub(tile_len);
            if starts.last().copied() != Some(last) {
                starts.push(last);
            }
            break;
        }
        starts.push(cur);
        cur = cur.saturating_add(stride);
    }
    starts
}

fn edge_ramp_weight(pos: usize, len: usize, has_prev: bool, has_next: bool, ov: f64) -> f64 {
    let mut w = 1.0f64;
    if has_prev && (pos as f64) < ov {
        w = w.min(((pos as f64) + 1.0) / ov);
    }
    if has_next {
        let dist_end = len.saturating_sub(1).saturating_sub(pos) as f64;
        if dist_end < ov {
            w = w.min((dist_end + 1.0) / ov);
        }
    }
    w.clamp(0.0, 1.0)
}

/// Helper to create a clean synthetic LaMa smoke-test crop + mask for `cleaner self-test`.
pub fn build_synthetic_lama_self_test_fixture() -> CleanerResultError<(ImageBuffer, MaskBuffer)> {
    let size = ImageSize::new(96, 64)?;
    let w = size.width() as usize;
    let h = size.height() as usize;
    let mut rgb = vec![0u8; w * h * 3];
    // Textured warm diagonal gradient background (so reconstruction is nontrivial)
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            rgb[idx] = (180 + (x * 40 / w)) as u8;
            rgb[idx + 1] = (140 + (y * 50 / h)) as u8;
            rgb[idx + 2] = (110 + ((x + y) * 30 / (w + h))) as u8;
        }
    }
    // Paint dark synthetic "text" strokes inside [28..68, 22..42]
    let mut mask = vec![0u8; w * h];
    for y in 22..42 {
        for x in 28..68 {
            if (x % 6 < 3) || (y == 31 || y == 32) {
                let idx = (y * w + x) * 3;
                rgb[idx] = 15;
                rgb[idx + 1] = 15;
                rgb[idx + 2] = 15;
                mask[y * w + x] = 255;
            }
        }
    }
    Ok((
        ImageBuffer::from_raw(size, PixelFormat::Rgb8, rgb)?,
        MaskBuffer::from_raw(size, MaskKind::Binary, mask)?,
    ))
}
