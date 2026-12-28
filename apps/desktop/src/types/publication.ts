import type { DesktopError, PreviewDescriptor } from "./backend";

export type PublicationTabId =
  | "workspace"
  | "profiles"
  | "watermarks"
  | "chapter_assets"
  | "optimization"
  | "history"
  | "website";

export type OutputImageFormat = "webp" | "png" | "jpeg";
export type CompressionMode = "lossless" | "lossy" | "adaptive";
export type CompressionPolicy =
  | "fixed_quality"
  | "target_file_size"
  | "maximum_file_size"
  | "quality_first"
  | "adaptive_by_content";
export type PngEffort = "fast" | "default" | "best";

export type WatermarkPosition =
  | "top_left"
  | "top_center"
  | "top_right"
  | "middle_left"
  | "center"
  | "middle_right"
  | "bottom_left"
  | "bottom_center"
  | "bottom_right"
  | "automatic"
  | "custom";

export type SliceMode = "fixed_height" | "smart_boundary" | "encoder_aware";
export type ChapterEndPlacement = "disabled" | "append_as_separate_page" | "append_to_last_page";
export type ExportPackageFormat = "folder" | "zip" | "folder_and_zip";
export type PublicationArchiveCompression = "stored" | "deflate";
export type PublicationReadiness = "ready" | "ready_with_review" | "incomplete" | "blocked";
export type ReviewStatus = "not_required" | "required" | "approved";
export type PublicationStatus =
  | "draft"
  | "preparing"
  | "prepared"
  | "exported_locally"
  | "upload_pending"
  | "uploading"
  | "uploaded_as_draft"
  | "published"
  | "failed"
  | "interrupted"
  | "stale"
  | "cancelled"
  | "blocked";

export type AssetType =
  | "watermark"
  | "chapter_end"
  | "chapter_start"
  | "logo"
  | "credit_page"
  | "seasonal_asset"
  | "translator_credits"
  | "editor_credits"
  | "announcement";

export type SeasonalTemplateCategory =
  | "normal"
  | "winter_season"
  | "new_year"
  | "summer_season"
  | "special_event"
  | "custom";

export type WatermarkDistribution =
  | { kind: "disabled" }
  | { kind: "every_page" }
  | { kind: "first_page_only" }
  | { kind: "last_page_only" }
  | { kind: "first_and_last" }
  | { kind: "every_nth_page"; every: number; offset?: number }
  | { kind: "selected_pages"; pages: number[] }
  | { kind: "deterministic_random"; seed: number; count: number };

export interface TextWatermarkConfig {
  text: string;
  font_family: string | null;
  font_weight: number;
  font_size_px: number | null;
  fill_color: [number, number, number];
  stroke_enabled: boolean;
  stroke_color: [number, number, number];
  stroke_width_px: number;
  shadow_enabled: boolean;
  shadow_color: [number, number, number];
  shadow_opacity: number;
  shadow_offset_x_px: number;
  shadow_offset_y_px: number;
  shadow_blur_px: number;
  letter_spacing_px: number;
  rotation_degrees: number;
}

export type WatermarkSource =
  | { kind: "png"; asset_id: string | null; asset_revision: number | null }
  | ({ kind: "text" } & TextWatermarkConfig);

export interface ManualWatermarkPlacement {
  x_px: number;
  y_px: number;
  width_px: number;
  rotation_degrees: number;
  opacity: number;
}

export interface WatermarkPlacementConfig {
  position: WatermarkPosition;
  horizontal_margin_px: number;
  vertical_margin_px: number;
  relative_width: number;
  absolute_width_px: number | null;
  opacity: number;
  rotation_degrees: number;
  min_width_px: number;
  max_width_px: number;
  max_page_width_fraction: number;
  max_page_area_fraction: number;
  repeated_vertical_interval_px: number | null;
  manual_pages: Record<string, ManualWatermarkPlacement>;
}

export interface WatermarkConfig {
  enabled: boolean;
  source: WatermarkSource;
  placement: WatermarkPlacementConfig;
  distribution: WatermarkDistribution;
}

export interface ImageOptimizationConfig {
  format: OutputImageFormat;
  mode: CompressionMode;
  policy: CompressionPolicy;
  quality: number;
  min_quality: number;
  target_file_size_bytes: number | null;
  max_file_size_bytes: number | null;
  strict_max_file_size: boolean;
  max_encode_attempts: number;
  png_effort: PngEffort;
  jpeg_background_rgb: [number, number, number];
}

export type ResizeModeConfig =
  | { mode: "preserve_original" }
  | { mode: "fit_width"; width: number }
  | { mode: "maximum_width"; max_width: number }
  | { mode: "maximum_dimensions"; max_width: number; max_height: number }
  | { mode: "custom"; width: number | null; height: number | null };

export interface ResizeConfig {
  mode: ResizeModeConfig;
  allow_upscale: boolean;
  interpolation: string;
}

export interface SliceConfig {
  enabled: boolean;
  mode: SliceMode;
  max_height_px: number;
  min_slice_height_px: number;
  boundary_search_radius_px: number;
}

export interface ChapterEndConfig {
  enabled: boolean;
  asset_id: string | null;
  asset_revision?: number | null;
  placement: ChapterEndPlacement;
  max_appended_height_px: number;
  append_background_rgb: [number, number, number];
  append_resize_asset_to_width: boolean;
}

export interface BrandingPageConfig {
  enabled: boolean;
  asset_id: string;
  asset_revision?: number | null;
  page_type: string;
}

export interface ChapterAssetsConfig {
  chapter_start?: BrandingPageConfig | null;
  chapter_end?: ChapterEndConfig | null;
  credits: BrandingPageConfig[];
}

export type FilenamePolicy =
  | { policy: "sequential" }
  | { policy: "original_filename" }
  | { policy: "custom_prefix"; prefix: string }
  | { policy: "chapter_and_page"; chapter_prefix?: string | null };

export interface PageMergeConfig {
  enabled: boolean;
  max_merged_height_px: number;
  max_merged_pixels: number;
}

export interface PublicationProfileConfig {
  schema_version: number;
  target: string;
  watermark: WatermarkConfig;
  chapter_assets: ChapterAssetsConfig;
  optimization: ImageOptimizationConfig;
  resize: ResizeConfig;
  slicing: SliceConfig;
  merge: PageMergeConfig;
  filename_policy: FilenamePolicy;
  archive_compression: PublicationArchiveCompression;
  export_zip_default: boolean;
}

export interface PublicationProfilePatch {
  watermark?: WatermarkConfig | null;
  chapter_assets?: ChapterAssetsConfig | null;
  optimization?: ImageOptimizationConfig | null;
  resize?: ResizeConfig | null;
  slicing?: SliceConfig | null;
  merge?: PageMergeConfig | null;
  filename_policy?: FilenamePolicy | null;
  archive_compression?: PublicationArchiveCompression | null;
  export_zip_default?: boolean | null;
}

export interface PublicationProfile {
  profile_id: string;
  name: string;
  description: string;
  is_builtin: boolean;
  revision: number;
  config: PublicationProfileConfig;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface PublicationTemplate {
  template_id: string;
  name: string;
  category: SeasonalTemplateCategory;
  description: string;
  is_builtin: boolean;
  revision: number;
  config: {
    watermark?: WatermarkConfig | null;
    chapter_assets?: ChapterAssetsConfig | null;
    optimization?: ImageOptimizationConfig | null;
  };
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface SeriesPublicationSettings {
  series_id: string;
  profile_id: string;
  template_id: string | null;
  overrides: PublicationProfilePatch;
  updated_unix_ms: number;
}

export interface BrandingAsset {
  asset_id: string;
  revision: number;
  display_name: string;
  asset_type: AssetType;
  original_format: string;
  width: number;
  height: number;
  has_alpha: boolean;
  sha256: string;
  storage_ref: string;
  license_info: string | null;
  preview_ref: string | null;
  created_unix_ms: number;
  is_current: boolean;
}

export interface BrandingAssetUsage {
  asset_id: string;
  referenced_by_profiles: string[];
  referenced_by_templates: string[];
  referenced_by_publications: string[];
  removable: boolean;
}

export interface BrandingAssetImportResult {
  asset: BrandingAsset;
  duplicate: boolean;
  preview_path: string | null;
}

export interface DesktopBrandingAssetImportResponse {
  import: BrandingAssetImportResult;
  preview: PreviewDescriptor | null;
}

export interface DesktopBrandingAssetInspect {
  asset: BrandingAsset;
  usage: BrandingAssetUsage;
  preview: PreviewDescriptor | null;
}

export interface PublicationWarning {
  code: string;
  message: string;
  severity: "info" | "warning" | "review";
  page_task_id: string | null;
  output_order: number | null;
}

export interface WatermarkDecision {
  applied: boolean;
  reason: string;
  source_kind: string;
  source_summary: string;
  rect_processed: { x: number; y: number; width: number; height: number } | null;
  width_px: number | null;
  height_px: number | null;
  opacity: number | null;
  rotation_degrees: number | null;
  position_used: WatermarkPosition | null;
  manual: boolean;
  collision_count: number;
  overlap_ratio: number;
  heuristic_score: number | null;
  heuristic_only: boolean;
  warnings: string[];
}

export interface SourcePagePlan {
  task_id: string;
  page_id: string | null;
  page_order: number;
  source_file_name: string;
  master_path: string;
  master_sha256: string;
  master_width: number;
  master_height: number;
  watermark: WatermarkDecision;
  slices: Array<{
    slice_index: number;
    output_width: number;
    output_height: number;
    cuts_text: boolean;
    cuts_watermark: boolean;
    warnings: string[];
  }>;
}

export interface PlannedOutput {
  output_order: number;
  filename: string;
  page_type: string;
  source_task_id: string | null;
  source_page_id: string | null;
  slice_index: number | null;
  slice_count: number | null;
  width: number;
  height: number;
}

export interface PublicationValidationReport {
  batch_chapter_id: string;
  chapter_label: string;
  readiness: PublicationReadiness;
  technical_valid: boolean;
  review_required: boolean;
  review_acknowledged: boolean;
  review_status: ReviewStatus;
  expected_pages: number;
  eligible_pages: number;
  review_required_pages: number;
  failed_pages: number;
  missing_pages: number;
  blocking_errors: string[];
  warnings: PublicationWarning[];
  branding_assets_ok: boolean;
  encoder_config_ok: boolean;
}

export interface PublicationPlan {
  schema_version: number;
  plan_id: string;
  revision: number;
  request: PublicationRequest;
  resolved_profile: {
    profile_id: string;
    profile_name: string;
    profile_revision: number;
    template_id: string | null;
    template_name: string | null;
    series_overrides_applied: boolean;
    resolution_chain: string[];
    config: PublicationProfileConfig;
  };
  chapter: {
    batch_id: string | null;
    batch_chapter_id: string;
    chapter_id: string | null;
    series_id: string | null;
    series_title: string | null;
    chapter_label: string;
    chapter_folder_token: string;
    chapter_number_token: string;
  };
  validation: PublicationValidationReport;
  master_pages: SourcePagePlan[];
  planned_outputs: PlannedOutput[];
  plan_fingerprint: string;
  reusable_publication_id: string | null;
  warnings: PublicationWarning[];
  readiness: PublicationReadiness;
  review_status: ReviewStatus;
  source_page_count: number;
  output_image_count: number;
  branding_image_count: number;
  estimated_master_bytes: number;
  heuristic_only: boolean;
}

export interface PublicationRequest {
  schema_version?: number;
  batch_id?: string | null;
  batch_chapter_id: string;
  profile_id: string;
  template_id?: string | null;
  series_overrides?: PublicationProfilePatch | null;
  overrides?: PublicationProfilePatch | null;
  allow_review_required?: boolean;
  reuse_existing?: boolean;
  export?: {
    destination_dir: string;
    format: ExportPackageFormat;
    zip_filename?: string | null;
    overwrite_existing?: boolean;
  } | null;
  apply_series_overrides?: boolean;
}

export type PublicationPlanEdit =
  | { operation: "set_request"; request: PublicationRequest }
  | {
      operation: "set_manual_watermark";
      page_task_id: string;
      placement: ManualWatermarkPlacement;
    }
  | { operation: "clear_manual_watermark"; page_task_id: string | null }
  | { operation: "reset_automatic_placement"; page_task_id: string | null }
  | { operation: "set_watermark_enabled"; enabled: boolean }
  | { operation: "set_watermark_distribution"; distribution: WatermarkDistribution };

export interface ImageQualityReport {
  expected_format: string;
  verified_format: string;
  format_matches: boolean;
  dimensions_preserved: boolean;
  alpha_preserved: boolean;
  lossless_exact: boolean | null;
  full_psnr_db: number;
  full_ssim: number;
  text_region_psnr_db: number | null;
  text_region_ssim: number | null;
  high_edge_ssim: number | null;
  max_abs_channel_diff: number;
  warnings: string[];
  requires_review: boolean;
}

export interface PublicationPreviewReport {
  plan_id: string;
  plan_revision: number;
  task_id: string;
  output_filename: string;
  master_width: number;
  master_height: number;
  output_width: number;
  output_height: number;
  resized: boolean;
  sliced: boolean;
  slice_index: number;
  slice_count: number;
  master_bytes: number;
  output_bytes: number;
  reduction_percent: number | null;
  encode_ms: number;
  quality: ImageQualityReport;
  watermark: WatermarkDecision;
  warnings: string[];
}

export interface DesktopPublicationPreviewResponse {
  report: PublicationPreviewReport;
  master_preview: PreviewDescriptor;
  output_preview: PreviewDescriptor;
}

export interface ChapterPublicationResult {
  publication_id: string;
  plan_id: string;
  plan_revision: number;
  status: PublicationStatus;
  readiness: PublicationReadiness;
  review_status: ReviewStatus;
  manifest_path: string | null;
  output_folder: string | null;
  output_zip: string | null;
  output_archive_sha256: string | null;
  duration_ms: number;
  master_total_bytes: number;
  final_total_bytes: number;
  source_page_count: number;
  output_image_count: number;
  branding_image_count: number;
  reused_existing: boolean;
  warnings: PublicationWarning[];
  integrity: {
    masters_verified_unchanged: boolean;
    originals_verified_unchanged: boolean;
    ai_pipeline_stages_executed: number;
  };
}

export interface PackageVerificationReport {
  publication_id: string;
  verified: boolean;
  package_kind: string;
  package_path: string;
  expected_image_count: number;
  actual_image_count: number;
  entries_match_manifest: boolean;
  dimensions_match: boolean;
  formats_match: boolean;
  checksums_match: boolean;
  archive_sha256: string | null;
  issues: string[];
}

export interface PublicationHistoryEntry {
  publication_id: string;
  plan_id: string;
  series_id: string | null;
  chapter_id: string | null;
  batch_chapter_id: string;
  chapter_label: string;
  profile_id: string;
  profile_revision: number;
  format: string;
  source_page_count: number;
  output_image_count: number;
  branding_image_count: number;
  master_size_bytes: number;
  final_size_bytes: number;
  duration_ms: number;
  export_destination: string | null;
  output_checksum: string;
  archive_sha256: string | null;
  status: PublicationStatus;
  readiness: PublicationReadiness;
  review_status: ReviewStatus;
  local_validation_status: string;
  remote_status: string | null;
  created_unix_ms: number;
  completed_unix_ms: number | null;
  stale: boolean;
}

export interface PublicationEvent {
  kind: string;
  publication_id: string | null;
  chapter_id: string | null;
  page_id: string | null;
  stage: string;
  progress_current: number;
  progress_total: number;
  timestamp_unix_ms: number;
  message: string;
  warning: string | null;
}

export interface PublicationFinishedEvent {
  publication_id: string | null;
  plan_id: string;
  success: boolean;
  cancelled: boolean;
  result: ChapterPublicationResult | null;
  error: DesktopError | null;
}

export interface WebsiteIntegrationStatus {
  target_site: string;
  mode: "local_export_only" | "configured_verified_api";
  status_label: string;
  configured: boolean;
  api_documentation_verified: boolean;
  credential_store_status: string;
  message: string;
  capabilities: {
    adapter_id: string;
    mode: string;
    target_origin: string;
    configured: boolean;
    supports_drafts: boolean;
    supports_remote_verification: boolean;
    supports_idempotency_key: boolean;
    max_file_size_bytes: number | null;
    max_parallel_uploads: number;
    allowed_formats: string[];
    missing_requirements: string[];
  };
}
