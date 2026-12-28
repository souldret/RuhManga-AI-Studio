//! Runtime, plan, manifest, history, and event data structures for the publication pipeline.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ruhmanga_image::{ImageFormat, Interpolation, PixelRect};
use serde::{Deserialize, Serialize};

use crate::config::{
    BrandingPageType, ChapterAssetsConfig, ChapterEndConfig, ChapterEndPlacement, CompressionMode,
    CompressionPolicy, ExportPackageFormat, FilenamePolicy, ImageOptimizationConfig,
    ManualWatermarkPlacement, OutputImageFormat, PublicationArchiveCompression,
    PublicationExportTarget, PublicationProfileConfig, PublicationProfilePatch, PublicationRequest,
    ResizeConfig, ResizeModeConfig, SeasonalTemplateCategory, SliceConfig, SliceMode,
    WatermarkDistribution, WatermarkPosition, WatermarkSource,
};

pub const PUBLICATION_MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const PUBLICATION_PLAN_SCHEMA_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Status & readiness
// ---------------------------------------------------------------------------

/// Publication readiness computed from technical validation gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PublicationReadiness {
    Ready,
    ReadyWithReview,
    #[default]
    Incomplete,
    Blocked,
}

impl PublicationReadiness {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::ReadyWithReview => "ready_with_review",
            Self::Incomplete => "incomplete",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub const fn is_technically_ready(self) -> bool {
        matches!(self, Self::Ready | Self::ReadyWithReview)
    }
}

/// Lifecycle status of a local/remote publication record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PublicationStatus {
    #[default]
    Draft,
    Preparing,
    Prepared,
    ExportedLocally,
    UploadPending,
    Uploading,
    UploadedAsDraft,
    Published,
    Failed,
    Interrupted,
    Stale,
    Cancelled,
    Blocked,
}

impl PublicationStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Preparing => "preparing",
            Self::Prepared => "prepared",
            Self::ExportedLocally => "exported_locally",
            Self::UploadPending => "upload_pending",
            Self::Uploading => "uploading",
            Self::UploadedAsDraft => "uploaded_as_draft",
            Self::Published => "published",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Stale => "stale",
            Self::Cancelled => "cancelled",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "preparing" => Self::Preparing,
            "prepared" => Self::Prepared,
            "exported_locally" => Self::ExportedLocally,
            "upload_pending" => Self::UploadPending,
            "uploading" => Self::Uploading,
            "uploaded_as_draft" => Self::UploadedAsDraft,
            "published" => Self::Published,
            "failed" => Self::Failed,
            "interrupted" => Self::Interrupted,
            "stale" => Self::Stale,
            "cancelled" => Self::Cancelled,
            "blocked" => Self::Blocked,
            _ => Self::Draft,
        }
    }

    #[must_use]
    pub const fn is_locally_available(self) -> bool {
        matches!(
            self,
            Self::Prepared
                | Self::ExportedLocally
                | Self::UploadPending
                | Self::Uploading
                | Self::UploadedAsDraft
                | Self::Published
        )
    }
}

/// Review requirement state, separate from technical validity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    #[default]
    NotRequired,
    Required,
    Approved,
}

impl ReviewStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotRequired => "not_required",
            Self::Required => "required",
            Self::Approved => "approved",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "required" => Self::Required,
            "approved" => Self::Approved,
            _ => Self::NotRequired,
        }
    }
}

// ---------------------------------------------------------------------------
// Branding assets
// ---------------------------------------------------------------------------

/// Supported branding asset categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetType {
    Watermark,
    ChapterEnd,
    ChapterStart,
    Logo,
    CreditPage,
    SeasonalAsset,
    TranslatorCredits,
    EditorCredits,
    Announcement,
}

impl AssetType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Watermark => "watermark",
            Self::ChapterEnd => "chapter_end",
            Self::ChapterStart => "chapter_start",
            Self::Logo => "logo",
            Self::CreditPage => "credit_page",
            Self::SeasonalAsset => "seasonal_asset",
            Self::TranslatorCredits => "translator_credits",
            Self::EditorCredits => "editor_credits",
            Self::Announcement => "announcement",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "watermark" => Some(Self::Watermark),
            "chapter_end" => Some(Self::ChapterEnd),
            "chapter_start" => Some(Self::ChapterStart),
            "logo" => Some(Self::Logo),
            "credit_page" => Some(Self::CreditPage),
            "seasonal_asset" => Some(Self::SeasonalAsset),
            "translator_credits" => Some(Self::TranslatorCredits),
            "editor_credits" => Some(Self::EditorCredits),
            "announcement" => Some(Self::Announcement),
            _ => None,
        }
    }

    #[must_use]
    pub fn matches_page_type(self, page_type: BrandingPageType) -> bool {
        self.as_str() == page_type.as_asset_type_name()
    }
}

/// Immutable revision of an imported branding asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrandingAsset {
    pub asset_id: String,
    pub revision: u32,
    pub display_name: String,
    pub asset_type: AssetType,
    pub original_format: String,
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub sha256: String,
    /// Storage reference relative to the publication assets directory.
    pub storage_ref: String,
    pub license_info: Option<String>,
    pub preview_ref: Option<String>,
    pub created_unix_ms: u64,
    pub is_current: bool,
}

/// Pinned asset reference recorded in plans & manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrandingAssetRef {
    pub asset_id: String,
    pub revision: u32,
    pub asset_type: AssetType,
    pub display_name: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

impl BrandingAssetRef {
    #[must_use]
    pub fn from_asset(asset: &BrandingAsset) -> Self {
        Self {
            asset_id: asset.asset_id.clone(),
            revision: asset.revision,
            asset_type: asset.asset_type,
            display_name: asset.display_name.clone(),
            sha256: asset.sha256.clone(),
            width: asset.width,
            height: asset.height,
        }
    }
}

/// Result of an asset import (including duplicate detection info and generated preview path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrandingAssetImportResult {
    pub asset: BrandingAsset,
    pub duplicate: bool,
    pub preview_path: Option<String>,
}

/// Usage report for safe deletion protection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrandingAssetUsage {
    pub asset_id: String,
    pub referenced_by_profiles: Vec<String>,
    pub referenced_by_templates: Vec<String>,
    pub referenced_by_publications: Vec<String>,
    pub removable: bool,
}

// ---------------------------------------------------------------------------
// Profiles & templates persisted records
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationProfile {
    pub profile_id: String,
    pub name: String,
    pub description: String,
    pub is_builtin: bool,
    pub revision: u32,
    pub config: PublicationProfileConfig,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

/// Resolved effective profile (profile + optional template + series + request overrides).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedProfile {
    pub profile_id: String,
    pub profile_name: String,
    pub profile_revision: u32,
    pub template_id: Option<String>,
    pub template_name: Option<String>,
    pub template_category: Option<SeasonalTemplateCategory>,
    pub series_overrides_applied: bool,
    pub resolution_chain: Vec<String>,
    pub config: PublicationProfileConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesPublicationSettings {
    pub series_id: String,
    pub profile_id: String,
    pub template_id: Option<String>,
    pub overrides: PublicationProfilePatch,
    pub updated_unix_ms: u64,
}

// ---------------------------------------------------------------------------
// Warnings, validation, protected regions, geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningSeverity {
    Info,
    Warning,
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationWarning {
    pub code: String,
    pub message: String,
    pub severity: WarningSeverity,
    pub page_task_id: Option<String>,
    pub output_order: Option<usize>,
}

impl PublicationWarning {
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        severity: WarningSeverity,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            severity,
            page_task_id: None,
            output_order: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectedRegionKind {
    TextLayer,
    Bubble,
    DetectionText,
    DetectionBubble,
    ArtworkPatch,
    ManualProtection,
    Watermark,
    ChapterEnd,
}

/// Protected image rectangle (in a defined coordinate space) used for collision avoidance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedRegion {
    pub kind: ProtectedRegionKind,
    pub rect: PixelRect,
    pub label: Option<String>,
}

/// Affine scale + translation mapping one coordinate space into another.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CoordinateTransform {
    pub scale_x: f64,
    pub scale_y: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

impl CoordinateTransform {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            scale_x: 1.0,
            scale_y: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }

    #[must_use]
    pub const fn new(scale_x: f64, scale_y: f64, offset_x: f64, offset_y: f64) -> Self {
        Self {
            scale_x,
            scale_y,
            offset_x,
            offset_y,
        }
    }

    #[must_use]
    pub fn map_x(&self, x: f64) -> f64 {
        x * self.scale_x + self.offset_x
    }

    #[must_use]
    pub fn map_y(&self, y: f64) -> f64 {
        y * self.scale_y + self.offset_y
    }

    /// Maps an integer rect through this transform (clamped rounding to enclosing bounds).
    #[must_use]
    pub fn map_rect(&self, rect: PixelRect) -> PixelRect {
        let x0 = (self.map_x(f64::from(rect.x0())).floor().max(0.0)) as u32;
        let y0 = (self.map_y(f64::from(rect.y0())).floor().max(0.0)) as u32;
        let x1 = (self.map_x(f64::from(rect.x1())).ceil().max(0.0)) as u32;
        let y1 = (self.map_y(f64::from(rect.y1())).ceil().max(0.0)) as u32;
        PixelRect::from_edges(
            x0,
            y0,
            x1.max(x0.saturating_add(1)),
            y1.max(y0.saturating_add(1)),
        )
        .unwrap_or(rect)
    }

    #[must_use]
    pub fn compose(&self, next: &Self) -> Self {
        Self {
            scale_x: self.scale_x * next.scale_x,
            scale_y: self.scale_y * next.scale_y,
            offset_x: self.map_x(next.offset_x),
            offset_y: self.map_y(next.offset_y),
        }
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationPageValidation {
    pub task_id: String,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub master_path: Option<String>,
    pub master_sha256: Option<String>,
    pub source_sha256: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub eligible: bool,
    pub review_required: bool,
    pub editor_document_id: Option<String>,
    pub editor_revision: Option<i64>,
    pub reasons: Vec<String>,
}

/// Result of one extensible quality gate (Task 017 hook point).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityGateResult {
    pub gate: String,
    pub passed: bool,
    pub read_only: bool,
    pub messages: Vec<String>,
}

pub trait QualityGate: Send + Sync {
    fn name(&self) -> &'static str;
    fn evaluate(&self, ctx: &QualityGateContext<'_>) -> QualityGateResult;
}

#[derive(Debug)]
pub struct QualityGateContext<'a> {
    pub batch_chapter_id: &'a str,
    pub readiness: PublicationReadiness,
    pub master_page_count: usize,
    pub branding_assets_ok: bool,
    pub encoder_config_ok: bool,
    pub blocking_errors: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationValidationReport {
    pub batch_id: Option<String>,
    pub batch_chapter_id: String,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    pub readiness: PublicationReadiness,
    pub technical_valid: bool,
    pub review_required: bool,
    pub review_acknowledged: bool,
    pub review_status: ReviewStatus,
    pub source_export_id: Option<String>,
    pub source_export_manifest_hash: Option<String>,
    pub expected_pages: usize,
    pub actual_pages: usize,
    pub eligible_pages: usize,
    pub review_required_pages: usize,
    pub failed_pages: usize,
    pub missing_pages: usize,
    pub pages: Vec<PublicationPageValidation>,
    pub blocking_errors: Vec<String>,
    pub warnings: Vec<PublicationWarning>,
    pub gate_results: Vec<QualityGateResult>,
    pub branding_assets_ok: bool,
    pub encoder_config_ok: bool,
    pub validated_unix_ms: u64,
}

// ---------------------------------------------------------------------------
// Plan structures
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationChapterRef {
    pub batch_id: Option<String>,
    pub batch_chapter_id: String,
    pub chapter_id: Option<String>,
    pub series_id: Option<String>,
    pub series_title: Option<String>,
    pub chapter_label: String,
    pub explicit_order: i64,
    pub chapter_folder_token: String,
    pub chapter_number_token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResizeDecision {
    pub applied: bool,
    pub mode_label: String,
    pub original_width: u32,
    pub original_height: u32,
    pub resized_width: u32,
    pub resized_height: u32,
    pub scale_x: f64,
    pub scale_y: f64,
    pub interpolation: Interpolation,
}

impl ResizeDecision {
    #[must_use]
    pub fn transform(&self) -> CoordinateTransform {
        CoordinateTransform::new(self.scale_x, self.scale_y, 0.0, 0.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatermarkDecision {
    pub applied: bool,
    pub reason: String,
    pub source_kind: String,
    pub source_summary: String,
    pub asset_ref: Option<BrandingAssetRef>,
    /// Bounding rectangle of the rendered watermark in processed (post-resize) page coordinates.
    pub rect_processed: Option<PixelRect>,
    /// Best-effort mapped rectangle in translated-master pixel coordinates.
    pub rect_master: Option<PixelRect>,
    pub width_px: Option<u32>,
    pub height_px: Option<u32>,
    pub opacity: Option<f32>,
    pub rotation_degrees: Option<f32>,
    pub position_used: Option<WatermarkPosition>,
    pub manual: bool,
    pub collision_count: usize,
    pub overlap_ratio: f32,
    pub heuristic_score: Option<f32>,
    pub heuristic_only: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlicePlan {
    pub slice_index: u32,
    /// Source rectangle in processed (post-resize, watermarked pre-slice) page coordinates.
    pub source_rect: PixelRect,
    pub output_width: u32,
    pub output_height: u32,
    pub transform_from_processed: CoordinateTransform,
    pub transform_from_master: CoordinateTransform,
    pub cuts_text: bool,
    pub cuts_watermark: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourcePagePlan {
    pub task_id: String,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub source_file_name: String,
    pub master_path: String,
    pub master_sha256: String,
    pub master_width: u32,
    pub master_height: u32,
    pub editor_document_id: Option<String>,
    pub editor_revision: Option<i64>,
    pub source_staged_path: String,
    pub source_sha256: String,
    pub protected_regions_master: Vec<ProtectedRegion>,
    pub protected_regions_processed: Vec<ProtectedRegion>,
    pub resize: ResizeDecision,
    pub watermark: WatermarkDecision,
    pub slices: Vec<SlicePlan>,
    pub master_to_processed: CoordinateTransform,
    /// Source task IDs merged into this unit (empty or `[self]` when not merged).
    #[serde(default)]
    pub merged_source_tasks: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Page provenance classification in output manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageType {
    Translated,
    TranslatedWithChapterEnd,
    ChapterStart,
    ChapterEnd,
    TranslatorCredits,
    EditorCredits,
    Announcement,
    CreditPage,
}

impl PageType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Translated => "translated",
            Self::TranslatedWithChapterEnd => "translated_with_chapter_end",
            Self::ChapterStart => "chapter_start",
            Self::ChapterEnd => "chapter_end",
            Self::TranslatorCredits => "translator_credits",
            Self::EditorCredits => "editor_credits",
            Self::Announcement => "announcement",
            Self::CreditPage => "credit_page",
        }
    }

    #[must_use]
    pub const fn is_branding_only(self) -> bool {
        !matches!(self, Self::Translated | Self::TranslatedWithChapterEnd)
    }
}

/// One final output image planned in deterministic order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedOutput {
    pub output_order: usize,
    pub filename: String,
    pub page_type: PageType,
    pub source_task_id: Option<String>,
    pub source_page_id: Option<String>,
    pub slice_index: Option<u32>,
    pub slice_count: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub branding_asset: Option<BrandingAssetRef>,
    #[serde(default)]
    pub append_branding_asset: Option<BrandingAssetRef>,
    #[serde(default)]
    pub append_height_px: Option<u32>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationCacheIdentity {
    pub engine_version: String,
    pub config_hash: String,
    pub masters_hash: String,
    pub branding_hash: String,
    pub encoder_identity: String,
    pub combined_plan_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationPlan {
    pub schema_version: u32,
    pub plan_id: String,
    pub revision: u64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    pub request: PublicationRequest,
    pub resolved_profile: ResolvedProfile,
    pub chapter: PublicationChapterRef,
    pub validation: PublicationValidationReport,
    pub master_pages: Vec<SourcePagePlan>,
    pub planned_outputs: Vec<PlannedOutput>,
    pub branding_assets: Vec<BrandingAssetRef>,
    pub plan_fingerprint: String,
    pub masters_fingerprint: String,
    pub cache_identity: PublicationCacheIdentity,
    pub reusable_publication_id: Option<String>,
    pub warnings: Vec<PublicationWarning>,
    pub readiness: PublicationReadiness,
    pub review_status: ReviewStatus,
    pub source_page_count: usize,
    pub output_image_count: usize,
    pub branding_image_count: usize,
    pub estimated_master_bytes: u64,
    pub watermark_distribution_basis: String,
    pub heuristic_only: bool,
}

// ---------------------------------------------------------------------------
// Quality & encoding reports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageQualityReport {
    pub expected_format: String,
    pub verified_format: String,
    pub format_matches: bool,
    pub dimensions_preserved: bool,
    pub alpha_preserved: bool,
    pub lossless_exact: Option<bool>,
    pub fully_transparent_rgb_preserved: Option<bool>,
    pub full_psnr_db: f64,
    pub full_ssim: f64,
    pub text_region_psnr_db: Option<f64>,
    pub text_region_ssim: Option<f64>,
    pub high_edge_psnr_db: Option<f64>,
    pub high_edge_ssim: Option<f64>,
    pub max_abs_channel_diff: u8,
    pub text_region_count: usize,
    pub warnings: Vec<String>,
    pub requires_review: bool,
    pub metric_notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodingAttempt {
    pub quality: Option<u8>,
    pub size_bytes: u64,
    pub encode_ms: f64,
    pub accepted: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodingReport {
    pub format: OutputImageFormat,
    pub mode: CompressionMode,
    pub policy: CompressionPolicy,
    pub quality: Option<u8>,
    pub lossless: bool,
    pub attempts: Vec<EncodingAttempt>,
    pub chosen_attempt_index: usize,
    pub encode_ms: f64,
    pub decode_verify_ms: f64,
    pub encoder_name: String,
    pub encoder_version: String,
    pub target_file_size_bytes: Option<u64>,
    pub max_file_size_bytes: Option<u64>,
    pub size_target_met: Option<bool>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrandingAssetRecordRef {
    pub asset_id: String,
    pub revision: u32,
    pub asset_type: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncoderIdentity {
    pub name: String,
    pub version: String,
    pub webp_lossless_supported: bool,
    pub webp_lossy_supported: bool,
    pub jpeg_supported: bool,
    pub png_lossless_supported: bool,
    pub jpeg_chroma_subsampling_configurable: bool,
    pub dominant_chroma_subsampling: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatermarkSummary {
    pub enabled: bool,
    pub source_kind: String,
    pub source_summary: String,
    pub asset_ref: Option<BrandingAssetRef>,
    pub distribution: WatermarkDistribution,
    pub distribution_description: String,
    pub distribution_basis: String,
    pub random_seed: Option<u64>,
    pub repeated_vertical_interval_px: Option<u32>,
    pub applied_count: usize,
    pub skipped_count: usize,
    pub heuristic_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MasterRecord {
    pub task_id: String,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub master_path: String,
    pub master_sha256: String,
    pub source_staged_path: String,
    pub source_sha256: String,
    pub width: u32,
    pub height: u32,
    pub editor_document_id: Option<String>,
    pub editor_revision: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationPage {
    pub output_order: usize,
    pub filename: String,
    pub page_type: PageType,
    pub source_page_id: Option<String>,
    pub source_task_id: Option<String>,
    pub source_page_orders: Vec<i64>,
    pub slice_index: Option<u32>,
    pub slice_count: Option<u32>,
    pub source_rect_master: Option<PixelRect>,
    pub source_rect_processed: Option<PixelRect>,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub file_size_bytes: u64,
    pub output_sha256: String,
    pub encoding: EncodingReport,
    pub quality: ImageQualityReport,
    pub watermark: Option<WatermarkDecision>,
    pub branding_assets: Vec<BrandingAssetRef>,
    pub coordinate_transform: CoordinateTransform,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveVerificationSummary {
    pub path: String,
    pub byte_size: u64,
    pub sha256: String,
    pub entry_count: usize,
    pub compression: PublicationArchiveCompression,
    pub entries_verified: bool,
    pub crc_verified: bool,
    pub formats_verified: bool,
    pub verified_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderVerificationSummary {
    pub folder_path: String,
    pub image_count: usize,
    pub total_bytes: u64,
    pub entries_verified: bool,
    pub verified_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadReceipt {
    pub adapter_id: String,
    pub remote_draft_id: String,
    pub remote_status: String,
    pub upload_attempt_id: String,
    pub verified_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct IntegrityReportSummary {
    pub masters_verified_unchanged: bool,
    pub originals_verified_unchanged: bool,
    pub verified_master_count: usize,
    pub verified_original_count: usize,
    pub watermark_applied_count: usize,
    pub watermark_collision_count: usize,
    pub watermark_overlap_warning_count: usize,
    pub slice_count: usize,
    pub protected_region_violations: usize,
    pub lossless_outputs_verified: usize,
    pub lossy_outputs_verified: usize,
    pub fully_transparent_rgb_changed_acknowledged: bool,
    pub ai_pipeline_stages_executed: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationManifest {
    pub schema_version: u32,
    pub publication_id: String,
    pub engine_version: String,
    pub target: String,
    pub series_id: Option<String>,
    pub series_title: Option<String>,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    pub batch_id: Option<String>,
    pub batch_chapter_id: String,
    pub status: PublicationStatus,
    pub readiness: PublicationReadiness,
    pub review_status: ReviewStatus,
    pub publication_ready: bool,
    pub profile_id: String,
    pub profile_revision: u32,
    pub profile_name: String,
    pub template_id: Option<String>,
    pub plan_id: String,
    pub plan_revision: u64,
    pub plan_fingerprint: String,
    pub input_export_manifest_hash: Option<String>,
    pub source_export_id: Option<String>,
    pub source_page_count: usize,
    pub output_image_count: usize,
    pub branding_image_count: usize,
    pub format: String,
    pub filename_policy: FilenamePolicy,
    pub archive_compression: PublicationArchiveCompression,
    pub encoder: EncoderIdentity,
    pub optimization: ImageOptimizationConfig,
    pub resize: ResizeConfig,
    pub slicing: SliceConfig,
    pub chapter_assets: ChapterAssetsConfig,
    pub watermark_summary: WatermarkSummary,
    pub masters: Vec<MasterRecord>,
    pub pages: Vec<PublicationPage>,
    pub branding_assets: Vec<BrandingAssetRef>,
    pub archive: Option<ArchiveVerificationSummary>,
    pub folder: Option<FolderVerificationSummary>,
    pub review_warnings: Vec<PublicationWarning>,
    pub warnings: Vec<PublicationWarning>,
    pub export_destination: Option<String>,
    pub output_folder: Option<String>,
    pub output_zip: Option<String>,
    pub manifest_path: Option<String>,
    pub upload_receipt: Option<UploadReceipt>,
    pub created_unix_ms: u64,
    pub completed_unix_ms: u64,
    pub duration_ms: u64,
    pub master_total_bytes: u64,
    pub final_total_bytes: u64,
    pub integrity: IntegrityReportSummary,
}

// ---------------------------------------------------------------------------
// Persistence records, history, results, events
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationCheckpoint {
    pub publication_id: String,
    pub output_filename: String,
    pub output_order: usize,
    pub sha256: String,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub page: Option<PublicationPage>,
    pub created_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationRecord {
    pub publication_id: String,
    pub plan_id: String,
    pub plan_revision: u64,
    pub batch_id: Option<String>,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub batch_chapter_id: String,
    pub chapter_label: String,
    pub profile_id: String,
    pub profile_revision: u32,
    pub plan_fingerprint: String,
    pub masters_fingerprint: String,
    pub status: PublicationStatus,
    pub readiness: PublicationReadiness,
    pub review_status: ReviewStatus,
    pub format: String,
    pub source_page_count: usize,
    pub output_image_count: usize,
    pub branding_image_count: usize,
    pub master_total_bytes: u64,
    pub final_total_bytes: u64,
    pub duration_ms: u64,
    pub generation: u32,
    pub output_dir: Option<String>,
    pub output_zip: Option<String>,
    pub output_archive_sha256: Option<String>,
    pub output_checksum: String,
    pub manifest_path: Option<String>,
    pub generation_dir: Option<String>,
    pub staging_dir: Option<String>,
    pub cancel_requested: bool,
    pub plan_json: String,
    pub manifest_json: Option<String>,
    pub warnings: Vec<PublicationWarning>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    pub completed_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationHistoryEntry {
    pub publication_id: String,
    pub plan_id: String,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub batch_chapter_id: String,
    pub chapter_label: String,
    pub profile_id: String,
    pub profile_revision: u32,
    pub format: String,
    pub source_page_count: usize,
    pub output_image_count: usize,
    pub branding_image_count: usize,
    pub master_size_bytes: u64,
    pub final_size_bytes: u64,
    pub duration_ms: u64,
    pub export_destination: Option<String>,
    pub output_checksum: String,
    pub archive_sha256: Option<String>,
    pub status: PublicationStatus,
    pub readiness: PublicationReadiness,
    pub review_status: ReviewStatus,
    pub local_validation_status: String,
    pub remote_status: Option<String>,
    pub created_unix_ms: u64,
    pub completed_unix_ms: Option<u64>,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationResult {
    pub publication_id: String,
    pub plan_id: String,
    pub plan_revision: u64,
    pub status: PublicationStatus,
    pub readiness: PublicationReadiness,
    pub review_status: ReviewStatus,
    pub manifest: Option<PublicationManifest>,
    pub manifest_path: Option<String>,
    pub generation_dir: Option<String>,
    pub output_folder: Option<String>,
    pub output_zip: Option<String>,
    pub output_archive_sha256: Option<String>,
    pub duration_ms: u64,
    pub master_total_bytes: u64,
    pub final_total_bytes: u64,
    pub source_page_count: usize,
    pub output_image_count: usize,
    pub branding_image_count: usize,
    pub reused_existing: bool,
    pub warnings: Vec<PublicationWarning>,
    pub integrity: IntegrityReportSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicationPreviewReport {
    pub plan_id: String,
    pub plan_revision: u64,
    pub task_id: String,
    pub page_id: Option<String>,
    pub output_filename: String,
    pub page_type: PageType,
    pub master_width: u32,
    pub master_height: u32,
    pub processed_width: u32,
    pub processed_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub resized: bool,
    pub sliced: bool,
    pub slice_index: u32,
    pub slice_count: u32,
    pub source_rect_processed: PixelRect,
    pub master_bytes: u64,
    pub output_bytes: u64,
    pub reduction_percent: Option<f64>,
    pub encode_ms: f64,
    pub quality: ImageQualityReport,
    pub encoding: EncodingReport,
    pub watermark: WatermarkDecision,
    pub protected_regions_processed: Vec<ProtectedRegion>,
    pub master_to_output: CoordinateTransform,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackageVerificationReport {
    pub publication_id: String,
    pub verified: bool,
    pub package_kind: String,
    pub package_path: String,
    pub expected_image_count: usize,
    pub actual_image_count: usize,
    pub entries_match_manifest: bool,
    pub dimensions_match: bool,
    pub formats_match: bool,
    pub checksums_match: bool,
    pub archive_sha256: Option<String>,
    pub issues: Vec<String>,
    pub verified_unix_ms: u64,
}

/// Publication progress event kinds (upload events only emitted by a verified adapter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationEventKind {
    PublicationStarted,
    PublicationValidated,
    WatermarkApplied,
    PageResized,
    PageSliced,
    PageEncoded,
    PageQualityChecked,
    PagePrepared,
    ArchiveCreated,
    ArchiveVerified,
    PublicationCompleted,
    PublicationFailed,
    PublicationCancelled,
    UploadStarted,
    UploadProgress,
    RemoteDraftCreated,
    UploadVerified,
    RemotePublicationConfirmed,
    UploadFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationEvent {
    pub kind: PublicationEventKind,
    pub publication_id: Option<String>,
    pub chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub stage: String,
    pub progress_current: usize,
    pub progress_total: usize,
    pub timestamp_unix_ms: u64,
    pub message: String,
    pub warning: Option<String>,
}

/// Summary of an asset revision pinned/hashed for plan cache identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ChapterAssetSummary {
    pub watermark_asset_ref: Option<BrandingAssetRef>,
    pub chapter_start_asset: Option<BrandingAssetRef>,
    pub chapter_end_asset: Option<BrandingAssetRef>,
    pub credit_assets: Vec<BrandingAssetRef>,
}

/// Mutable plan edit operations accepted by `update_publication_plan`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum PublicationPlanEdit {
    SetRequest {
        request: Box<PublicationRequest>,
    },
    SetManualWatermark {
        page_task_id: String,
        placement: ManualWatermarkPlacement,
    },
    SetManualWatermarkForPages {
        page_task_ids: Vec<String>,
        placement: ManualWatermarkPlacement,
    },
    ClearManualWatermark {
        page_task_id: Option<String>,
    },
    ResetAutomaticPlacement {
        page_task_id: Option<String>,
    },
    SetWatermarkEnabled {
        enabled: bool,
    },
    SetWatermarkDistribution {
        distribution: WatermarkDistribution,
    },
}

/// Batch publication input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchPublicationRequest {
    pub batch_id: String,
    #[serde(default)]
    pub batch_chapter_ids: Option<Vec<String>>,
    pub profile_id: String,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub overrides: Option<PublicationProfilePatch>,
    #[serde(default)]
    pub allow_review_required: bool,
    #[serde(default)]
    pub reuse_existing: bool,
    #[serde(default)]
    pub export_destination_dir: Option<PathBuf>,
    #[serde(default)]
    pub export_format: ExportPackageFormat,
    #[serde(default)]
    pub overwrite_existing: bool,
    #[serde(default)]
    pub max_parallel_chapters: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchPublicationOutcome {
    pub batch_id: String,
    pub results: Vec<PublicationResult>,
    pub failures: Vec<BatchPublicationFailure>,
    pub total_duration_ms: u64,
    pub max_parallel_chapters: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchPublicationFailure {
    pub batch_chapter_id: String,
    pub chapter_label: String,
    pub error: String,
}

/// Conversion helpers from branding page types to manifest page types.
#[must_use]
pub fn page_type_from_branding(kind: BrandingPageType) -> PageType {
    match kind {
        BrandingPageType::ChapterStart => PageType::ChapterStart,
        BrandingPageType::ChapterEnd => PageType::ChapterEnd,
        BrandingPageType::TranslatorCredits => PageType::TranslatorCredits,
        BrandingPageType::EditorCredits => PageType::EditorCredits,
        BrandingPageType::Announcement => PageType::Announcement,
        BrandingPageType::CreditPage => PageType::CreditPage,
        BrandingPageType::Logo | BrandingPageType::SeasonalAsset => PageType::CreditPage,
    }
}

/// Helpers for ResizeConfig description.
#[must_use]
pub fn resize_mode_label(mode: &ResizeModeConfig) -> String {
    match mode {
        ResizeModeConfig::PreserveOriginal => "preserve_original".to_owned(),
        ResizeModeConfig::FitWidth { width } => format!("fit_width({width})"),
        ResizeModeConfig::MaximumWidth { max_width } => format!("maximum_width({max_width})"),
        ResizeModeConfig::MaximumDimensions {
            max_width,
            max_height,
        } => format!("maximum_dimensions({max_width}x{max_height})"),
        ResizeModeConfig::Custom { width, height } => {
            format!("custom({:?}x{:?})", width, height)
        }
    }
}

/// Helper for ChapterEnd effective placement label.
#[must_use]
pub fn chapter_end_placement_label(cfg: &ChapterEndConfig) -> &'static str {
    if !cfg.enabled {
        return "disabled";
    }
    match cfg.placement {
        ChapterEndPlacement::Disabled => "disabled",
        ChapterEndPlacement::AppendAsSeparatePage => "append_as_separate_page",
        ChapterEndPlacement::AppendToLastPage => "append_to_last_page",
    }
}

/// Helper mapping ImageFormat to output format label.
#[must_use]
pub fn image_format_label(format: ImageFormat) -> &'static str {
    format.as_str()
}

/// Determines output map keys for manual page placements (ordered BTreeMap in config).
#[must_use]
pub fn manual_pages_ordered(
    cfg: &crate::config::WatermarkPlacementConfig,
) -> Vec<(&String, &ManualWatermarkPlacement)> {
    cfg.manual_pages.iter().collect()
}

/// Helper for template config summary keys.
#[must_use]
pub fn template_override_keys(patch: &PublicationProfilePatch) -> Vec<&'static str> {
    let mut keys = Vec::new();
    if patch.watermark.is_some() {
        keys.push("watermark");
    }
    if patch.chapter_assets.is_some() {
        keys.push("chapter_assets");
    }
    if patch.optimization.is_some() {
        keys.push("optimization");
    }
    if patch.resize.is_some() {
        keys.push("resize");
    }
    if patch.slicing.is_some() {
        keys.push("slicing");
    }
    if patch.merge.is_some() {
        keys.push("merge");
    }
    if patch.filename_policy.is_some() {
        keys.push("filename_policy");
    }
    keys
}

/// Returns true if the filename policy depends on original filename stems.
#[must_use]
pub fn filename_policy_uses_original(policy: &FilenamePolicy) -> bool {
    matches!(policy, FilenamePolicy::OriginalFilename)
}

/// Sorting helper for deterministic map output in manifests.
pub type OrderedStringMap = BTreeMap<String, String>;

/// Convenience: converts export target format to a human label.
#[must_use]
pub fn export_format_label(format: ExportPackageFormat) -> &'static str {
    match format {
        ExportPackageFormat::Folder => "folder",
        ExportPackageFormat::Zip => "zip",
        ExportPackageFormat::FolderAndZip => "folder_and_zip",
    }
}

/// Converts optional export target to reference.
#[must_use]
pub fn export_target_format(target: &PublicationExportTarget) -> ExportPackageFormat {
    target.format
}

/// Utility to check a slice mode label.
#[must_use]
pub fn slice_mode_label(mode: SliceMode) -> &'static str {
    match mode {
        SliceMode::FixedHeight => "fixed_height",
        SliceMode::SmartBoundary => "smart_boundary",
        SliceMode::EncoderAware => "encoder_aware",
    }
}

/// Utility to check watermark source kind label.
#[must_use]
pub fn watermark_source_kind(source: &WatermarkSource) -> &'static str {
    match source {
        WatermarkSource::Png { .. } => "png",
        WatermarkSource::Text(_) => "text",
    }
}

/// Utility to map OutputImageFormat to image crate format label.
#[must_use]
pub fn output_format_is_lossless_capable(format: OutputImageFormat, mode: CompressionMode) -> bool {
    match format {
        OutputImageFormat::Png => mode == CompressionMode::Lossless,
        OutputImageFormat::Webp => true,
        OutputImageFormat::Jpeg => mode != CompressionMode::Lossless,
    }
}

/// Utility used by UI summaries for optimization policy names.
#[must_use]
pub fn compression_policy_label(policy: CompressionPolicy) -> &'static str {
    match policy {
        CompressionPolicy::FixedQuality => "fixed_quality",
        CompressionPolicy::TargetFileSize => "target_file_size",
        CompressionPolicy::MaximumFileSize => "maximum_file_size",
        CompressionPolicy::QualityFirst => "quality_first",
        CompressionPolicy::AdaptiveByContent => "adaptive_by_content",
    }
}
