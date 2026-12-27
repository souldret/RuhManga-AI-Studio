//! Versioned typesetting result schema (`schema_version = 1`), font descriptors, layout shapes,
//! text layers, transactional rollback records, and decoupled serde views for Task 004/007/008 inputs.

use std::path::Component;

use ruhmanga_image::{ImageBuffer, PixelFormat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{
    FontSlant, LayoutMode, TextAlignment, TextStyle, TypesettingConfig, VerticalAlignment,
};
use crate::error::{TypesettingError, TypesettingResultError};

/// Current typesetting JSON output schema version.
pub const TYPESETTING_SCHEMA_VERSION: u32 = 1;

/// Canonical source image fingerprint matching Task 004/005/006/007/008 bit-for-bit
/// without linking ONNX Runtime or detection crates.
#[must_use]
pub fn compute_image_fingerprint(image: &ImageBuffer) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ruhmanga-img-v1\0");
    hasher.update(image.width().to_le_bytes());
    hasher.update(image.height().to_le_bytes());
    let fmt_tag: u8 = match image.format() {
        PixelFormat::Rgb8 => 1,
        PixelFormat::Rgba8 => 2,
        PixelFormat::Grayscale8 => 3,
    };
    hasher.update([fmt_tag]);
    hasher.update(image.as_bytes());
    bytes_to_lower_hex(&hasher.finalize())
}

/// Formats a byte slice as lowercase hex.
#[must_use]
pub fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Origin of a discovered or loaded font face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSource {
    Bundled,
    UserImported,
    CustomDirectory,
    WindowsSystem,
}

/// Turkish glyph coverage check result verified directly against the font's real `cmap` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontCoverageReport {
    pub turkish_core_complete: bool,
    pub turkish_punctuation_complete: bool,
    pub missing_turkish_chars: Vec<char>,
    pub missing_symbol_chars: Vec<char>,
}

/// Rich font face identity (never just a family name string!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontDescriptor {
    pub family: String,
    pub postscript_name: Option<String>,
    pub weight: u16,
    pub slant: FontSlant,
    pub face_index: u32,
    pub source: FontSource,
    pub file_sha256: Option<String>,
    pub license: Option<String>,
    pub local_path: Option<String>,
    pub coverage: FontCoverageReport,
}

/// Compact font identity recorded on each rendered `TextLayer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontSelection {
    pub family: String,
    pub weight: u16,
    pub slant: FontSlant,
    pub face_index: u32,
    pub source: FontSource,
    pub file_sha256: Option<String>,
    pub fallback_used: bool,
    pub fallback_reason: Option<String>,
    pub fallback_families: Vec<String>,
    pub faux_bold: bool,
    pub faux_italic: bool,
}

/// Integer half-open rectangle `[x0, x1) x [y0, y1)` in image coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TsRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl TsRect {
    #[must_use]
    pub const fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    #[must_use]
    pub const fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    #[must_use]
    pub const fn area(self) -> u64 {
        (self.width() as u64) * (self.height() as u64)
    }
}

/// Shape geometry used to constrain line widths inside speech bubbles or boxes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayoutShape {
    Rectangle { rect: TsRect },
    Ellipse { cx: f32, cy: f32, rx: f32, ry: f32 },
    RoundedRectangle { rect: TsRect, corner_radius_px: f32 },
    Polygon { vertices: Vec<(f32, f32)> },
}

/// Resolved safe typesetting region distinguishing heuristic approximations from verified contours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SafeTextArea {
    pub bounds: TsRect,
    pub shape: LayoutShape,
    pub padding_px: u32,
    pub is_heuristic: bool,
    pub source_kind: String,
}

/// Authorization status for typesetting a single region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypesettingAuthorization {
    Eligible,
    Preserved,
    MissingTranslation,
    CleaningFailed,
    CleaningNotAuthorized,
    InvalidRegionMapping,
    InvalidSourceIdentity,
    UnsafeLayoutArea,
    ReviewRequired,
}

impl TypesettingAuthorization {
    #[must_use]
    pub const fn is_eligible(self) -> bool {
        matches!(self, Self::Eligible)
    }
}

/// Machine-readable typesetting quality / review reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypesettingReviewReason {
    MissingFont,
    UnsupportedGlyph,
    InvalidFont,
    TextOverflow,
    FontTooSmall,
    UnsafeLayoutArea,
    BubbleBoundaryViolation,
    TextCollision,
    LowContrast,
    InvalidTranslation,
    IncompleteTextRendering,
    CleaningPatchMismatch,
    SourceIdentityMismatch,
    UnsupportedTextStyle,
    RenderingFailed,
    RollbackRequired,
}

/// Lifecycle outcome of a text layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextLayerStatus {
    Rendered,
    RenderedReviewRequired,
    Preserved,
    RolledBack,
    Failed,
}

/// Single shaped & positioned line inside a `TextLayout`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextLineMetrics {
    pub line_index: usize,
    pub text: String,
    pub x_px: f32,
    pub baseline_y_px: f32,
    pub advance_width_px: f32,
    pub available_width_px: f32,
    pub line_height_px: f32,
    pub glyph_count: usize,
}

/// Complete measured layout of a text region (computed from real `cosmic-text` shaping).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextLayout {
    pub layout_mode: LayoutMode,
    pub font_size_px: f32,
    pub line_spacing_multiplier: f32,
    pub letter_spacing_px: f32,
    pub horizontal_alignment: TextAlignment,
    pub vertical_alignment: VerticalAlignment,
    pub lines: Vec<TextLineMetrics>,
    pub content_width_px: f32,
    pub content_height_px: f32,
    pub ink_bounds: TsRect,
    pub occupancy_ratio: f32,
    pub missing_glyph_count: usize,
    pub overflow_detected: bool,
    pub shape_violation_detected: bool,
}

/// Measurable quality validation report for a rendered text layer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TypesettingQualityReport {
    pub translation_graphemes: usize,
    pub display_graphemes: usize,
    pub text_complete: bool,
    pub missing_glyph_count: usize,
    pub fallback_used: bool,
    pub font_size_px: f32,
    pub line_count: usize,
    pub occupancy_ratio: f32,
    pub contrast_ratio: f32,
    pub overflow_detected: bool,
    pub shape_violation_detected: bool,
    pub collision_detected: bool,
    pub rolled_back: bool,
    pub requires_review: bool,
    pub review_reasons: Vec<TypesettingReviewReason>,
}

/// Record of a single layout retry attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutRetryRecord {
    pub attempt: usize,
    pub adjustment: String,
    pub font_size_px: f32,
    pub succeeded: bool,
    pub reasons: Vec<TypesettingReviewReason>,
}

/// Non-destructive, editable text layer preserving both original Turkish translation and display text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextLayer {
    pub layer_id: String,
    pub layer_order: usize,
    pub visible: bool,
    pub source_detection_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ocr_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_translation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cleaning_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cleaning_patch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_bubble_id: Option<String>,
    pub source_image_fingerprint: String,
    /// Verbatim Turkish translation (NEVER mutated by casing or wrapping!).
    pub translation_text: String,
    /// Display text after Turkish casing transform.
    pub display_text: String,
    pub authorization: TypesettingAuthorization,
    pub authorization_reason: String,
    pub style: TextStyle,
    pub style_heuristic_note: Option<String>,
    pub font: Option<FontSelection>,
    pub effective_fill_color: [u8; 3],
    pub safe_area: Option<SafeTextArea>,
    pub layout: Option<TextLayout>,
    /// Page-space bounding rectangle of the rendered transparent RGBA layer PNG.
    pub render_rect: Option<TsRect>,
    /// Relative path to compact transparent RGBA layer PNG inside output directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_asset_path: Option<String>,
    pub status: TextLayerStatus,
    pub requires_review: bool,
    pub quality: TypesettingQualityReport,
    #[serde(default)]
    pub retry_history: Vec<LayoutRetryRecord>,
    pub processing_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Transactional commit/rollback record linking cleaning patches to text layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleaningTransactionGroup {
    pub group_id: String,
    pub patch_ids: Vec<String>,
    pub layer_ids: Vec<String>,
    pub committed: bool,
    pub reason: String,
}

/// Page-wide pixel integrity verification report for final composited output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypesettingPixelIntegrity {
    pub total_pixels: u64,
    pub allowed_area_pixels: u64,
    pub changed_pixels_inside_allowed: u64,
    pub outside_allowed_changed_pixels: u64,
    pub protected_pixels_changed: u64,
    pub integrity_passed: bool,
}

/// Aggregate typesetting statistics across all regions on a page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypesettingStatistics {
    pub total_regions: usize,
    pub eligible_regions: usize,
    pub rendered_layers: usize,
    pub review_required_layers: usize,
    pub preserved_regions: usize,
    pub rolled_back_regions: usize,
    pub failed_regions: usize,
    pub committed_patches: usize,
    pub rolled_back_patches: usize,
    pub fallback_layers: usize,
    pub total_retries: usize,
}

/// Per-stage measured wall-clock durations in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TypesettingTimingMs {
    pub font_init_ms: f64,
    pub authorization_ms: f64,
    pub geometry_ms: f64,
    pub layout_ms: f64,
    pub rendering_ms: f64,
    pub collision_and_qc_ms: f64,
    pub rollback_and_composition_ms: f64,
    pub encoding_and_io_ms: f64,
    pub total_ms: f64,
}

/// Saved output artifact paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypesettingOutputAssets {
    pub final_image_path: Option<String>,
    pub cleaning_base_dir: Option<String>,
    pub safe_layout_overlay_path: Option<String>,
    pub bubble_shape_overlay_path: Option<String>,
    pub line_layout_overlay_path: Option<String>,
    pub collision_overlay_path: Option<String>,
    pub rollback_overlay_path: Option<String>,
    pub difference_map_path: Option<String>,
}

/// Image provenance metadata embedded in `TypesettingResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypesettingImageSummary {
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub source_image_fingerprint: String,
    pub source_file_sha256: Option<String>,
}

/// Dry-run layout plan output (`ruhmanga typesetting plan --json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypesettingPlan {
    pub schema_version: u32,
    pub source_image_width: u32,
    pub source_image_height: u32,
    pub source_image_fingerprint: String,
    pub eligible_count: usize,
    pub preserved_count: usize,
    pub layers: Vec<TextLayer>,
}

/// Top-level versioned typesetting output (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypesettingResult {
    pub schema_version: u32,
    pub image: TypesettingImageSummary,
    pub config: TypesettingConfig,
    pub statistics: TypesettingStatistics,
    pub timing_ms: TypesettingTimingMs,
    pub pixel_integrity: TypesettingPixelIntegrity,
    pub assets: TypesettingOutputAssets,
    pub transaction_groups: Vec<CleaningTransactionGroup>,
    pub committed_patches: Vec<CleanerPatchRef>,
    pub rolled_back_patch_ids: Vec<String>,
    pub layers: Vec<TextLayer>,
}

impl TypesettingResult {
    pub fn to_pretty_json(&self) -> TypesettingResultError<String> {
        serde_json::to_string_pretty(self).map_err(|err| TypesettingError::Json {
            detail: err.to_string(),
        })
    }

    pub fn from_json_str(raw: &str) -> TypesettingResultError<Self> {
        let parsed: Self = serde_json::from_str(raw).map_err(|err| TypesettingError::Json {
            detail: err.to_string(),
        })?;
        if parsed.schema_version != TYPESETTING_SCHEMA_VERSION {
            return Err(TypesettingError::InvalidUpstreamInput {
                artifact: "typesetting_result",
                detail: format!(
                    "unsupported typesetting schema_version `{}` (expected {})",
                    parsed.schema_version, TYPESETTING_SCHEMA_VERSION
                ),
            });
        }
        Ok(parsed)
    }
}

// ---------------------------------------------------------------------------
// Decoupled schema_version=1 serde views for Task 004 / 007 / 008 inputs
// (keeps `ruhmanga-typesetting` 100% free of ONNX Runtime & llama-server!).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TsBBox {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionTsInput {
    pub schema_version: u32,
    pub image: DetectionTsImage,
    pub regions: Vec<DetectionTsRegion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionTsImage {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub source_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionTsRegion {
    pub id: String,
    pub class: String,
    pub bbox: TsBBox,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    #[serde(default)]
    pub reading_order_index: Option<usize>,
    #[serde(default)]
    pub review_required: bool,
}

impl DetectionTsInput {
    pub fn from_json_str(raw: &str) -> TypesettingResultError<Self> {
        let d: Self =
            serde_json::from_str(raw).map_err(|err| TypesettingError::InvalidUpstreamInput {
                artifact: "detections",
                detail: err.to_string(),
            })?;
        if d.schema_version != 1 {
            return Err(TypesettingError::InvalidUpstreamInput {
                artifact: "detections",
                detail: format!(
                    "unsupported detections schema_version `{}`",
                    d.schema_version
                ),
            });
        }
        Ok(d)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationTsSource {
    pub image_width: u32,
    pub image_height: u32,
    pub image_fingerprint_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationTsInput {
    pub schema_version: u32,
    #[serde(default)]
    pub source: Option<TranslationTsSource>,
    #[serde(default)]
    pub source_image_fingerprint: Option<String>,
    #[serde(default)]
    pub source_image_width: Option<u32>,
    #[serde(default)]
    pub source_image_height: Option<u32>,
    #[serde(alias = "units")]
    pub regions: Vec<TranslationTsUnit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationTsUnit {
    pub translation_id: String,
    pub source_ocr_id: String,
    pub source_detection_id: String,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    #[serde(default)]
    pub reading_order: Option<usize>,
    pub status: String,
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default)]
    pub translated_text: Option<String>,
}

impl TranslationTsInput {
    pub fn from_json_str(raw: &str) -> TypesettingResultError<Self> {
        let t: Self =
            serde_json::from_str(raw).map_err(|err| TypesettingError::InvalidUpstreamInput {
                artifact: "translation",
                detail: err.to_string(),
            })?;
        if t.schema_version != 1 {
            return Err(TypesettingError::InvalidUpstreamInput {
                artifact: "translation",
                detail: format!(
                    "unsupported translation schema_version `{}`",
                    t.schema_version
                ),
            });
        }
        Ok(t)
    }

    #[must_use]
    pub fn effective_fingerprint(&self) -> Option<&str> {
        self.source
            .as_ref()
            .map(|s| s.image_fingerprint_sha256.as_str())
            .or(self.source_image_fingerprint.as_deref())
    }

    #[must_use]
    pub fn effective_dimensions(&self) -> Option<(u32, u32)> {
        if let Some(ref s) = self.source {
            return Some((s.image_width, s.image_height));
        }
        match (self.source_image_width, self.source_image_height) {
            (Some(w), Some(h)) => Some((w, h)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanerPatchRef {
    pub patch_id: String,
    pub source_image_fingerprint: String,
    pub source_region_ids: Vec<String>,
    pub origin_x: u32,
    pub origin_y: u32,
    pub width: u32,
    pub height: u32,
    pub cleaned_pixel_asset: String,
    pub mask_asset: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanerTsImage {
    pub width: u32,
    pub height: u32,
    pub source_image_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerTsQuality {
    #[serde(default)]
    pub ready_for_typesetting: bool,
    #[serde(default)]
    pub requires_review: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerTsRegion {
    pub cleaning_id: String,
    pub source_detection_id: String,
    #[serde(default)]
    pub source_ocr_id: Option<String>,
    #[serde(default)]
    pub source_translation_id: Option<String>,
    #[serde(default)]
    pub parent_bubble_id: Option<String>,
    pub authorization: String,
    pub status: String,
    #[serde(default)]
    pub requires_review: bool,
    #[serde(default)]
    pub mask_bbox: Option<TsRect>,
    #[serde(default)]
    pub patch: Option<CleanerPatchRef>,
    #[serde(default)]
    pub quality: Option<CleanerTsQuality>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerTsAssets {
    #[serde(default)]
    pub cleaned_image_path: Option<String>,
    #[serde(default)]
    pub protected_mask_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerTsInput {
    pub schema_version: u32,
    pub image: CleanerTsImage,
    #[serde(default)]
    pub assets: Option<CleanerTsAssets>,
    pub regions: Vec<CleanerTsRegion>,
}

impl CleanerTsInput {
    pub fn from_json_str(raw: &str) -> TypesettingResultError<Self> {
        let c: Self =
            serde_json::from_str(raw).map_err(|err| TypesettingError::InvalidUpstreamInput {
                artifact: "cleaning",
                detail: err.to_string(),
            })?;
        if c.schema_version != 1 {
            return Err(TypesettingError::InvalidUpstreamInput {
                artifact: "cleaning",
                detail: format!("unsupported cleaning schema_version `{}`", c.schema_version),
            });
        }
        Ok(c)
    }
}

/// Validates that a relative asset path contains no root, drive prefix, or `..` traversal.
pub fn validate_safe_relative_asset_path(rel: &str) -> TypesettingResultError<()> {
    if rel.trim().is_empty() {
        return Err(TypesettingError::UnsafeAssetPath {
            path: rel.to_owned(),
            detail: "asset path cannot be empty".to_owned(),
        });
    }
    let p = std::path::Path::new(rel);
    if p.is_absolute() {
        return Err(TypesettingError::UnsafeAssetPath {
            path: rel.to_owned(),
            detail: "absolute paths are forbidden for layer/patch assets".to_owned(),
        });
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(TypesettingError::UnsafeAssetPath {
                    path: rel.to_owned(),
                    detail: "path traversal or root component forbidden".to_owned(),
                });
            }
        }
    }
    Ok(())
}
