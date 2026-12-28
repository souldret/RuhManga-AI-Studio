//! `ruhmanga-publication` — Non-destructive publication pipeline for RuhManga AI Studio (Task 016).
//!
//! Operates strictly on verified translated masters (`Original Source` -> `Translated Master` ->
//! `Publication Output`). Never mutates original sources or translated masters and never initializes
//! AI models during publication.

#![forbid(unsafe_code)]

pub mod assets;
pub mod chapter_assets;
pub mod config;
pub mod error;
pub mod export;
pub mod naming;
pub mod optimization;
pub mod placement;
pub mod profiles;
pub mod quality;
pub mod resize;
pub mod service;
pub mod slicing;
pub mod store;
pub mod types;
pub mod validation;
pub mod watermark;
pub mod website;

pub use config::{
    BrandingPageConfig, BrandingPageType, ChapterAssetsConfig, ChapterEndConfig,
    ChapterEndPlacement, CompressionMode, CompressionPolicy, DEFAULT_WATERMARK_TEXT,
    ExportPackageFormat, FilenamePolicy, ImageOptimizationConfig, JPEG_ENCODER_MAX_DIMENSION,
    ManualWatermarkPlacement, OutputImageFormat, PNG_ENCODER_MAX_DIMENSION,
    PUBLICATION_ENGINE_VERSION, PUBLICATION_PROFILE_SCHEMA_VERSION, PUBLICATION_TARGET,
    PageMergeConfig, PngEffort, PublicationArchiveCompression, PublicationExportTarget,
    PublicationProfileConfig, PublicationProfilePatch, PublicationRequest, PublicationTemplate,
    ResizeConfig, ResizeModeConfig, SeasonalTemplateCategory, SeasonalTemplateConfig, SliceConfig,
    SliceMode, TextWatermarkConfig, WEBP_ENCODER_MAX_DIMENSION, WatermarkConfig,
    WatermarkDistribution, WatermarkPlacementConfig, WatermarkPosition, WatermarkSource,
};
pub use error::{PublicationError, PublicationResult};
pub use optimization::{OptimizedImage, encoder_identity, optimize_image};
pub use profiles::{
    PROFILE_ARCHIVE, PROFILE_BALANCED, PROFILE_COMPACT, PROFILE_CUSTOM, PROFILE_HIGH_QUALITY,
    TEMPLATE_CUSTOM, TEMPLATE_NEW_YEAR, TEMPLATE_NORMAL, TEMPLATE_SPECIAL_EVENT, TEMPLATE_SUMMER,
    TEMPLATE_WINTER, builtin_profiles, builtin_templates, resolve_profile,
};
pub use service::{
    PublicationEventSink, PublicationSelfTestCheck, PublicationSelfTestReport, PublicationService,
    PublicationWorkspacePaths, RenderedPublicationPreview,
};
pub use types::{
    ArchiveVerificationSummary, AssetType, BatchPublicationFailure, BatchPublicationOutcome,
    BatchPublicationRequest, BrandingAsset, BrandingAssetImportResult, BrandingAssetRef,
    BrandingAssetUsage, CoordinateTransform, EncoderIdentity, EncodingAttempt, EncodingReport,
    FolderVerificationSummary, ImageQualityReport, IntegrityReportSummary, MasterRecord,
    PUBLICATION_MANIFEST_SCHEMA_VERSION, PUBLICATION_PLAN_SCHEMA_VERSION,
    PackageVerificationReport, PageType, PlannedOutput, ProtectedRegion, ProtectedRegionKind,
    PublicationCacheIdentity, PublicationChapterRef, PublicationCheckpoint, PublicationEvent,
    PublicationEventKind, PublicationHistoryEntry, PublicationManifest, PublicationPage,
    PublicationPageValidation, PublicationPlan, PublicationPlanEdit, PublicationPreviewReport,
    PublicationProfile, PublicationReadiness, PublicationRecord,
    PublicationResult as ChapterPublicationResult, PublicationStatus, PublicationValidationReport,
    PublicationWarning, QualityGate, QualityGateContext, QualityGateResult, ResizeDecision,
    ResolvedProfile, ReviewStatus, SeriesPublicationSettings, SlicePlan, SourcePagePlan,
    UploadReceipt, WarningSeverity, WatermarkDecision, WatermarkSummary,
};
pub use website::{
    CredentialStore, LocalExportOnlyAdapter, NoPlaintextCredentialStore, RemoteChapterRef,
    RemoteDraftReceipt, RemoteSeriesRef, RemoteVerificationResult, UploadAttemptRecord,
    UploadSecurityPolicy, WebsiteAdapter, WebsiteCapabilities, WebsiteIntegrationMode,
    WebsiteIntegrationStatus, execute_draft_first_upload, redact_secret, redact_url_userinfo,
};
