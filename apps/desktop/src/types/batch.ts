import type {
  ComputeDevice,
  DesktopError,
  OcrLanguage,
  PipelinePreset,
  PreviewDescriptor,
  TranslationProfile,
} from "./backend";

export type BatchStatus =
  | "draft"
  | "ready"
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

export type ChapterStatus =
  | "pending"
  | "queued"
  | "running"
  | "paused"
  | "cancelled"
  | "interrupted"
  | "completed"
  | "completed_with_review"
  | "partially_completed"
  | "failed"
  | "blocked";

export type QueueStatus =
  | "pending"
  | "queued"
  | "running"
  | "paused"
  | "cancelled"
  | "interrupted"
  | "completed"
  | "completed_with_review"
  | "failed"
  | "blocked";

export type QueuePriority = "normal" | "high";

/** Supported modes in current engine: Auto, PageByPage, Hybrid (StageByStage rejected by backend validation). */
export type BatchProcessingMode = "auto" | "page_by_page" | "hybrid";

export type BatchFailurePolicy =
  | "stop_entire_batch"
  | "stop_current_chapter"
  | "continue_with_review";

export type MemorySnapshotPolicy =
  | "frozen_chapter_snapshot"
  | "safe_boundary_update"
  | "explicit_reprocessing";

export type ContextDependencyPolicy =
  | "wait_for_required_context"
  | "use_approved_snapshot"
  | "reduced_context";

export type ChapterReadiness = "ready" | "review_required" | "incomplete" | "blocked";

export type PageExportEligibility =
  | "eligible"
  | "eligible_with_review"
  | "missing_output"
  | "failed"
  | "stale"
  | "invalid";

export type PageOrderPolicy = "natural" | "file_name" | "archive_order" | "manual";

export type DuplicateResolution =
  | "keep_both"
  | "skip_duplicate"
  | "reuse_existing_page"
  | "replace_source";

export type ExportFormat = "folder" | "zip" | "cbz";

export type ArchiveCompression = "stored" | "deflate";

export type ExportPolicy =
  | "only_eligible"
  | "successful_pages_only"
  | "failed_pages_as_original";

export type ExportFilenamePolicy =
  | "sequential"
  | "original_filename"
  | { custom_prefix: { prefix: string } };

export type QueueReorderAction =
  | "move_up"
  | "move_down"
  | "move_to_top"
  | "move_to_bottom";

export interface BatchContextConfig {
  snapshot_policy: MemorySnapshotPolicy;
  dependency_policy: ContextDependencyPolicy;
  use_series_memory: boolean;
  context_token_budget: number | null;
}

export interface ArchiveLimits {
  max_archive_file_size_bytes: number;
  max_entries: number;
  max_single_entry_uncompressed_bytes: number;
  max_total_extracted_bytes: number;
  max_compression_ratio: number;
  max_extraction_duration_secs: number;
  max_path_depth: number;
  max_entry_name_chars: number;
  min_free_disk_reserve_bytes: number;
}

export interface BatchConfig {
  schema_version: number;
  processing_mode: BatchProcessingMode;
  page_window_size: number;
  max_active_page_tasks: number;
  max_page_attempts: number;
  total_retry_budget: number;
  preset: PipelinePreset;
  compute_device: ComputeDevice;
  hardware_profile: string;
  source_language: OcrLanguage;
  translation_profile: TranslationProfile;
  translation_model_id: string | null;
  failure_policy: BatchFailurePolicy;
  context: BatchContextConfig;
  output_format: "png" | "webp_lossless" | { jpeg: { quality: number } };
  debug_enabled: boolean;
  cache_enabled: boolean;
  checkpoint_enabled: boolean;
  auto_resume_on_start: boolean;
  max_consecutive_global_failures: number;
  archive_limits: ArchiveLimits;
}

export interface ImportScanRequest {
  input_paths: string[];
  recursive: boolean;
  series_id: string | null;
  page_order: PageOrderPolicy;
  staging_root?: string | null;
}

export interface ImportPageCandidate {
  page_candidate_id: string;
  source_identity: string;
  display_file_name: string;
  source_kind: string;
  source_origin: string;
  archive_entry_name: string | null;
  source_path: string;
  file_size_bytes: number;
  width: number;
  height: number;
  actual_format: string;
  sha256: string;
  status: "ready" | "invalid" | "unsupported" | "duplicate";
  included: boolean;
  proposed_order: number;
  duplicate_action: DuplicateResolution;
  duplicate_of_page_id: string | null;
  duplicate_of_chapter_id: string | null;
  duplicate_of_series_id: string | null;
  duplicate_of_candidate_id: string | null;
  source_modified_unix_ms: number | null;
}

export interface ImportChapterCandidate {
  chapter_key: string;
  chapter_label: string;
  proposed_order: number;
  chronological_order: number;
  grouping_source: string;
  grouping_ambiguous: boolean;
  existing_chapter_id: string | null;
  pages: ImportPageCandidate[];
}

export interface ImportIssue {
  kind: string;
  severity: "info" | "warning" | "error";
  message: string;
  source: string | null;
  page_candidate_id: string | null;
  chapter_key: string | null;
}

export interface UnsupportedImportFile {
  source: string;
  file_name: string;
  reason: string;
}

export interface DuplicateCandidate {
  page_candidate_id: string;
  chapter_key: string;
  sha256: string;
  existing_page_id: string | null;
  existing_chapter_id: string | null;
  existing_series_id: string | null;
  duplicate_candidate_id: string | null;
  detail: string;
}

export interface ImportPlan {
  schema_version: number;
  plan_id: string;
  revision: number;
  status: string;
  display_name: string;
  source_kind: string;
  source_root: string;
  series_id: string | null;
  created_unix_ms: number;
  updated_unix_ms: number;
  fingerprint: string;
  order_policy: PageOrderPolicy;
  chapters: ImportChapterCandidate[];
  unsupported_files: UnsupportedImportFile[];
  issues: ImportIssue[];
  duplicate_candidates: DuplicateCandidate[];
  estimated_extraction_bytes: number;
  estimated_required_bytes: number;
  available_disk_bytes: number | null;
  disk_reserve_bytes: number;
  disk_sufficient: boolean | null;
  staging_dir: string | null;
  total_chapters: number;
  total_candidates: number;
  ready_candidates: number;
  invalid_candidates: number;
  unsupported_count: number;
  duplicate_count: number;
  ambiguous_chapter_count: number;
}

export type ImportPlanEdit =
  | { operation: "remove_page"; page_candidate_id: string }
  | { operation: "remove_chapter"; chapter_key: string }
  | { operation: "reorder_pages"; chapter_key: string; page_candidate_ids: string[] }
  | { operation: "reorder_chapters"; chapter_keys: string[] }
  | { operation: "rename_chapter"; chapter_key: string; label: string }
  | { operation: "merge_chapters"; chapter_keys: string[]; label: string | null }
  | {
      operation: "split_chapter";
      chapter_key: string;
      page_candidate_ids: string[];
      new_label: string;
    }
  | { operation: "move_page"; page_candidate_id: string; target_chapter_key: string }
  | { operation: "set_page_included"; page_candidate_id: string; included: boolean }
  | { operation: "set_duplicate_action"; page_candidate_id: string; action: DuplicateResolution }
  | { operation: "assign_existing_chapter"; chapter_key: string; existing_chapter_id: string | null }
  | { operation: "set_series"; series_id: string | null }
  | { operation: "set_ambiguous_acknowledged"; chapter_key: string; acknowledged: boolean };

export interface ImportValidationReport {
  plan_id: string;
  revision: number;
  valid: boolean;
  blocking_errors: string[];
  warnings: string[];
  chapter_count: number;
  selected_page_count: number;
  duplicate_count: number;
  invalid_count: number;
  ambiguous_chapter_count: number;
  estimated_required_bytes: number;
  available_disk_bytes: number | null;
}

export interface CommitImportRequest {
  plan_id: string;
  expected_revision: number;
  batch_name: string | null;
  config: BatchConfig;
}

export interface CommitImportResult {
  import_id: string;
  batch_id: string;
  chapter_ids: string[];
  batch_chapter_ids: string[];
  created_chapter_count: number;
  created_page_count: number;
  skipped_duplicate_count: number;
  imported_bytes: number;
}

export interface CreateBatchRequest {
  name: string;
  series_id: string | null;
  chapter_ids: string[];
  config: BatchConfig;
  priority: QueuePriority;
}

export interface BatchRecord {
  batch_id: string;
  name: string;
  series_id: string | null;
  source_import_id: string | null;
  status: BatchStatus;
  pipeline_config_json: string;
  config: BatchConfig;
  hardware_profile: string;
  quality_preset: string;
  priority: QueuePriority;
  explicit_order: number;
  pause_requested: boolean;
  cancel_requested: boolean;
  current_chapter_id: string | null;
  current_page_id: string | null;
  current_stage: string | null;
  memory_snapshot_ref: string | null;
  memory_snapshot_ids: string[];
  created_unix_ms: number;
  updated_unix_ms: number;
  started_unix_ms: number | null;
  completed_unix_ms: number | null;
  last_error: string | null;
}

export interface BatchChapterRecord {
  batch_chapter_id: string;
  batch_id: string;
  chapter_id: string | null;
  chapter_label: string;
  group_label: string;
  grouping_source: string;
  grouping_ambiguous: boolean;
  chronological_order: number;
  explicit_order: number;
  priority: QueuePriority;
  status: ChapterStatus;
  page_count: number;
  completed_pages: number;
  review_pages: number;
  failed_pages: number;
  cancelled_pages: number;
  paused: boolean;
  current_stage: string | null;
  started_unix_ms: number | null;
  completed_unix_ms: number | null;
  readiness: ChapterReadiness;
  export_status: string;
  last_error: string | null;
}

export interface PageTaskRecord {
  task_id: string;
  batch_id: string;
  batch_chapter_id: string;
  chapter_id: string | null;
  page_id: string | null;
  page_order: number;
  explicit_order: number;
  priority: QueuePriority;
  source_kind: string;
  source_origin: string;
  source_staged_path: string;
  source_file_name: string;
  source_sha256: string;
  source_size_bytes: number;
  image_width: number;
  image_height: number;
  image_format: string;
  status: QueueStatus;
  stage: string | null;
  claim_owner: string | null;
  claim_expires_unix_ms: number | null;
  cancel_requested: boolean;
  attempt_count: number;
  max_attempts: number;
  active_attempt_id: string | null;
  pipeline_job_id: string | null;
  retry_from_stage: string | null;
  last_checkpoint_ref: string | null;
  context_snapshot_id: string | null;
  output_path: string | null;
  output_sha256: string | null;
  output_revision: number;
  editor_document_id: string | null;
  editor_revision: number | null;
  review_required: boolean;
  review_acknowledged: boolean;
  review_reasons: string[];
  last_error: string | null;
  last_error_code: string | null;
  elapsed_ms: number;
  processed_regions: number;
  stage_cache_hits: number;
  stage_executions: number;
  model_load_ms: number;
  model_load_count: number;
  created_unix_ms: number;
  updated_unix_ms: number;
  started_unix_ms: number | null;
  completed_unix_ms: number | null;
}

export interface TaskAttemptRecord {
  attempt_id: string;
  task_id: string;
  attempt_number: number;
  claim_owner: string;
  status: string;
  pipeline_job_id: string | null;
  started_unix_ms: number;
  completed_unix_ms: number | null;
  error_code: string | null;
  error_message: string | null;
}

export interface BatchProgress {
  batch_id: string;
  status: BatchStatus;
  total_chapters: number;
  completed_chapters: number;
  active_chapters: number;
  pending_chapters: number;
  total_pages: number;
  completed_pages: number;
  running_pages: number;
  failed_pages: number;
  review_required_pages: number;
  cancelled_pages: number;
  queued_pages: number;
  paused_pages: number;
  processed_text_regions: number;
  current_chapter_id: string | null;
  current_page_id: string | null;
  current_stage: string | null;
  progress_method: string;
  estimated_remaining_seconds: number | null;
  eta_basis: string;
}

export interface BatchStatistics {
  total_pages: number;
  successful_pages: number;
  review_required_pages: number;
  failed_pages: number;
  cancelled_pages: number;
  total_attempts: number;
  total_retries: number;
  total_wall_ms: number;
  average_page_ms: number | null;
  pages_per_minute: number | null;
  processed_text_regions: number;
  output_bytes: number;
  model_load_ms_total: number;
  model_load_count: number;
  stage_cache_hits: number;
  stage_executions: number;
  peak_memory_pressure: string | null;
  database_size_bytes: number;
}

export interface BatchEventRecord {
  event_seq: number;
  batch_id: string | null;
  chapter_id: string | null;
  page_id: string | null;
  pipeline_job_id: string | null;
  attempt_id: string | null;
  event_kind: string;
  message: string;
  payload_json: string;
  timestamp_unix_ms: number;
}

export interface BatchDetail {
  batch: BatchRecord;
  chapters: BatchChapterRecord[];
  progress: BatchProgress;
  statistics: BatchStatistics;
  events: BatchEventRecord[];
}

export interface BatchReviewItem {
  batch_id: string;
  batch_chapter_id: string;
  chapter_id: string | null;
  chapter_label: string;
  task_id: string;
  page_id: string | null;
  page_order: number;
  pipeline_job_id: string | null;
  region_id: string | null;
  error_category: string;
  reason: string;
  relevant_artifact: string | null;
  suggested_action: string;
  human_acknowledged: boolean;
  technical_valid: boolean;
}

export interface PageValidationRecord {
  task_id: string;
  page_id: string | null;
  page_order: number;
  status: QueueStatus;
  eligibility: PageExportEligibility;
  reasons: string[];
  pipeline_job_id: string | null;
  output_path: string | null;
  output_sha256: string | null;
  output_width: number | null;
  output_height: number | null;
  editor_document_id: string | null;
  editor_revision: number | null;
  review_required: boolean;
}

export interface ChapterValidationReport {
  batch_id: string;
  batch_chapter_id: string;
  chapter_id: string | null;
  chapter_label: string;
  readiness: ChapterReadiness;
  expected_pages: number;
  actual_pages: number;
  eligible_pages: number;
  review_required_pages: number;
  failed_pages: number;
  missing_pages: number;
  pages: PageValidationRecord[];
  issues: string[];
  validated_unix_ms: number;
}

export interface ChapterNavigationEntry {
  task_id: string;
  page_id: string | null;
  page_order: number;
  file_name: string;
  status: QueueStatus;
  review_required: boolean;
  pipeline_job_id: string | null;
  editor_document_id: string | null;
}

export interface ChapterEditorNavigation {
  batch_id: string;
  batch_chapter_id: string;
  chapter_label: string;
  current_task_id: string;
  current_page_order: number;
  total_pages: number;
  previous_task_id: string | null;
  next_task_id: string | null;
  previous_review_task_id: string | null;
  next_review_task_id: string | null;
  pages: ChapterNavigationEntry[];
}

export interface PageRetryRequest {
  from_stage: string | null;
  allow_overwrite_manual_edits: boolean;
  stages_only: boolean;
}

export interface ExportRequest {
  batch_id: string;
  batch_chapter_ids: string[] | null;
  format: ExportFormat;
  output_dir: string;
  filename_policy: ExportFilenamePolicy;
  compression: ArchiveCompression;
  policy: ExportPolicy;
  overwrite_existing: boolean;
}

export interface ExportPlannedChapter {
  batch_chapter_id: string;
  chapter_label: string;
  target_name: string;
  readiness: ChapterReadiness;
  expected_pages: number;
  exportable_pages: number;
  fallback_pages: number;
  partial: boolean;
  publication_ready: boolean;
}

export interface ExportBlockedChapter {
  batch_chapter_id: string;
  chapter_label: string;
  readiness: ChapterReadiness;
  reasons: string[];
}

export interface ExportPlan {
  batch_id: string;
  format: ExportFormat;
  output_dir: string;
  chapters: ExportPlannedChapter[];
  blocked_chapters: ExportBlockedChapter[];
  estimated_total_bytes: number;
}

export interface ExportResultRecord {
  export_id: string;
  batch_id: string;
  chapter_id: string | null;
  format: ExportFormat;
  status: string;
  policy: ExportPolicy;
  output_path: string | null;
  manifest_path: string | null;
  archive_sha256: string | null;
  expected_pages: number;
  exported_pages: number;
  translated_pages: number;
  fallback_pages: number;
  publication_ready: boolean;
  created_unix_ms: number;
}

export interface BatchExportOutcome {
  batch_id: string;
  results: ExportResultRecord[];
  blocked_chapters: ExportBlockedChapter[];
}

export interface BatchFinishedEvent {
  batch_id: string;
  status: string;
  detail: BatchDetail | null;
  error: DesktopError | null;
}

export interface PageStatusBundle {
  task: PageTaskRecord;
  attempts: TaskAttemptRecord[];
  source_preview: PreviewDescriptor | null;
  output_preview: PreviewDescriptor | null;
}

export type BatchViewTab = "queue" | "review" | "export" | "config";

export function defaultBatchConfig(): BatchConfig {
  return {
    schema_version: 1,
    processing_mode: "auto",
    page_window_size: 2,
    max_active_page_tasks: 1,
    max_page_attempts: 2,
    total_retry_budget: 4,
    preset: "balanced",
    compute_device: "auto",
    hardware_profile: "auto",
    source_language: "auto",
    translation_profile: "general",
    translation_model_id: null,
    failure_policy: "continue_with_review",
    context: {
      snapshot_policy: "frozen_chapter_snapshot",
      dependency_policy: "use_approved_snapshot",
      use_series_memory: true,
      context_token_budget: null,
    },
    output_format: "png",
    debug_enabled: false,
    cache_enabled: true,
    checkpoint_enabled: true,
    auto_resume_on_start: false,
    max_consecutive_global_failures: 2,
    archive_limits: {
      max_archive_file_size_bytes: 2 * 1024 * 1024 * 1024,
      max_entries: 5000,
      max_single_entry_uncompressed_bytes: 100 * 1024 * 1024,
      max_total_extracted_bytes: 10 * 1024 * 1024 * 1024,
      max_compression_ratio: 200,
      max_extraction_duration_secs: 300,
      max_path_depth: 16,
      max_entry_name_chars: 240,
      min_free_disk_reserve_bytes: 256 * 1024 * 1024,
    },
  };
}
