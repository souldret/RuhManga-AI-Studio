//! Probability map validation, letterbox padding removal, coordinate restoration,
//! thresholding (strict `>` vs inclusive `>=`), and sub-crop probability merging.

use ruhmanga_image::{ImageSize, MaskBuffer, MaskKind, PixelRect, ResizeResult};

use crate::config::{PostprocessOrder, ThresholdComparison};
use crate::error::{SegmentationError, SegmentationResultError};

/// Single-channel Float32 probability map in `[0.0, 1.0]` at crop resolution.
///
/// Kept ephemeral per region so full-page Float32 probability maps never accumulate in RAM.
#[derive(Debug, Clone)]
pub struct ProbabilityMap {
    pub width: u32,
    pub height: u32,
    pub values: Vec<f32>,
}

impl ProbabilityMap {
    /// Creates an all-zero probability map of dimensions `size`.
    pub fn zeros(size: ImageSize) -> SegmentationResultError<Self> {
        let len = usize::try_from(size.pixel_count()?).map_err(|_| {
            SegmentationError::InvalidModelOutput {
                detail: "probability map dimensions overflow usize".to_owned(),
            }
        })?;
        Ok(Self {
            width: size.width(),
            height: size.height(),
            values: vec![0.0_f32; len],
        })
    }

    /// Merges a sub-crop probability map into `self` at `local_rect` using pixel-wise maximum.
    pub fn merge_max_at(
        &mut self,
        sub: &Self,
        local_rect: PixelRect,
    ) -> SegmentationResultError<()> {
        if sub.width != local_rect.width() || sub.height != local_rect.height() {
            return Err(SegmentationError::InvalidModelOutput {
                detail: format!(
                    "sub-crop probability map {}x{} does not match target rect {}x{}",
                    sub.width,
                    sub.height,
                    local_rect.width(),
                    local_rect.height()
                ),
            });
        }
        if local_rect.x1() > self.width || local_rect.y1() > self.height {
            return Err(SegmentationError::InvalidModelOutput {
                detail: "sub-crop rect exceeds parent probability map bounds".to_owned(),
            });
        }
        let dst_w = self.width as usize;
        let sub_w = sub.width as usize;
        for sy in 0..sub.height as usize {
            let dy = local_rect.y0() as usize + sy;
            let dst_row = dy * dst_w + local_rect.x0() as usize;
            let src_row = sy * sub_w;
            for sx in 0..sub_w {
                let v = sub.values[src_row + sx];
                let slot = &mut self.values[dst_row + sx];
                if v > *slot {
                    *slot = v;
                }
            }
        }
        Ok(())
    }

    /// Thresholds this crop-resolution probability map into a binary `MaskBuffer` (`0` / `255`).
    pub fn to_binary_mask(
        &self,
        threshold: f32,
        comparison: ThresholdComparison,
    ) -> SegmentationResultError<MaskBuffer> {
        let size = ImageSize::new(self.width, self.height)?;
        let data: Vec<u8> = self
            .values
            .iter()
            .map(|&p| {
                if comparison.is_foreground(p, threshold) {
                    255
                } else {
                    0
                }
            })
            .collect();
        Ok(MaskBuffer::from_raw(size, MaskKind::Binary, data)?)
    }
}

/// Restored raw probability map and thresholded binary mask for a single crop/sub-crop.
#[derive(Debug, Clone)]
pub struct DecodedSegmentationCrop {
    pub probability_map: ProbabilityMap,
    pub raw_binary_mask: MaskBuffer,
}

/// Validates ONNX probability output `[1, 1, S, S]`, strips letterbox padding, restores
/// coordinates to exact original crop dimensions, and produces the raw binary mask.
///
/// Never applies a second sigmoid — rejects outputs outside `[-1e-3, 1.0 + 1e-3]` so
/// unactivated raw logits are caught explicitly instead of silently misclassified.
pub fn decode_probability_output(
    out_shape: &[usize],
    out_data: &[f32],
    resize: &ResizeResult,
    threshold: f32,
    comparison: ThresholdComparison,
    order: PostprocessOrder,
) -> SegmentationResultError<DecodedSegmentationCrop> {
    let target_w = resize.target_size.width() as usize;
    let target_h = resize.target_size.height() as usize;

    if out_shape != [1, 1, target_h, target_w] {
        return Err(SegmentationError::InvalidModelOutput {
            detail: format!(
                "expected segmentation output shape [1, 1, {target_h}, {target_w}], got {out_shape:?}"
            ),
        });
    }
    let expected_len =
        target_w
            .checked_mul(target_h)
            .ok_or_else(|| SegmentationError::InvalidModelOutput {
                detail: "output tensor size overflow".to_owned(),
            })?;
    if out_data.len() != expected_len {
        return Err(SegmentationError::InvalidModelOutput {
            detail: format!(
                "output data length {} does not match shape elements {expected_len}",
                out_data.len()
            ),
        });
    }

    // Validate finite probability range [0.0, 1.0] (with tiny floating-point tolerance).
    const RANGE_EPS: f32 = 1e-3;
    for (idx, &v) in out_data.iter().enumerate() {
        if !v.is_finite() {
            return Err(SegmentationError::InvalidModelOutput {
                detail: format!("non-finite probability value `{v}` at output index {idx}"),
            });
        }
        if v < -RANGE_EPS || v > 1.0 + RANGE_EPS {
            return Err(SegmentationError::InvalidModelOutput {
                detail: format!(
                    "probability value `{v}` at index {idx} outside expected [0.0, 1.0] range (possible missing sigmoid)"
                ),
            });
        }
    }

    let pad_left = resize.padding.left as usize;
    let pad_top = resize.padding.top as usize;
    let content_w = resize.resized_size.width() as usize;
    let content_h = resize.resized_size.height() as usize;

    if pad_left + content_w > target_w || pad_top + content_h > target_h {
        return Err(SegmentationError::InvalidModelOutput {
            detail: "letterbox content window exceeds model output canvas".to_owned(),
        });
    }

    // Extract strictly the unpadded content slice (padding region is discarded).
    let mut content_probs = Vec::with_capacity(content_w * content_h);
    for y in 0..content_h {
        let row_start = (pad_top + y) * target_w + pad_left;
        for x in 0..content_w {
            content_probs.push(out_data[row_start + x].clamp(0.0, 1.0));
        }
    }

    let crop_w = resize.original_size.width();
    let crop_h = resize.original_size.height();

    // Restore continuous probability map at original crop resolution (bilinear) for quality analysis.
    let restored_prob_values = resize_f32_bilinear(
        &content_probs,
        content_w,
        content_h,
        crop_w as usize,
        crop_h as usize,
    );
    let probability_map = ProbabilityMap {
        width: crop_w,
        height: crop_h,
        values: restored_prob_values,
    };

    let raw_binary_mask = match order {
        PostprocessOrder::UpstreamMaskFirst => {
            // Threshold on model content canvas, then nearest-neighbor restore to crop dimensions.
            let content_bin: Vec<u8> = content_probs
                .iter()
                .map(|&p| {
                    if comparison.is_foreground(p, threshold) {
                        255
                    } else {
                        0
                    }
                })
                .collect();
            let restored_bin = resize_u8_nearest(
                &content_bin,
                content_w,
                content_h,
                crop_w as usize,
                crop_h as usize,
            );
            MaskBuffer::from_raw(resize.original_size, MaskKind::Binary, restored_bin)?
        }
        PostprocessOrder::ProbResizeFirst => {
            probability_map.to_binary_mask(threshold, comparison)?
        }
    };

    Ok(DecodedSegmentationCrop {
        probability_map,
        raw_binary_mask,
    })
}

/// Bilinear resize for a single-channel `f32` probability grid using pixel-center alignment.
pub(crate) fn resize_f32_bilinear(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<f32> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0.0_f32; dst_w * dst_h];
    let scale_x = (src_w as f64) / (dst_w as f64);
    let scale_y = (src_h as f64) / (dst_h as f64);

    for dy in 0..dst_h {
        let sy = ((dy as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (src_h.saturating_sub(1)) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = (sy - y0 as f64) as f32;
        let inv_wy = 1.0 - wy;
        let row0 = y0 * src_w;
        let row1 = y1 * src_w;
        let out_row = dy * dst_w;

        for dx in 0..dst_w {
            let sx =
                ((dx as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (src_w.saturating_sub(1)) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = (sx - x0 as f64) as f32;
            let inv_wx = 1.0 - wx;

            let v00 = src[row0 + x0];
            let v10 = src[row0 + x1];
            let v01 = src[row1 + x0];
            let v11 = src[row1 + x1];

            let top = v00 * inv_wx + v10 * wx;
            let bot = v01 * inv_wx + v11 * wx;
            out[out_row + dx] = (top * inv_wy + bot * wy).clamp(0.0, 1.0);
        }
    }
    out
}

/// Nearest-neighbor resize for a binary `u8` (`0` / `255`) mask using pixel-center mapping.
pub(crate) fn resize_u8_nearest(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0_u8; dst_w * dst_h];
    for dy in 0..dst_h {
        let sy = ((dy * src_h) / dst_h).min(src_h - 1);
        let src_row = sy * src_w;
        let dst_row = dy * dst_w;
        for dx in 0..dst_w {
            let sx = ((dx * src_w) / dst_w).min(src_w - 1);
            out[dst_row + dx] = src[src_row + sx];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::{
        ImageBuffer, Interpolation, LetterboxAlignment, PixelFormat, letterbox_resize_aligned,
    };

    #[test]
    fn rejects_nan_infinity_bad_shape_and_unactivated_logits()
    -> Result<(), Box<dyn std::error::Error>> {
        let img =
            ImageBuffer::filled(ImageSize::new(64, 32)?, PixelFormat::Rgb8, &[255, 255, 255])?;
        let res = letterbox_resize_aligned(
            &img,
            ImageSize::new(64, 64)?,
            Interpolation::Bilinear,
            [0, 0, 0, 255],
            LetterboxAlignment::TopLeft,
        )?;

        let ok_buf = vec![0.25_f32; 64 * 64];
        assert!(
            decode_probability_output(
                &[1, 1, 32, 64],
                &ok_buf,
                &res,
                0.5,
                ThresholdComparison::GreaterThan,
                PostprocessOrder::UpstreamMaskFirst
            )
            .is_err()
        );

        let mut nan_buf = ok_buf.clone();
        nan_buf[10] = f32::NAN;
        assert!(
            decode_probability_output(
                &[1, 1, 64, 64],
                &nan_buf,
                &res,
                0.5,
                ThresholdComparison::GreaterThan,
                PostprocessOrder::UpstreamMaskFirst
            )
            .is_err()
        );

        let mut logit_buf = ok_buf.clone();
        logit_buf[10] = 3.5; // Raw logit > 1.0 must be rejected
        assert!(
            decode_probability_output(
                &[1, 1, 64, 64],
                &logit_buf,
                &res,
                0.5,
                ThresholdComparison::GreaterThan,
                PostprocessOrder::UpstreamMaskFirst
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn strips_padding_and_distinguishes_strict_gt_vs_ge_threshold()
    -> Result<(), Box<dyn std::error::Error>> {
        let img =
            ImageBuffer::filled(ImageSize::new(64, 32)?, PixelFormat::Rgb8, &[255, 255, 255])?;
        let res = letterbox_resize_aligned(
            &img,
            ImageSize::new(64, 64)?,
            Interpolation::Bilinear,
            [0, 0, 0, 255],
            LetterboxAlignment::TopLeft,
        )?;
        // Put 0.50 in content (rows 0..32) and 1.0 in padding (rows 32..64).
        let mut out = vec![0.0_f32; 64 * 64];
        for y in 0..32 {
            for x in 0..64 {
                out[y * 64 + x] = 0.5;
            }
        }
        for y in 32..64 {
            for x in 0..64 {
                out[y * 64 + x] = 1.0; // must be stripped!
            }
        }

        let gt = decode_probability_output(
            &[1, 1, 64, 64],
            &out,
            &res,
            0.5,
            ThresholdComparison::GreaterThan,
            PostprocessOrder::UpstreamMaskFirst,
        )?;
        assert_eq!(gt.raw_binary_mask.size(), ImageSize::new(64, 32)?);
        assert_eq!(
            gt.raw_binary_mask
                .as_bytes()
                .iter()
                .filter(|&&b| b == 255)
                .count(),
            0
        );

        let ge = decode_probability_output(
            &[1, 1, 64, 64],
            &out,
            &res,
            0.5,
            ThresholdComparison::GreaterOrEqual,
            PostprocessOrder::UpstreamMaskFirst,
        )?;
        assert_eq!(
            ge.raw_binary_mask
                .as_bytes()
                .iter()
                .filter(|&&b| b == 255)
                .count(),
            64 * 32
        );
        Ok(())
    }
}
