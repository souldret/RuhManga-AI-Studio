//! Type-safe configuration, style presets, font roles, layout modes, stroke/shadow styles,
//! and font size policies for `ruhmanga-typesetting`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{TypesettingError, TypesettingResultError};
use crate::turkish::TextCaseTransform;

/// Horizontal alignment of lines within the safe layout area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlignment {
    Left,
    #[default]
    Center,
    Right,
}

/// Vertical alignment of the text block inside the safe layout area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlignment {
    Top,
    #[default]
    Center,
    Bottom,
}

/// Line wrapping & shape-fitting strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    Greedy,
    Balanced,
    #[default]
    ShapeAware,
    PreserveExplicitBreaks,
}

/// Semantic font role mapped to verified OFL Turkish starter fonts (overridable by caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontRole {
    Dialogue,
    Shout,
    Thought,
    Whisper,
    Narration,
    System,
    Effect,
    Fallback,
}

/// Real configurable style presets with distinct typography, stroke, shadow, and alignment rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StylePreset {
    #[default]
    Dialogue,
    Shout,
    Thought,
    Whisper,
    Narration,
    System,
    Effect,
    Custom,
}

/// Font weight classification (`100..=900`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontWeight {
    Light,
    #[default]
    Regular,
    Medium,
    SemiBold,
    Bold,
    Black,
}

impl FontWeight {
    #[must_use]
    pub const fn numeric(self) -> u16 {
        match self {
            Self::Light => 300,
            Self::Regular => 400,
            Self::Medium => 500,
            Self::SemiBold => 600,
            Self::Bold => 700,
            Self::Black => 900,
        }
    }

    #[must_use]
    pub const fn to_cosmic(self) -> cosmic_text::Weight {
        cosmic_text::Weight(self.numeric())
    }
}

/// Font slant style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSlant {
    #[default]
    Normal,
    Italic,
}

impl FontSlant {
    #[must_use]
    pub const fn to_cosmic(self) -> cosmic_text::Style {
        match self {
            Self::Normal => cosmic_text::Style::Normal,
            Self::Italic => cosmic_text::Style::Italic,
        }
    }
}

/// Stroke join hint for raster distance-field text outline rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeJoin {
    #[default]
    Round,
    Miter,
}

/// Configurable text outline / stroke parameters (in image-space pixels).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub enabled: bool,
    pub color: [u8; 3],
    pub width_px: f32,
    pub opacity: f32,
    pub join: StrokeJoin,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            color: [255, 255, 255],
            width_px: 2.0,
            opacity: 1.0,
            join: StrokeJoin::Round,
        }
    }
}

/// Configurable drop shadow parameters (rendered strictly inside bounded layer crop).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowStyle {
    pub enabled: bool,
    pub color: [u8; 3],
    pub opacity: f32,
    pub offset_x_px: f32,
    pub offset_y_px: f32,
    pub blur_radius_px: f32,
}

impl Default for ShadowStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            color: [0, 0, 0],
            opacity: 0.45,
            offset_x_px: 2.0,
            offset_y_px: 2.0,
            blur_radius_px: 2.0,
        }
    }
}

/// Complete resolved visual style for a single text layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub preset: StylePreset,
    pub font_role: FontRole,
    /// Optional explicit font family override (e.g., `"Balsamiq Sans"`, `"Roboto Condensed"`).
    pub font_family: Option<String>,
    pub font_weight: FontWeight,
    pub font_slant: FontSlant,
    pub case_transform: TextCaseTransform,
    /// Optional explicit RGB fill color; `None` enables automatic background contrast selection.
    pub fill_color: Option<[u8; 3]>,
    pub opacity: f32,
    pub letter_spacing_px: f32,
    pub line_spacing_multiplier: f32,
    pub horizontal_alignment: TextAlignment,
    pub vertical_alignment: VerticalAlignment,
    pub rotation_degrees: f32,
    pub stroke: StrokeStyle,
    pub shadow: ShadowStyle,
    pub underline: bool,
}

impl TextStyle {
    /// Returns a genuinely distinct, production-calibrated style for each preset.
    #[must_use]
    pub fn for_preset(preset: StylePreset) -> Self {
        match preset {
            StylePreset::Dialogue => Self {
                preset,
                font_role: FontRole::Dialogue,
                font_family: None,
                font_weight: FontWeight::Regular,
                font_slant: FontSlant::Normal,
                case_transform: TextCaseTransform::Preserve,
                fill_color: None,
                opacity: 1.0,
                letter_spacing_px: 0.0,
                line_spacing_multiplier: 1.18,
                horizontal_alignment: TextAlignment::Center,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: 0.0,
                stroke: StrokeStyle::default(),
                shadow: ShadowStyle::default(),
                underline: false,
            },
            StylePreset::Shout => Self {
                preset,
                font_role: FontRole::Shout,
                font_family: None,
                font_weight: FontWeight::Bold,
                font_slant: FontSlant::Normal,
                case_transform: TextCaseTransform::TurkishUppercase,
                fill_color: None,
                opacity: 1.0,
                letter_spacing_px: 0.4,
                line_spacing_multiplier: 1.10,
                horizontal_alignment: TextAlignment::Center,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: 0.0,
                stroke: StrokeStyle {
                    enabled: true,
                    color: [255, 255, 255],
                    width_px: 2.0,
                    opacity: 0.95,
                    join: StrokeJoin::Round,
                },
                shadow: ShadowStyle::default(),
                underline: false,
            },
            StylePreset::Thought => Self {
                preset,
                font_role: FontRole::Thought,
                font_family: None,
                font_weight: FontWeight::Regular,
                font_slant: FontSlant::Italic,
                case_transform: TextCaseTransform::Preserve,
                fill_color: None,
                opacity: 0.94,
                letter_spacing_px: 0.2,
                line_spacing_multiplier: 1.22,
                horizontal_alignment: TextAlignment::Center,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: 0.0,
                stroke: StrokeStyle::default(),
                shadow: ShadowStyle::default(),
                underline: false,
            },
            StylePreset::Whisper => Self {
                preset,
                font_role: FontRole::Whisper,
                font_family: None,
                font_weight: FontWeight::Light,
                font_slant: FontSlant::Italic,
                case_transform: TextCaseTransform::Preserve,
                fill_color: Some([62, 62, 68]),
                opacity: 0.88,
                letter_spacing_px: 0.5,
                line_spacing_multiplier: 1.24,
                horizontal_alignment: TextAlignment::Center,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: 0.0,
                stroke: StrokeStyle::default(),
                shadow: ShadowStyle::default(),
                underline: false,
            },
            StylePreset::Narration => Self {
                preset,
                font_role: FontRole::Narration,
                font_family: None,
                font_weight: FontWeight::Regular,
                font_slant: FontSlant::Normal,
                case_transform: TextCaseTransform::Preserve,
                fill_color: None,
                opacity: 1.0,
                letter_spacing_px: 0.1,
                line_spacing_multiplier: 1.22,
                horizontal_alignment: TextAlignment::Left,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: 0.0,
                stroke: StrokeStyle::default(),
                shadow: ShadowStyle::default(),
                underline: false,
            },
            StylePreset::System => Self {
                preset,
                font_role: FontRole::System,
                font_family: None,
                font_weight: FontWeight::SemiBold,
                font_slant: FontSlant::Normal,
                case_transform: TextCaseTransform::TurkishUppercase,
                fill_color: None,
                opacity: 1.0,
                letter_spacing_px: 0.3,
                line_spacing_multiplier: 1.22,
                horizontal_alignment: TextAlignment::Left,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: 0.0,
                stroke: StrokeStyle {
                    enabled: true,
                    color: [16, 22, 32],
                    width_px: 1.5,
                    opacity: 0.75,
                    join: StrokeJoin::Round,
                },
                shadow: ShadowStyle {
                    enabled: true,
                    color: [0, 0, 0],
                    opacity: 0.35,
                    offset_x_px: 1.5,
                    offset_y_px: 1.5,
                    blur_radius_px: 1.5,
                },
                underline: false,
            },
            StylePreset::Effect => Self {
                preset,
                font_role: FontRole::Effect,
                font_family: None,
                font_weight: FontWeight::Bold,
                font_slant: FontSlant::Normal,
                case_transform: TextCaseTransform::TurkishUppercase,
                fill_color: Some([245, 55, 45]),
                opacity: 1.0,
                letter_spacing_px: 1.0,
                line_spacing_multiplier: 1.06,
                horizontal_alignment: TextAlignment::Center,
                vertical_alignment: VerticalAlignment::Center,
                rotation_degrees: -6.0,
                stroke: StrokeStyle {
                    enabled: true,
                    color: [255, 255, 255],
                    width_px: 3.5,
                    opacity: 1.0,
                    join: StrokeJoin::Round,
                },
                shadow: ShadowStyle {
                    enabled: true,
                    color: [0, 0, 0],
                    opacity: 0.55,
                    offset_x_px: 3.0,
                    offset_y_px: 3.0,
                    blur_radius_px: 2.0,
                },
                underline: false,
            },
            StylePreset::Custom => Self::for_preset(StylePreset::Dialogue),
        }
    }
}

/// Image-space pixel font-size fitting policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FontSizePolicy {
    pub min_font_size_px: f32,
    pub max_font_size_px: f32,
    pub preferred_font_size_px: f32,
    pub size_step_px: f32,
    /// Target visual occupancy `[0.35, 0.90]` so dialogue sits comfortably without touching edges.
    pub target_occupancy: f32,
    pub min_line_spacing: f32,
    pub max_line_spacing: f32,
    /// Relative safe margin inside bubble shape (`0.08` = 8% per side).
    pub safe_padding_ratio: f32,
    pub min_safe_padding_px: u32,
}

impl Default for FontSizePolicy {
    fn default() -> Self {
        Self {
            min_font_size_px: 11.0,
            max_font_size_px: 64.0,
            preferred_font_size_px: 26.0,
            size_step_px: 1.0,
            target_occupancy: 0.72,
            min_line_spacing: 1.06,
            max_line_spacing: 1.32,
            safe_padding_ratio: 0.11,
            min_safe_padding_px: 10,
        }
    }
}

/// Top-level typesetting configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypesettingConfig {
    pub layout_mode: LayoutMode,
    pub default_style: TextStyle,
    /// Auto-select heuristic style (`System` for stat/brackets, `Shout` for `!`/`?!` all-caps, else default).
    pub auto_style_heuristics: bool,
    pub font_size_policy: FontSizePolicy,
    /// Explicit custom font directory scanned in addition to bundled & user-imported fonts.
    pub custom_fonts_dir: Option<PathBuf>,
    /// Whether to scan OS system fonts (true in CLI; false in deterministic bundled-only tests).
    pub include_system_fonts: bool,
    /// Allow falling back to condensed font (`Roboto Condensed`) during retry when primary overflows.
    pub allow_condensed_fallback: bool,
    /// Maximum additional layout retry attempts per region (default: 3).
    pub max_layout_retries: usize,
    /// Minimum WCAG contrast ratio before flagging `LowContrast` (default: 3.5).
    pub min_contrast_ratio: f32,
    /// Automatically add a thin contrast stroke when background is dark/complex and contrast < threshold.
    pub auto_contrast_stroke: bool,
    /// Persist compact region-local transparent PNG layers under `layers/`.
    pub save_layer_assets: bool,
    /// Emit optional visual debug overlays (`--debug`).
    pub debug_outputs: bool,
    /// Allow overwriting existing files inside `--output-dir` (never overwrites original input).
    pub overwrite_outputs: bool,
    /// Maximum characters permitted in a single text region (bounds DP wrapping complexity).
    pub max_region_chars: usize,
    /// Explicit detection IDs preserved untouched (never typeset).
    #[serde(default)]
    pub preserve_region_ids: Vec<String>,
}

impl Default for TypesettingConfig {
    fn default() -> Self {
        Self {
            layout_mode: LayoutMode::ShapeAware,
            default_style: TextStyle::for_preset(StylePreset::Dialogue),
            auto_style_heuristics: true,
            font_size_policy: FontSizePolicy::default(),
            custom_fonts_dir: None,
            include_system_fonts: true,
            allow_condensed_fallback: true,
            max_layout_retries: 3,
            min_contrast_ratio: 3.5,
            auto_contrast_stroke: true,
            save_layer_assets: true,
            debug_outputs: false,
            overwrite_outputs: false,
            max_region_chars: 1200,
            preserve_region_ids: Vec::new(),
        }
    }
}

impl TypesettingConfig {
    pub fn validate(&self) -> TypesettingResultError<()> {
        let f = &self.font_size_policy;
        if f.min_font_size_px < 6.0 || f.max_font_size_px < f.min_font_size_px {
            return Err(TypesettingError::InvalidConfig {
                detail: format!(
                    "invalid font size range [{}, {}] (min must be >= 6.0 and <= max)",
                    f.min_font_size_px, f.max_font_size_px
                ),
            });
        }
        if f.size_step_px <= 0.0 || !f.size_step_px.is_finite() {
            return Err(TypesettingError::InvalidConfig {
                detail: "font_size_policy.size_step_px must be finite and > 0".to_owned(),
            });
        }
        if self.max_layout_retries > 8 {
            return Err(TypesettingError::InvalidConfig {
                detail: format!(
                    "max_layout_retries ({}) exceeds cap 8",
                    self.max_layout_retries
                ),
            });
        }
        Ok(())
    }
}
