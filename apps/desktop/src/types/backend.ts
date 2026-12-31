export type ScreenId =
  | "overview"
  | "studio"
  | "editor"
  | "batch"
  | "publication"
  | "quality"
  | "series"
  | "history"
  | "models"
  | "fonts"
  | "performance"
  | "settings"
  | "diagnostics";

export interface DesktopError {
  code: string;
  message: string;
  technical_details?: string | null;
  job_id?: string | null;
  stage?: string | null;
  model_id?: string | null;
  recoverable: boolean;
  suggested_action?: string | null;
}

export interface AppInfo {
  name: string;
  version: string;
  release_channel?: string;
  git_commit?: string;
  settings_schema_version: number;
  database_schema_version?: number;
  worker_protocol_version?: number;
  os: string;
  arch: string;
  offline_capable: boolean;
  isolated_vision_worker: boolean;
  portable_mode?: boolean;
  website?: string;
  operation_mode?: string;
  ui_language: string;
}

export interface AppPathsInfo {
  app_data_dir: string;
  models_dir: string;
  jobs_dir: string;
  cache_dir: string;
  previews_dir: string;
  settings_file: string;
  user_fonts_dir?: string | null;
  bundled_fonts_dir?: string | null;
  shared_with_cli: boolean;
  portable_mode?: boolean;
}

export interface DiagnosticCheckItem {
  id: string;
  category: string;
  title: string;
  status: "ok" | "warning" | "error" | "unavailable" | string;
  detail: string;
  action_label?: string | null;
  action_target?: ScreenId | string | null;
}

export interface StartupStatus {
  ready_for_offline_translation: boolean;
  settings_recovered: boolean;
  settings_recovery_warning?: string | null;
  vision_worker_available: boolean;
  vision_worker_path?: string | null;
  onnx_runtime_available: boolean;
  onnx_runtime_path?: string | null;
  llama_server_available: boolean;
  llama_server_path?: string | null;
  cuda_driver_detected: boolean;
  cuda_cudnn9_detected: boolean;
  verified_models_count: number;
  total_registered_models: number;
  turkish_fonts_ready_count: number;
  interrupted_jobs_count: number;
  interrupted_batches_count?: number;
  checks: DiagnosticCheckItem[];
}

export interface PreviewDescriptor {
  preview_id: string;
  url_path: string;
  source_width: number;
  source_height: number;
  preview_width: number;
  preview_height: number;
  scale_factor: number;
  downscaled: boolean;
  byte_size: number;
}

export interface ImportedImageInfo {
  image_id: string;
  display_name: string;
  file_path: string;
  width: number;
  height: number;
  format: string;
  file_size_bytes: number;
  sha256: string;
  aspect_ratio: number;
  is_long_webtoon: boolean;
  estimated_decoded_bytes: number;
  preview: PreviewDescriptor;
}

export type OcrLanguage =
  | "auto"
  | "japanese"
  | "korean"
  | "chinese_simplified"
  | "chinese_traditional"
  | "english";

export type PipelinePreset = "fast" | "balanced" | "accurate";

export type TranslationProfile =
  | "general"
  | "shonen"
  | "seinen"
  | "romance"
  | "webtoon_casual"
  | "action_fantasy"
  | "formal";

export type ComputeDevice = "auto" | "cpu" | "cuda";
export type HardwareProfile = "auto" | "low_ram_cpu" | "balanced_cpu" | "gpu_6gb" | "gpu_8gb" | "gpu_12gb_plus";
export type ExecutionMode = "isolated_worker" | "in_process";
export type FailurePolicy = "fail_fast" | "preserve_and_review";
export type DesktopOutputFormat = "png" | "webp_lossless" | "jpeg";

export interface DesktopSettings {
  schema_version: number;
  ui_language: string;
  theme: string;
  source_language: OcrLanguage;
  preset: PipelinePreset;
  translation_profile: TranslationProfile;
  translation_model_id: string;
  compute_device: ComputeDevice;
  hardware_profile: HardwareProfile;
  execution_mode: ExecutionMode;
  failure_policy: FailurePolicy;
  default_font_family: string;
  include_system_fonts: boolean;
  output_format: DesktopOutputFormat;
  jpeg_quality: number;
  cache_enabled: boolean;
  checkpoint_enabled: boolean;
  debug_outputs_enabled: boolean;
  keep_vision_worker_warm: boolean;
  retain_translation_server: boolean;
  vram_budget_ratio: number;
  ram_budget_ratio: number;
  max_cpu_threads: number | null;
  telemetry_poll_interval_ms: number;
  offline_mode_strict: boolean;
  confirm_before_delete_job: boolean;
  default_export_dir: string | null;
  external_api_enabled: boolean;
}

export interface SettingsValidationReport {
  valid: boolean;
  errors: string[];
  warnings: string[];
}

export interface CreateJobInput {
  image_id: string;
  source_language?: OcrLanguage;
  preset?: PipelinePreset;
  translation_profile?: TranslationProfile;
  translation_model_id?: string;
  compute_device?: ComputeDevice;
  font_family?: string;
  output_format?: DesktopOutputFormat;
  series_id?: string | null;
  chapter_id?: string | null;
}

export type JobStatus =
  | "created"
  | "preflighting"
  | "queued"
  | "running"
  | "pause_requested"
  | "paused"
  | "cancel_requested"
  | "cancelled"
  | "interrupted"
  | "completed"
  | "completed_with_review"
  | "partially_completed"
  | "failed"
  | "blocked";

export interface JobListEntry {
  job_id: string;
  status: JobStatus;
  source_input_path: string;
  target_output_path: string;
  image_width: number;
  image_height: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface ModelInstallPlanItem {
  model_id: string;
  display_name: string;
  category: string;
  status: "ready" | "missing" | "corrupted" | "downloading" | "optional";
  required: boolean;
  download_bytes: number;
  installed_bytes: number;
  will_download: boolean;
  force_redownload: boolean;
  reason: string;
}

export interface ModelInstallPlan {
  scope: string;
  source_language: string;
  translation_model_id: string;
  items: ModelInstallPlanItem[];
  missing_count: number;
  corrupted_count: number;
  ready_count: number;
  total_download_bytes: number;
  estimated_temp_bytes: number;
  available_disk_bytes?: number | null;
  has_sufficient_disk_space: boolean;
  all_required_ready: boolean;
}

export type BulkJobDeleteMode = "clear_cache_only" | "delete_workspace";

export interface JobStorageSummary {
  job_id: string;
  workspace_bytes: number;
  cache_bytes: number;
  has_editor_document: boolean;
  is_active: boolean;
}

export interface BulkJobDeletePlan {
  mode: BulkJobDeleteMode;
  requested_count: number;
  eligible_count: number;
  skipped_active_count: number;
  estimated_reclaimable_bytes: number;
  affected_editor_docs_count: number;
  items: JobStorageSummary[];
}

export interface BulkJobDeleteItemResult {
  job_id: string;
  deleted: boolean;
  skipped_reason?: string | null;
  error?: string | null;
  freed_bytes: number;
}

export interface BulkJobDeleteReport {
  mode: BulkJobDeleteMode;
  requested_count: number;
  deleted_count: number;
  skipped_count: number;
  failed_count: number;
  estimated_reclaimable_bytes: number;
  actual_freed_bytes: number;
  items: BulkJobDeleteItemResult[];
}

export interface StageExecutionRecord {
  stage: string;
  status: string;
  invocation_count: number;
  cache_hit: boolean;
  model_identity?: string | null;
  effective_provider?: string | null;
  fallback_reason?: string | null;
  duration_ms: number;
  review_required_regions: number;
  retry_count: number;
  output_verified: boolean;
}

export interface FinalValidationReport {
  passed: boolean;
  source_image_fingerprint_verified: boolean;
  original_source_file_unchanged: boolean;
  final_dimensions_match: boolean;
  region_id_consistency_ok: boolean;
  outside_allowed_changed_pixels: number;
  protected_pixels_changed: number;
  issues: string[];
}

export interface PipelineStatistics {
  detected_bubble_regions: number;
  detected_text_regions: number;
  segmented_regions: number;
  recognized_regions: number;
  translated_regions: number;
  cleaned_regions: number;
  rendered_regions: number;
  preserved_regions: number;
  rolled_back_regions: number;
  review_required_regions: number;
  detected_text_coverage_percent: number;
  total_wall_ms: number;
}

export interface PipelineResult {
  job_id: string;
  status: JobStatus;
  source_language: string;
  target_language: string;
  preset: PipelinePreset;
  source_file_sha256: string;
  statistics: PipelineStatistics;
  stages: Record<string, StageExecutionRecord>;
  validation?: FinalValidationReport | null;
  output: {
    path?: string | null;
    width: number;
    height: number;
    sha256?: string | null;
    size_bytes?: number | null;
    committed: boolean;
  };
  warnings: string[];
  known_coverage_note: string;
}

export interface DesktopJobDetail {
  manifest: {
    job_id: string;
    created_unix_ms: number;
    updated_unix_ms: number;
    source_input_path: string;
    target_output_path: string;
    image_width: number;
    image_height: number;
    source_file_sha256: string;
    preset: PipelinePreset;
  };
  state: {
    job_id: string;
    status: JobStatus;
    current_stage?: string | null;
    stages: Record<string, StageExecutionRecord>;
    final_output_path?: string | null;
    warnings: string[];
    errors: Array<{ message: string; remediation?: string }>;
  };
  result?: PipelineResult | null;
  active: boolean;
  source_preview?: PreviewDescriptor | null;
  output_preview?: PreviewDescriptor | null;
}

export interface PipelineEvent {
  event_id: number;
  job_id: string;
  timestamp_unix_ms: number;
  stage?: string | null;
  event_type: string;
  completed_units?: number | null;
  total_units?: number | null;
  estimated_progress_ratio?: number | null;
  progress_is_estimate: boolean;
  eta?: { available: boolean; remaining_seconds?: number | null; basis: string } | null;
  message: string;
}

export interface JobFinishedEvent {
  job_id: string;
  status: JobStatus;
  result?: PipelineResult | null;
  output_preview?: PreviewDescriptor | null;
  error?: DesktopError | null;
}

export interface PreflightReport {
  ready_to_run: boolean;
  offline_ready: boolean;
  requested_device: string;
  blocking_issues: string[];
  warnings: string[];
  checks: Array<{
    component: string;
    required: boolean;
    ready: boolean;
    status: string;
    detail: string;
    remediation?: string | null;
  }>;
}

export interface DesktopModelEntry {
  model_id: string;
  display_name: string;
  kind: string;
  precision: string;
  format: string;
  revision: string;
  license: string;
  total_size_bytes: number;
  installed_bytes: number;
  status: string;
  downloading: boolean;
  active_in_worker: boolean;
  file_count: number;
  primary_filename: string;
  source_repo: string;
  local_dir: string;
}

export interface ModelStorageUsage {
  models_dir: string;
  total_installed_bytes: number;
  verified_count: number;
  installed_or_partial_count: number;
  total_registered_count: number;
}

export interface DesktopStorageReport {
  models_bytes: number;
  jobs_bytes: number;
  pipeline_cache_bytes: number;
  previews_bytes: number;
  previews_file_count: number;
  unreferenced_preview_files: number;
  unreferenced_preview_bytes: number;
  database_bytes: number;
  free_disk_bytes?: number | null;
  min_free_disk_reserve_bytes: number;
  low_disk_warning: boolean;
  preview_cache_max_files: number;
  preview_cache_max_bytes: number;
  pipeline_cache_max_bytes: number;
}

export interface PreviewCacheClearReport {
  removed_files: number;
  freed_bytes: number;
}

export interface StageCacheClearReport {
  removed_entries: number;
  freed_bytes: number;
}

export interface GpuAccelerationTestReport {
  success: boolean;
  gpu_name: string | null;
  onnx_runtime_version: string | null;
  cudnn9_available: boolean;
  worker_pid: number | null;
  job_object_active: boolean;
  effective_vision_provider: string;
  translation_cuda_ready: boolean;
  duration_ms: number;
  summary: string;
  suggested_action: string | null;
}

export interface ModelDownloadProgressEvent {
  model_id: string;
  filename: string;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
  speed_bytes_per_sec?: number | null;
}

export interface ModelDownloadFinishedEvent {
  model_id: string;
  success: boolean;
  cancelled: boolean;
  already_verified: boolean;
  total_bytes: number;
  error?: DesktopError | null;
}

export interface FontDescriptor {
  family: string;
  postscript_name?: string | null;
  weight: number;
  slant: string;
  source: string;
  license?: string | null;
  local_path?: string | null;
  coverage: {
    turkish_core_complete: boolean;
    missing_core_chars: string[];
    punctuation_complete: boolean;
    missing_punctuation_chars: string[];
  };
}

export interface FontPreviewOutput {
  requested_family: string;
  resolved_family: string;
  fallback_used: boolean;
  fallback_reason?: string | null;
  missing_chars: string[];
  preview: PreviewDescriptor;
}

export interface WorkerSupervisorSnapshot {
  state: string;
  active_pid?: number | null;
  restart_count: number;
  completed_requests: number;
  failed_requests: number;
  last_error?: string | null;
  handshake?: {
    worker_pid: number;
    onnx_runtime_version: string;
    cudnn9_detected: boolean;
    job_object_attached: boolean;
  } | null;
}

export interface TelemetrySample {
  timestamp_unix_ms: number;
  cpu_utilization_percent?: number | null;
  total_ram_bytes?: number | null;
  available_ram_bytes?: number | null;
  parent_process_memory: {
    pid: number;
    state: string;
    working_set_bytes?: number | null;
    private_commit_bytes?: number | null;
  };
  vision_worker_memory?: {
    pid: number;
    state: string;
    working_set_bytes?: number | null;
    private_commit_bytes?: number | null;
  } | null;
  gpus: Array<{
    device_index: number;
    name: string;
    total_vram_bytes?: number | null;
    used_vram_bytes?: number | null;
    free_vram_bytes?: number | null;
    gpu_utilization_percent?: number | null;
    temperature_celsius?: number | null;
    per_process_vram_state: string;
    wddm_limitation_note?: string | null;
  }>;
}

export interface PerformanceDiagnosticsSnapshot {
  timestamp_unix_ms: number;
  current_job_id?: string | null;
  current_stage?: string | null;
  active_model?: string | null;
  active_worker_pid?: number | null;
  active_worker_state: string;
  requested_device: string;
  actual_device?: string | null;
  memory_pressure: string;
  telemetry: TelemetrySample;
  model_lifecycle: {
    resident_count: number;
    total_loads: number;
    total_reuses?: number;
    total_evictions: number;
    entries: Array<{
      key: { model_id: string; device: string };
      state: string;
      estimated_ram_bytes: number;
      estimated_vram_bytes: number;
    }>;
  };
  worker_restart_count: number;
  oom_recovery_count: number;
}

export interface RuntimeStatusSummary {
  onnx_runtime_found: boolean;
  onnx_runtime_path?: string | null;
  vision_worker_found: boolean;
  vision_worker_path?: string | null;
  llama_server_found: boolean;
  llama_server_path?: string | null;
  cuda_driver_detected: boolean;
  cuda_runtime_detected: boolean;
  cuda_cudnn9_detected: boolean;
  onnx_loaded_in_main_process: boolean;
  recommended_vision_device: string;
  recommended_translation_device: string;
  effective_profile: string;
}

export interface DesktopDiagnosticsBundle {
  generated_unix_ms: number;
  app: AppInfo;
  startup: StartupStatus;
  runtime: RuntimeStatusSummary;
  worker: WorkerSupervisorSnapshot;
  telemetry: TelemetrySample;
  resource_snapshot: PerformanceDiagnosticsSnapshot;
  model_storage: ModelStorageUsage;
  total_jobs: number;
  interrupted_jobs: number;
  active_job_id?: string | null;
  checks: DiagnosticCheckItem[];
}

export interface ExportOutputReport {
  job_id: string;
  destination_path: string;
  format: string;
  byte_size: number;
  source_preserved: boolean;
}
