//! Configuration structures, model contracts, presets, and policies for `ruhmanga-segmentation`.

use ruhmanga_image::{Interpolation, LetterboxAlignment};
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{ModelKind, ModelManifest};
use serde::{Deserialize, Serialize};

use crate::error::{SegmentationError, SegmentationResultError};

/// Threshold comparison operator required by a segmentation model's upstream contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdComparison {
    /// Strict `prob > threshold` (upstream `TareHimself/comic-text-mask` / `DeWoke/comic-text-mask-onnx`).
    GreaterThan,
    /// Inclusive `prob >= threshold` (upstream `cinderella233/comic-text-mask-distill`).
    GreaterOrEqual,
}

impl ThresholdComparison {
    /// Evaluates whether `prob` crosses `threshold` under this model contract.
    #[must_use]
    pub fn is_foreground(self, prob: f32, threshold: f32) -> bool {
        match self {
            Self::GreaterThan => prob > threshold,
            Self::GreaterOrEqual => prob >= threshold,
        }
    }
}

/// Verified runtime I/O contract extracted from a segmentation `ModelManifest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationModelContract {
    pub model_id: String,
    pub input_name: String,
    pub output_name: String,
    pub input_size: u32,
    pub letterbox_alignment: LetterboxAlignment,
    pub interpolation: Interpolation,
    pub pad_value: u8,
    pub normalization_embedded: bool,
    pub sigmoid_embedded: bool,
    pub default_threshold: f32,
    pub threshold_comparison: ThresholdComparison,
    pub predicts_glyph_strokes: bool,
}

impl SegmentationModelContract {
    /// Derives and validates the runtime segmentation contract from a trusted `ModelManifest`.
    pub fn from_manifest(manifest: &ModelManifest) -> SegmentationResultError<Self> {
        if manifest.model_kind != ModelKind::Segmentation {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "model `{}` has kind `{:?}`, expected `Segmentation`",
                    manifest.model_id, manifest.model_kind
                ),
            });
        }

        let input = manifest.input_metadata.first().ok_or_else(|| {
            SegmentationError::InvalidModelContract {
                detail: format!("model `{}` manifest defines no inputs", manifest.model_id),
            }
        })?;
        let output = manifest.output_metadata.first().ok_or_else(|| {
            SegmentationError::InvalidModelContract {
                detail: format!("model `{}` manifest defines no outputs", manifest.model_id),
            }
        })?;

        if input.dtype != "uint8" {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "model `{}` input `{}` has unsupported dtype `{}` (expected `uint8`)",
                    manifest.model_id, input.name, input.dtype
                ),
            });
        }
        if output.dtype != "float32" {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "model `{}` output `{}` has unsupported dtype `{}` (expected `float32`)",
                    manifest.model_id, output.name, output.dtype
                ),
            });
        }

        let pre = manifest.preprocessing.as_ref().ok_or_else(|| {
            SegmentationError::InvalidModelContract {
                detail: format!(
                    "model `{}` manifest has no preprocessing specification",
                    manifest.model_id
                ),
            }
        })?;

        let target_w = pre
            .target_width
            .ok_or_else(|| SegmentationError::InvalidModelContract {
                detail: format!("model `{}` missing target_width", manifest.model_id),
            })?;
        let target_h =
            pre.target_height
                .ok_or_else(|| SegmentationError::InvalidModelContract {
                    detail: format!("model `{}` missing target_height", manifest.model_id),
                })?;
        if target_w == 0 || target_w != target_h {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "model `{}` requires square positive input dimensions, got {target_w}x{target_h}",
                    manifest.model_id
                ),
            });
        }

        let alignment = match pre.resize_mode.as_str() {
            "letterbox_top_left" => LetterboxAlignment::TopLeft,
            "letterbox_center" | "letterbox" => LetterboxAlignment::Center,
            other => {
                return Err(SegmentationError::InvalidModelContract {
                    detail: format!(
                        "model `{}` uses unsupported segmentation resize_mode `{other}`",
                        manifest.model_id
                    ),
                });
            }
        };

        let interpolation = match pre.interpolation.as_deref() {
            Some("nearest") => Interpolation::Nearest,
            Some("bicubic") => Interpolation::Bicubic,
            Some("lanczos3") => Interpolation::Lanczos3,
            _ => Interpolation::Bilinear,
        };

        let normalization_embedded = pre.normalization == "embedded_in_graph";
        if !normalization_embedded {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "model `{}` specifies normalization `{}`; Comic Text Mask runner expects `embedded_in_graph` for UInt8 input",
                    manifest.model_id, pre.normalization
                ),
            });
        }

        let post = manifest.postprocessing.as_ref();
        let default_threshold = post
            .and_then(|p| p.default_confidence_threshold)
            .unwrap_or(0.5);
        let notes = post.and_then(|p| p.notes.as_deref()).unwrap_or_default();
        let threshold_comparison = if notes.contains(">=") {
            ThresholdComparison::GreaterOrEqual
        } else {
            ThresholdComparison::GreaterThan
        };
        let predicts_glyph_strokes = notes.to_ascii_lowercase().contains("stroke");

        Ok(Self {
            model_id: manifest.model_id.clone(),
            input_name: input.name.clone(),
            output_name: output.name.clone(),
            input_size: target_w,
            letterbox_alignment: alignment,
            interpolation,
            pad_value: 0,
            normalization_embedded,
            sigmoid_embedded: true,
            default_threshold,
            threshold_comparison,
            predicts_glyph_strokes,
        })
    }
}

/// Order of thresholding vs. resizing when restoring the letterboxed probability output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostprocessOrder {
    /// Upstream reference behavior: threshold at model canvas -> strip padding -> nearest resize to crop.
    #[default]
    UpstreamMaskFirst,
    /// Alternative: strip padding -> bilinear resize probability map to crop -> threshold at crop resolution.
    ProbResizeFirst,
}

/// Mask refinement quality preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskPreset {
    /// Minimal intervention on model output (thresholded & restored binary mask only).
    Raw,
    /// Prioritizes artwork preservation (0 or minimal dilation, strict clipping & protection).
    Conservative,
    /// Controlled edge coverage (1 px adaptive dilation for text-in-bubble, punctuation-preserving).
    #[default]
    Balanced,
}

/// Processing policy for `DetectionClass::FreeText` (SFX, captions, signs outside bubbles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreeTextPolicy {
    /// Keep region metadata, do not run active cleaning mask inclusion.
    Preserve,
    /// Segment with AI so reviewer can inspect, but never mark eligible for automatic cleaning.
    #[default]
    SegmentForReview,
    /// Segment with conservative refinement; still subject to all quality/artwork review checks.
    Conservative,
}

/// Policy for validating source image identity against `DetectionResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceValidationPolicy {
    /// Require matching dimensions AND matching `source_fingerprint`; reject legacy JSONs lacking a fingerprint.
    #[default]
    Strict,
    /// Require matching dimensions; allow legacy JSONs with `source_fingerprint = None` (still rejects mismatched fingerprints).
    AllowUnverifiedLegacy,
}

/// Configurable crop margin expansion around each detected text bounding box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CropExpansionConfig {
    /// Relative margin per side as a fraction of box width/height (e.g. `0.10` = 10%).
    pub relative_ratio: f64,
    /// Minimum margin added on each side in pixels (clamped to image bounds).
    pub min_margin_px: u32,
    /// Maximum margin added on each side in pixels.
    pub max_margin_px: u32,
    /// Safety cap on single crop pixel area (`width * height`).
    pub max_crop_pixels: u64,
}

impl Default for CropExpansionConfig {
    fn default() -> Self {
        Self {
            relative_ratio: 0.10,
            min_margin_px: 4,
            max_margin_px: 48,
            max_crop_pixels: 16_000_000,
        }
    }
}

/// Sub-crop splitting policy for extreme aspect ratio or oversized text regions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubCropConfig {
    pub enabled: bool,
    /// Trigger overlapping sub-crops when `max(w/h, h/w) >= aspect_ratio_trigger` and long side exceeds `min_long_side_px`.
    pub aspect_ratio_trigger: f64,
    pub min_long_side_px: u32,
    /// Maximum sub-crop span along the split axis.
    pub max_sub_crop_span_px: u32,
    /// Overlap between adjacent sub-crops in pixels.
    pub overlap_px: u32,
    /// Hard safety limit on sub-crops generated for a single region.
    pub max_sub_crops_per_region: usize,
}

impl Default for SubCropConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            aspect_ratio_trigger: 4.5,
            min_long_side_px: 512,
            max_sub_crop_span_px: 768,
            overlap_px: 96,
            max_sub_crops_per_region: 16,
        }
    }
}

/// Morphological refinement & artwork protection settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefinementConfig {
    /// Optional explicit dilation override in pixels (`None` uses preset-adaptive value).
    pub dilation_px_override: Option<u8>,
    /// Optional erosion radius in pixels (`0` disabled by default).
    pub erosion_px: u8,
    /// Morphological opening radius (`0` disabled by default; preserves small punctuation).
    pub opening_px: u8,
    /// Morphological closing radius (`0` disabled by default; avoids filling letter counters).
    pub closing_px: u8,
    /// Clip refined mask strictly to the region's allowed bounds.
    pub clip_to_allowed_region: bool,
    /// Enable artwork / bubble-border protection heuristics.
    pub enable_protection: bool,
    /// Maximum refined-to-raw pixel expansion ratio before flagging excessive expansion.
    pub max_expansion_ratio: f32,
    /// Keep small connected components (periods, commas, dakuten) from being erased by opening/erosion.
    pub preserve_small_components: bool,
}

impl Default for RefinementConfig {
    fn default() -> Self {
        Self {
            dilation_px_override: None,
            erosion_px: 0,
            opening_px: 0,
            closing_px: 0,
            clip_to_allowed_region: true,
            enable_protection: true,
            max_expansion_ratio: 2.0,
            preserve_small_components: true,
        }
    }
}

/// Configurable thresholds for heuristic mask quality & review flagging.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityThresholds {
    pub min_coverage_ratio: f32,
    pub max_coverage_text_in_bubble: f32,
    pub max_coverage_free_text: f32,
    pub near_full_region_ratio: f32,
    pub boundary_contact_warn_ratio: f32,
    pub uncertain_prob_low: f32,
    pub uncertain_prob_high: f32,
    pub max_uncertain_pixel_ratio: f32,
    pub min_short_side_px: u32,
    pub extreme_aspect_ratio: f64,
    pub low_detection_confidence: f32,
    pub high_gradient_overlap_warn_ratio: f32,
}

impl Default for QualityThresholds {
    fn default() -> Self {
        Self {
            min_coverage_ratio: 0.002,
            max_coverage_text_in_bubble: 0.90,
            max_coverage_free_text: 0.80,
            near_full_region_ratio: 0.95,
            boundary_contact_warn_ratio: 0.15,
            uncertain_prob_low: 0.30,
            uncertain_prob_high: 0.70,
            max_uncertain_pixel_ratio: 0.25,
            min_short_side_px: 18,
            extreme_aspect_ratio: 8.0,
            low_detection_confidence: 0.45,
            high_gradient_overlap_warn_ratio: 0.35,
        }
    }
}

/// Complete segmentation execution configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationConfig {
    pub device: ComputeDevice,
    pub cuda_device_id: i32,
    /// Optional probability threshold override in `(0.0, 1.0)`. `None` uses the model contract default (`0.5`).
    pub threshold: Option<f32>,
    pub postprocess_order: PostprocessOrder,
    pub preset: MaskPreset,
    pub free_text_policy: FreeTextPolicy,
    pub source_validation: SourceValidationPolicy,
    pub crop_expansion: CropExpansionConfig,
    pub sub_crop: SubCropConfig,
    pub refinement: RefinementConfig,
    pub quality: QualityThresholds,
    /// Whether to write per-region debug crops, raw masks, and overlays.
    pub generate_debug_artifacts: bool,
    /// Whether to also export probability heatmaps (only when `generate_debug_artifacts = true`).
    pub generate_heatmaps: bool,
    /// Alpha blend strength for visual overlay masks in `[0.0, 1.0]`.
    pub overlay_alpha: f32,
    /// Optional cap on preview overlay longest dimension for huge webtoons (actual masks stay full-res).
    pub max_overlay_dimension: Option<u32>,
    /// Whether existing files inside the output directory may be overwritten (source image is NEVER overwritten).
    pub overwrite: bool,
}

impl Default for SegmentationConfig {
    fn default() -> Self {
        Self {
            device: ComputeDevice::Auto,
            cuda_device_id: 0,
            threshold: None,
            postprocess_order: PostprocessOrder::UpstreamMaskFirst,
            preset: MaskPreset::Balanced,
            free_text_policy: FreeTextPolicy::SegmentForReview,
            source_validation: SourceValidationPolicy::Strict,
            crop_expansion: CropExpansionConfig::default(),
            sub_crop: SubCropConfig::default(),
            refinement: RefinementConfig::default(),
            quality: QualityThresholds::default(),
            generate_debug_artifacts: false,
            generate_heatmaps: false,
            overlay_alpha: 0.45,
            max_overlay_dimension: Some(16_384),
            overwrite: false,
        }
    }
}

impl SegmentationConfig {
    /// Validates all numeric invariants before running inference.
    pub fn validate(&self) -> SegmentationResultError<()> {
        if let Some(t) = self.threshold
            && (!t.is_finite() || t <= 0.0 || t >= 1.0)
        {
            return Err(SegmentationError::InvalidConfig {
                detail: format!("threshold must be finite in (0.0, 1.0), got {t}"),
            });
        }
        if !self.crop_expansion.relative_ratio.is_finite()
            || self.crop_expansion.relative_ratio < 0.0
            || self.crop_expansion.relative_ratio > 1.0
        {
            return Err(SegmentationError::InvalidConfig {
                detail: format!(
                    "crop_expansion.relative_ratio must be in [0.0, 1.0], got {}",
                    self.crop_expansion.relative_ratio
                ),
            });
        }
        if self.crop_expansion.min_margin_px > self.crop_expansion.max_margin_px {
            return Err(SegmentationError::InvalidConfig {
                detail: format!(
                    "crop_expansion.min_margin_px ({}) > max_margin_px ({})",
                    self.crop_expansion.min_margin_px, self.crop_expansion.max_margin_px
                ),
            });
        }
        if self.crop_expansion.max_crop_pixels == 0 {
            return Err(SegmentationError::InvalidConfig {
                detail: "crop_expansion.max_crop_pixels must be > 0".to_owned(),
            });
        }
        if self.sub_crop.enabled
            && (self.sub_crop.max_sub_crop_span_px <= self.sub_crop.overlap_px
                || self.sub_crop.max_sub_crops_per_region == 0)
        {
            return Err(SegmentationError::InvalidConfig {
                detail: "sub_crop.overlap_px must be smaller than max_sub_crop_span_px and max_sub_crops_per_region > 0"
                    .to_owned(),
            });
        }
        if !self.overlay_alpha.is_finite() || !(0.0..=1.0).contains(&self.overlay_alpha) {
            return Err(SegmentationError::InvalidConfig {
                detail: format!(
                    "overlay_alpha must be in [0.0, 1.0], got {}",
                    self.overlay_alpha
                ),
            });
        }
        Ok(())
    }
}
