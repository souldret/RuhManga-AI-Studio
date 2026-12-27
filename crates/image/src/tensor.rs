//! Runtime-independent AI tensor preprocessing (NCHW/NHWC, RGB/BGR/Gray, configurable normalization).
//!
//! Intentionally decoupled from ONNX Runtime (`ort`) so `ruhmanga-image` runs with zero ML runtime dependencies.

use serde::{Deserialize, Serialize};

use crate::buffer::{ImageBuffer, PixelFormat};
use crate::error::{ImageError, ImageResult};
use crate::geometry::ImageSize;
use crate::limits::ImageLimits;
use crate::transform::SpatialTransform;

/// Memory layout of the output tensor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TensorLayout {
    /// Channel-first (`[N, C, H, W]` or `[C, H, W]`).
    Nchw,
    /// Channel-last (`[N, H, W, C]` or `[H, W, C]`).
    Nhwc,
}

/// Target channel ordering for model input tensors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelOrder {
    Rgb,
    Bgr,
    Grayscale,
}

impl ChannelOrder {
    /// Expected number of channels for this ordering.
    #[must_use]
    pub const fn channels(self) -> usize {
        match self {
            Self::Rgb | Self::Bgr => 3,
            Self::Grayscale => 1,
        }
    }
}

/// Explicit policy for handling `Rgba8` alpha channels during tensor conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "policy", rename_all = "snake_case")]
pub enum AlphaPolicy {
    /// Reject `Rgba8` input unless caller converts explicitly beforehand.
    Reject,
    /// Drop the alpha channel, keeping raw RGB channels.
    Drop,
    /// Composite straight alpha over the given RGB background color before conversion.
    CompositeOver { background: [u8; 3] },
}

/// Configurable numeric normalization applied when producing `f32` tensors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Normalization {
    /// Raw `[0.0, 255.0]` float32 values with no scaling.
    None,
    /// Scale `[0, 255]` linearly to `[0.0, 1.0]` (`v / 255.0`).
    Scale01,
    /// Scale `[0, 255]` linearly to `[-1.0, 1.0]` (`v / 127.5 - 1.0`).
    ScaleNeg1Pos1,
    /// Standard `(v / 255.0 - mean[c]) / std[c]` per channel (ImageNet/vision standard).
    MeanStd { mean: Vec<f32>, std: Vec<f32> },
    /// Arbitrary per-channel affine `v * scale[c] + offset[c]` on raw `[0.0, 255.0]` values.
    ScaleOffset { scale: Vec<f32>, offset: Vec<f32> },
}

/// Complete, model-customizable preprocessing configuration for image -> tensor conversion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TensorPreprocessConfig {
    pub layout: TensorLayout,
    pub channel_order: ChannelOrder,
    pub alpha_policy: AlphaPolicy,
    pub normalization: Normalization,
    /// Prepends leading batch axis `1` (`[1, C, H, W]` or `[1, H, W, C]`).
    pub include_batch_dim: bool,
}

impl Default for TensorPreprocessConfig {
    fn default() -> Self {
        Self {
            layout: TensorLayout::Nchw,
            channel_order: ChannelOrder::Rgb,
            alpha_policy: AlphaPolicy::CompositeOver {
                background: [255, 255, 255],
            },
            normalization: Normalization::Scale01,
            include_batch_dim: true,
        }
    }
}

/// Runtime-independent owned `f32` tensor buffer with explicit layout and spatial metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct TensorBufferF32 {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
    pub layout: TensorLayout,
    pub channel_order: ChannelOrder,
    pub image_size: ImageSize,
    pub spatial_transform: Option<SpatialTransform>,
}

/// Runtime-independent owned `u8` tensor buffer (`No normalization`).
#[derive(Debug, Clone, PartialEq)]
pub struct TensorBufferU8 {
    pub shape: Vec<usize>,
    pub data: Vec<u8>,
    pub layout: TensorLayout,
    pub channel_order: ChannelOrder,
    pub image_size: ImageSize,
    pub spatial_transform: Option<SpatialTransform>,
}

/// Converts `image` into a `TensorBufferF32` according to `config` and `limits`.
pub fn image_to_tensor_f32(
    image: &ImageBuffer,
    config: &TensorPreprocessConfig,
    spatial_transform: Option<SpatialTransform>,
    limits: &ImageLimits,
) -> ImageResult<TensorBufferF32> {
    let channels = config.channel_order.channels();
    validate_normalization(&config.normalization, channels)?;

    let prepared = prepare_channel_source(image, config.channel_order, config.alpha_policy)?;
    let (shape, element_count) = compute_tensor_shape(
        prepared.size(),
        channels,
        config.layout,
        config.include_batch_dim,
    )?;

    let tensor_bytes = (element_count as u64)
        .checked_mul(std::mem::size_of::<f32>() as u64)
        .ok_or(ImageError::ArithmeticOverflow {
            context: "f32 tensor byte size",
        })?;
    limits.validate_temporary_bytes(tensor_bytes)?;

    let mut data = Vec::new();
    data.try_reserve_exact(element_count)
        .map_err(|_| ImageError::LimitExceeded {
            limit: "allocation_capacity",
            actual: tensor_bytes,
            max: limits.max_temporary_bytes,
        })?;

    let (scales, offsets) = resolve_affine_norm(&config.normalization, channels)?;
    let w = prepared.width() as usize;
    let h = prepared.height() as usize;
    let hw = w.checked_mul(h).ok_or(ImageError::ArithmeticOverflow {
        context: "tensor w * h",
    })?;
    let src = prepared.as_bytes();

    match config.layout {
        TensorLayout::Nhwc => match config.channel_order {
            ChannelOrder::Grayscale => {
                for &v in src {
                    data.push(f32::from(v) * scales[0] + offsets[0]);
                }
            }
            ChannelOrder::Rgb => {
                for px in src.as_chunks::<3>().0 {
                    data.push(f32::from(px[0]) * scales[0] + offsets[0]);
                    data.push(f32::from(px[1]) * scales[1] + offsets[1]);
                    data.push(f32::from(px[2]) * scales[2] + offsets[2]);
                }
            }
            ChannelOrder::Bgr => {
                for px in src.as_chunks::<3>().0 {
                    data.push(f32::from(px[2]) * scales[0] + offsets[0]);
                    data.push(f32::from(px[1]) * scales[1] + offsets[1]);
                    data.push(f32::from(px[0]) * scales[2] + offsets[2]);
                }
            }
        },
        TensorLayout::Nchw => {
            data.resize(element_count, 0.0_f32);
            match config.channel_order {
                ChannelOrder::Grayscale => {
                    for (idx, &v) in src.iter().enumerate() {
                        data[idx] = f32::from(v) * scales[0] + offsets[0];
                    }
                }
                ChannelOrder::Rgb => {
                    let (plane_c0, rest) = data.split_at_mut(hw);
                    let (plane_c1, plane_c2) = rest.split_at_mut(hw);
                    for (idx, px) in src.as_chunks::<3>().0.iter().enumerate() {
                        plane_c0[idx] = f32::from(px[0]) * scales[0] + offsets[0];
                        plane_c1[idx] = f32::from(px[1]) * scales[1] + offsets[1];
                        plane_c2[idx] = f32::from(px[2]) * scales[2] + offsets[2];
                    }
                }
                ChannelOrder::Bgr => {
                    let (plane_c0, rest) = data.split_at_mut(hw);
                    let (plane_c1, plane_c2) = rest.split_at_mut(hw);
                    for (idx, px) in src.as_chunks::<3>().0.iter().enumerate() {
                        plane_c0[idx] = f32::from(px[2]) * scales[0] + offsets[0];
                        plane_c1[idx] = f32::from(px[1]) * scales[1] + offsets[1];
                        plane_c2[idx] = f32::from(px[0]) * scales[2] + offsets[2];
                    }
                }
            }
        }
    }

    Ok(TensorBufferF32 {
        shape,
        data,
        layout: config.layout,
        channel_order: config.channel_order,
        image_size: prepared.size(),
        spatial_transform,
    })
}

/// Converts `image` into a `TensorBufferU8` (raw `u8` values in requested channel order & layout).
pub fn image_to_tensor_u8(
    image: &ImageBuffer,
    layout: TensorLayout,
    channel_order: ChannelOrder,
    alpha_policy: AlphaPolicy,
    include_batch_dim: bool,
    spatial_transform: Option<SpatialTransform>,
    limits: &ImageLimits,
) -> ImageResult<TensorBufferU8> {
    let channels = channel_order.channels();
    let prepared = prepare_channel_source(image, channel_order, alpha_policy)?;
    let (shape, element_count) =
        compute_tensor_shape(prepared.size(), channels, layout, include_batch_dim)?;

    limits.validate_temporary_bytes(element_count as u64)?;
    let mut data = Vec::new();
    data.try_reserve_exact(element_count)
        .map_err(|_| ImageError::LimitExceeded {
            limit: "allocation_capacity",
            actual: element_count as u64,
            max: limits.max_temporary_bytes,
        })?;

    let hw = (prepared.width() as usize)
        .checked_mul(prepared.height() as usize)
        .ok_or(ImageError::ArithmeticOverflow {
            context: "u8 tensor w * h",
        })?;
    let src = prepared.as_bytes();

    match layout {
        TensorLayout::Nhwc => match channel_order {
            ChannelOrder::Grayscale | ChannelOrder::Rgb => data.extend_from_slice(src),
            ChannelOrder::Bgr => {
                for px in src.as_chunks::<3>().0 {
                    data.extend_from_slice(&[px[2], px[1], px[0]]);
                }
            }
        },
        TensorLayout::Nchw => {
            data.resize(element_count, 0);
            match channel_order {
                ChannelOrder::Grayscale => data.copy_from_slice(src),
                ChannelOrder::Rgb => {
                    let (p0, rest) = data.split_at_mut(hw);
                    let (p1, p2) = rest.split_at_mut(hw);
                    for (i, px) in src.as_chunks::<3>().0.iter().enumerate() {
                        p0[i] = px[0];
                        p1[i] = px[1];
                        p2[i] = px[2];
                    }
                }
                ChannelOrder::Bgr => {
                    let (p0, rest) = data.split_at_mut(hw);
                    let (p1, p2) = rest.split_at_mut(hw);
                    for (i, px) in src.as_chunks::<3>().0.iter().enumerate() {
                        p0[i] = px[2];
                        p1[i] = px[1];
                        p2[i] = px[0];
                    }
                }
            }
        }
    }

    Ok(TensorBufferU8 {
        shape,
        data,
        layout,
        channel_order,
        image_size: prepared.size(),
        spatial_transform,
    })
}

fn prepare_channel_source(
    image: &ImageBuffer,
    channel_order: ChannelOrder,
    alpha_policy: AlphaPolicy,
) -> ImageResult<ImageBuffer> {
    let alpha_bg = match (image.format(), alpha_policy) {
        (PixelFormat::Rgba8, AlphaPolicy::Reject) => {
            return Err(ImageError::InvalidTensor {
                detail: "input image is Rgba8 and AlphaPolicy::Reject is active; convert or choose Drop/CompositeOver".to_owned(),
            });
        }
        (PixelFormat::Rgba8, AlphaPolicy::Drop) => None,
        (PixelFormat::Rgba8, AlphaPolicy::CompositeOver { background }) => Some(background),
        _ => None,
    };

    match channel_order {
        ChannelOrder::Rgb | ChannelOrder::Bgr => image.to_rgb8(alpha_bg),
        ChannelOrder::Grayscale => image.to_grayscale8(alpha_bg),
    }
}

fn compute_tensor_shape(
    size: ImageSize,
    channels: usize,
    layout: TensorLayout,
    include_batch_dim: bool,
) -> ImageResult<(Vec<usize>, usize)> {
    let w = usize::try_from(size.width()).map_err(|_| ImageError::ArithmeticOverflow {
        context: "tensor width to usize",
    })?;
    let h = usize::try_from(size.height()).map_err(|_| ImageError::ArithmeticOverflow {
        context: "tensor height to usize",
    })?;

    let shape = match (include_batch_dim, layout) {
        (true, TensorLayout::Nchw) => vec![1, channels, h, w],
        (false, TensorLayout::Nchw) => vec![channels, h, w],
        (true, TensorLayout::Nhwc) => vec![1, h, w, channels],
        (false, TensorLayout::Nhwc) => vec![h, w, channels],
    };

    let mut total = 1_usize;
    for &dim in &shape {
        total = total
            .checked_mul(dim)
            .ok_or(ImageError::ArithmeticOverflow {
                context: "tensor shape element product",
            })?;
    }

    Ok((shape, total))
}

fn validate_normalization(norm: &Normalization, channels: usize) -> ImageResult<()> {
    match norm {
        Normalization::None | Normalization::Scale01 | Normalization::ScaleNeg1Pos1 => Ok(()),
        Normalization::MeanStd { mean, std } => {
            if mean.len() != channels || std.len() != channels {
                return Err(ImageError::InvalidTensor {
                    detail: format!(
                        "mean (len {}) and std (len {}) must match channel count ({channels})",
                        mean.len(),
                        std.len()
                    ),
                });
            }
            for (&m, &s) in mean.iter().zip(std.iter()) {
                if !m.is_finite() || !s.is_finite() {
                    return Err(ImageError::InvalidTensor {
                        detail: "mean and std parameters must be finite (no NaN or Infinity)"
                            .to_owned(),
                    });
                }
                if s <= 0.0 {
                    return Err(ImageError::InvalidTensor {
                        detail: format!("std value must be > 0, got {s}"),
                    });
                }
            }
            Ok(())
        }
        Normalization::ScaleOffset { scale, offset } => {
            if scale.len() != channels || offset.len() != channels {
                return Err(ImageError::InvalidTensor {
                    detail: format!(
                        "scale (len {}) and offset (len {}) must match channel count ({channels})",
                        scale.len(),
                        offset.len()
                    ),
                });
            }
            for (&s, &o) in scale.iter().zip(offset.iter()) {
                if !s.is_finite() || !o.is_finite() {
                    return Err(ImageError::InvalidTensor {
                        detail: "scale and offset parameters must be finite".to_owned(),
                    });
                }
            }
            Ok(())
        }
    }
}

fn resolve_affine_norm(norm: &Normalization, channels: usize) -> ImageResult<(Vec<f32>, Vec<f32>)> {
    match norm {
        Normalization::None => Ok((vec![1.0; channels], vec![0.0; channels])),
        Normalization::Scale01 => Ok((vec![1.0 / 255.0; channels], vec![0.0; channels])),
        Normalization::ScaleNeg1Pos1 => Ok((vec![1.0 / 127.5; channels], vec![-1.0; channels])),
        Normalization::MeanStd { mean, std } => {
            // (v / 255.0 - mean) / std = v * (1 / (255 * std)) + (-mean / std)
            let scales = std.iter().map(|&s| 1.0 / (255.0 * s)).collect();
            let offsets = mean.iter().zip(std.iter()).map(|(&m, &s)| -m / s).collect();
            Ok((scales, offsets))
        }
        Normalization::ScaleOffset { scale, offset } => Ok((scale.clone(), offset.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_pixel_nchw_and_nhwc_rgb_bgr_layouts_match_exact_memory_order() -> ImageResult<()> {
        // 2x1 RGB image: pixel0 = [255, 128, 0], pixel1 = [0, 64, 255]
        let img = ImageBuffer::from_raw(
            ImageSize::new(2, 1)?,
            PixelFormat::Rgb8,
            vec![255, 128, 0, 0, 64, 255],
        )?;
        let limits = ImageLimits::default();

        // NCHW RGB 0..1 -> plane R=[1.0, 0.0], G=[128/255, 64/255], B=[0.0, 1.0]
        let nchw_rgb =
            image_to_tensor_f32(&img, &TensorPreprocessConfig::default(), None, &limits)?;
        assert_eq!(nchw_rgb.shape, vec![1, 3, 1, 2]);
        assert!((nchw_rgb.data[0] - 1.0).abs() < 1e-6);
        assert!((nchw_rgb.data[1] - 0.0).abs() < 1e-6);
        assert!((nchw_rgb.data[2] - (128.0 / 255.0)).abs() < 1e-5);
        assert!((nchw_rgb.data[3] - (64.0 / 255.0)).abs() < 1e-5);
        assert!((nchw_rgb.data[4] - 0.0).abs() < 1e-6);
        assert!((nchw_rgb.data[5] - 1.0).abs() < 1e-6);

        // NHWC BGR 0..1 -> pixel0=[0, 128/255, 1.0], pixel1=[1.0, 64/255, 0]
        let bgr_cfg = TensorPreprocessConfig {
            layout: TensorLayout::Nhwc,
            channel_order: ChannelOrder::Bgr,
            alpha_policy: AlphaPolicy::Drop,
            normalization: Normalization::Scale01,
            include_batch_dim: true,
        };
        let nhwc_bgr = image_to_tensor_f32(&img, &bgr_cfg, None, &limits)?;
        assert_eq!(nhwc_bgr.shape, vec![1, 1, 2, 3]);
        assert!((nhwc_bgr.data[0] - 0.0).abs() < 1e-6);
        assert!((nhwc_bgr.data[1] - (128.0 / 255.0)).abs() < 1e-5);
        assert!((nhwc_bgr.data[2] - 1.0).abs() < 1e-6);
        assert!((nhwc_bgr.data[3] - 1.0).abs() < 1e-6);
        assert!((nhwc_bgr.data[4] - (64.0 / 255.0)).abs() < 1e-5);
        assert!((nhwc_bgr.data[5] - 0.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn rejects_invalid_normalization_and_rejected_alpha() -> ImageResult<()> {
        let limits = ImageLimits::default();
        let rgba = ImageBuffer::zeros(ImageSize::new(2, 2)?, PixelFormat::Rgba8)?;

        // Reject alpha policy
        let reject_cfg = TensorPreprocessConfig {
            alpha_policy: AlphaPolicy::Reject,
            ..TensorPreprocessConfig::default()
        };
        assert!(image_to_tensor_f32(&rgba, &reject_cfg, None, &limits).is_err());

        // Zero std
        let zero_std = TensorPreprocessConfig {
            normalization: Normalization::MeanStd {
                mean: vec![0.5, 0.5, 0.5],
                std: vec![0.5, 0.0, 0.5],
            },
            ..TensorPreprocessConfig::default()
        };
        assert!(image_to_tensor_f32(&rgba, &zero_std, None, &limits).is_err());

        // NaN mean
        let nan_mean = TensorPreprocessConfig {
            normalization: Normalization::MeanStd {
                mean: vec![f32::NAN, 0.5, 0.5],
                std: vec![0.5, 0.5, 0.5],
            },
            ..TensorPreprocessConfig::default()
        };
        assert!(image_to_tensor_f32(&rgba, &nan_mean, None, &limits).is_err());

        // Channel mismatch (2 values for 3-channel RGB)
        let bad_len = TensorPreprocessConfig {
            normalization: Normalization::MeanStd {
                mean: vec![0.5, 0.5],
                std: vec![0.5, 0.5],
            },
            ..TensorPreprocessConfig::default()
        };
        assert!(image_to_tensor_f32(&rgba, &bad_len, None, &limits).is_err());
        Ok(())
    }
}
