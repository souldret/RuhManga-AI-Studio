//! Type-safe cleaner configuration, modes, strategies, FreeText policies, and LaMa inpainting settings.

use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::DEFAULT_INPAINTING_MODEL_ID;
use serde::{Deserialize, Serialize};

use crate::error::{CleanerError, CleanerResultError};

/// High-level cleaning execution mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningMode {
    /// Adaptive selection: SolidFill -> GradientReconstruction -> ClassicalInpainting -> LaMaAI.
    Auto,
    /// Never load or invoke LaMa ONNX; use only classical methods (complex regions flagged for review).
    ClassicalOnly,
    /// Process every authorized region with LaMa ONNX (still enforces authorization & pixel protection!).
    AiOnly,
    /// Adaptive cleaning for speech-bubble text while preserving all FreeText regions untouched.
    PreserveFreeText,
}

/// Concrete cleaning strategy selected or attempted for a single region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningStrategy {
    Preserve,
    SolidFill,
    GradientReconstruction,
    ClassicalInpainting,
    LaMaAi,
    ManualReview,
}

/// Policy governing non-bubble `FreeText` regions (SFX, signs, narration, artwork overlays).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreeTextCleaningPolicy {
    /// Always preserve FreeText untouched in automatic mode (safest default).
    Preserve,
    /// Never auto-clean; emit explicit `ReviewRequired` authorization status.
    ReviewOnly,
    /// Default fansub policy: authorize multi-word dialogue, internal monologue, and
    /// narration outside bubbles while preserving SFX, credits, URLs, and short noise.
    DialogueAndNarration,
    /// Allow cleaning ONLY when detection, segmentation, OCR, and translation are all clean & safe.
    AuthorizedOnly,
    /// Allowed only via explicit manual user selection.
    ManualSelection,
}

/// Padding strategy used when padding LaMa input crops to a multiple of `pad_multiple` (8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LamaPaddingMode {
    /// Upstream `comic-translate` verified default (`np.pad(..., mode="symmetric")`).
    Symmetric,
    /// Edge pixel replication (`a b c -> a b c c c`).
    Edge,
    /// Constant zero padding (diagnostic / test only).
    Zero,
}

/// Model-specific LaMa ONNX inference and crop/tile configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InpaintingConfig {
    pub model_id: String,
    pub device: ComputeDevice,
    pub cuda_device_id: u32,
    pub pad_multiple: u32,
    pub min_inference_dim: u32,
    /// Maximum single-pass tile width/height before bounded tile-based inpainting activates.
    pub max_tile_size: u32,
    /// Maximum single-pass pixel budget (`width * height`) before tiling activates.
    pub max_tile_pixels: u64,
    /// Spatial overlap between adjacent tiles for oversized masked regions.
    pub tile_overlap: u32,
    /// Default base context padding (px) around authorized mask bounding boxes.
    pub base_context_padding: u32,
    /// Maximum expanded context padding (px) during retry escalation.
    pub max_context_padding: u32,
    pub padding_mode: LamaPaddingMode,
    pub intra_op_threads: Option<usize>,
}

impl Default for InpaintingConfig {
    fn default() -> Self {
        Self {
            model_id: DEFAULT_INPAINTING_MODEL_ID.to_owned(),
            device: ComputeDevice::Auto,
            cuda_device_id: 0,
            pad_multiple: 8,
            min_inference_dim: 8,
            max_tile_size: 768,
            max_tile_pixels: 768 * 768,
            tile_overlap: 64,
            base_context_padding: 48,
            max_context_padding: 128,
            padding_mode: LamaPaddingMode::Symmetric,
            intra_op_threads: None,
        }
    }
}

/// Top-level cleaner configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerConfig {
    pub mode: CleaningMode,
    pub free_text_policy: FreeTextCleaningPolicy,
    pub inpainting: InpaintingConfig,
    /// Maximum additional retry attempts per region after initial attempt (default: 2).
    pub max_retries: usize,
    /// Allow regions whose translation is flagged for review? Always `false` by default!
    pub allow_translation_review_regions: bool,
    /// Allow cleaning when upstream detection/segmentation fingerprint is unverified? Always `false` by default!
    pub allow_unverified_source_fingerprint: bool,
    /// Persist per-region reversible cleaning patches (`patches/` & `masks/`).
    pub save_patches: bool,
    /// Emit optional visual inspection artifacts (strategy overlay, difference map, review overlay).
    pub debug_outputs: bool,
    /// Allow overwriting existing files in output directory (`false` by default for output safety).
    pub overwrite_outputs: bool,
    /// Enable gradient reconstruction inside `Auto` mode (calibrated empirically against ground truth).
    pub enable_gradient_reconstruction: bool,
    /// Enable classical harmonic diffusion inpainting for tiny masks on simple backgrounds in `Auto` mode.
    pub enable_classical_inpainting: bool,
    /// Maximum mask area (pixels) eligible for classical inpainting in `Auto` mode before escalating to LaMa.
    pub classical_max_mask_pixels: u64,
    /// Maximum mask fraction lost to protected-region subtraction before flagging `ProtectedRegionConflict`.
    pub max_protected_subtraction_ratio: f32,
    /// Optional explicit set of `source_detection_id`s to preserve regardless of translation status.
    #[serde(default)]
    pub preserve_region_ids: Vec<String>,
}

impl Default for CleanerConfig {
    fn default() -> Self {
        Self {
            mode: CleaningMode::Auto,
            free_text_policy: FreeTextCleaningPolicy::Preserve,
            inpainting: InpaintingConfig::default(),
            max_retries: 2,
            allow_translation_review_regions: false,
            allow_unverified_source_fingerprint: false,
            save_patches: true,
            debug_outputs: false,
            overwrite_outputs: false,
            enable_gradient_reconstruction: true,
            enable_classical_inpainting: true,
            classical_max_mask_pixels: 4096,
            max_protected_subtraction_ratio: 0.25,
            preserve_region_ids: Vec::new(),
        }
    }
}

impl CleanerConfig {
    /// Validates configuration invariants before any model loading or image mutation.
    pub fn validate(&self) -> CleanerResultError<()> {
        if self.inpainting.pad_multiple == 0 || !self.inpainting.pad_multiple.is_multiple_of(8) {
            return Err(CleanerError::InvalidConfig {
                detail: format!(
                    "inpainting.pad_multiple must be a positive multiple of 8 (got {})",
                    self.inpainting.pad_multiple
                ),
            });
        }
        if self.inpainting.min_inference_dim < 8
            || !self.inpainting.min_inference_dim.is_multiple_of(8)
        {
            return Err(CleanerError::InvalidConfig {
                detail: format!(
                    "inpainting.min_inference_dim must be >= 8 and multiple of 8 (got {})",
                    self.inpainting.min_inference_dim
                ),
            });
        }
        if self.inpainting.max_tile_size < 64 {
            return Err(CleanerError::InvalidConfig {
                detail: format!(
                    "inpainting.max_tile_size must be >= 64 (got {})",
                    self.inpainting.max_tile_size
                ),
            });
        }
        if self.inpainting.tile_overlap >= self.inpainting.max_tile_size / 2 {
            return Err(CleanerError::InvalidConfig {
                detail: format!(
                    "inpainting.tile_overlap ({}) must be < max_tile_size / 2 ({})",
                    self.inpainting.tile_overlap,
                    self.inpainting.max_tile_size / 2
                ),
            });
        }
        if self.inpainting.max_context_padding < self.inpainting.base_context_padding {
            return Err(CleanerError::InvalidConfig {
                detail: "max_context_padding must be >= base_context_padding".to_owned(),
            });
        }
        if self.max_retries > 5 {
            return Err(CleanerError::InvalidConfig {
                detail: format!("max_retries ({}) exceeds safety cap 5", self.max_retries),
            });
        }
        Ok(())
    }
}
