//! Region crop planning, overlapping sub-crop splitting for extreme aspect ratios,
//! and model-specific UInt8 letterbox tensor preprocessing.

use ruhmanga_detection::{DetectionBBox, DetectionClass, DetectionRegion};
use ruhmanga_image::{
    AlphaPolicy, ChannelOrder, CropBoundsPolicy, FloatRect, ImageBuffer, ImageLimits, ImageSize,
    PixelFormat, PixelRect, ResizeResult, RoundingPolicy, SpatialTransform, TensorBufferU8,
    TensorLayout, TileConfig, TilePlan, TilingMode, image_to_tensor_u8, letterbox_resize_aligned,
    rasterize_float_rect,
};

use crate::config::{CropExpansionConfig, SegmentationModelContract, SubCropConfig};
use crate::error::{SegmentationError, SegmentationResultError};

/// Single sub-crop rectangle inside an expanded region crop (`[x0, x1) x [y0, y1)` local to crop).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubCropSpec {
    pub index: usize,
    pub local_rect: PixelRect,
}

/// Deterministic crop and optional sub-crop plan for a single text detection region.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionCropPlan {
    pub source_detection_id: String,
    pub source_class: DetectionClass,
    pub original_bbox: DetectionBBox,
    /// Rasterized tight detection box in original image coordinates.
    pub tight_rect: PixelRect,
    /// Expanded crop rectangle clamped to original image bounds.
    pub expanded_crop_rect: PixelRect,
    /// Allowed region rectangle local to `expanded_crop_rect` (used for boundary clipping).
    pub allowed_local_rect: PixelRect,
    /// Optional parent bubble rectangle intersected with `expanded_crop_rect` (local coords).
    pub parent_bubble_local_rect: Option<PixelRect>,
    /// Overlapping sub-crops inside `expanded_crop_rect` (1 element for normal regions).
    pub sub_crops: Vec<SubCropSpec>,
    /// Whether this region exceeded aspect-ratio or sub-crop thresholds.
    pub extreme_aspect_ratio: bool,
}

/// Prepared UInt8 NCHW input tensor + exact letterbox geometry for one inference call.
#[derive(Debug, Clone)]
pub struct PreparedSegmentationInput {
    pub tensor: TensorBufferU8,
    pub resize: ResizeResult,
    pub crop_origin_x: u32,
    pub crop_origin_y: u32,
    pub source_image_size: ImageSize,
}

/// Validates a detection box and computes a deterministic expanded crop & sub-crop plan.
pub fn plan_region_crop(
    region: &DetectionRegion,
    parent_bubble: Option<&DetectionRegion>,
    image_size: ImageSize,
    expansion: &CropExpansionConfig,
    sub_crop: &SubCropConfig,
    limits: &ImageLimits,
    extreme_aspect_threshold: f64,
) -> SegmentationResultError<RegionCropPlan> {
    let b = region.bbox;
    if !b.x1.is_finite() || !b.y1.is_finite() || !b.x2.is_finite() || !b.y2.is_finite() {
        return Err(SegmentationError::InvalidDetectionInput {
            detail: format!("region `{}` has non-finite bounding box", region.id),
        });
    }
    if b.x1 < 0.0 || b.y1 < 0.0 || b.x2 <= b.x1 || b.y2 <= b.y1 {
        return Err(SegmentationError::InvalidDetectionInput {
            detail: format!(
                "region `{}` has invalid or negative bounding box ({}, {}, {}, {})",
                region.id, b.x1, b.y1, b.x2, b.y2
            ),
        });
    }

    let float_rect = FloatRect::from_edges(b.x1, b.y1, b.x2, b.y2)?;
    let tight_rect = rasterize_float_rect(
        float_rect,
        RoundingPolicy::Outward,
        image_size,
        CropBoundsPolicy::Clamped,
    )?;

    let margin_x = ((f64::from(tight_rect.width()) * expansion.relative_ratio).round() as u32)
        .clamp(expansion.min_margin_px, expansion.max_margin_px);
    let margin_y = ((f64::from(tight_rect.height()) * expansion.relative_ratio).round() as u32)
        .clamp(expansion.min_margin_px, expansion.max_margin_px);

    let expanded_x0 = tight_rect.x0().saturating_sub(margin_x);
    let expanded_y0 = tight_rect.y0().saturating_sub(margin_y);
    let expanded_x1 = tight_rect
        .x1()
        .saturating_add(margin_x)
        .min(image_size.width());
    let expanded_y1 = tight_rect
        .y1()
        .saturating_add(margin_y)
        .min(image_size.height());

    let expanded_crop_rect =
        PixelRect::from_edges(expanded_x0, expanded_y0, expanded_x1, expanded_y1)?
            .clip_to(image_size)
            .ok_or_else(|| SegmentationError::InvalidDetectionInput {
                detail: format!(
                    "region `{}` collapsed to empty crop after clipping",
                    region.id
                ),
            })?;

    let crop_pixels = u64::from(expanded_crop_rect.width())
        .checked_mul(u64::from(expanded_crop_rect.height()))
        .ok_or_else(|| SegmentationError::InvalidDetectionInput {
            detail: format!("region `{}` crop pixel count overflow", region.id),
        })?;
    if crop_pixels > expansion.max_crop_pixels || crop_pixels > limits.max_total_pixels {
        return Err(SegmentationError::InvalidDetectionInput {
            detail: format!(
                "region `{}` expanded crop ({}x{} = {crop_pixels} px) exceeds max_crop_pixels ({})",
                region.id,
                expanded_crop_rect.width(),
                expanded_crop_rect.height(),
                expansion.max_crop_pixels
            ),
        });
    }

    // Allowed region inside crop: tight detection box plus small conservative safety margin
    // (smaller for FreeText so masks don't bleed into background artwork).
    let allowed_pad = match region.class {
        DetectionClass::FreeText => margin_x.min(margin_y).min(4),
        DetectionClass::TextInBubble | DetectionClass::Bubble => margin_x.min(margin_y).min(8),
    };
    let mut allowed_global = PixelRect::from_edges(
        tight_rect.x0().saturating_sub(allowed_pad),
        tight_rect.y0().saturating_sub(allowed_pad),
        tight_rect
            .x1()
            .saturating_add(allowed_pad)
            .min(expanded_crop_rect.x1()),
        tight_rect
            .y1()
            .saturating_add(allowed_pad)
            .min(expanded_crop_rect.y1()),
    )?;
    allowed_global = allowed_global
        .intersect(expanded_crop_rect)
        .unwrap_or(expanded_crop_rect);

    let parent_bubble_local_rect = if let Some(pb) = parent_bubble {
        let pb_float = FloatRect::from_edges(pb.bbox.x1, pb.bbox.y1, pb.bbox.x2, pb.bbox.y2)?;
        let pb_rect = rasterize_float_rect(
            pb_float,
            RoundingPolicy::Outward,
            image_size,
            CropBoundsPolicy::Clamped,
        )?;
        pb_rect
            .intersect(expanded_crop_rect)
            .map(|r| global_to_local(r, expanded_crop_rect))
            .transpose()?
    } else {
        None
    };

    let allowed_local_rect = global_to_local(allowed_global, expanded_crop_rect)?;

    let crop_w = expanded_crop_rect.width();
    let crop_h = expanded_crop_rect.height();
    let aspect = (f64::from(crop_w) / f64::from(crop_h)).max(f64::from(crop_h) / f64::from(crop_w));
    let long_side = crop_w.max(crop_h);
    let extreme_aspect_ratio = aspect >= extreme_aspect_threshold;

    let sub_crops = plan_sub_crops(crop_w, crop_h, aspect, long_side, sub_crop, limits)?;

    Ok(RegionCropPlan {
        source_detection_id: region.id.clone(),
        source_class: region.class,
        original_bbox: b,
        tight_rect,
        expanded_crop_rect,
        allowed_local_rect,
        parent_bubble_local_rect,
        sub_crops,
        extreme_aspect_ratio,
    })
}

fn global_to_local(
    global: PixelRect,
    crop_origin: PixelRect,
) -> SegmentationResultError<PixelRect> {
    let x0 = global.x0().saturating_sub(crop_origin.x0());
    let y0 = global.y0().saturating_sub(crop_origin.y0());
    let x1 = global.x1().saturating_sub(crop_origin.x0());
    let y1 = global.y1().saturating_sub(crop_origin.y0());
    Ok(PixelRect::from_edges(x0, y0, x1, y1)?)
}

fn plan_sub_crops(
    crop_w: u32,
    crop_h: u32,
    aspect: f64,
    long_side: u32,
    cfg: &SubCropConfig,
    limits: &ImageLimits,
) -> SegmentationResultError<Vec<SubCropSpec>> {
    let crop_size = ImageSize::new(crop_w, crop_h)?;
    if !cfg.enabled || aspect < cfg.aspect_ratio_trigger || long_side <= cfg.min_long_side_px {
        return Ok(vec![SubCropSpec {
            index: 0,
            local_rect: crop_size.full_rect(),
        }]);
    }

    let tile_cfg = if crop_h >= crop_w {
        TileConfig {
            mode: TilingMode::Vertical,
            max_tile_width: crop_w,
            max_tile_height: cfg.max_sub_crop_span_px.min(crop_h).max(1),
            overlap_x: 0,
            overlap_y: cfg
                .overlap_px
                .min(cfg.max_sub_crop_span_px.saturating_sub(1)),
        }
    } else {
        TileConfig {
            mode: TilingMode::Grid2D,
            max_tile_width: cfg.max_sub_crop_span_px.min(crop_w).max(1),
            max_tile_height: crop_h,
            overlap_x: cfg
                .overlap_px
                .min(cfg.max_sub_crop_span_px.saturating_sub(1)),
            overlap_y: 0,
        }
    };

    let plan = TilePlan::build(crop_size, 3, tile_cfg, limits)?;
    if plan.tiles.len() > cfg.max_sub_crops_per_region {
        // Fallback to single crop if a degenerate input would exceed sub-crop budget;
        // `extreme_aspect_ratio` flag will ensure manual review.
        return Ok(vec![SubCropSpec {
            index: 0,
            local_rect: crop_size.full_rect(),
        }]);
    }

    Ok(plan
        .tiles
        .iter()
        .map(|t| SubCropSpec {
            index: t.index,
            local_rect: t.source_rect,
        })
        .collect())
}

/// Converts a region crop into a raw UInt8 RGB NCHW letterboxed tensor matching `contract`.
///
/// Crucially:
/// - Never applies external normalization (normalization is baked into the ONNX graph).
/// - Uses zero padding (`[0, 0, 0]`) with the model's exact alignment (`TopLeft` vs `Center`).
/// - Flattens RGBA inputs deterministically over white `[255, 255, 255]` without mutating source.
pub fn prepare_segmentation_input(
    crop: &ImageBuffer,
    crop_origin_x: u32,
    crop_origin_y: u32,
    source_image_size: ImageSize,
    contract: &SegmentationModelContract,
    limits: &ImageLimits,
) -> SegmentationResultError<PreparedSegmentationInput> {
    let rgb_crop = match crop.format() {
        PixelFormat::Rgb8 => crop.clone(),
        PixelFormat::Grayscale8 | PixelFormat::Rgba8 => crop.to_rgb8(Some([255, 255, 255]))?,
    };

    let target_size = ImageSize::new(contract.input_size, contract.input_size)?;
    let pad_color = [
        contract.pad_value,
        contract.pad_value,
        contract.pad_value,
        255,
    ];

    let resize = letterbox_resize_aligned(
        &rgb_crop,
        target_size,
        contract.interpolation,
        pad_color,
        contract.letterbox_alignment,
    )?;

    let spatial_transform = Some(
        SpatialTransform::into_crop_local(crop_origin_x, crop_origin_y)?
            .then(resize.forward_transform)?,
    );
    let tensor = image_to_tensor_u8(
        &resize.image,
        TensorLayout::Nchw,
        ChannelOrder::Rgb,
        AlphaPolicy::CompositeOver {
            background: [255, 255, 255],
        },
        true,
        spatial_transform,
        limits,
    )?;

    Ok(PreparedSegmentationInput {
        tensor,
        resize,
        crop_origin_x,
        crop_origin_y,
        source_image_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::LetterboxAlignment;

    #[test]
    fn top_left_letterbox_300x100_to_384x384_produces_exact_padding_and_uint8_nchw()
    -> Result<(), Box<dyn std::error::Error>> {
        let crop = ImageBuffer::filled(
            ImageSize::new(300, 100)?,
            PixelFormat::Rgb8,
            &[200, 100, 50],
        )?;
        let contract = SegmentationModelContract {
            model_id: "comic-text-mask-fp32".to_owned(),
            input_name: "image".to_owned(),
            output_name: "prob".to_owned(),
            input_size: 384,
            letterbox_alignment: LetterboxAlignment::TopLeft,
            interpolation: ruhmanga_image::Interpolation::Bilinear,
            pad_value: 0,
            normalization_embedded: true,
            sigmoid_embedded: true,
            default_threshold: 0.5,
            threshold_comparison: crate::config::ThresholdComparison::GreaterThan,
            predicts_glyph_strokes: false,
        };
        let prep = prepare_segmentation_input(
            &crop,
            10,
            20,
            ImageSize::new(800, 1200)?,
            &contract,
            &ImageLimits::default(),
        )?;
        assert_eq!(prep.tensor.shape, vec![1, 3, 384, 384]);
        assert_eq!(prep.resize.resized_size, ImageSize::new(384, 128)?);
        assert_eq!(prep.resize.padding.left, 0);
        assert_eq!(prep.resize.padding.top, 0);
        assert_eq!(prep.resize.padding.right, 0);
        assert_eq!(prep.resize.padding.bottom, 256);

        // Top-left content pixel (0,0) has RGB=(200, 100, 50)
        let plane = 384 * 384;
        assert_eq!(prep.tensor.data[0], 200);
        assert_eq!(prep.tensor.data[plane], 100);
        assert_eq!(prep.tensor.data[2 * plane], 50);
        // Bottom padding row (y=200, x=0) must be strictly 0
        let pad_idx = 200 * 384;
        assert_eq!(prep.tensor.data[pad_idx], 0);
        assert_eq!(prep.tensor.data[plane + pad_idx], 0);
        assert_eq!(prep.tensor.data[2 * plane + pad_idx], 0);
        Ok(())
    }

    #[test]
    fn center_letterbox_300x100_to_256x256_places_padding_symmetrically()
    -> Result<(), Box<dyn std::error::Error>> {
        let crop =
            ImageBuffer::filled(ImageSize::new(300, 100)?, PixelFormat::Rgb8, &[120, 80, 40])?;
        let contract = SegmentationModelContract {
            model_id: "comic-text-mask-distill-int8".to_owned(),
            input_name: "image".to_owned(),
            output_name: "mask".to_owned(),
            input_size: 256,
            letterbox_alignment: LetterboxAlignment::Center,
            interpolation: ruhmanga_image::Interpolation::Bilinear,
            pad_value: 0,
            normalization_embedded: true,
            sigmoid_embedded: true,
            default_threshold: 0.5,
            threshold_comparison: crate::config::ThresholdComparison::GreaterOrEqual,
            predicts_glyph_strokes: true,
        };
        let prep = prepare_segmentation_input(
            &crop,
            0,
            0,
            ImageSize::new(300, 100)?,
            &contract,
            &ImageLimits::default(),
        )?;
        assert_eq!(prep.tensor.shape, vec![1, 3, 256, 256]);
        assert_eq!(prep.resize.resized_size, ImageSize::new(256, 85)?);
        assert_eq!(prep.resize.padding.left, 0);
        assert_eq!(prep.resize.padding.top, 85);
        assert_eq!(prep.resize.padding.bottom, 86);
        // Top padding row (y=0) is zero; centered row (y=128) is content (120)
        assert_eq!(prep.tensor.data[0], 0);
        assert_eq!(prep.tensor.data[128 * 256], 120);
        Ok(())
    }
}
