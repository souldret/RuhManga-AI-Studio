//! OCR configuration, language selection, orientation policy, presets, and retry budgets.

use std::path::PathBuf;

use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{
    DEFAULT_CHINESE_OCR_MODEL_ID, DEFAULT_ENGLISH_OCR_MODEL_ID, DEFAULT_JAPANESE_OCR_MODEL_ID,
    DEFAULT_KOREAN_OCR_MODEL_ID,
};
use ruhmanga_segmentation::SourceValidationPolicy;
use serde::{Deserialize, Serialize};

use crate::error::{OcrError, OcrResultError};

/// Source text language selection for OCR routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrLanguage {
    #[default]
    Auto,
    Japanese,
    Korean,
    ChineseSimplified,
    ChineseTraditional,
    English,
}

impl OcrLanguage {
    /// Returns the default verified model ID for an explicit language.
    #[must_use]
    pub const fn default_model_id(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Japanese => Some(DEFAULT_JAPANESE_OCR_MODEL_ID),
            Self::Korean => Some(DEFAULT_KOREAN_OCR_MODEL_ID),
            Self::ChineseSimplified | Self::ChineseTraditional => {
                Some(DEFAULT_CHINESE_OCR_MODEL_ID)
            }
            Self::English => Some(DEFAULT_ENGLISH_OCR_MODEL_ID),
        }
    }

    /// Returns a canonical CLI/JSON string name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Japanese => "japanese",
            Self::Korean => "korean",
            Self::ChineseSimplified => "chinese_simplified",
            Self::ChineseTraditional => "chinese_traditional",
            Self::English => "english",
        }
    }
}

/// Text layout orientation inside a speech bubble or text region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextOrientation {
    #[default]
    Auto,
    Horizontal,
    Vertical,
    Unknown,
}

/// OCR quality vs. speed execution preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrPreset {
    /// Primary model, minimal preprocessing, zero retries.
    Fast,
    /// Primary model with 1 controlled retry on suspicious/low-confidence regions.
    #[default]
    Balanced,
    /// Controlled alternate preprocessing/margin retry (up to 2 retries) with candidate comparison.
    Accurate,
}

/// Policy for handling `DetectionClass::FreeText` regions during OCR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrFreeTextPolicy {
    /// Recognize `FreeText` regions (SFX, captions, signs) alongside bubble text.
    #[default]
    Recognize,
    /// Skip `FreeText` regions during OCR (keep them in detection metadata only).
    Skip,
}

/// Quality control thresholds for OCR review flagging.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrQualityThresholds {
    /// Minimum mean CTC probability before flagging `LowConfidence` (PaddleOCR models).
    pub min_ctc_confidence: f32,
    /// Minimum mean autoregressive token probability before flagging `LowConfidence` (Manga OCR).
    pub min_ar_confidence: f32,
    /// Maximum reasonable character length before flagging excessive length.
    pub max_reasonable_chars: usize,
    /// Minimum foreground/ink contrast standard deviation to avoid Manga OCR hallucination on blank crops.
    pub min_crop_ink_std: f64,
}

impl Default for OcrQualityThresholds {
    fn default() -> Self {
        Self {
            min_ctc_confidence: 0.72,
            min_ar_confidence: 0.60,
            max_reasonable_chars: 240,
            min_crop_ink_std: 4.0,
        }
    }
}

/// Complete configuration for an OCR run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrConfig {
    pub device: ComputeDevice,
    pub cuda_device_id: i32,
    pub language: OcrLanguage,
    /// Optional series-level language hint used when `language == OcrLanguage::Auto`.
    pub series_language_hint: Option<OcrLanguage>,
    /// Optional page-level language hint used when `language == OcrLanguage::Auto`.
    pub page_language_hint: Option<OcrLanguage>,
    pub orientation: TextOrientation,
    pub preset: OcrPreset,
    pub free_text_policy: OcrFreeTextPolicy,
    pub source_validation: SourceValidationPolicy,
    /// Optional explicit model ID override (e.g. `manga-ocr-2025-onnx` for comparative runs).
    pub model_id_override: Option<String>,
    /// Maximum generated tokens for autoregressive Manga OCR decoder (default: 160, capped at 300).
    pub max_manga_ocr_tokens: usize,
    /// Hard retry budget per region (never exceeds 3).
    pub max_retries_per_region: usize,
    /// Crop margin expansion around each detected text region.
    pub crop_margin_ratio: f64,
    pub crop_min_margin_px: u32,
    pub crop_max_margin_px: u32,
    /// Apply optional NFKC compatibility normalization (`false` by default — NFC only!).
    pub apply_nfkc: bool,
    pub quality: OcrQualityThresholds,
    /// Optional directory for saving debug crops, line overlays, and UTF-8 reports.
    pub debug_dir: Option<PathBuf>,
    /// Allow overwriting existing output files (never overwrites source image).
    pub overwrite: bool,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            device: ComputeDevice::Auto,
            cuda_device_id: 0,
            language: OcrLanguage::Auto,
            series_language_hint: None,
            page_language_hint: None,
            orientation: TextOrientation::Auto,
            preset: OcrPreset::Balanced,
            free_text_policy: OcrFreeTextPolicy::Recognize,
            source_validation: SourceValidationPolicy::Strict,
            model_id_override: None,
            max_manga_ocr_tokens: 160,
            max_retries_per_region: 1,
            crop_margin_ratio: 0.04,
            crop_min_margin_px: 2,
            crop_max_margin_px: 16,
            apply_nfkc: false,
            quality: OcrQualityThresholds::default(),
            debug_dir: None,
            overwrite: false,
        }
    }
}

impl OcrConfig {
    /// Validates numeric invariants before loading models or running recognition.
    pub fn validate(&self) -> OcrResultError<()> {
        if self.max_manga_ocr_tokens == 0 || self.max_manga_ocr_tokens > 300 {
            return Err(OcrError::InvalidConfig {
                detail: format!(
                    "max_manga_ocr_tokens must be in 1..=300, got {}",
                    self.max_manga_ocr_tokens
                ),
            });
        }
        if self.max_retries_per_region > 3 {
            return Err(OcrError::InvalidConfig {
                detail: format!(
                    "max_retries_per_region capped at 3 to prevent unbounded loops, got {}",
                    self.max_retries_per_region
                ),
            });
        }
        if !self.crop_margin_ratio.is_finite()
            || self.crop_margin_ratio < 0.0
            || self.crop_margin_ratio > 0.5
        {
            return Err(OcrError::InvalidConfig {
                detail: format!(
                    "crop_margin_ratio must be in [0.0, 0.5], got {}",
                    self.crop_margin_ratio
                ),
            });
        }
        if self.crop_min_margin_px > self.crop_max_margin_px {
            return Err(OcrError::InvalidConfig {
                detail: "crop_min_margin_px must be <= crop_max_margin_px".to_owned(),
            });
        }
        Ok(())
    }

    /// Effective retry count derived from `preset` and `max_retries_per_region`.
    #[must_use]
    pub fn effective_retry_budget(&self) -> usize {
        match self.preset {
            OcrPreset::Fast => 0,
            OcrPreset::Balanced => self.max_retries_per_region.min(1),
            OcrPreset::Accurate => self.max_retries_per_region.clamp(2, 3),
        }
    }
}
