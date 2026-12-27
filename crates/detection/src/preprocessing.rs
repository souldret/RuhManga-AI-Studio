//! Verified RT-DETR-v2 preprocessing pipeline using `ruhmanga-image`.
//!
//! Verified upstream contract (`ogkalu/comic-text-and-bubble-detector` `preprocessor_config.json`
//! + ONNX graph inspection):
//! - Direct stretched resize (`ResizeMode::Exact`, NOT letterbox) to `640 x 640`, Bilinear.
//! - RGB channel order (`RGBA8` composited explicitly over white `[255, 255, 255]`, `Grayscale8` -> RGB).
//! - NCHW Float32 `[1, 3, 640, 640]` scaled to `[0.0, 1.0]` (`do_normalize = false`, `do_rescale = true`).
//! - Auxiliary `orig_target_sizes` Int64 `[1, 2]` in **`[width, height]`** order (empirically verified!).

use ruhmanga_image::{
    AlphaPolicy, ChannelOrder, ImageBuffer, ImageLimits, ImageSize, Interpolation, Normalization,
    TensorBufferF32, TensorLayout, TensorPreprocessConfig, image_to_tensor_f32, resize_exact,
};

use crate::error::DetectionResultError;

/// RT-DETR-v2 fixed training & inference spatial dimension (`640 x 640`).
pub const RTDETR_INPUT_SIZE: u32 = 640;

/// Prepared model inputs for a single full-image or single-tile RT-DETR inference call.
#[derive(Debug, Clone)]
pub struct RtdetrPreparedInput {
    /// `images` tensor: Float32 `[1, 3, 640, 640]`, RGB, `[0.0, 1.0]`.
    pub image_tensor: TensorBufferF32,
    /// `orig_target_sizes` tensor data: Int64 `[width, height]` matching the image/tile passed in.
    pub orig_target_sizes: [i64; 2],
    /// Dimensions of the input image/tile before resizing.
    pub source_size: ImageSize,
}

/// Converts a source page or tile into verified RT-DETR-v2 ONNX inputs without letterbox distortion.
pub fn prepare_rtdetr_input(
    source: &ImageBuffer,
    limits: &ImageLimits,
) -> DetectionResultError<RtdetrPreparedInput> {
    let source_size = source.size();
    let target_size = ImageSize::new(RTDETR_INPUT_SIZE, RTDETR_INPUT_SIZE)?;

    // Convert explicitly to RGB8 first so RGBA transparency is deterministically flattened
    // over white comic paper background [255, 255, 255] before bilinear resampling.
    let rgb = source.to_rgb8(Some([255, 255, 255]))?;
    let resized = resize_exact(&rgb, target_size, Interpolation::Bilinear)?;

    let tensor_cfg = TensorPreprocessConfig {
        layout: TensorLayout::Nchw,
        channel_order: ChannelOrder::Rgb,
        alpha_policy: AlphaPolicy::CompositeOver {
            background: [255, 255, 255],
        },
        normalization: Normalization::Scale01,
        include_batch_dim: true,
    };

    let image_tensor = image_to_tensor_f32(&resized.image, &tensor_cfg, None, limits)?;

    Ok(RtdetrPreparedInput {
        image_tensor,
        orig_target_sizes: [
            i64::from(source_size.width()),
            i64::from(source_size.height()),
        ],
        source_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::PixelFormat;

    #[test]
    fn prepares_exact_640x640_nchw_rgb_and_width_height_target_sizes() -> DetectionResultError<()> {
        let limits = ImageLimits::default();
        let non_square = ImageBuffer::filled(
            ImageSize::new(800, 1200)?,
            PixelFormat::Rgba8,
            &[255, 128, 0, 255],
        )?;
        let prepared = prepare_rtdetr_input(&non_square, &limits)?;

        assert_eq!(prepared.image_tensor.shape, vec![1, 3, 640, 640]);
        assert_eq!(prepared.orig_target_sizes, [800, 1200]);
        assert!((prepared.image_tensor.data[0] - 1.0).abs() < 1e-6);
        let plane = 640 * 640;
        assert!((prepared.image_tensor.data[plane] - (128.0 / 255.0)).abs() < 1e-5);
        assert!((prepared.image_tensor.data[plane * 2] - 0.0).abs() < 1e-6);

        let gray = ImageBuffer::filled(ImageSize::new(333, 501)?, PixelFormat::Grayscale8, &[100])?;
        let prep_gray = prepare_rtdetr_input(&gray, &limits)?;
        assert_eq!(prep_gray.image_tensor.shape, vec![1, 3, 640, 640]);
        assert_eq!(prep_gray.orig_target_sizes, [333, 501]);
        Ok(())
    }
}
