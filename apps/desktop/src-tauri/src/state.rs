//! Central Rust desktop application state owning `StudioBackendController`,
//! `ModelRegistry`, `ModelStorage`, `PreviewService`, `DesktopSettings`,
//! active background jobs, active model downloads, and graceful shutdown coordination.
//!
//! Architectural boundary:
//! - Main desktop process NEVER loads `onnxruntime.dll` directly; vision inference runs
//!   inside the isolated `ruhmanga-vision-worker` OS process managed by `StudioBackendController`.
//! - All IPC commands validate inputs, protect source images from mutation, and emit
//!   structured `DesktopError` values cleanly.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ruhmanga_batch::BatchService;
use ruhmanga_core::{APP_NAME, APP_VERSION};
use ruhmanga_editor::EditorService;
use ruhmanga_image::{
    ImageLimits, OutputFormat, PngCompression, SaveOptions, decode_image_file, save_image_file,
};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig, resolve_runtime_library_path};
use ruhmanga_memory::MemoryService;
use ruhmanga_models::{
    DownloadOptions, DownloadProgress, ModelManifest, ModelRegistry, ModelStatus, ModelStorage,
    ModelVerificationReport, download_model,
};
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_pipeline::{
    CancellationToken, DEFAULT_STAGE_CACHE_MAX_BYTES, EventBus, JobId, JobListEntry, JobManifest,
    JobState, JobStatus, PipelineConfig, PipelineEvent, PipelineEventKind, PipelinePreset,
    PipelineRequest, PipelineResult, PipelineStage, PipelineStageCache, PipelineWorkspacePaths,
    PreflightReport, StudioBackendController, WorkerSupervisorSnapshot,
    resolve_vision_worker_executable, write_bytes_atomically,
};
use ruhmanga_publication::{PublicationService, PublicationWorkspacePaths};
use ruhmanga_quality::{QualityService, QualityWorkspacePaths};
use ruhmanga_resources::{
    ExtendedHardwareInfo, HardwareRecommendation, LifecycleStatistics, MemoryPressureLevel,
    PerformanceDiagnosticsSnapshot, ResourceBudget, TelemetrySample, available_disk_space_for_path,
};
use ruhmanga_translation::{TranslationProfile, discover_llama_server_executable};
use ruhmanga_typesetting::{
    FontCoverageReport, FontDescriptor, FontManager, FontRole, FontSizePolicy, LayoutMode,
    LayoutShape, SafeTextArea, StylePreset, TextStyle, TsRect, composite_text_layer_onto_canvas,
    fit_text_layout, render_text_layer,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::error::{DesktopError, DesktopResult, redact_secrets};
use crate::preview::{
    DEFAULT_PREVIEW_MAX_EDGE, ImportedImageInfo, PREVIEW_CACHE_MAX_BYTES, PREVIEW_CACHE_MAX_FILES,
    PreviewDescriptor, PreviewService, create_font_preview_canvas, validate_safe_export_path,
};
use crate::settings::{
    AppPathsInfo, DESKTOP_SETTINGS_SCHEMA_VERSION, DesktopOutputFormat, DesktopSettings,
    LoadedSettings, SettingsValidationReport, load_settings_with_recovery,
    save_settings_atomically,
};

/// Static application metadata returned by `get_app_info`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub release_channel: String,
    pub git_commit: String,
    pub settings_schema_version: u32,
    pub database_schema_version: u32,
    pub worker_protocol_version: u32,
    pub os: String,
    pub arch: String,
    pub offline_capable: bool,
    pub isolated_vision_worker: bool,
    pub portable_mode: bool,
    pub website: String,
    pub operation_mode: String,
    pub ui_language: String,
}

/// Capabilities exposed honestly by this desktop build.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppCapabilities {
    pub manual_visual_editor: bool,
    pub series_glossary_database: bool,
    pub batch_chapter_zip_export: bool,
    pub publication_pipeline: bool,
    pub quality_assurance: bool,
    pub single_page_translation: bool,
    pub model_management: bool,
    pub font_management: bool,
    pub isolated_vision_worker: bool,
    pub live_hardware_telemetry: bool,
    pub custom_preview_protocol: bool,
}

/// Individual startup or diagnostics check item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticCheckItem {
    pub id: String,
    pub category: String,
    pub title: String,
    pub status: String, // "ok" | "warning" | "error" | "unavailable"
    pub detail: String,
    pub action_label: Option<String>,
    pub action_target: Option<String>, // screen name: "models" | "fonts" | "settings" | "performance" | "history"
}

/// Honest startup readiness snapshot evaluated without blocking UI render or loading VRAM models.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupStatus {
    pub ready_for_offline_translation: bool,
    pub settings_recovered: bool,
    pub settings_recovery_warning: Option<String>,
    pub vision_worker_available: bool,
    pub vision_worker_path: Option<PathBuf>,
    pub onnx_runtime_available: bool,
    pub onnx_runtime_path: Option<PathBuf>,
    pub llama_server_available: bool,
    pub llama_server_path: Option<PathBuf>,
    pub cuda_driver_detected: bool,
    pub cuda_cudnn9_detected: bool,
    pub verified_models_count: usize,
    pub total_registered_models: usize,
    pub turkish_fonts_ready_count: usize,
    pub interrupted_jobs_count: usize,
    pub interrupted_batches_count: usize,
    pub checks: Vec<DiagnosticCheckItem>,
}

/// Rich model catalog row merging manifest metadata with live disk status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopModelEntry {
    pub model_id: String,
    pub display_name: String,
    pub kind: String,
    pub precision: String,
    pub format: String,
    pub revision: String,
    pub license: String,
    pub total_size_bytes: u64,
    pub installed_bytes: u64,
    pub status: ModelStatus,
    pub downloading: bool,
    pub active_in_worker: bool,
    pub file_count: usize,
    pub primary_filename: String,
    pub source_repo: String,
    pub local_dir: PathBuf,
    pub manifest: ModelManifest,
}

/// Aggregate disk usage across the model storage directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelStorageUsage {
    pub models_dir: PathBuf,
    pub total_installed_bytes: u64,
    pub verified_count: usize,
    pub installed_or_partial_count: usize,
    pub total_registered_count: usize,
}

/// Request payload for `create_and_start_job` and `preflight_job`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateJobInput {
    pub image_id: String,
    #[serde(default)]
    pub series_id: Option<String>,
    #[serde(default)]
    pub chapter_id: Option<String>,
    pub source_language: Option<OcrLanguage>,
    pub preset: Option<PipelinePreset>,
    pub translation_profile: Option<TranslationProfile>,
    pub translation_model_id: Option<String>,
    pub compute_device: Option<ComputeDevice>,
    pub font_family: Option<String>,
    pub output_format: Option<DesktopOutputFormat>,
}

/// Detailed job inspection bundle returned by `get_job`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopJobDetail {
    pub manifest: JobManifest,
    pub state: JobState,
    pub result: Option<PipelineResult>,
    pub active: bool,
    pub source_preview: Option<PreviewDescriptor>,
    pub output_preview: Option<PreviewDescriptor>,
}

/// Artifact listing item for a persisted job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobArtifactEntry {
    pub stage: String,
    pub name: String,
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub exists: bool,
}

/// Result of exporting a job's translated image to a user-chosen destination.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOutputReport {
    pub job_id: String,
    pub destination_path: PathBuf,
    pub format: String,
    pub byte_size: u64,
    pub source_preserved: bool,
}

/// Result of rendering a real Turkish font preview through `ruhmanga-typesetting`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontPreviewOutput {
    pub requested_family: String,
    pub resolved_family: String,
    pub fallback_used: bool,
    pub fallback_reason: Option<String>,
    pub missing_chars: Vec<char>,
    pub preview: PreviewDescriptor,
}

/// Runtime binary & provider status returned by `get_runtime_status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeStatusSummary {
    pub onnx_runtime_found: bool,
    pub onnx_runtime_path: Option<PathBuf>,
    pub vision_worker_found: bool,
    pub vision_worker_path: Option<PathBuf>,
    pub llama_server_found: bool,
    pub llama_server_path: Option<PathBuf>,
    pub cuda_driver_detected: bool,
    pub cuda_runtime_detected: bool,
    pub cuda_cudnn9_detected: bool,
    pub onnx_loaded_in_main_process: bool,
    pub recommended_vision_device: String,
    pub recommended_translation_device: String,
    pub effective_profile: String,
}

/// Real isolated-worker GPU acceleration verification report returned by `test_gpu_acceleration`.
#[derive(Debug, Clone, Serialize)]
pub struct GpuAccelerationTestReport {
    pub success: bool,
    pub gpu_name: Option<String>,
    pub onnx_runtime_version: Option<String>,
    pub cudnn9_available: bool,
    pub worker_pid: Option<u32>,
    pub job_object_active: bool,
    pub effective_vision_provider: String,
    pub translation_cuda_ready: bool,
    pub duration_ms: f64,
    pub summary: String,
    pub suggested_action: Option<String>,
}

/// Full diagnostics bundle returned by `get_diagnostics` and exported by `export_diagnostics_report`.
#[derive(Debug, Clone, Serialize)]
pub struct DesktopDiagnosticsBundle {
    pub generated_unix_ms: u64,
    pub app: AppInfo,
    pub startup: StartupStatus,
    pub runtime: RuntimeStatusSummary,
    pub worker: WorkerSupervisorSnapshot,
    pub hardware: ExtendedHardwareInfo,
    pub telemetry: TelemetrySample,
    pub resource_snapshot: PerformanceDiagnosticsSnapshot,
    pub model_storage: ModelStorageUsage,
    pub total_jobs: usize,
    pub interrupted_jobs: usize,
    pub active_job_id: Option<String>,
    pub checks: Vec<DiagnosticCheckItem>,
}

/// Shutdown completion summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShutdownReport {
    pub cancelled_active_jobs: usize,
    pub cancelled_downloads: usize,
    pub worker_stopped: bool,
    pub elapsed_ms: f64,
}

/// Minimum free disk reserve before the UI shows a low-disk warning (Task 018).
pub const MIN_FREE_DISK_RESERVE_BYTES: u64 = 10 * 1024 * 1024 * 1024;

/// Per-category local storage usage report (read-only inspection; never deletes user data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopStorageReport {
    pub models_bytes: u64,
    pub jobs_bytes: u64,
    pub pipeline_cache_bytes: u64,
    pub previews_bytes: u64,
    pub previews_file_count: usize,
    pub unreferenced_preview_files: usize,
    pub unreferenced_preview_bytes: u64,
    pub database_bytes: u64,
    pub free_disk_bytes: Option<u64>,
    pub min_free_disk_reserve_bytes: u64,
    pub low_disk_warning: bool,
    pub preview_cache_max_files: usize,
    pub preview_cache_max_bytes: u64,
    pub pipeline_cache_max_bytes: u64,
}

/// Result of removing regenerable unreferenced preview cache files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewCacheClearReport {
    pub removed_files: usize,
    pub freed_bytes: u64,
}

/// Result of clearing the regenerable pipeline stage cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageCacheClearReport {
    pub removed_entries: usize,
    pub freed_bytes: u64,
}

/// Event emitted to frontend on model download progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDownloadProgressEvent {
    pub model_id: String,
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
    #[serde(default)]
    pub speed_bytes_per_sec: Option<f64>,
}

/// One model entry in an installation plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInstallPlanItem {
    pub model_id: String,
    pub display_name: String,
    pub category: String,
    pub status: String, // "ready" | "missing" | "corrupted" | "downloading" | "optional"
    pub required: bool,
    pub download_bytes: u64,
    pub installed_bytes: u64,
    pub will_download: bool,
    pub force_redownload: bool,
    pub reason: String,
}

/// Deterministic plan computed before one-click model installation or translation start.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInstallPlan {
    pub scope: String,
    pub source_language: String,
    pub translation_model_id: String,
    pub items: Vec<ModelInstallPlanItem>,
    pub missing_count: usize,
    pub corrupted_count: usize,
    pub ready_count: usize,
    pub total_download_bytes: u64,
    pub estimated_temp_bytes: u64,
    pub available_disk_bytes: Option<u64>,
    pub has_sufficient_disk_space: bool,
    pub all_required_ready: bool,
}

/// Deletion mode for safe bulk history management.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkJobDeleteMode {
    /// Removes regenerable artifacts/checkpoints while keeping final output and editor docs.
    ClearCacheOnly,
    /// Removes the job workspace directory (NEVER touches original source images or exports).
    DeleteWorkspace,
}

/// Storage & safety metadata for one job entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobStorageSummary {
    pub job_id: String,
    pub workspace_bytes: u64,
    pub cache_bytes: u64,
    pub has_editor_document: bool,
    pub is_active: bool,
}

/// Preview plan returned before executing a bulk job delete.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkJobDeletePlan {
    pub mode: BulkJobDeleteMode,
    pub requested_count: usize,
    pub eligible_count: usize,
    pub skipped_active_count: usize,
    pub estimated_reclaimable_bytes: u64,
    pub affected_editor_docs_count: usize,
    pub items: Vec<JobStorageSummary>,
}

/// Per-job outcome of a bulk delete operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkJobDeleteItemResult {
    pub job_id: String,
    pub deleted: bool,
    pub skipped_reason: Option<String>,
    pub error: Option<String>,
    pub freed_bytes: u64,
}

/// Full report of a bulk delete execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkJobDeleteReport {
    pub mode: BulkJobDeleteMode,
    pub requested_count: usize,
    pub deleted_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub estimated_reclaimable_bytes: u64,
    pub actual_freed_bytes: u64,
    pub items: Vec<BulkJobDeleteItemResult>,
}

/// Event emitted to frontend when a model download completes, cancels, or fails.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDownloadFinishedEvent {
    pub model_id: String,
    pub success: bool,
    pub cancelled: bool,
    pub already_verified: bool,
    pub total_bytes: u64,
    pub error: Option<DesktopError>,
}

/// Event emitted when a background translation job finishes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobFinishedEvent {
    pub job_id: String,
    pub status: JobStatus,
    pub result: Option<PipelineResult>,
    pub output_preview: Option<PreviewDescriptor>,
    pub error: Option<DesktopError>,
}

struct ActiveJobRecord {
    job_id: String,
    cancel_token: CancellationToken,
    started_at: Instant,
}

/// Thread-safe application state registered into Tauri (`app.manage(state)`).
pub struct DesktopAppState {
    pub paths: AppPathsInfo,
    pub registry: ModelRegistry,
    pub storage: ModelStorage,
    pub controller: Mutex<StudioBackendController>,
    pub settings: Mutex<DesktopSettings>,
    pub settings_recovery: Mutex<(bool, Option<String>)>,
    pub preview: Arc<PreviewService>,
    pub editor: Arc<EditorService>,
    pub memory: Arc<MemoryService>,
    pub batch: Arc<BatchService>,
    pub publication: Arc<PublicationService>,
    pub quality: Arc<QualityService>,
    active_job: Mutex<Option<ActiveJobRecord>>,
    active_batch_id: Mutex<Option<String>>,
    active_downloads: Mutex<HashMap<String, Arc<AtomicBool>>>,
    shutting_down: AtomicBool,
}

impl std::fmt::Debug for DesktopAppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopAppState")
            .field("models_dir", &self.paths.models_dir)
            .field("jobs_dir", &self.paths.jobs_dir)
            .finish()
    }
}

impl DesktopAppState {
    /// Initializes desktop backend state using standard shared CLI storage paths.
    pub fn initialize_default() -> DesktopResult<Self> {
        let paths = AppPathsInfo::discover_default();
        Self::initialize_with_paths(paths)
    }

    /// Initializes desktop backend state rooted under `paths` (also used by automated tests).
    pub fn initialize_with_paths(paths: AppPathsInfo) -> DesktopResult<Self> {
        paths.ensure_writable_dirs()?;

        let loaded: LoadedSettings = load_settings_with_recovery(&paths.settings_file);
        if loaded.recovered_from_corruption {
            warn!(
                warning = ?loaded.recovery_warning,
                "recovered desktop settings from corruption; persisting clean defaults"
            );
            let _ = save_settings_atomically(&paths.settings_file, &loaded.settings);
        }

        let registry =
            ModelRegistry::load_builtin().map_err(|e| DesktopError::from_model(&e, None))?;
        let storage = ModelStorage::with_root(paths.models_dir.clone())
            .map_err(|e| DesktopError::from_model(&e, None))?;

        let pipeline_paths = PipelineWorkspacePaths {
            jobs_dir: paths.jobs_dir.clone(),
            cache_dir: paths.cache_dir.clone(),
        };
        let runtime_config = RuntimeConfig::discover();

        let controller = StudioBackendController::new(
            pipeline_paths,
            registry.clone(),
            storage.clone(),
            runtime_config,
            loaded.settings.hardware_profile,
            loaded.settings.retain_translation_server,
        );
        // Warm GPU telemetry cache once at startup so Overview/StatusBar immediately show live GPU info.
        let _ = controller.telemetry_sample(true);

        let preview = Arc::new(PreviewService::new(
            paths.previews_dir.clone(),
            ImageLimits::default(),
        ));
        let editor = Arc::new(EditorService::new(paths.jobs_dir.clone()));
        let memory_svc = if paths.shared_with_cli {
            MemoryService::open_default(APP_VERSION)
        } else {
            MemoryService::open_under_root(&paths.app_data_dir, APP_VERSION)
        }
        .map_err(|e| DesktopError::from_memory(&e))?;
        let memory = Arc::new(memory_svc);

        let batch_workspace_root = paths
            .jobs_dir
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| paths.app_data_dir.clone());
        let batch_svc = BatchService::new(
            Arc::clone(&memory),
            &batch_workspace_root,
            paths.jobs_dir.clone(),
        )
        .map_err(|e| DesktopError::from_batch(&e))?;
        let batch = Arc::new(batch_svc);
        let pub_paths = PublicationWorkspacePaths::under_root(
            &batch_workspace_root,
            Some(paths.jobs_dir.clone()),
        );
        let pub_svc = PublicationService::new(Arc::clone(memory.database()), pub_paths)
            .map_err(|e| DesktopError::from_publication(&e))?;
        let publication = Arc::new(pub_svc);
        let quality_paths =
            QualityWorkspacePaths::under_root(&batch_workspace_root, paths.jobs_dir.clone());
        let quality_svc = QualityService::new(
            Arc::clone(memory.database()),
            Arc::clone(&memory),
            Arc::clone(&editor),
            Some(Arc::clone(&publication)),
            quality_paths,
            Some(paths.models_dir.clone()),
        )
        .map_err(|e| DesktopError::from_quality(&e))?;
        let quality = Arc::new(quality_svc);

        Ok(Self {
            paths,
            registry,
            storage,
            controller: Mutex::new(controller),
            settings: Mutex::new(loaded.settings),
            settings_recovery: Mutex::new((
                loaded.recovered_from_corruption,
                loaded.recovery_warning,
            )),
            preview,
            editor,
            memory,
            batch,
            publication,
            quality,
            active_job: Mutex::new(None),
            active_batch_id: Mutex::new(None),
            active_downloads: Mutex::new(HashMap::new()),
            shutting_down: AtomicBool::new(false),
        })
    }

    #[must_use]
    pub fn app_info(&self) -> AppInfo {
        let external_api = self
            .settings
            .lock()
            .map(|s| s.external_api_enabled)
            .unwrap_or(false);
        AppInfo {
            name: APP_NAME.to_owned(),
            version: APP_VERSION.to_owned(),
            release_channel: env!("RUHMANGA_RELEASE_CHANNEL").to_owned(),
            git_commit: env!("RUHMANGA_GIT_COMMIT").to_owned(),
            settings_schema_version: DESKTOP_SETTINGS_SCHEMA_VERSION,
            database_schema_version: ruhmanga_storage::LATEST_SCHEMA_VERSION,
            worker_protocol_version: 1,
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            offline_capable: true,
            isolated_vision_worker: true,
            portable_mode: self.paths.portable_mode,
            website: "https://ruhmanga.net".to_owned(),
            operation_mode: if external_api {
                "Yerel + İsteğe Bağlı Harici API".to_owned()
            } else {
                "Yerel / Çevrimdışı".to_owned()
            },
            ui_language: "tr".to_owned(),
        }
    }

    #[must_use]
    pub fn capabilities(&self) -> AppCapabilities {
        AppCapabilities {
            manual_visual_editor: true,
            series_glossary_database: true,
            batch_chapter_zip_export: true,
            publication_pipeline: true,
            quality_assurance: true,
            single_page_translation: true,
            model_management: true,
            font_management: true,
            isolated_vision_worker: true,
            live_hardware_telemetry: true,
            custom_preview_protocol: true,
        }
    }

    pub fn get_settings(&self) -> DesktopResult<DesktopSettings> {
        self.settings.lock().map(|s| s.clone()).map_err(|_| {
            DesktopError::internal("Ayar kilidi alınamadı.", "settings mutex poisoned")
        })
    }

    pub fn validate_settings(&self, candidate: &DesktopSettings) -> SettingsValidationReport {
        candidate.validate()
    }

    pub fn update_settings(&self, candidate: DesktopSettings) -> DesktopResult<DesktopSettings> {
        let report = candidate.validate();
        if !report.valid {
            return Err(DesktopError::invalid_input(
                "Ayarlar kaydedilemedi: geçersiz değerler var.",
                report.errors.join(" | "),
            ));
        }

        save_settings_atomically(&self.paths.settings_file, &candidate)?;

        // Synchronize live resource budget into StudioBackendController without restarting app!
        {
            let mut ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            let total_ram = ctrl.hardware_info().system.memory.total_bytes;
            let total_vram = ctrl
                .hardware_info()
                .system
                .gpus
                .first()
                .and_then(|g| g.vram_total_bytes);
            let mut budget: ResourceBudget = ctrl.hardware_recommendation().budget.clone();
            if let Some(ram) = total_ram {
                budget.maximum_system_memory_usage_bytes =
                    ((ram as f64) * f64::from(candidate.ram_budget_ratio)).round() as u64;
            }
            if let Some(vram) = total_vram {
                budget.maximum_gpu_memory_budget_bytes =
                    ((vram as f64) * f64::from(candidate.vram_budget_ratio)).round() as u64;
            }
            if let Some(threads) = candidate.max_cpu_threads {
                budget.maximum_cpu_threads = threads;
            }
            if let Err(err) = ctrl.update_resource_budget(budget) {
                warn!(error = %err, "failed to apply updated resource budget dynamically");
            }
        }

        {
            let mut guard = self.settings.lock().map_err(|_| {
                DesktopError::internal("Ayar kilidi alınamadı.", "settings mutex poisoned")
            })?;
            *guard = candidate.clone();
        }
        Ok(candidate)
    }

    pub fn reset_settings(&self) -> DesktopResult<DesktopSettings> {
        let defaults = DesktopSettings::default();
        self.update_settings(defaults)
    }

    pub fn effective_pipeline_config(
        &self,
        overrides: Option<&CreateJobInput>,
    ) -> DesktopResult<PipelineConfig> {
        let settings = self.get_settings()?;
        match overrides {
            Some(o) => settings
                .to_pipeline_config(
                    o.source_language,
                    o.preset,
                    o.translation_profile,
                    o.translation_model_id.as_deref(),
                    o.compute_device,
                    o.font_family.as_deref(),
                    o.output_format,
                )
                .map(|mut cfg| {
                    cfg.series_id = o.series_id.clone();
                    cfg.chapter_id = o.chapter_id.clone();
                    cfg
                }),
            None => settings.to_pipeline_config(None, None, None, None, None, None, None),
        }
    }

    pub fn has_active_job(&self) -> bool {
        self.active_job.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn has_active_batch(&self) -> bool {
        self.batch.has_active_batch()
            || self
                .active_batch_id
                .lock()
                .map(|g| g.is_some())
                .unwrap_or(false)
    }

    pub fn has_any_active_work(&self) -> bool {
        self.has_active_job() || self.has_active_batch()
    }

    pub fn active_batch_id(&self) -> Option<String> {
        self.active_batch_id.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_active_batch_id(&self, id: Option<String>) {
        if let Ok(mut guard) = self.active_batch_id.lock() {
            *guard = id;
        }
    }

    pub fn active_job_id(&self) -> Option<String> {
        self.active_job
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|r| r.job_id.clone()))
    }

    pub fn clear_active_job_if_matches(&self, job_id: &str) {
        if let Ok(mut guard) = self.active_job.lock()
            && guard.as_ref().is_some_and(|r| r.job_id == job_id)
        {
            *guard = None;
        }
    }

    pub fn import_input_images(&self, paths: &[PathBuf]) -> DesktopResult<Vec<ImportedImageInfo>> {
        if paths.is_empty() {
            return Err(DesktopError::invalid_input(
                "En az bir görsel dosyası seçin.",
                "empty import path list",
            ));
        }
        let mut results = Vec::with_capacity(paths.len());
        for p in paths {
            results.push(self.preview.register_input_image(p)?);
        }
        Ok(results)
    }

    pub fn get_image_metadata(&self, image_id: &str) -> DesktopResult<ImportedImageInfo> {
        self.preview.get_image(image_id)
    }

    pub fn get_image_preview(
        &self,
        image_id: &str,
        max_edge: Option<u32>,
    ) -> DesktopResult<PreviewDescriptor> {
        let info = self.preview.get_image(image_id)?;
        let edge = max_edge.unwrap_or(DEFAULT_PREVIEW_MAX_EDGE);
        self.preview
            .register_image_file_preview(&info.file_path, edge, "src")
    }

    /// Runs preflight checks for a proposed translation job without modifying disk or loading models.
    pub fn preflight_job(&self, input: &CreateJobInput) -> DesktopResult<PreflightReport> {
        let _img = self.preview.get_image(&input.image_id)?;
        let cfg = self.effective_pipeline_config(Some(input))?;
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        ctrl.engine()
            .preflight(&cfg, None)
            .map_err(|e| DesktopError::from_pipeline(&e))
    }

    /// Starts a real non-blocking background translation job through `StudioBackendController`.
    /// Prevents duplicate concurrent job execution cleanly!
    pub fn start_job<F, C>(
        self: &Arc<Self>,
        input: &CreateJobInput,
        on_event: F,
        on_finished: C,
    ) -> DesktopResult<String>
    where
        F: Fn(&PipelineEvent) + Send + Sync + 'static,
        C: FnOnce(JobFinishedEvent) + Send + 'static,
    {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(DesktopError::conflict(
                "Uygulama kapanış sürecinde olduğu için yeni işlem başlatılamaz.",
                "shutdown in progress",
            ));
        }

        // Guard against duplicate concurrent job execution.
        {
            let guard = self.active_job.lock().map_err(|_| {
                DesktopError::internal("Aktif işlem kilidi alınamadı.", "active_job mutex poisoned")
            })?;
            if let Some(ref existing) = *guard {
                return Err(DesktopError::conflict(
                    format!(
                        "Şu anda çalışan bir çeviri işlemi var ({}). Aynı anda ikinci bir işlem başlatılamaz.",
                        existing.job_id
                    ),
                    format!("active job {} running for {:?}", existing.job_id, existing.started_at.elapsed()),
                )
                .with_job_id(existing.job_id.clone()));
            }
        }

        let img = self.preview.get_image(&input.image_id)?;
        let cfg = self.effective_pipeline_config(Some(input))?;
        let ext = match cfg.output_format {
            ruhmanga_pipeline::PipelineOutputFormat::Png => "png",
            ruhmanga_pipeline::PipelineOutputFormat::WebpLossless => "webp",
            ruhmanga_pipeline::PipelineOutputFormat::Jpeg { .. } => "jpg",
        };
        let ts = ruhmanga_resources::current_unix_ms();
        let output_dir = self.paths.app_data_dir.join("outputs");
        fs::create_dir_all(&output_dir).map_err(|e| {
            DesktopError::internal(
                "Çıktı klasörü oluşturulamadı.",
                format!("create_dir_all `{}`: {e}", output_dir.display()),
            )
        })?;
        let stem = img
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("page");
        let output_path = output_dir.join(format!("{stem}_tr_{ts}.{ext}"));

        let request = PipelineRequest {
            input_path: img.file_path.clone(),
            output_path,
            config: cfg,
        };

        let event_bus = Arc::new(EventBus::new(256).with_callback(on_event));

        let handle = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            ctrl.start_background_job(request, event_bus)
                .map_err(|e| DesktopError::from_pipeline(&e))?
        };

        let job_id_str = handle.job_id.as_str().to_owned();
        {
            let mut guard = self.active_job.lock().map_err(|_| {
                DesktopError::internal("Aktif işlem kilidi alınamadı.", "active_job mutex poisoned")
            })?;
            *guard = Some(ActiveJobRecord {
                job_id: job_id_str.clone(),
                cancel_token: handle.cancel_token.clone(),
                started_at: Instant::now(),
            });
        }

        let state_arc = Arc::clone(self);
        let jid_watch = job_id_str.clone();
        std::thread::spawn(move || {
            let outcome = handle.join();
            state_arc.clear_active_job_if_matches(&jid_watch);
            let finished_evt = state_arc.build_job_finished_event(&jid_watch, outcome);
            on_finished(finished_evt);
        });

        Ok(job_id_str)
    }

    /// Resumes or retries an existing persisted job on a background worker thread.
    pub fn resume_or_retry_job<F, C>(
        self: &Arc<Self>,
        raw_job_id: &str,
        retry_from_stage: Option<PipelineStage>,
        on_event: F,
        on_finished: C,
    ) -> DesktopResult<String>
    where
        F: Fn(&PipelineEvent) + Send + Sync + 'static,
        C: FnOnce(JobFinishedEvent) + Send + 'static,
    {
        let job_id = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;

        {
            let guard = self.active_job.lock().map_err(|_| {
                DesktopError::internal("Aktif işlem kilidi alınamadı.", "active_job mutex poisoned")
            })?;
            if let Some(ref existing) = *guard {
                return Err(DesktopError::conflict(
                    format!(
                        "Aktif bir işlem çalışırken ({}) devam ettirme başlatılamaz.",
                        existing.job_id
                    ),
                    format!("active job {}", existing.job_id),
                )
                .with_job_id(existing.job_id.clone()));
            }
        }

        let event_bus = Arc::new(EventBus::new(256).with_callback(on_event));
        let handle = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            ctrl.resume_background_job(job_id.clone(), retry_from_stage, event_bus)
                .map_err(|e| DesktopError::from_pipeline(&e))?
        };

        let job_id_str = job_id.as_str().to_owned();
        {
            let mut guard = self.active_job.lock().map_err(|_| {
                DesktopError::internal("Aktif işlem kilidi alınamadı.", "active_job mutex poisoned")
            })?;
            *guard = Some(ActiveJobRecord {
                job_id: job_id_str.clone(),
                cancel_token: handle.cancel_token.clone(),
                started_at: Instant::now(),
            });
        }

        let state_arc = Arc::clone(self);
        let jid_watch = job_id_str.clone();
        std::thread::spawn(move || {
            let outcome = handle.join();
            state_arc.clear_active_job_if_matches(&jid_watch);
            let finished_evt = state_arc.build_job_finished_event(&jid_watch, outcome);
            on_finished(finished_evt);
        });

        Ok(job_id_str)
    }

    pub fn request_job_pause(&self, raw_job_id: &str) -> DesktopResult<()> {
        let _ = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;
        let guard = self.active_job.lock().map_err(|_| {
            DesktopError::internal("Aktif işlem kilidi alınamadı.", "active_job mutex poisoned")
        })?;
        if let Some(ref rec) = *guard
            && rec.job_id == raw_job_id
        {
            rec.cancel_token.request_pause();
            return Ok(());
        }
        Err(DesktopError::not_found(
            "Duraklatılacak aktif işlem bulunamadı.",
            format!("job `{raw_job_id}` is not currently active"),
        )
        .with_job_id(raw_job_id))
    }

    pub fn request_job_cancel(&self, raw_job_id: &str) -> DesktopResult<()> {
        let _ = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;
        let guard = self.active_job.lock().map_err(|_| {
            DesktopError::internal("Aktif işlem kilidi alınamadı.", "active_job mutex poisoned")
        })?;
        if let Some(ref rec) = *guard
            && rec.job_id == raw_job_id
        {
            rec.cancel_token.request_cancel();
            return Ok(());
        }
        Err(DesktopError::not_found(
            "İptal edilecek aktif işlem bulunamadı.",
            format!("job `{raw_job_id}` is not currently active"),
        )
        .with_job_id(raw_job_id))
    }

    pub fn list_jobs(&self) -> DesktopResult<Vec<JobListEntry>> {
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        ctrl.engine()
            .list_jobs()
            .map_err(|e| DesktopError::from_pipeline(&e))
    }

    pub fn get_job_detail(&self, raw_job_id: &str) -> DesktopResult<DesktopJobDetail> {
        let job_id = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;
        let (manifest, state, result) = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            ctrl.engine()
                .inspect_job(&job_id)
                .map_err(|e| DesktopError::from_pipeline(&e))?
        };

        let active = self.active_job_id().is_some_and(|id| id == manifest.job_id);

        let src_path = manifest
            .source_local_copy_path
            .as_deref()
            .unwrap_or(&manifest.source_input_path);
        let source_preview = if src_path.is_file() {
            self.preview
                .register_image_file_preview(src_path, DEFAULT_PREVIEW_MAX_EDGE, "jobsrc")
                .ok()
        } else {
            None
        };

        let out_path = state
            .final_output_path
            .as_deref()
            .or_else(|| result.as_ref().and_then(|r| r.output.path.as_deref()));
        let output_preview = match out_path {
            Some(p) if p.is_file() => self
                .preview
                .register_image_file_preview(p, DEFAULT_PREVIEW_MAX_EDGE, "jobout")
                .ok(),
            _ => None,
        };

        Ok(DesktopJobDetail {
            manifest,
            state,
            result,
            active,
            source_preview,
            output_preview,
        })
    }

    pub fn get_job_artifacts(&self, raw_job_id: &str) -> DesktopResult<Vec<JobArtifactEntry>> {
        let job_id = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;
        let (job_dir, state) = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            let (_, state, _) = ctrl
                .engine()
                .inspect_job(&job_id)
                .map_err(|e| DesktopError::from_pipeline(&e))?;
            (ctrl.engine().job_dir(&job_id), state)
        };

        let mut items = Vec::new();
        for (stage, rec) in &state.stages {
            for art in &rec.output_artifacts {
                let abs = job_dir.join(&art.relative_path);
                items.push(JobArtifactEntry {
                    stage: stage.as_str().to_owned(),
                    name: art.name.clone(),
                    relative_path: art.relative_path.clone(),
                    sha256: art.sha256.clone(),
                    size_bytes: art.size_bytes,
                    exists: abs.is_file(),
                });
            }
        }
        Ok(items)
    }

    /// Exports a completed job's final translated image to `destination` without touching the source image!
    pub fn save_job_output(
        &self,
        raw_job_id: &str,
        destination: &Path,
        format: Option<DesktopOutputFormat>,
        jpeg_quality: Option<u8>,
    ) -> DesktopResult<ExportOutputReport> {
        let job_id = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;
        let (manifest, state, result) = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            ctrl.engine()
                .inspect_job(&job_id)
                .map_err(|e| DesktopError::from_pipeline(&e))?
        };

        let safe_dst = validate_safe_export_path(&manifest.source_input_path, destination)?;
        let produced_path = state
            .final_output_path
            .as_deref()
            .or_else(|| result.as_ref().and_then(|r| r.output.path.as_deref()))
            .ok_or_else(|| {
                DesktopError::not_found(
                    "Bu işlem için henüz dışa aktarılabilecek son çıktı görseli üretilmemiş.",
                    format!("job `{raw_job_id}` has no committed final_output_path"),
                )
            })?;

        if !produced_path.is_file() {
            return Err(DesktopError::not_found(
                "Üretilen son çıktı dosyası diskte bulunamadı.",
                format!("missing file `{}`", produced_path.display()),
            ));
        }

        let target_fmt = format.unwrap_or_else(|| infer_format_from_ext(&safe_dst));
        let quality = jpeg_quality.unwrap_or(92).clamp(50, 100);
        let decoded = decode_image_file(produced_path, &ImageLimits::default())
            .map_err(|e| DesktopError::internal("Son çıktı görseli okunamadı.", e.to_string()))?;
        let out_fmt = match target_fmt {
            DesktopOutputFormat::Png => OutputFormat::Png {
                compression: PngCompression::Default,
            },
            DesktopOutputFormat::WebpLossless => OutputFormat::WebpLossless,
            DesktopOutputFormat::Jpeg => OutputFormat::Jpeg { quality },
        };
        let limits = ImageLimits::default();
        let saved = save_image_file(
            &decoded.buffer,
            &safe_dst,
            Some(&manifest.source_input_path),
            &SaveOptions {
                format: out_fmt,
                overwrite: true,
                jpeg_alpha_background: [255, 255, 255],
                verify_after_save: true,
            },
            &limits,
        )
        .map_err(|e| DesktopError::internal("Çevrilmiş görsel kaydedilemedi.", e.to_string()))?;

        Ok(ExportOutputReport {
            job_id: manifest.job_id,
            destination_path: safe_dst,
            format: format!("{out_fmt:?}"),
            byte_size: saved.bytes_written,
            source_preserved: true,
        })
    }

    /// Removes a non-active job's workspace artifacts cleanly (NEVER touches original source image!).
    pub fn remove_job(&self, raw_job_id: &str) -> DesktopResult<()> {
        let job_id = JobId::parse(raw_job_id).map_err(|e| DesktopError::from_pipeline(&e))?;
        if self
            .active_job_id()
            .is_some_and(|active| active == job_id.as_str())
        {
            return Err(DesktopError::conflict(
                "Çalışan bir işlem silinemez. Önce işlemi durdurun veya iptal edin.",
                format!("cannot remove active job `{job_id}`"),
            )
            .with_job_id(job_id.as_str()));
        }
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        ctrl.engine()
            .remove_job_artifacts(&job_id)
            .map_err(|e| DesktopError::from_pipeline(&e))
    }

    /// Computes per-job workspace and regenerable cache sizes safely without reading full-res images.
    pub fn get_jobs_storage_summary(
        &self,
        job_ids: &[String],
    ) -> DesktopResult<Vec<JobStorageSummary>> {
        let active_id = self.active_job_id();
        let jobs_root = self
            .paths
            .jobs_dir
            .canonicalize()
            .unwrap_or_else(|_| self.paths.jobs_dir.clone());
        let mut out = Vec::with_capacity(job_ids.len());
        for raw_id in job_ids {
            let Ok(job_id) = JobId::parse(raw_id) else {
                continue;
            };
            let job_dir = self.paths.jobs_dir.join(job_id.as_str());
            if !job_dir.exists() {
                continue;
            }
            // Reject symlinks/junctions to prevent escaping jobs_dir.
            if fs::symlink_metadata(&job_dir)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true)
            {
                continue;
            }
            if let Ok(canon) = job_dir.canonicalize()
                && !canon.starts_with(&jobs_root)
            {
                continue;
            }
            let workspace_bytes = dir_size_no_symlink(&job_dir);
            let cache_bytes = dir_size_no_symlink(&job_dir.join("artifacts"))
                + dir_size_no_symlink(&job_dir.join("checkpoints"));
            let has_editor_document = job_dir.join("editor").join("document.json").is_file();
            let is_active = active_id.as_deref() == Some(job_id.as_str());
            out.push(JobStorageSummary {
                job_id: job_id.as_str().to_owned(),
                workspace_bytes,
                cache_bytes,
                has_editor_document,
                is_active,
            });
        }
        Ok(out)
    }

    /// Plans a safe bulk delete or cache cleanup for selected job IDs.
    pub fn plan_bulk_job_delete(
        &self,
        job_ids: &[String],
        mode: BulkJobDeleteMode,
    ) -> DesktopResult<BulkJobDeletePlan> {
        let summaries = self.get_jobs_storage_summary(job_ids)?;
        let mut eligible_count = 0usize;
        let mut skipped_active_count = 0usize;
        let mut estimated_reclaimable_bytes = 0u64;
        let mut affected_editor_docs_count = 0usize;

        for s in &summaries {
            if s.is_active {
                skipped_active_count += 1;
                continue;
            }
            eligible_count += 1;
            match mode {
                BulkJobDeleteMode::ClearCacheOnly => {
                    estimated_reclaimable_bytes =
                        estimated_reclaimable_bytes.saturating_add(s.cache_bytes);
                }
                BulkJobDeleteMode::DeleteWorkspace => {
                    estimated_reclaimable_bytes =
                        estimated_reclaimable_bytes.saturating_add(s.workspace_bytes);
                    if s.has_editor_document {
                        affected_editor_docs_count += 1;
                    }
                }
            }
        }

        Ok(BulkJobDeletePlan {
            mode,
            requested_count: job_ids.len(),
            eligible_count,
            skipped_active_count,
            estimated_reclaimable_bytes,
            affected_editor_docs_count,
            items: summaries,
        })
    }

    /// Executes a validated bulk job delete or cache cleanup.
    /// NEVER deletes original source images, user exports, series memory, or AI models.
    pub fn execute_bulk_job_delete(
        &self,
        job_ids: &[String],
        mode: BulkJobDeleteMode,
    ) -> DesktopResult<BulkJobDeleteReport> {
        let plan = self.plan_bulk_job_delete(job_ids, mode)?;
        let jobs_root = self
            .paths
            .jobs_dir
            .canonicalize()
            .unwrap_or_else(|_| self.paths.jobs_dir.clone());
        let active_id = self.active_job_id();

        let mut deleted_count = 0usize;
        let mut skipped_count = 0usize;
        let mut failed_count = 0usize;
        let mut actual_freed_bytes = 0u64;
        let mut results = Vec::with_capacity(job_ids.len());

        for raw_id in job_ids {
            let Ok(job_id) = JobId::parse(raw_id) else {
                skipped_count += 1;
                results.push(BulkJobDeleteItemResult {
                    job_id: raw_id.clone(),
                    deleted: false,
                    skipped_reason: Some("Geçersiz işlem kimliği.".to_owned()),
                    error: None,
                    freed_bytes: 0,
                });
                continue;
            };

            if active_id.as_deref() == Some(job_id.as_str()) {
                skipped_count += 1;
                results.push(BulkJobDeleteItemResult {
                    job_id: job_id.as_str().to_owned(),
                    deleted: false,
                    skipped_reason: Some("Aktif çalışan işlem silinemez.".to_owned()),
                    error: None,
                    freed_bytes: 0,
                });
                continue;
            }

            let job_dir = self.paths.jobs_dir.join(job_id.as_str());
            if !job_dir.exists() {
                skipped_count += 1;
                results.push(BulkJobDeleteItemResult {
                    job_id: job_id.as_str().to_owned(),
                    deleted: false,
                    skipped_reason: Some("İşlem klasörü zaten kaldırılmış.".to_owned()),
                    error: None,
                    freed_bytes: 0,
                });
                continue;
            }

            if fs::symlink_metadata(&job_dir)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true)
            {
                skipped_count += 1;
                results.push(BulkJobDeleteItemResult {
                    job_id: job_id.as_str().to_owned(),
                    deleted: false,
                    skipped_reason: Some(
                        "Symlink/junction güvenlik koruması nedeniyle atlandı.".to_owned(),
                    ),
                    error: None,
                    freed_bytes: 0,
                });
                continue;
            }

            let canon_ok = job_dir
                .canonicalize()
                .map(|c| c.starts_with(&jobs_root))
                .unwrap_or(false);
            if !canon_ok {
                skipped_count += 1;
                results.push(BulkJobDeleteItemResult {
                    job_id: job_id.as_str().to_owned(),
                    deleted: false,
                    skipped_reason: Some("Kanonik yol doğrulaması başarısız.".to_owned()),
                    error: None,
                    freed_bytes: 0,
                });
                continue;
            }

            let before_bytes = dir_size_no_symlink(&job_dir);
            let op_res: Result<(), String> = match mode {
                BulkJobDeleteMode::ClearCacheOnly => {
                    let mut err_msg: Option<String> = None;
                    for sub in ["artifacts", "checkpoints"] {
                        let target = job_dir.join(sub);
                        if target.exists() {
                            let is_sym = fs::symlink_metadata(&target)
                                .map(|m| m.file_type().is_symlink())
                                .unwrap_or(true);
                            if !is_sym && let Err(e) = fs::remove_dir_all(&target) {
                                err_msg = Some(e.to_string());
                            }
                        }
                    }
                    match err_msg {
                        Some(e) => Err(e),
                        None => Ok(()),
                    }
                }
                BulkJobDeleteMode::DeleteWorkspace => {
                    let ctrl = self.controller.lock().map_err(|_| {
                        DesktopError::internal(
                            "Denetleyici kilidi alınamadı.",
                            "controller mutex poisoned",
                        )
                    })?;
                    ctrl.engine()
                        .remove_job_artifacts(&job_id)
                        .map_err(|e| e.to_string())
                }
            };

            let after_bytes = if job_dir.exists() {
                dir_size_no_symlink(&job_dir)
            } else {
                0
            };
            let freed = before_bytes.saturating_sub(after_bytes);
            actual_freed_bytes = actual_freed_bytes.saturating_add(freed);

            match op_res {
                Ok(()) => {
                    deleted_count += 1;
                    results.push(BulkJobDeleteItemResult {
                        job_id: job_id.as_str().to_owned(),
                        deleted: true,
                        skipped_reason: None,
                        error: None,
                        freed_bytes: freed,
                    });
                }
                Err(e) => {
                    failed_count += 1;
                    results.push(BulkJobDeleteItemResult {
                        job_id: job_id.as_str().to_owned(),
                        deleted: false,
                        skipped_reason: None,
                        error: Some(e),
                        freed_bytes: freed,
                    });
                }
            }
        }

        Ok(BulkJobDeleteReport {
            mode,
            requested_count: job_ids.len(),
            deleted_count,
            skipped_count,
            failed_count,
            estimated_reclaimable_bytes: plan.estimated_reclaimable_bytes,
            actual_freed_bytes,
            items: results,
        })
    }

    // -----------------------------------------------------------------------
    // Models Management (Real ModelRegistry + ModelStorage + SHA-256)
    // -----------------------------------------------------------------------

    pub fn list_models(&self) -> DesktopResult<Vec<DesktopModelEntry>> {
        let loaded_ids: Vec<String> = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            ctrl.loaded_models()
                .entries
                .into_iter()
                .map(|e| e.key.model_id)
                .collect()
        };
        let downloading_ids: Vec<String> = self
            .active_downloads
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();

        let mut rows = Vec::new();
        for manifest in self.registry.list() {
            rows.push(self.build_model_entry(manifest, &loaded_ids, &downloading_ids));
        }
        Ok(rows)
    }

    pub fn get_model_info(&self, model_id: &str) -> DesktopResult<DesktopModelEntry> {
        let manifest = self
            .registry
            .get(model_id)
            .map_err(|e| DesktopError::from_model(&e, Some(model_id)))?;
        let loaded_ids: Vec<String> = self
            .controller
            .lock()
            .map(|c| {
                c.loaded_models()
                    .entries
                    .into_iter()
                    .map(|e| e.key.model_id)
                    .collect()
            })
            .unwrap_or_default();
        let downloading_ids: Vec<String> = self
            .active_downloads
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        Ok(self.build_model_entry(manifest, &loaded_ids, &downloading_ids))
    }

    pub fn verify_model(&self, model_id: &str) -> DesktopResult<ModelVerificationReport> {
        let manifest = self
            .registry
            .get(model_id)
            .map_err(|e| DesktopError::from_model(&e, Some(model_id)))?;
        self.storage
            .verify_model(manifest, true)
            .map_err(|e| DesktopError::from_model(&e, Some(model_id)))
    }

    /// Starts a real streaming HTTPS download on a background thread with cancellation & SHA-256 verification.
    pub fn start_model_download<P, F>(
        self: &Arc<Self>,
        model_id: &str,
        force: bool,
        on_progress: P,
        on_finished: F,
    ) -> DesktopResult<()>
    where
        P: Fn(ModelDownloadProgressEvent) + Send + Sync + 'static,
        F: FnOnce(ModelDownloadFinishedEvent) + Send + 'static,
    {
        let settings = self.get_settings()?;
        if settings.offline_mode_strict {
            return Err(DesktopError::new(
                "offline_mode_enabled",
                "Sıkı çevrimdışı mod açıkken model indirilemez.",
                Some("settings.offline_mode_strict == true".to_owned()),
                true,
                Some("Ayarlar ekranından çevrimdışı modu kapatıp tekrar deneyin.".to_owned()),
            )
            .with_model_id(model_id));
        }

        let manifest = self
            .registry
            .get(model_id)
            .map_err(|e| DesktopError::from_model(&e, Some(model_id)))?
            .clone();

        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut map = self.active_downloads.lock().map_err(|_| {
                DesktopError::internal(
                    "İndirme kilidi alınamadı.",
                    "active_downloads mutex poisoned",
                )
            })?;
            if map.contains_key(model_id) {
                return Err(DesktopError::conflict(
                    "Bu model şu anda zaten indiriliyor.",
                    format!("download already active for `{model_id}`"),
                )
                .with_model_id(model_id));
            }
            map.insert(model_id.to_owned(), Arc::clone(&cancel_flag));
        }

        let state_arc = Arc::clone(self);
        let storage = self.storage.clone();
        let mid = model_id.to_owned();
        std::thread::spawn(move || {
            let opts = DownloadOptions {
                force,
                https_only: true,
                cancel_flag: Some(cancel_flag),
                ..DownloadOptions::default()
            };
            let last_emit = Mutex::new(Instant::now() - Duration::from_secs(1));
            let res = download_model(
                &manifest,
                &storage,
                &opts,
                |filename, prog: DownloadProgress| {
                    let should_emit = if let Ok(mut t) = last_emit.lock() {
                        if t.elapsed() >= Duration::from_millis(120)
                            || prog.downloaded_bytes >= prog.total_bytes
                        {
                            *t = Instant::now();
                            true
                        } else {
                            false
                        }
                    } else {
                        true
                    };
                    if should_emit {
                        let pct = if prog.total_bytes > 0 {
                            (prog.downloaded_bytes as f64 / prog.total_bytes as f64 * 100.0)
                                .clamp(0.0, 100.0)
                        } else {
                            0.0
                        };
                        on_progress(ModelDownloadProgressEvent {
                            model_id: mid.clone(),
                            filename: filename.to_owned(),
                            downloaded_bytes: prog.downloaded_bytes,
                            total_bytes: prog.total_bytes,
                            percent: pct,
                            speed_bytes_per_sec: None,
                        });
                    }
                },
            );

            if let Ok(mut map) = state_arc.active_downloads.lock() {
                map.remove(&mid);
            }

            let finished = match res {
                Ok(rep) => ModelDownloadFinishedEvent {
                    model_id: mid,
                    success: true,
                    cancelled: false,
                    already_verified: rep.already_verified,
                    total_bytes: rep.total_bytes,
                    error: None,
                },
                Err(err) => {
                    let cancelled =
                        matches!(err, ruhmanga_models::ModelError::DownloadCancelled { .. });
                    ModelDownloadFinishedEvent {
                        model_id: mid.clone(),
                        success: false,
                        cancelled,
                        already_verified: false,
                        total_bytes: 0,
                        error: Some(DesktopError::from_model(&err, Some(&mid))),
                    }
                }
            };
            on_finished(finished);
        });

        Ok(())
    }

    pub fn cancel_model_download(&self, model_id: &str) -> DesktopResult<()> {
        let map = self.active_downloads.lock().map_err(|_| {
            DesktopError::internal(
                "İndirme kilidi alınamadı.",
                "active_downloads mutex poisoned",
            )
        })?;
        if let Some(flag) = map.get(model_id) {
            flag.store(true, Ordering::SeqCst);
            return Ok(());
        }
        Err(DesktopError::not_found(
            "İptal edilecek aktif model indirmesi bulunamadı.",
            format!("no active download for `{model_id}`"),
        )
        .with_model_id(model_id))
    }

    /// Cancels all active model downloads and queued installations.
    pub fn cancel_all_model_downloads(&self) -> DesktopResult<usize> {
        let map = self.active_downloads.lock().map_err(|_| {
            DesktopError::internal(
                "İndirme kilidi alınamadı.",
                "active_downloads mutex poisoned",
            )
        })?;
        let count = map.len();
        for flag in map.values() {
            flag.store(true, Ordering::SeqCst);
        }
        Ok(count)
    }

    /// Computes a deterministic one-click installation plan for required models.
    /// Already verified models are skipped (`will_download = false`).
    pub fn plan_model_install(
        &self,
        source_language: Option<&str>,
        scope: Option<&str>,
        translation_model_id: Option<&str>,
    ) -> DesktopResult<ModelInstallPlan> {
        let settings = self.get_settings()?;
        let effective_lang = source_language
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| settings.source_language.as_str())
            .to_ascii_lowercase();
        let effective_scope = scope
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("current_language")
            .to_ascii_lowercase();
        let tr_model_id = translation_model_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| settings.translation_model_id.clone());

        let mut required_ids: Vec<(String, &'static str, &'static str)> = vec![
            (
                ruhmanga_models::DEFAULT_DETECTOR_MODEL_ID.to_owned(),
                "Metin Algılama",
                "Konuşma balonları ve serbest metin tespiti için zorunlu",
            ),
            (
                ruhmanga_models::DEFAULT_SEGMENTATION_MODEL_ID.to_owned(),
                "Metin Segmentasyonu",
                "Piksel hassasiyetinde maske üretimi için zorunlu",
            ),
            (
                ruhmanga_models::DEFAULT_INPAINTING_MODEL_ID.to_owned(),
                "Görsel Temizleme (LaMa)",
                "Çizim koruyarak metin temizleme için zorunlu",
            ),
            (
                tr_model_id.clone(),
                "Yerel Çeviri (LLM)",
                "Bağlamsal Türkçe çeviri için zorunlu",
            ),
        ];

        let mut add_ocr = |id: &str, cat: &'static str, reason: &'static str| {
            if !required_ids.iter().any(|(existing, _, _)| existing == id) {
                required_ids.push((id.to_owned(), cat, reason));
            }
        };

        if effective_scope == "all_languages" || effective_lang == "auto" {
            add_ocr(
                ruhmanga_models::DEFAULT_ENGLISH_OCR_MODEL_ID,
                "İngilizce OCR",
                "İngilizce manga ve webtoon metin okuması için",
            );
            add_ocr(
                ruhmanga_models::DEFAULT_JAPANESE_OCR_MODEL_ID,
                "Japonca OCR",
                "Japonca dikey/yatay manga metin okuması için",
            );
            add_ocr(
                ruhmanga_models::DEFAULT_KOREAN_OCR_MODEL_ID,
                "Korece OCR",
                "Korece manhwa metin okuması için",
            );
            add_ocr(
                ruhmanga_models::DEFAULT_CHINESE_OCR_MODEL_ID,
                "Çince OCR",
                "Basitleştirilmiş ve Geleneksel Çince manhua metin okuması için",
            );
        } else {
            match effective_lang.as_str() {
                "english" | "en" => add_ocr(
                    ruhmanga_models::DEFAULT_ENGLISH_OCR_MODEL_ID,
                    "İngilizce OCR",
                    "Seçili kaynak dil (İngilizce) için zorunlu",
                ),
                "japanese" | "ja" => add_ocr(
                    ruhmanga_models::DEFAULT_JAPANESE_OCR_MODEL_ID,
                    "Japonca OCR",
                    "Seçili kaynak dil (Japonca) için zorunlu",
                ),
                "korean" | "ko" => add_ocr(
                    ruhmanga_models::DEFAULT_KOREAN_OCR_MODEL_ID,
                    "Korece OCR",
                    "Seçili kaynak dil (Korece) için zorunlu",
                ),
                "chinese" | "chinese_simplified" | "chinese_traditional" | "zh" => add_ocr(
                    ruhmanga_models::DEFAULT_CHINESE_OCR_MODEL_ID,
                    "Çince OCR",
                    "Seçili kaynak dil (Çince) için zorunlu",
                ),
                _ => add_ocr(
                    ruhmanga_models::DEFAULT_ENGLISH_OCR_MODEL_ID,
                    "İngilizce OCR",
                    "Varsayılan Latin OCR modeli",
                ),
            }
        }

        let downloading_ids: Vec<String> = self
            .active_downloads
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();

        let mut items = Vec::with_capacity(required_ids.len());
        let mut missing_count = 0usize;
        let mut corrupted_count = 0usize;
        let mut ready_count = 0usize;
        let mut total_download_bytes = 0u64;
        let mut max_single_download_bytes = 0u64;

        for (model_id, category, reason) in required_ids {
            let Ok(manifest) = self.registry.get(&model_id) else {
                continue;
            };
            let expected = manifest.total_expected_bytes().unwrap_or(0);
            let installed = installed_model_bytes(&self.storage, manifest);
            let is_downloading = downloading_ids.iter().any(|d| d == &model_id);
            let status_enum = self.storage.inspect_status(manifest);
            let (status_str, will_download, force_redownload, dl_bytes) = if is_downloading {
                ("downloading", false, false, 0)
            } else {
                match status_enum {
                    ModelStatus::Verified => {
                        ready_count += 1;
                        ("ready", false, false, 0)
                    }
                    ModelStatus::Corrupted => {
                        corrupted_count += 1;
                        ("corrupted", true, true, expected)
                    }
                    ModelStatus::Downloading => ("downloading", false, false, 0),
                    ModelStatus::NotInstalled
                    | ModelStatus::Installed
                    | ModelStatus::VerificationRequired
                    | ModelStatus::Incompatible
                    | ModelStatus::Unavailable => {
                        missing_count += 1;
                        ("missing", true, false, expected)
                    }
                }
            };
            if will_download {
                total_download_bytes = total_download_bytes.saturating_add(dl_bytes);
                max_single_download_bytes = max_single_download_bytes.max(dl_bytes);
            }
            items.push(ModelInstallPlanItem {
                model_id,
                display_name: manifest.display_name.clone(),
                category: category.to_owned(),
                status: status_str.to_owned(),
                required: true,
                download_bytes: dl_bytes,
                installed_bytes: installed,
                will_download,
                force_redownload,
                reason: reason.to_owned(),
            });
        }

        let estimated_temp_bytes = max_single_download_bytes;
        let available_disk_bytes = available_disk_space_for_path(self.storage.root_dir());
        let safety_reserve: u64 = 512 * 1024 * 1024;
        let has_sufficient_disk_space = match available_disk_bytes {
            Some(free) => {
                total_download_bytes == 0
                    || free
                        >= total_download_bytes
                            .saturating_add(estimated_temp_bytes)
                            .saturating_add(safety_reserve)
            }
            None => true,
        };
        let all_required_ready = missing_count == 0 && corrupted_count == 0;

        Ok(ModelInstallPlan {
            scope: effective_scope,
            source_language: effective_lang,
            translation_model_id: tr_model_id,
            items,
            missing_count,
            corrupted_count,
            ready_count,
            total_download_bytes,
            estimated_temp_bytes,
            available_disk_bytes,
            has_sufficient_disk_space,
            all_required_ready,
        })
    }

    /// Starts a sequential background installation queue for the requested model IDs.
    /// Already verified healthy models are skipped automatically.
    pub fn start_model_install_queue<P, F>(
        self: &Arc<Self>,
        model_ids: Vec<String>,
        force_corrupted: bool,
        on_progress: P,
        on_finished: F,
    ) -> DesktopResult<Vec<String>>
    where
        P: Fn(ModelDownloadProgressEvent) + Send + Sync + 'static,
        F: Fn(ModelDownloadFinishedEvent) + Send + Sync + 'static,
    {
        let settings = self.get_settings()?;
        if settings.offline_mode_strict {
            return Err(DesktopError::new(
                "offline_mode_enabled",
                "Sıkı çevrimdışı mod açıkken modeller indirilemez.",
                Some("settings.offline_mode_strict == true".to_owned()),
                true,
                Some("Ayarlar ekranından çevrimdışı modu kapatıp tekrar deneyin.".to_owned()),
            ));
        }

        let mut queue: Vec<(ModelManifest, bool)> = Vec::new();
        let mut total_needed_bytes = 0u64;
        let mut max_single_bytes = 0u64;

        for raw_id in model_ids {
            let manifest = self
                .registry
                .get(&raw_id)
                .map_err(|e| DesktopError::from_model(&e, Some(&raw_id)))?
                .clone();
            let status = self.storage.inspect_status(&manifest);
            if status == ModelStatus::Verified {
                continue;
            }
            let force = force_corrupted && status == ModelStatus::Corrupted;
            let sz = manifest.total_expected_bytes().unwrap_or(0);
            total_needed_bytes = total_needed_bytes.saturating_add(sz);
            max_single_bytes = max_single_bytes.max(sz);
            if !queue.iter().any(|(m, _)| m.model_id == manifest.model_id) {
                queue.push((manifest, force));
            }
        }

        if queue.is_empty() {
            return Ok(Vec::new());
        }

        if let Some(free) = available_disk_space_for_path(self.storage.root_dir()) {
            let required_free = total_needed_bytes
                .saturating_add(max_single_bytes)
                .saturating_add(512 * 1024 * 1024);
            if free < required_free {
                return Err(DesktopError::new(
                    "insufficient_disk_space",
                    "Seçilen modelleri indirmek ve doğrulamak için yeterli disk alanı yok.",
                    Some(format!("free={free}, required={required_free}")),
                    true,
                    Some(
                        "Depolama Yönetimi ekranından eski önbellekleri temizleyip tekrar deneyin."
                            .to_owned(),
                    ),
                ));
            }
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let queued_ids: Vec<String> = queue.iter().map(|(m, _)| m.model_id.clone()).collect();
        {
            let mut map = self.active_downloads.lock().map_err(|_| {
                DesktopError::internal(
                    "İndirme kilidi alınamadı.",
                    "active_downloads mutex poisoned",
                )
            })?;
            for id in &queued_ids {
                if map.contains_key(id) {
                    return Err(DesktopError::conflict(
                        "Bu modellerden biri şu anda zaten indiriliyor.",
                        format!("download already active for `{id}`"),
                    )
                    .with_model_id(id));
                }
            }
            for id in &queued_ids {
                map.insert(id.clone(), Arc::clone(&cancel_flag));
            }
        }

        let state_arc = Arc::clone(self);
        let storage = self.storage.clone();
        std::thread::spawn(move || {
            for (manifest, force) in queue {
                let mid = manifest.model_id.clone();
                if cancel_flag.load(Ordering::SeqCst) {
                    if let Ok(mut map) = state_arc.active_downloads.lock() {
                        map.remove(&mid);
                    }
                    on_finished(ModelDownloadFinishedEvent {
                        model_id: mid,
                        success: false,
                        cancelled: true,
                        already_verified: false,
                        total_bytes: 0,
                        error: None,
                    });
                    continue;
                }

                let opts = DownloadOptions {
                    force,
                    https_only: true,
                    cancel_flag: Some(Arc::clone(&cancel_flag)),
                    ..DownloadOptions::default()
                };
                let started = Instant::now();
                let last_emit = Mutex::new(Instant::now() - Duration::from_secs(1));
                let res = download_model(
                    &manifest,
                    &storage,
                    &opts,
                    |filename, prog: DownloadProgress| {
                        let should_emit = if let Ok(mut t) = last_emit.lock() {
                            if t.elapsed() >= Duration::from_millis(120)
                                || prog.downloaded_bytes >= prog.total_bytes
                            {
                                *t = Instant::now();
                                true
                            } else {
                                false
                            }
                        } else {
                            true
                        };
                        if should_emit {
                            let pct = if prog.total_bytes > 0 {
                                (prog.downloaded_bytes as f64 / prog.total_bytes as f64 * 100.0)
                                    .clamp(0.0, 100.0)
                            } else {
                                0.0
                            };
                            let elapsed = started.elapsed().as_secs_f64();
                            let speed = if elapsed > 0.25 && prog.downloaded_bytes > 0 {
                                Some(prog.downloaded_bytes as f64 / elapsed)
                            } else {
                                None
                            };
                            on_progress(ModelDownloadProgressEvent {
                                model_id: mid.clone(),
                                filename: filename.to_owned(),
                                downloaded_bytes: prog.downloaded_bytes,
                                total_bytes: prog.total_bytes,
                                percent: pct,
                                speed_bytes_per_sec: speed,
                            });
                        }
                    },
                );

                if let Ok(mut map) = state_arc.active_downloads.lock() {
                    map.remove(&mid);
                }

                let finished = match res {
                    Ok(rep) => ModelDownloadFinishedEvent {
                        model_id: mid,
                        success: true,
                        cancelled: false,
                        already_verified: rep.already_verified,
                        total_bytes: rep.total_bytes,
                        error: None,
                    },
                    Err(err) => {
                        let cancelled =
                            matches!(err, ruhmanga_models::ModelError::DownloadCancelled { .. });
                        ModelDownloadFinishedEvent {
                            model_id: mid.clone(),
                            success: false,
                            cancelled,
                            already_verified: false,
                            total_bytes: 0,
                            error: Some(DesktopError::from_model(&err, Some(&mid))),
                        }
                    }
                };
                on_finished(finished);
            }
        });

        Ok(queued_ids)
    }

    /// Safely removes an installed model ONLY if no active job or download is using it!
    pub fn remove_model(&self, model_id: &str) -> DesktopResult<()> {
        let manifest = self
            .registry
            .get(model_id)
            .map_err(|e| DesktopError::from_model(&e, Some(model_id)))?;

        if self.has_active_job() {
            return Err(DesktopError::conflict(
                "Aktif bir çeviri işlemi çalışırken modeller silinemez.",
                format!("active job present while attempting to remove model `{model_id}`"),
            )
            .with_model_id(model_id));
        }

        if let Ok(map) = self.active_downloads.lock()
            && map.contains_key(model_id)
        {
            return Err(DesktopError::conflict(
                "İndirilmekte olan model silinemez. Önce indirmeyi iptal edin.",
                format!("download active for `{model_id}`"),
            )
            .with_model_id(model_id));
        }

        self.storage
            .remove_model(manifest)
            .map_err(|e| DesktopError::from_model(&e, Some(model_id)))
    }

    pub fn model_storage_usage(&self) -> ModelStorageUsage {
        let mut total_installed_bytes = 0u64;
        let mut verified_count = 0usize;
        let mut installed_or_partial_count = 0usize;

        for manifest in self.registry.list() {
            let status = self.storage.inspect_status(manifest);
            if status == ModelStatus::Verified {
                verified_count += 1;
            }
            let bytes = self.installed_bytes_for_manifest(manifest);
            if bytes > 0 {
                installed_or_partial_count += 1;
                total_installed_bytes = total_installed_bytes.saturating_add(bytes);
            }
        }

        ModelStorageUsage {
            models_dir: self.paths.models_dir.clone(),
            total_installed_bytes,
            verified_count,
            installed_or_partial_count,
            total_registered_count: self.registry.list().len(),
        }
    }

    // -----------------------------------------------------------------------
    // Storage Management (Task 018 — read-only inspection + safe regenerable cleanup)
    // -----------------------------------------------------------------------

    /// Inspects per-category local disk usage without deleting or mutating any user data.
    pub fn storage_report(&self) -> DesktopStorageReport {
        let usage = self.model_storage_usage();
        let jobs_bytes = directory_size_bytes(&self.paths.jobs_dir);
        let pipeline_cache_bytes =
            PipelineStageCache::new(self.paths.cache_dir.clone()).total_size_bytes();
        let preview_stats = self.preview.disk_stats();
        let db_path = self.memory.database().db_path().to_path_buf();
        let database_bytes = file_with_sidecars_size(&db_path);
        let free_disk_bytes = available_disk_space_for_path(&self.paths.app_data_dir);
        let low_disk_warning =
            free_disk_bytes.is_some_and(|free| free < MIN_FREE_DISK_RESERVE_BYTES);

        DesktopStorageReport {
            models_bytes: usage.total_installed_bytes,
            jobs_bytes,
            pipeline_cache_bytes,
            previews_bytes: preview_stats.total_bytes,
            previews_file_count: preview_stats.file_count,
            unreferenced_preview_files: preview_stats.unreferenced_file_count,
            unreferenced_preview_bytes: preview_stats.unreferenced_bytes,
            database_bytes,
            free_disk_bytes,
            min_free_disk_reserve_bytes: MIN_FREE_DISK_RESERVE_BYTES,
            low_disk_warning,
            preview_cache_max_files: PREVIEW_CACHE_MAX_FILES,
            preview_cache_max_bytes: PREVIEW_CACHE_MAX_BYTES,
            pipeline_cache_max_bytes: DEFAULT_STAGE_CACHE_MAX_BYTES,
        }
    }

    /// Removes ONLY regenerable preview PNGs from previous sessions that are not referenced by
    /// the active UI session. User jobs/outputs/sources/database/models are never touched.
    pub fn clear_unreferenced_preview_cache(&self) -> PreviewCacheClearReport {
        let report = self.preview.remove_unreferenced_previews();
        PreviewCacheClearReport {
            removed_files: report.removed_files,
            freed_bytes: report.freed_bytes,
        }
    }

    /// Clears regenerable pipeline **stage cache** entries (`data/cache/pipeline/<stage>/<key>`).
    /// Refused while any AI job/batch is active so running work is never disrupted.
    pub fn clear_pipeline_stage_cache(&self) -> DesktopResult<StageCacheClearReport> {
        if self.has_any_active_work() {
            return Err(DesktopError::conflict(
                "Aktif bir işlem sürerken aşama önbelleği temizlenemez.",
                "stage cache clear rejected: active job or batch in progress",
            ));
        }
        let root = &self.paths.cache_dir;
        let mut removed_entries = 0usize;
        let mut freed_bytes = 0u64;
        let Ok(children) = fs::read_dir(root) else {
            return Ok(StageCacheClearReport {
                removed_entries,
                freed_bytes,
            });
        };
        // Only recognized pipeline stage directories are eligible for removal.
        let cacheable_stage_dirs = [
            "validate_input",
            "detect",
            "segment",
            "recognize",
            "translate",
            "clean",
            "typeset",
            "validate_output",
            "finalize",
        ];
        for child in children.flatten() {
            let path = child.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !cacheable_stage_dirs.contains(&name) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let entry_path = entry.path();
                let Ok(entry_meta) = fs::symlink_metadata(&entry_path) else {
                    continue;
                };
                if !entry_meta.file_type().is_dir() || !entry_path.join("entry.json").is_file() {
                    continue;
                }
                let size = directory_size_bytes(&entry_path);
                if fs::remove_dir_all(&entry_path).is_ok() {
                    removed_entries += 1;
                    freed_bytes = freed_bytes.saturating_add(size);
                }
            }
        }
        info!(
            removed_entries,
            freed_bytes, "cleared regenerable pipeline stage cache entries"
        );
        Ok(StageCacheClearReport {
            removed_entries,
            freed_bytes,
        })
    }

    // -----------------------------------------------------------------------
    // Font Management (Real FontManager + Real Cosmic-Text Turkish Preview!)
    // -----------------------------------------------------------------------

    pub fn list_fonts(
        &self,
        include_system_fonts: Option<bool>,
    ) -> DesktopResult<Vec<FontDescriptor>> {
        let include_sys = match include_system_fonts {
            Some(v) => v,
            None => self.get_settings()?.include_system_fonts,
        };
        let fm = FontManager::initialize(None, include_sys)
            .map_err(|e| DesktopError::internal("Yazı tipleri yüklenemedi.", e.to_string()))?;
        Ok(fm.list_fonts().into_iter().cloned().collect())
    }

    pub fn inspect_font(&self, family: &str) -> DesktopResult<Vec<FontDescriptor>> {
        let include_sys = self.get_settings()?.include_system_fonts;
        let fm = FontManager::initialize(None, include_sys)
            .map_err(|e| DesktopError::internal("Yazı tipi denetlenemedi.", e.to_string()))?;
        let matches: Vec<FontDescriptor> = fm.inspect_family(family).into_iter().cloned().collect();
        if matches.is_empty() {
            return Err(DesktopError::not_found(
                format!("`{family}` yazı tipi ailesi bulunamadı."),
                format!("font family `{family}` not found"),
            ));
        }
        Ok(matches)
    }

    pub fn import_font(&self, source_path: &Path) -> DesktopResult<FontDescriptor> {
        let target_override = if self.paths.shared_with_cli {
            None
        } else {
            self.paths.user_fonts_dir.as_deref()
        };
        FontManager::import_font_file(source_path, target_override).map_err(|e| {
            DesktopError::invalid_input(
                "Yazı tipi dosyası içe aktarılamadı (.ttf / .otf / .ttc gereklidir).",
                e.to_string(),
            )
        })
    }

    pub fn check_font_coverage(&self, family: &str) -> DesktopResult<FontCoverageReport> {
        let faces = self.inspect_font(family)?;
        faces.into_iter().next().map(|f| f.coverage).ok_or_else(|| {
            DesktopError::not_found(
                "Yazı tipi kapsamı bulunamadı.",
                format!("family `{family}`"),
            )
        })
    }

    /// Renders REAL Turkish sample text using `cosmic-text` + `SwashCache` + `tiny-skia`
    /// onto a PNG served by `PreviewService` — NEVER CSS-faked!
    pub fn render_font_preview(
        &self,
        family: &str,
        sample_text: Option<&str>,
        style_preset: Option<StylePreset>,
    ) -> DesktopResult<FontPreviewOutput> {
        let text = sample_text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("İstanbul'da Şafak! ÇĞİÖŞÜ çğıöşü — Hızlı mı, değil mi?");
        if text.chars().count() > 280 {
            return Err(DesktopError::invalid_input(
                "Önizleme metni en fazla 280 karakter olabilir.",
                "sample_text exceeded 280 chars",
            ));
        }

        let include_sys = self.get_settings()?.include_system_fonts;
        let mut fm = FontManager::initialize(None, include_sys).map_err(|e| {
            DesktopError::internal("Yazı tipi motoru başlatılamadı.", e.to_string())
        })?;
        let missing_chars = fm.missing_chars_for_family(family, text);
        let style = TextStyle::for_preset(style_preset.unwrap_or(StylePreset::Dialogue));
        let font_sel = fm
            .resolve_font_for_region(
                Some(family),
                FontRole::Dialogue,
                style.font_weight,
                style.font_slant,
                text,
            )
            .map_err(|e| DesktopError::internal("Yazı tipi çözümlenemedi.", e.to_string()))?;

        let canvas_w = 680u32;
        let canvas_h = 220u32;
        let bounds = TsRect {
            x0: 28,
            y0: 24,
            x1: canvas_w - 28,
            y1: canvas_h - 24,
        };
        let safe_area = SafeTextArea {
            bounds,
            shape: LayoutShape::Rectangle { rect: bounds },
            padding_px: 12,
            is_heuristic: false,
            source_kind: "font_preview".to_owned(),
        };
        let policy = FontSizePolicy {
            min_font_size_px: 14.0,
            max_font_size_px: 42.0,
            ..FontSizePolicy::default()
        };

        let layout = fit_text_layout(
            &mut fm,
            text,
            &font_sel,
            &style,
            &safe_area,
            LayoutMode::Balanced,
            &policy,
            None,
        )
        .map_err(|e| {
            DesktopError::internal("Türkçe metin yerleşimi hesaplanamadı.", e.to_string())
        })?;

        let rendered = render_text_layer(
            &mut fm,
            &layout,
            &font_sel,
            &style,
            [20, 22, 28],
            canvas_w,
            canvas_h,
        )
        .map_err(|e| {
            DesktopError::internal("Türkçe yazı tipi görseli oluşturulamadı.", e.to_string())
        })?;

        let mut canvas = create_font_preview_canvas(canvas_w, canvas_h)?;
        composite_text_layer_onto_canvas(&mut canvas, &rendered, None).map_err(|e| {
            DesktopError::internal("Önizleme katmanı birleştirilemedi.", e.to_string())
        })?;

        let seed = format!("{family}:{}:{text}:{style_preset:?}", font_sel.family);
        let preview = self
            .preview
            .register_buffer_preview("font", &seed, &canvas)?;

        Ok(FontPreviewOutput {
            requested_family: family.to_owned(),
            resolved_family: font_sel.family,
            fallback_used: font_sel.fallback_used,
            fallback_reason: font_sel.fallback_reason,
            missing_chars,
            preview,
        })
    }

    // -----------------------------------------------------------------------
    // Hardware Telemetry, Worker Supervision & Diagnostics
    // -----------------------------------------------------------------------

    pub fn hardware_info(&self) -> DesktopResult<(ExtendedHardwareInfo, HardwareRecommendation)> {
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        Ok((
            ctrl.hardware_info().clone(),
            ctrl.hardware_recommendation().clone(),
        ))
    }

    pub fn telemetry_sample(&self, force_gpu_refresh: bool) -> DesktopResult<TelemetrySample> {
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        Ok(ctrl.telemetry_sample(force_gpu_refresh))
    }

    pub fn resource_status(&self) -> DesktopResult<PerformanceDiagnosticsSnapshot> {
        let active_id = self.active_job_id();
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        Ok(ctrl.diagnostics_snapshot(active_id, None))
    }

    pub fn worker_status(&self) -> DesktopResult<WorkerSupervisorSnapshot> {
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        Ok(ctrl.worker_status())
    }

    pub fn loaded_models(&self) -> DesktopResult<LifecycleStatistics> {
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        Ok(ctrl.loaded_models())
    }

    pub fn memory_pressure(&self) -> DesktopResult<MemoryPressureLevel> {
        let ctrl = self.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        Ok(ctrl.memory_pressure())
    }

    pub fn runtime_status(&self) -> DesktopResult<RuntimeStatusSummary> {
        let ort_cfg = RuntimeConfig::discover();
        let ort_path = resolve_runtime_library_path(&ort_cfg).ok();
        let worker_path = resolve_vision_worker_executable(None);
        let llama_path = discover_llama_server_executable(None);
        let (hw, rec) = self.hardware_info()?;
        Ok(RuntimeStatusSummary {
            onnx_runtime_found: ort_path.is_some(),
            onnx_runtime_path: ort_path,
            vision_worker_found: worker_path.is_some(),
            vision_worker_path: worker_path,
            llama_server_found: llama_path.is_some(),
            llama_server_path: llama_path,
            cuda_driver_detected: hw.cuda_readiness.gpu_detected,
            cuda_runtime_detected: hw.cuda_readiness.cuda_backend_available,
            cuda_cudnn9_detected: hw.cuda_readiness.cudnn9_available,
            onnx_loaded_in_main_process: ruhmanga_inference::current_runtime().is_some(),
            recommended_vision_device: rec.recommended_vision_device,
            recommended_translation_device: rec.recommended_translation_device,
            effective_profile: format!("{:?}", rec.effective_profile),
        })
    }

    /// Runs a real isolated vision-worker CUDA readiness & handshake test without loading
    /// ONNX Runtime into the main desktop UI process, then releases worker resources cleanly.
    pub fn test_gpu_acceleration(&self) -> DesktopResult<GpuAccelerationTestReport> {
        let started = Instant::now();
        let rt = self.runtime_status()?;
        let (hw, _rec) = self.hardware_info()?;
        let gpu_name = hw.system.gpus.first().map(|g| g.model.clone());

        let mut cfg = ruhmanga_pipeline::WorkerSupervisorConfig::for_models_root(
            self.paths.models_dir.clone(),
        );
        if let Some(ref wp) = rt.vision_worker_path {
            cfg.explicit_worker_executable = Some(wp.clone());
        }
        if let Some(ref op) = rt.onnx_runtime_path {
            cfg.runtime_library_path = Some(op.clone());
        }
        let sup = ruhmanga_pipeline::WorkerSupervisor::new(
            cfg,
            ruhmanga_resources::ResourceEventQueue::new(32),
        );

        match sup.ensure_started() {
            Ok(hs) => {
                let job_object_active = sup.snapshot().job_object_active;
                let _ = sup.shutdown();
                let vision_cuda =
                    rt.cuda_driver_detected && hs.cuda_provider_compiled && hs.cudnn9_detected;
                let effective_vision_provider = if vision_cuda {
                    "CUDAExecutionProvider (device 0)".to_owned()
                } else {
                    "CPUExecutionProvider".to_owned()
                };
                let translation_cuda_ready = rt.cuda_driver_detected && rt.llama_server_found;
                let success = vision_cuda && translation_cuda_ready;
                let ort_ver_display = hs.onnxruntime_version.as_deref().unwrap_or("bilinmiyor");
                let summary = if success {
                    format!(
                        "CUDA doğrulandı — Görsel ({effective_vision_provider}, ONNX {ort_ver_display}, cuDNN 9 aktif) ve Çeviri (llama.cpp CUDA) hazır."
                    )
                } else if !rt.cuda_driver_detected {
                    "NVIDIA CUDA uyumlu GPU algılanmadı; sistem kontrollü CPU modunda çalışır."
                        .to_owned()
                } else if !hs.cudnn9_detected {
                    "NVIDIA GPU algılandı ancak cuDNN 9 (cudnn64_9.dll) eksik; görsel modeller CPU, çeviri CUDA kullanır."
                        .to_owned()
                } else {
                    "Görsel CUDA hazır ancak yerel llama-server.exe bulunamadı.".to_owned()
                };
                let suggested_action = if success {
                    None
                } else if !hs.cudnn9_detected && rt.cuda_driver_detected {
                    Some(
                        "Resmi NVIDIA cuDNN 9 (CUDA 13) DLL dosyalarını uygulamanın runtime klasörüne yerleştirin."
                            .to_owned(),
                    )
                } else {
                    Some(
                        "Sorun Giderme ekranından çalışma zamanı dosyalarını kontrol edin."
                            .to_owned(),
                    )
                };
                Ok(GpuAccelerationTestReport {
                    success,
                    gpu_name,
                    onnx_runtime_version: hs.onnxruntime_version,
                    cudnn9_available: hs.cudnn9_detected,
                    worker_pid: Some(hs.worker_pid),
                    job_object_active,
                    effective_vision_provider,
                    translation_cuda_ready,
                    duration_ms: started.elapsed().as_secs_f64() * 1000.0,
                    summary,
                    suggested_action,
                })
            }
            Err(err) => Ok(GpuAccelerationTestReport {
                success: false,
                gpu_name,
                onnx_runtime_version: None,
                cudnn9_available: rt.cuda_cudnn9_detected,
                worker_pid: None,
                job_object_active: false,
                effective_vision_provider: "Başlatılamadı".to_owned(),
                translation_cuda_ready: rt.cuda_driver_detected && rt.llama_server_found,
                duration_ms: started.elapsed().as_secs_f64() * 1000.0,
                summary: format!("GPU hızlandırması başlatılamadı: {err}"),
                suggested_action: Some(
                    "ruhmanga-vision-worker.exe ve onnxruntime.dll dosyalarının mevcut olduğunu doğrulayın."
                        .to_owned(),
                ),
            }),
        }
    }

    pub fn startup_status(&self) -> DesktopResult<StartupStatus> {
        let rt = self.runtime_status()?;
        let usage = self.model_storage_usage();
        let fonts = self.list_fonts(None).unwrap_or_default();
        let turkish_fonts_ready_count = fonts
            .iter()
            .filter(|f| f.coverage.turkish_core_complete)
            .count();
        let jobs = self.list_jobs().unwrap_or_default();
        let interrupted_jobs_count = jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status,
                    JobStatus::Paused | JobStatus::Interrupted | JobStatus::PartiallyCompleted
                )
            })
            .count();
        let interrupted_batches_count = self
            .batch
            .list_interrupted_batches()
            .map(|v| v.len())
            .unwrap_or(0);
        let (settings_recovered, settings_recovery_warning) = self
            .settings_recovery
            .lock()
            .map(|g| g.clone())
            .unwrap_or((false, None));

        let mut checks = Vec::new();
        checks.push(DiagnosticCheckItem {
            id: "vision_worker".to_owned(),
            category: "Çalışma Zamanı".to_owned(),
            title: "Yalıtılmış Vision Worker İkili Dosyası".to_owned(),
            status: if rt.vision_worker_found {
                "ok"
            } else {
                "error"
            }
            .to_owned(),
            detail: rt.vision_worker_path.as_ref().map_or_else(
                || "ruhmanga-vision-worker.exe bulunamadı.".to_owned(),
                |p| format!("Hazır: {}", p.display()),
            ),
            action_label: if rt.vision_worker_found {
                None
            } else {
                Some("Sorun Giderme".to_owned())
            },
            action_target: Some("diagnostics".to_owned()),
        });

        checks.push(DiagnosticCheckItem {
            id: "onnx_runtime".to_owned(),
            category: "Çalışma Zamanı".to_owned(),
            title: "ONNX Runtime (CPU / CUDA)".to_owned(),
            status: if rt.onnx_runtime_found {
                if rt.cuda_cudnn9_detected {
                    "ok"
                } else {
                    "warning"
                }
            } else {
                "error"
            }
            .to_owned(),
            detail: match (&rt.onnx_runtime_path, rt.cuda_cudnn9_detected) {
                (Some(p), true) => format!("ONNX Runtime ve cuDNN 9 hazır ({}).", p.display()),
                (Some(p), false) => format!(
                    "ONNX Runtime CPU hazır ({}); sistemde cudnn64_9.dll eksik olduğu için vision modelleri kontrollü CPU modunda çalışır.",
                    p.display()
                ),
                (None, _) => "onnxruntime.dll bulunamadı.".to_owned(),
            },
            action_label: Some("Performans".to_owned()),
            action_target: Some("performance".to_owned()),
        });

        checks.push(DiagnosticCheckItem {
            id: "llama_server".to_owned(),
            category: "Çalışma Zamanı".to_owned(),
            title: "Yerel Çeviri Motoru (llama-server)".to_owned(),
            status: if rt.llama_server_found { "ok" } else { "error" }.to_owned(),
            detail: rt.llama_server_path.as_ref().map_or_else(
                || "llama-server.exe yerel runtime klasöründe bulunamadı.".to_owned(),
                |p| {
                    format!(
                        "Hazır ({}): {}",
                        rt.recommended_translation_device,
                        p.display()
                    )
                },
            ),
            action_label: Some("Sorun Giderme".to_owned()),
            action_target: Some("diagnostics".to_owned()),
        });

        checks.push(DiagnosticCheckItem {
            id: "models_ready".to_owned(),
            category: "Modeller".to_owned(),
            title: "Doğrulanmış Yapay Zekâ Modelleri".to_owned(),
            status: if usage.verified_count >= 4 {
                "ok"
            } else if usage.verified_count > 0 {
                "warning"
            } else {
                "error"
            }
            .to_owned(),
            detail: format!(
                "{} / {} model SHA-256 doğrulamalı ve çevrimdışı kullanıma hazır.",
                usage.verified_count, usage.total_registered_count
            ),
            action_label: Some("Model Merkezini Aç".to_owned()),
            action_target: Some("models".to_owned()),
        });

        checks.push(DiagnosticCheckItem {
            id: "turkish_fonts".to_owned(),
            category: "Tipografi".to_owned(),
            title: "Türkçe Yazı Tipi Desteği".to_owned(),
            status: if turkish_fonts_ready_count > 0 {
                "ok"
            } else {
                "error"
            }
            .to_owned(),
            detail: format!(
                "{turkish_fonts_ready_count} yazı tipi tüm Türkçe karakterleri (ÇĞİÖŞÜ çğıöşü) eksiksiz destekliyor."
            ),
            action_label: Some("Font Kütüphanesini Aç".to_owned()),
            action_target: Some("fonts".to_owned()),
        });

        if interrupted_jobs_count > 0 {
            checks.push(DiagnosticCheckItem {
                id: "interrupted_jobs".to_owned(),
                category: "Kurtarma".to_owned(),
                title: "Yarım Kalan İşlemler".to_owned(),
                status: "warning".to_owned(),
                detail: format!(
                    "{interrupted_jobs_count} yarım kalmış veya duraklatılmış işlem kontrol noktasından devam ettirilebilir."
                ),
                action_label: Some("İşlem Geçmişini Aç".to_owned()),
                action_target: Some("history".to_owned()),
            });
        }

        if interrupted_batches_count > 0 {
            checks.push(DiagnosticCheckItem {
                id: "interrupted_batches".to_owned(),
                category: "Kurtarma".to_owned(),
                title: "Yarım Kalan Toplu İşlemler".to_owned(),
                status: "warning".to_owned(),
                detail: format!(
                    "{interrupted_batches_count} yarım kalmış veya duraklatılmış toplu işlem SQLite kuyruğundan devam ettirilebilir."
                ),
                action_label: Some("Toplu İşlemleri Aç".to_owned()),
                action_target: Some("batch".to_owned()),
            });
        }

        if settings_recovered {
            checks.push(DiagnosticCheckItem {
                id: "settings_recovery".to_owned(),
                category: "Ayarlar".to_owned(),
                title: "Ayar Dosyası Kurtarıldı".to_owned(),
                status: "warning".to_owned(),
                detail: settings_recovery_warning
                    .clone()
                    .unwrap_or_else(|| "Bozuk ayar dosyası varsayılanlara döndürüldü.".to_owned()),
                action_label: Some("Ayarları Aç".to_owned()),
                action_target: Some("settings".to_owned()),
            });
        }

        let ready_for_offline_translation = rt.vision_worker_found
            && rt.onnx_runtime_found
            && rt.llama_server_found
            && usage.verified_count >= 4
            && turkish_fonts_ready_count > 0;

        Ok(StartupStatus {
            ready_for_offline_translation,
            settings_recovered,
            settings_recovery_warning,
            vision_worker_available: rt.vision_worker_found,
            vision_worker_path: rt.vision_worker_path,
            onnx_runtime_available: rt.onnx_runtime_found,
            onnx_runtime_path: rt.onnx_runtime_path,
            llama_server_available: rt.llama_server_found,
            llama_server_path: rt.llama_server_path,
            cuda_driver_detected: rt.cuda_driver_detected,
            cuda_cudnn9_detected: rt.cuda_cudnn9_detected,
            verified_models_count: usage.verified_count,
            total_registered_models: usage.total_registered_count,
            turkish_fonts_ready_count,
            interrupted_jobs_count,
            interrupted_batches_count,
            checks,
        })
    }

    pub fn diagnostics_bundle(&self) -> DesktopResult<DesktopDiagnosticsBundle> {
        let startup = self.startup_status()?;
        let runtime = self.runtime_status()?;
        let worker = self.worker_status()?;
        let (hardware, _) = self.hardware_info()?;
        let telemetry = self.telemetry_sample(false)?;
        let resource_snapshot = self.resource_status()?;
        let model_storage = self.model_storage_usage();
        let jobs = self.list_jobs().unwrap_or_default();
        let interrupted_jobs = jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status,
                    JobStatus::Paused | JobStatus::Interrupted | JobStatus::PartiallyCompleted
                )
            })
            .count();

        Ok(DesktopDiagnosticsBundle {
            generated_unix_ms: ruhmanga_resources::current_unix_ms(),
            app: self.app_info(),
            checks: startup.checks.clone(),
            startup,
            runtime,
            worker,
            hardware,
            telemetry,
            resource_snapshot,
            model_storage,
            total_jobs: jobs.len(),
            interrupted_jobs,
            active_job_id: self.active_job_id(),
        })
    }

    /// Exports a secret-redacted JSON diagnostics bundle to `destination`.
    pub fn export_diagnostics_report(&self, destination: &Path) -> DesktopResult<PathBuf> {
        let bundle = self.diagnostics_bundle()?;
        let raw = serde_json::to_string_pretty(&bundle).map_err(|e| {
            DesktopError::internal("Tanılama raporu serileştirilemedi.", e.to_string())
        })?;
        let redacted = redact_secrets(&raw);
        if let Some(parent) = destination.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| {
                DesktopError::internal("Rapor klasörü oluşturulamadı.", e.to_string())
            })?;
        }
        write_bytes_atomically(destination, redacted.as_bytes())
            .map_err(|e| DesktopError::from_pipeline(&e))?;
        Ok(destination.to_path_buf())
    }

    /// Gracefully stops active jobs/downloads, shuts down isolated vision worker & `llama-server`,
    /// Pauses any active batch/job cleanly at a safe boundary and shuts down workers.
    pub fn pause_and_shutdown_application(&self) -> DesktopResult<ShutdownReport> {
        let started = Instant::now();
        self.shutting_down.store(true, Ordering::SeqCst);

        let mut paused_count = 0usize;
        if let Ok(guard) = self.active_job.lock()
            && let Some(ref rec) = *guard
        {
            rec.cancel_token.request_pause();
            paused_count += 1;
        }
        if let Some(bid) = self.active_batch_id() {
            let _ = self.batch.pause_batch(&bid);
            paused_count += 1;
        }

        let mut cancelled_downloads = 0usize;
        if let Ok(map) = self.active_downloads.lock() {
            for flag in map.values() {
                flag.store(true, Ordering::SeqCst);
                cancelled_downloads += 1;
            }
        }

        if paused_count > 0 {
            let deadline = Instant::now() + Duration::from_secs(4);
            while self.has_any_active_work() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        let worker_stopped = if let Ok(ctrl) = self.controller.lock() {
            ctrl.shutdown().is_ok()
        } else {
            false
        };

        Ok(ShutdownReport {
            cancelled_active_jobs: paused_count,
            cancelled_downloads,
            worker_stopped,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    /// ensuring ZERO orphan worker processes remain on exit!
    pub fn shutdown_application(&self) -> DesktopResult<ShutdownReport> {
        let started = Instant::now();
        self.shutting_down.store(true, Ordering::SeqCst);

        let mut cancelled_active_jobs = 0usize;
        if let Ok(guard) = self.active_job.lock()
            && let Some(ref rec) = *guard
        {
            rec.cancel_token.request_cancel();
            cancelled_active_jobs += 1;
        }
        if let Some(bid) = self.active_batch_id() {
            let _ = self.batch.cancel_batch(&bid);
            cancelled_active_jobs += 1;
        }

        let mut cancelled_downloads = 0usize;
        if let Ok(map) = self.active_downloads.lock() {
            for flag in map.values() {
                flag.store(true, Ordering::SeqCst);
                cancelled_downloads += 1;
            }
        }

        // Wait briefly for cooperative active job/batch shutdown (bounded to avoid freezing exit).
        if cancelled_active_jobs > 0 {
            let deadline = Instant::now() + Duration::from_secs(3);
            while self.has_any_active_work() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        let worker_stopped = if let Ok(ctrl) = self.controller.lock() {
            ctrl.shutdown().is_ok()
        } else {
            false
        };

        info!(
            cancelled_active_jobs,
            cancelled_downloads,
            worker_stopped,
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            "desktop application backend shutdown complete"
        );

        Ok(ShutdownReport {
            cancelled_active_jobs,
            cancelled_downloads,
            worker_stopped,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    // -----------------------------------------------------------------------
    // Internal helpers
    // -----------------------------------------------------------------------

    fn build_model_entry(
        &self,
        manifest: &ModelManifest,
        loaded_ids: &[String],
        downloading_ids: &[String],
    ) -> DesktopModelEntry {
        let status = self.storage.inspect_status(manifest);
        let total_size_bytes = manifest.total_expected_bytes().unwrap_or(0);
        let installed_bytes = self.installed_bytes_for_manifest(manifest);
        let primary_filename = manifest
            .primary_file()
            .map_or_else(|_| String::new(), |f| f.filename.clone());
        let local_dir = self
            .storage
            .model_dir(&manifest.model_id)
            .unwrap_or_else(|_| self.paths.models_dir.join(&manifest.model_id));

        DesktopModelEntry {
            model_id: manifest.model_id.clone(),
            display_name: manifest.display_name.clone(),
            kind: format!("{:?}", manifest.model_kind),
            precision: format!("{:?}", manifest.precision),
            format: format!("{:?}", manifest.model_format),
            revision: manifest.revision.clone(),
            license: manifest.license.clone(),
            total_size_bytes,
            installed_bytes,
            status,
            downloading: downloading_ids.iter().any(|id| id == &manifest.model_id),
            active_in_worker: loaded_ids.iter().any(|id| id == &manifest.model_id),
            file_count: manifest.files.len(),
            primary_filename,
            source_repo: manifest.source_repository.clone(),
            local_dir,
            manifest: manifest.clone(),
        }
    }

    fn installed_bytes_for_manifest(&self, manifest: &ModelManifest) -> u64 {
        let mut sum = 0u64;
        for f in &manifest.files {
            if let Ok(path) = self
                .storage
                .resolve_file_path(&manifest.model_id, &f.filename)
                && let Ok(meta) = fs::metadata(path)
            {
                sum = sum.saturating_add(meta.len());
            }
        }
        sum
    }

    fn build_job_finished_event(
        &self,
        job_id: &str,
        outcome: ruhmanga_pipeline::PipelineResultError<PipelineResult>,
    ) -> JobFinishedEvent {
        match outcome {
            Ok(result) => {
                let output_preview = result.output.path.as_deref().and_then(|p| {
                    if p.is_file() {
                        self.preview
                            .register_image_file_preview(p, DEFAULT_PREVIEW_MAX_EDGE, "jobout")
                            .ok()
                    } else {
                        None
                    }
                });
                JobFinishedEvent {
                    job_id: job_id.to_owned(),
                    status: result.status,
                    result: Some(result),
                    output_preview,
                    error: None,
                }
            }
            Err(err) => {
                let status = match err.code {
                    ruhmanga_pipeline::PipelineErrorCode::Interrupted => JobStatus::Paused,
                    ruhmanga_pipeline::PipelineErrorCode::Cancelled => JobStatus::Cancelled,
                    ruhmanga_pipeline::PipelineErrorCode::SourceMismatch
                    | ruhmanga_pipeline::PipelineErrorCode::MissingModel
                    | ruhmanga_pipeline::PipelineErrorCode::RuntimeUnavailable => {
                        JobStatus::Blocked
                    }
                    _ => JobStatus::Failed,
                };
                JobFinishedEvent {
                    job_id: job_id.to_owned(),
                    status,
                    result: None,
                    output_preview: None,
                    error: Some(DesktopError::from_pipeline(&err)),
                }
            }
        }
    }
}

/// Converts a `PipelineEventKind` into a clean Turkish status string for logging/fallback.
#[must_use]
pub const fn event_kind_label(kind: PipelineEventKind) -> &'static str {
    match kind {
        PipelineEventKind::JobCreated => "İşlem oluşturuldu",
        PipelineEventKind::PreflightStarted => "Ön kontroller başlatıldı",
        PipelineEventKind::PreflightCompleted => "Ön kontroller tamamlandı",
        PipelineEventKind::JobStarted => "İşlem başladı",
        PipelineEventKind::StageStarted => "Aşama başladı",
        PipelineEventKind::StageProgress => "Aşama ilerliyor",
        PipelineEventKind::RegionStarted => "Bölge işleniyor",
        PipelineEventKind::RegionCompleted => "Bölge tamamlandı",
        PipelineEventKind::TileCompleted => "Karo tamamlandı",
        PipelineEventKind::StageCompleted => "Aşama tamamlandı",
        PipelineEventKind::StageCacheHit => "Önbellekten kullanıldı",
        PipelineEventKind::StageInvalidated => "Aşama geçersiz kılındı",
        PipelineEventKind::Warning => "Uyarı",
        PipelineEventKind::RetryScheduled => "Yeniden deneme planlandı",
        PipelineEventKind::ModelLoading => "Model yükleniyor",
        PipelineEventKind::ModelLoaded => "Model yüklendi",
        PipelineEventKind::ModelUnloaded => "Model bellekten bırakıldı",
        PipelineEventKind::DeviceFallback => "Cihaz geri dönüşü (CPU)",
        PipelineEventKind::CheckpointSaved => "Kontrol noktası kaydedildi",
        PipelineEventKind::JobPauseRequested => "Duraklatma istendi",
        PipelineEventKind::JobPaused => "İşlem duraklatıldı",
        PipelineEventKind::JobResumed => "İşlem devam ediyor",
        PipelineEventKind::JobCancelRequested => "İptal istendi",
        PipelineEventKind::JobCancelled => "İşlem iptal edildi",
        PipelineEventKind::JobInterrupted => "İşlem kesintiye uğradı",
        PipelineEventKind::JobCompleted => "İşlem tamamlandı",
        PipelineEventKind::JobFailed => "İşlem başarısız oldu",
    }
}

fn infer_format_from_ext(path: &Path) -> DesktopOutputFormat {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("webp") => DesktopOutputFormat::WebpLossless,
        Some("jpg" | "jpeg") => DesktopOutputFormat::Jpeg,
        _ => DesktopOutputFormat::Png,
    }
}

/// Recursively computes total regular-file bytes under `dir` (skips symlinks/junctions).
fn dir_size_no_symlink(dir: &Path) -> u64 {
    directory_size_bytes(dir)
}

/// Computes total installed bytes on disk for a registered model manifest.
fn installed_model_bytes(storage: &ModelStorage, manifest: &ModelManifest) -> u64 {
    manifest
        .files
        .iter()
        .filter_map(|f| {
            storage
                .resolve_file_path(&manifest.model_id, &f.filename)
                .ok()
        })
        .filter_map(|p| fs::metadata(p).ok())
        .map(|m| m.len())
        .sum()
}

/// Recursively computes total regular-file bytes under `dir` (skips symlinks/junctions).
fn directory_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            total = total.saturating_add(directory_size_bytes(&path));
        } else if meta.file_type().is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Computes SQLite main file + `-wal` / `-shm` sidecar bytes.
fn file_with_sidecars_size(db_path: &Path) -> u64 {
    let mut total = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    for suffix in ["-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_os_string();
        os.push(suffix);
        if let Ok(meta) = fs::metadata(PathBuf::from(os)) {
            total = total.saturating_add(meta.len());
        }
    }
    total
}
