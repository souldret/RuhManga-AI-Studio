//! Versioned configuration types for publication profiles, watermarking,
//! chapter assets, resizing, webtoon slicing, image optimization, and naming.

use std::collections::BTreeMap;

use ruhmanga_image::Interpolation;
use serde::{Deserialize, Serialize};

use crate::error::{PublicationError, PublicationResult};

pub const PUBLICATION_TARGET: &str = "ruhmanga.net";
pub const DEFAULT_WATERMARK_TEXT: &str = "ruhmanga.net";
pub const PUBLICATION_PROFILE_SCHEMA_VERSION: u32 = 1;
pub const PUBLICATION_ENGINE_VERSION: &str = "1.0.0";
pub const PUBLIC_ENGINE_DEFAULT_PARALLEL_CHAPTERS: usize = 2;
pub const WEBP_ENCODER_MAX_DIMENSION: u32 = 16_383;
pub const JPEG_ENCODER_MAX_DIMENSION: u32 = 65_500;
pub const PNG_ENCODER_MAX_DIMENSION: u32 = 100_000;

/// Supported output image formats for publication output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OutputImageFormat {
    #[default]
    Webp,
    Png,
    Jpeg,
}

impl OutputImageFormat {
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Webp => "webp",
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    #[must_use]
    pub const fn format_label(self) -> &'static str {
        match self {
            Self::Webp => "webp",
            Self::Png => "png",
            Self::Jpeg => "jpeg",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "webp" => Some(Self::Webp),
            "png" => Some(Self::Png),
            "jpeg" | "jpg" => Some(Self::Jpeg),
            _ => None,
        }
    }

    /// Maximum image height/width accepted by the real encoder used for this format.
    #[must_use]
    pub const fn encoder_max_dimension(self) -> u32 {
        match self {
            Self::Webp => WEBP_ENCODER_MAX_DIMENSION,
            Self::Png => PNG_ENCODER_MAX_DIMENSION,
            Self::Jpeg => JPEG_ENCODER_MAX_DIMENSION,
        }
    }

    #[must_use]
    pub const fn supports_alpha(self) -> bool {
        !matches!(self, Self::Jpeg)
    }
}

/// Compression behavior. `Lossless` never performs lossy quantization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompressionMode {
    Lossless,
    Lossy,
    #[default]
    Adaptive,
}

/// Adaptive compression policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompressionPolicy {
    FixedQuality,
    TargetFileSize,
    MaximumFileSize,
    QualityFirst,
    #[default]
    AdaptiveByContent,
}

/// PNG lossless compression effort (distinct from lossy quality).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PngEffort {
    Fast,
    #[default]
    Default,
    Best,
}

impl PngEffort {
    #[must_use]
    pub const fn to_encoder(self) -> image::codecs::png::CompressionType {
        match self {
            Self::Fast => image::codecs::png::CompressionType::Fast,
            Self::Default => image::codecs::png::CompressionType::Default,
            Self::Best => image::codecs::png::CompressionType::Best,
        }
    }
}

/// Encoder/optimization configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageOptimizationConfig {
    pub format: OutputImageFormat,
    pub mode: CompressionMode,
    pub policy: CompressionPolicy,
    /// Desired lossy quality (`1..=100`). Codec parameter, NOT a visual accuracy percentage.
    pub quality: u8,
    /// Minimum allowed lossy quality floor (`1..=quality`).
    pub min_quality: u8,
    pub target_file_size_bytes: Option<u64>,
    pub max_file_size_bytes: Option<u64>,
    /// When true, failing to satisfy `max_file_size_bytes` fails the page instead of warning.
    pub strict_max_file_size: bool,
    /// Maximum encodes per page including the initial attempt (`1..=10`).
    pub max_encode_attempts: u8,
    pub png_effort: PngEffort,
    /// Background used when flattening transparent pixels for JPEG.
    pub jpeg_background_rgb: [u8; 3],
}

impl Default for ImageOptimizationConfig {
    fn default() -> Self {
        Self {
            format: OutputImageFormat::Webp,
            mode: CompressionMode::Adaptive,
            policy: CompressionPolicy::AdaptiveByContent,
            quality: 85,
            min_quality: 78,
            target_file_size_bytes: None,
            max_file_size_bytes: None,
            strict_max_file_size: false,
            max_encode_attempts: 6,
            png_effort: PngEffort::Best,
            jpeg_background_rgb: [255, 255, 255],
        }
    }
}

impl ImageOptimizationConfig {
    pub fn validate(&self) -> PublicationResult<()> {
        if self.quality == 0 || self.quality > 100 {
            return Err(PublicationError::invalid_config(format!(
                "quality must be in 1..=100, got {}",
                self.quality
            )));
        }
        if self.min_quality == 0 || self.min_quality > self.quality {
            return Err(PublicationError::invalid_config(format!(
                "min_quality must be in 1..=quality ({}), got {}",
                self.quality, self.min_quality
            )));
        }
        if self.max_encode_attempts == 0 || self.max_encode_attempts > 10 {
            return Err(PublicationError::invalid_config(format!(
                "max_encode_attempts must be in 1..=10, got {}",
                self.max_encode_attempts
            )));
        }
        match (self.format, self.mode) {
            (OutputImageFormat::Png, CompressionMode::Lossless) => {}
            (OutputImageFormat::Png, _) => {
                return Err(PublicationError::invalid_config(
                    "PNG export supports only lossless optimization (no lossy PNG quality mode exists)",
                ));
            }
            (OutputImageFormat::Jpeg, CompressionMode::Lossless) => {
                return Err(PublicationError::invalid_config(
                    "JPEG is lossy and cannot be configured as Lossless",
                ));
            }
            (OutputImageFormat::Webp, _) => {}
            (OutputImageFormat::Jpeg, _) => {}
        }
        if self.mode != CompressionMode::Lossless && self.format != OutputImageFormat::Png {
            if self.policy == CompressionPolicy::TargetFileSize
                && self.target_file_size_bytes.is_none()
            {
                return Err(PublicationError::invalid_config(
                    "TargetFileSize policy requires target_file_size_bytes",
                ));
            }
            if self.policy == CompressionPolicy::MaximumFileSize
                && self.max_file_size_bytes.is_none()
            {
                return Err(PublicationError::invalid_config(
                    "MaximumFileSize policy requires max_file_size_bytes",
                ));
            }
        }
        if let Some(max) = self.max_file_size_bytes
            && max == 0
        {
            return Err(PublicationError::invalid_config(
                "max_file_size_bytes must be greater than zero",
            ));
        }
        if let Some(target) = self.target_file_size_bytes
            && target == 0
        {
            return Err(PublicationError::invalid_config(
                "target_file_size_bytes must be greater than zero",
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn label(&self) -> String {
        match self.mode {
            CompressionMode::Lossless => format!("{} lossless", self.format.format_label()),
            CompressionMode::Lossy => format!("{} q{}", self.format.format_label(), self.quality),
            CompressionMode::Adaptive => {
                format!(
                    "{} adaptive (q{}-q{})",
                    self.format.format_label(),
                    self.min_quality,
                    self.quality
                )
            }
        }
    }
}

/// Watermark anchor positions on the processed page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WatermarkPosition {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    #[default]
    Automatic,
    Custom,
}

impl WatermarkPosition {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
            Self::MiddleLeft => "middle_left",
            Self::Center => "center",
            Self::MiddleRight => "middle_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomCenter => "bottom_center",
            Self::BottomRight => "bottom_right",
            Self::Automatic => "automatic",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub const fn all_anchors() -> [Self; 9] {
        [
            Self::TopLeft,
            Self::TopCenter,
            Self::TopRight,
            Self::MiddleLeft,
            Self::Center,
            Self::MiddleRight,
            Self::BottomLeft,
            Self::BottomCenter,
            Self::BottomRight,
        ]
    }
}

/// Text watermark configuration rendered through `ruhmanga-typesetting` (cosmic-text + skrifa).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextWatermarkConfig {
    pub text: String,
    pub font_family: Option<String>,
    /// CSS-like weight `100..=900` (mapped to `FontWeight` buckets).
    pub font_weight: u16,
    /// Explicit pixel font size; `None` derives size from resolved watermark width.
    pub font_size_px: Option<f32>,
    pub fill_color: [u8; 3],
    pub stroke_enabled: bool,
    pub stroke_color: [u8; 3],
    pub stroke_width_px: f32,
    pub shadow_enabled: bool,
    pub shadow_color: [u8; 3],
    pub shadow_opacity: f32,
    pub shadow_offset_x_px: f32,
    pub shadow_offset_y_px: f32,
    pub shadow_blur_px: f32,
    pub letter_spacing_px: f32,
    pub rotation_degrees: f32,
}

impl Default for TextWatermarkConfig {
    fn default() -> Self {
        Self {
            text: DEFAULT_WATERMARK_TEXT.to_owned(),
            font_family: Some("Balsamiq Sans".to_owned()),
            font_weight: 700,
            font_size_px: None,
            fill_color: [255, 255, 255],
            stroke_enabled: true,
            stroke_color: [20, 22, 28],
            stroke_width_px: 2.0,
            shadow_enabled: true,
            shadow_color: [0, 0, 0],
            shadow_opacity: 0.45,
            shadow_offset_x_px: 1.5,
            shadow_offset_y_px: 1.5,
            shadow_blur_px: 2.0,
            letter_spacing_px: 0.0,
            rotation_degrees: 0.0,
        }
    }
}

/// Watermark content source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WatermarkSource {
    Png {
        asset_id: Option<String>,
        asset_revision: Option<u32>,
    },
    Text(TextWatermarkConfig),
}

/// Manual watermark placement persisted in translated-master pixel coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManualWatermarkPlacement {
    pub x_px: u32,
    pub y_px: u32,
    pub width_px: u32,
    pub rotation_degrees: f32,
    pub opacity: f32,
}

/// Placement geometry and constraints for a watermark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatermarkPlacementConfig {
    pub position: WatermarkPosition,
    pub horizontal_margin_px: u32,
    pub vertical_margin_px: u32,
    /// Relative width compared to processed page width (default `0.22`).
    pub relative_width: f32,
    /// Optional absolute width override (processed page pixels).
    pub absolute_width_px: Option<u32>,
    pub opacity: f32,
    pub rotation_degrees: f32,
    pub min_width_px: u32,
    pub max_width_px: u32,
    /// Safety: watermark width cannot exceed this fraction of page width.
    pub max_page_width_fraction: f32,
    /// Safety: watermark bounding area cannot exceed this fraction of page area.
    pub max_page_area_fraction: f32,
    /// Optional repeated vertical watermark interval in image-space coordinates.
    pub repeated_vertical_interval_px: Option<u32>,
    /// Manual per-source-page placements keyed by batch page task id.
    #[serde(default)]
    pub manual_pages: BTreeMap<String, ManualWatermarkPlacement>,
}

impl Default for WatermarkPlacementConfig {
    fn default() -> Self {
        Self {
            position: WatermarkPosition::Automatic,
            horizontal_margin_px: 20,
            vertical_margin_px: 20,
            relative_width: 0.22,
            absolute_width_px: None,
            opacity: 0.82,
            rotation_degrees: 0.0,
            min_width_px: 72,
            max_width_px: 420,
            max_page_width_fraction: 0.55,
            max_page_area_fraction: 0.25,
            repeated_vertical_interval_px: None,
            manual_pages: BTreeMap::new(),
        }
    }
}

impl WatermarkPlacementConfig {
    pub fn validate(&self) -> PublicationResult<()> {
        if !self.relative_width.is_finite()
            || self.relative_width <= 0.0
            || self.relative_width > 1.0
        {
            return Err(PublicationError::invalid_config(format!(
                "relative_width must be in (0, 1], got {}",
                self.relative_width
            )));
        }
        if let Some(abs) = self.absolute_width_px
            && abs == 0
        {
            return Err(PublicationError::invalid_config(
                "absolute_width_px must be greater than zero",
            ));
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err(PublicationError::invalid_config(format!(
                "watermark opacity must be in 0..=1, got {}",
                self.opacity
            )));
        }
        if !self.rotation_degrees.is_finite() || self.rotation_degrees.abs() > 180.0 {
            return Err(PublicationError::invalid_config(format!(
                "watermark rotation must be finite in -180..=180, got {}",
                self.rotation_degrees
            )));
        }
        if self.min_width_px == 0 || self.max_width_px == 0 || self.min_width_px > self.max_width_px
        {
            return Err(PublicationError::invalid_config(format!(
                "watermark width bounds invalid: min {} max {}",
                self.min_width_px, self.max_width_px
            )));
        }
        if !self.max_page_width_fraction.is_finite()
            || self.max_page_width_fraction <= 0.0
            || self.max_page_width_fraction > 1.0
        {
            return Err(PublicationError::invalid_config(
                "max_page_width_fraction must be in (0, 1]",
            ));
        }
        if !self.max_page_area_fraction.is_finite()
            || self.max_page_area_fraction <= 0.0
            || self.max_page_area_fraction > 1.0
        {
            return Err(PublicationError::invalid_config(
                "max_page_area_fraction must be in (0, 1]",
            ));
        }
        for (task_id, m) in &self.manual_pages {
            if m.width_px == 0 {
                return Err(PublicationError::invalid_config(format!(
                    "manual watermark width for page `{task_id}` must be > 0"
                )));
            }
            if !m.opacity.is_finite() || !(0.0..=1.0).contains(&m.opacity) {
                return Err(PublicationError::invalid_config(format!(
                    "manual watermark opacity for page `{task_id}` must be in 0..=1"
                )));
            }
            if !m.rotation_degrees.is_finite() || m.rotation_degrees.abs() > 180.0 {
                return Err(PublicationError::invalid_config(format!(
                    "manual watermark rotation for page `{task_id}` must be in -180..=180"
                )));
            }
        }
        Ok(())
    }
}

/// Page selection policy for watermarking (always evaluated on translated source pages/units).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WatermarkDistribution {
    Disabled,
    #[default]
    EveryPage,
    FirstPageOnly,
    LastPageOnly,
    FirstAndLast,
    EveryNthPage {
        every: u32,
        #[serde(default)]
        offset: u32,
    },
    SelectedPages {
        pages: Vec<u32>,
    },
    DeterministicRandom {
        seed: u64,
        count: u32,
    },
}

impl WatermarkDistribution {
    pub fn validate(&self) -> PublicationResult<()> {
        match self {
            Self::EveryNthPage { every, .. } => {
                if *every == 0 {
                    return Err(PublicationError::invalid_config(
                        "EveryNthPage `every` must be greater than zero",
                    ));
                }
            }
            Self::SelectedPages { pages } if pages.contains(&0) => {
                return Err(PublicationError::invalid_config(
                    "SelectedPages uses 1-based page numbers; 0 is invalid",
                ));
            }
            Self::DeterministicRandom { count, .. } if *count == 0 => {
                return Err(PublicationError::invalid_config(
                    "DeterministicRandom count must be greater than zero",
                ));
            }
            _ => {}
        }
        Ok(())
    }

    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Disabled => "disabled".to_owned(),
            Self::EveryPage => "every_page".to_owned(),
            Self::FirstPageOnly => "first_page_only".to_owned(),
            Self::LastPageOnly => "last_page_only".to_owned(),
            Self::FirstAndLast => "first_and_last".to_owned(),
            Self::EveryNthPage { every, offset } => {
                format!("every_nth_page(every={every},offset={offset})")
            }
            Self::SelectedPages { pages } => format!("selected_pages({pages:?})"),
            Self::DeterministicRandom { seed, count } => {
                format!("deterministic_random(seed={seed},count={count})")
            }
        }
    }
}

/// Complete watermark configuration (content + placement + distribution).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatermarkConfig {
    pub enabled: bool,
    pub source: WatermarkSource,
    pub placement: WatermarkPlacementConfig,
    pub distribution: WatermarkDistribution,
}

impl Default for WatermarkConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            source: WatermarkSource::Text(TextWatermarkConfig::default()),
            placement: WatermarkPlacementConfig::default(),
            distribution: WatermarkDistribution::EveryPage,
        }
    }
}

impl WatermarkConfig {
    pub fn validate(&self) -> PublicationResult<()> {
        self.placement.validate()?;
        self.distribution.validate()?;
        match &self.source {
            WatermarkSource::Png { asset_id, .. } => {
                if self.enabled && asset_id.as_deref().is_none_or(str::is_empty) {
                    return Err(PublicationError::invalid_config(
                        "PNG watermark requires an imported branding asset id",
                    ));
                }
            }
            WatermarkSource::Text(text) => {
                if self.enabled && text.text.trim().is_empty() {
                    return Err(PublicationError::invalid_config(
                        "text watermark cannot be empty",
                    ));
                }
                if let Some(size) = text.font_size_px
                    && (!size.is_finite() || size < 6.0 || size > 512.0)
                {
                    return Err(PublicationError::invalid_config(format!(
                        "text watermark font_size_px must be finite in 6..=512, got {size}"
                    )));
                }
                if !text.stroke_width_px.is_finite() || text.stroke_width_px < 0.0 {
                    return Err(PublicationError::invalid_config(
                        "text watermark stroke_width_px must be >= 0",
                    ));
                }
                if !text.letter_spacing_px.is_finite() {
                    return Err(PublicationError::invalid_config(
                        "text watermark letter_spacing_px must be finite",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Branding page categories (provenance distinct from translated manga pages).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrandingPageType {
    ChapterStart,
    ChapterEnd,
    TranslatorCredits,
    EditorCredits,
    Announcement,
    CreditPage,
    Logo,
    SeasonalAsset,
}

impl BrandingPageType {
    #[must_use]
    pub const fn as_asset_type_name(self) -> &'static str {
        match self {
            Self::ChapterStart => "chapter_start",
            Self::ChapterEnd => "chapter_end",
            Self::TranslatorCredits => "translator_credits",
            Self::EditorCredits => "editor_credits",
            Self::Announcement => "announcement",
            Self::CreditPage => "credit_page",
            Self::Logo => "logo",
            Self::SeasonalAsset => "seasonal_asset",
        }
    }
}

/// Optional separate branding page (chapter start, credits, announcement).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrandingPageConfig {
    pub enabled: bool,
    pub asset_id: String,
    #[serde(default)]
    pub asset_revision: Option<u32>,
    pub page_type: BrandingPageType,
}

/// Chapter-end asset placement modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChapterEndPlacement {
    Disabled,
    /// Safest default: appended as its own page after the last translated/sliced page.
    #[default]
    AppendAsSeparatePage,
    /// Appended below the final manga page without covering any existing pixels.
    AppendToLastPage,
}

/// Chapter-end image configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterEndConfig {
    pub enabled: bool,
    pub asset_id: Option<String>,
    #[serde(default)]
    pub asset_revision: Option<u32>,
    pub placement: ChapterEndPlacement,
    /// Maximum total height after AppendToLastPage composition.
    pub max_appended_height_px: u32,
    pub append_background_rgb: [u8; 3],
    /// When true, a width-mismatched end image is aspect-preservingly scaled to the last page width.
    pub append_resize_asset_to_width: bool,
}

impl Default for ChapterEndConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            asset_id: None,
            asset_revision: None,
            placement: ChapterEndPlacement::AppendAsSeparatePage,
            max_appended_height_px: 8_000,
            append_background_rgb: [255, 255, 255],
            append_resize_asset_to_width: true,
        }
    }
}

/// Chapter-start, credits, and chapter-end asset configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ChapterAssetsConfig {
    #[serde(default)]
    pub chapter_start: Option<BrandingPageConfig>,
    #[serde(default)]
    pub chapter_end: Option<ChapterEndConfig>,
    #[serde(default)]
    pub credits: Vec<BrandingPageConfig>,
}

impl ChapterAssetsConfig {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.chapter_start.is_none() && self.chapter_end.is_none() && self.credits.is_empty()
    }
}

/// Image resize mode configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ResizeModeConfig {
    #[default]
    PreserveOriginal,
    FitWidth {
        width: u32,
    },
    MaximumWidth {
        max_width: u32,
    },
    MaximumDimensions {
        max_width: u32,
        max_height: u32,
    },
    Custom {
        width: Option<u32>,
        height: Option<u32>,
    },
}

/// Resize configuration with aspect-ratio preservation by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResizeConfig {
    pub mode: ResizeModeConfig,
    /// Never upscale low-resolution pages unless explicitly enabled.
    pub allow_upscale: bool,
    pub interpolation: Interpolation,
}

impl Default for ResizeConfig {
    fn default() -> Self {
        Self {
            mode: ResizeModeConfig::PreserveOriginal,
            allow_upscale: false,
            interpolation: Interpolation::Lanczos3,
        }
    }
}

impl ResizeConfig {
    pub fn validate(&self) -> PublicationResult<()> {
        match &self.mode {
            ResizeModeConfig::PreserveOriginal => {}
            ResizeModeConfig::FitWidth { width } => {
                if *width == 0 {
                    return Err(PublicationError::invalid_config("resize width must be > 0"));
                }
            }
            ResizeModeConfig::MaximumWidth { max_width } => {
                if *max_width == 0 {
                    return Err(PublicationError::invalid_config(
                        "resize max_width must be > 0",
                    ));
                }
            }
            ResizeModeConfig::MaximumDimensions {
                max_width,
                max_height,
            } => {
                if *max_width == 0 || *max_height == 0 {
                    return Err(PublicationError::invalid_config(
                        "resize max dimensions must be > 0",
                    ));
                }
            }
            ResizeModeConfig::Custom { width, height } => {
                if width.is_none() && height.is_none() {
                    return Err(PublicationError::invalid_config(
                        "Custom resize requires width and/or height",
                    ));
                }
                if matches!(width, Some(0)) || matches!(height, Some(0)) {
                    return Err(PublicationError::invalid_config(
                        "Custom resize dimensions must be > 0",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Long webtoon slicing strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SliceMode {
    FixedHeight,
    SmartBoundary,
    #[default]
    EncoderAware,
}

/// Long image slicing configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SliceConfig {
    pub enabled: bool,
    pub mode: SliceMode,
    /// Target maximum slice height. `0` means "use the encoder's real maximum dimension" in EncoderAware mode.
    pub max_height_px: u32,
    pub min_slice_height_px: u32,
    pub boundary_search_radius_px: u32,
}

impl Default for SliceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: SliceMode::EncoderAware,
            max_height_px: 16_000,
            min_slice_height_px: 64,
            boundary_search_radius_px: 160,
        }
    }
}

impl SliceConfig {
    pub fn validate(&self, format: OutputImageFormat) -> PublicationResult<()> {
        if !self.enabled {
            return Ok(());
        }
        if self.min_slice_height_px == 0 {
            return Err(PublicationError::invalid_config(
                "min_slice_height_px must be greater than zero",
            ));
        }
        if self.mode == SliceMode::FixedHeight && self.max_height_px == 0 {
            return Err(PublicationError::invalid_config(
                "FixedHeight slicing requires max_height_px > 0",
            ));
        }
        if self.mode == SliceMode::FixedHeight
            && self.max_height_px > format.encoder_max_dimension()
        {
            return Err(PublicationError::invalid_config(format!(
                "FixedHeight {} exceeds {} encoder maximum dimension {}",
                self.max_height_px,
                format.format_label(),
                format.encoder_max_dimension()
            )));
        }
        if self.mode == SliceMode::FixedHeight
            && self.max_height_px < self.min_slice_height_px.saturating_mul(2)
        {
            return Err(PublicationError::invalid_config(
                "FixedHeight must be at least 2x min_slice_height_px",
            ));
        }
        Ok(())
    }

    /// Resolves the effective maximum slice height against the real encoder limit.
    #[must_use]
    pub fn effective_max_height(&self, format: OutputImageFormat) -> u32 {
        let encoder_max = format.encoder_max_dimension();
        match self.mode {
            SliceMode::EncoderAware => {
                if self.max_height_px == 0 {
                    encoder_max
                } else {
                    self.max_height_px
                        .min(encoder_max)
                        .max(self.min_slice_height_px.saturating_mul(2))
                }
            }
            SliceMode::FixedHeight => self.max_height_px.min(encoder_max),
            SliceMode::SmartBoundary => {
                if self.max_height_px == 0 {
                    encoder_max
                } else {
                    self.max_height_px.min(encoder_max)
                }
            }
        }
    }
}

/// Optional controlled vertical merge of consecutive compatible pages (disabled by default).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageMergeConfig {
    pub enabled: bool,
    pub max_merged_height_px: u32,
    pub max_merged_pixels: u64,
}

impl Default for PageMergeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_merged_height_px: 8_000,
            max_merged_pixels: 40_000_000,
        }
    }
}

impl PageMergeConfig {
    pub fn validate(&self) -> PublicationResult<()> {
        if self.enabled && (self.max_merged_height_px == 0 || self.max_merged_pixels == 0) {
            return Err(PublicationError::invalid_config(
                "page merge limits must be greater than zero when enabled",
            ));
        }
        Ok(())
    }
}

/// Deterministic output filename policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "policy", rename_all = "snake_case")]
pub enum FilenamePolicy {
    /// `001.webp`, `002.webp`, ... (digit width = max(3, digits(total))).
    #[default]
    Sequential,
    /// Sanitized original source filename stem (extension follows actual output format).
    OriginalFilename,
    /// `<prefix>_001.webp`.
    CustomPrefix { prefix: String },
    /// `<chapter>_<page>.webp`, e.g. `101_001.webp`.
    ChapterAndPage {
        #[serde(default)]
        chapter_prefix: Option<String>,
    },
}

impl FilenamePolicy {
    pub fn validate(&self) -> PublicationResult<()> {
        match self {
            Self::CustomPrefix { prefix } => {
                if prefix.trim().is_empty() {
                    return Err(PublicationError::invalid_config(
                        "CustomPrefix filename policy requires a non-empty prefix",
                    ));
                }
            }
            Self::ChapterAndPage { chapter_prefix } => {
                if let Some(p) = chapter_prefix
                    && p.trim().is_empty()
                {
                    return Err(PublicationError::invalid_config(
                        "ChapterAndPage chapter_prefix cannot be empty when provided",
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// ZIP archive compression for publication packages (images are already compressed → Stored default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PublicationArchiveCompression {
    #[default]
    Stored,
    Deflate,
}

/// Export package format requested for a publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExportPackageFormat {
    Folder,
    #[default]
    Zip,
    FolderAndZip,
}

/// Optional local export destination attached to a publication request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationExportTarget {
    pub destination_dir: std::path::PathBuf,
    pub format: ExportPackageFormat,
    #[serde(default)]
    pub zip_filename: Option<String>,
    #[serde(default)]
    pub overwrite_existing: bool,
}

/// Complete resolved profile configuration (persisted in `publication_profiles.config_json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationProfileConfig {
    pub schema_version: u32,
    pub target: String,
    pub watermark: WatermarkConfig,
    pub chapter_assets: ChapterAssetsConfig,
    pub optimization: ImageOptimizationConfig,
    pub resize: ResizeConfig,
    pub slicing: SliceConfig,
    pub merge: PageMergeConfig,
    pub filename_policy: FilenamePolicy,
    pub archive_compression: PublicationArchiveCompression,
    pub export_zip_default: bool,
}

impl Default for PublicationProfileConfig {
    fn default() -> Self {
        Self {
            schema_version: PUBLICATION_PROFILE_SCHEMA_VERSION,
            target: PUBLICATION_TARGET.to_owned(),
            watermark: WatermarkConfig::default(),
            chapter_assets: ChapterAssetsConfig::default(),
            optimization: ImageOptimizationConfig::default(),
            resize: ResizeConfig::default(),
            slicing: SliceConfig::default(),
            merge: PageMergeConfig::default(),
            filename_policy: FilenamePolicy::Sequential,
            archive_compression: PublicationArchiveCompression::Stored,
            export_zip_default: true,
        }
    }
}

impl PublicationProfileConfig {
    pub fn validate(&self) -> PublicationResult<()> {
        if self.target.trim() != PUBLICATION_TARGET {
            return Err(PublicationError::invalid_config(format!(
                "publication target must be `{PUBLICATION_TARGET}`, got `{}`",
                self.target
            )));
        }
        self.watermark.validate()?;
        self.optimization.validate()?;
        self.resize.validate()?;
        self.slicing.validate(self.optimization.format)?;
        self.merge.validate()?;
        self.filename_policy.validate()?;
        if let Some(end) = &self.chapter_assets.chapter_end
            && end.enabled
        {
            if end.asset_id.as_deref().is_none_or(str::is_empty) {
                return Err(PublicationError::invalid_config(
                    "enabled chapter-end image requires an asset id",
                ));
            }
            if end.placement == ChapterEndPlacement::Disabled {
                return Err(PublicationError::invalid_config(
                    "chapter-end config enabled with Disabled placement",
                ));
            }
            if end.max_appended_height_px == 0 {
                return Err(PublicationError::invalid_config(
                    "chapter-end max_appended_height_px must be > 0",
                ));
            }
        }
        if let Some(start) = &self.chapter_assets.chapter_start
            && start.enabled
            && start.asset_id.trim().is_empty()
        {
            return Err(PublicationError::invalid_config(
                "enabled chapter-start image requires an asset id",
            ));
        }
        for credit in &self.chapter_assets.credits {
            if credit.enabled && credit.asset_id.trim().is_empty() {
                return Err(PublicationError::invalid_config(
                    "enabled credits page requires an asset id",
                ));
            }
        }
        Ok(())
    }
}

/// Partial profile override applied by seasonal templates, series settings, or requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PublicationProfilePatch {
    #[serde(default)]
    pub watermark: Option<WatermarkConfig>,
    #[serde(default)]
    pub chapter_assets: Option<ChapterAssetsConfig>,
    #[serde(default)]
    pub optimization: Option<ImageOptimizationConfig>,
    #[serde(default)]
    pub resize: Option<ResizeConfig>,
    #[serde(default)]
    pub slicing: Option<SliceConfig>,
    #[serde(default)]
    pub merge: Option<PageMergeConfig>,
    #[serde(default)]
    pub filename_policy: Option<FilenamePolicy>,
    #[serde(default)]
    pub archive_compression: Option<PublicationArchiveCompression>,
    #[serde(default)]
    pub export_zip_default: Option<bool>,
}

impl PublicationProfilePatch {
    pub fn apply_to(&self, config: &mut PublicationProfileConfig) {
        if let Some(v) = &self.watermark {
            config.watermark = v.clone();
        }
        if let Some(v) = &self.chapter_assets {
            config.chapter_assets = v.clone();
        }
        if let Some(v) = &self.optimization {
            config.optimization = v.clone();
        }
        if let Some(v) = &self.resize {
            config.resize = v.clone();
        }
        if let Some(v) = &self.slicing {
            config.slicing = v.clone();
        }
        if let Some(v) = &self.merge {
            config.merge = v.clone();
        }
        if let Some(v) = &self.filename_policy {
            config.filename_policy = v.clone();
        }
        if let Some(v) = self.archive_compression {
            config.archive_compression = v;
        }
        if let Some(v) = self.export_zip_default {
            config.export_zip_default = v;
        }
    }
}

/// Seasonal template categories (assets are never fabricated; user imports real files).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SeasonalTemplateCategory {
    #[default]
    Normal,
    WinterSeason,
    NewYear,
    SummerSeason,
    SpecialEvent,
    Custom,
}

impl SeasonalTemplateCategory {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::WinterSeason => "winter_season",
            Self::NewYear => "new_year",
            Self::SummerSeason => "summer_season",
            Self::SpecialEvent => "special_event",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "winter_season" => Self::WinterSeason,
            "new_year" => Self::NewYear,
            "summer_season" => Self::SummerSeason,
            "special_event" => Self::SpecialEvent,
            "custom" => Self::Custom,
            _ => Self::Normal,
        }
    }
}

/// Seasonal branding template carrying its own asset & optimization overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeasonalTemplateConfig {
    pub watermark: Option<WatermarkConfig>,
    pub chapter_assets: Option<ChapterAssetsConfig>,
    pub optimization: Option<ImageOptimizationConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationTemplate {
    pub template_id: String,
    pub name: String,
    pub category: SeasonalTemplateCategory,
    pub description: String,
    pub is_builtin: bool,
    pub revision: u32,
    pub config: SeasonalTemplateConfig,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

impl PublicationTemplate {
    #[must_use]
    pub fn to_patch(&self) -> PublicationProfilePatch {
        PublicationProfilePatch {
            watermark: self.config.watermark.clone(),
            chapter_assets: self.config.chapter_assets.clone(),
            optimization: self.config.optimization.clone(),
            ..PublicationProfilePatch::default()
        }
    }
}

fn default_schema_version() -> u32 {
    PUBLICATION_PROFILE_SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

/// Publication request for creating/updating a plan or preparing a chapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationRequest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub batch_id: Option<String>,
    pub batch_chapter_id: String,
    pub profile_id: String,
    #[serde(default)]
    pub template_id: Option<String>,
    /// Series-specific override patch (from series settings / caller).
    #[serde(default)]
    pub series_overrides: Option<PublicationProfilePatch>,
    /// Request-level override patch (manual UI/CLI controls).
    #[serde(default)]
    pub overrides: Option<PublicationProfilePatch>,
    /// Explicit approval allowing review-required chapters to be exported locally.
    #[serde(default)]
    pub allow_review_required: bool,
    /// Reuse an already verified publication with identical fingerprint & masters.
    #[serde(default)]
    pub reuse_existing: bool,
    /// Optional direct export target committed atomically during `prepare_publication`.
    #[serde(default)]
    pub export: Option<PublicationExportTarget>,
    /// Apply persisted series-specific overrides (default true).
    #[serde(default = "default_true")]
    pub apply_series_overrides: bool,
}

impl Default for PublicationRequest {
    fn default() -> Self {
        Self {
            schema_version: PUBLICATION_PROFILE_SCHEMA_VERSION,
            batch_id: None,
            batch_chapter_id: String::new(),
            profile_id: "ruhmanga-balanced".to_owned(),
            template_id: None,
            series_overrides: None,
            overrides: None,
            allow_review_required: false,
            reuse_existing: false,
            export: None,
            apply_series_overrides: true,
        }
    }
}
