//! Typed, narrowly-scoped Tauri 2 IPC command handlers for RuhManga AI Studio.
//!
//! Security boundary:
//! - NO generic `read_any_file`, `write_any_file`, `execute_any_command`, or raw shell commands.
//! - Every file/model/job identifier is validated in Rust before touching disk or workers.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use ruhmanga_editor::{
    EditorCommand, EditorExportReport, EditorSessionSnapshot, EditorValidationReport, ImageRect,
    RegionCleanMethod, RetranslateAction,
};
use ruhmanga_models::ModelVerificationReport;
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_pipeline::{
    JobListEntry, PipelineConfig, PipelineStage, PreflightReport, WorkerSupervisorSnapshot,
};
use ruhmanga_resources::{
    ExtendedHardwareInfo, HardwareRecommendation, PerformanceDiagnosticsSnapshot, TelemetrySample,
};
use ruhmanga_translation::TranslationProfile;
use ruhmanga_typesetting::{FontCoverageReport, FontDescriptor, StylePreset};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::editor_bridge::{
    DesktopEditorAiRequestAck, DesktopEditorComposeResponse, DesktopEditorHistoryResponse,
    DesktopEditorMaskOverlayResponse, DesktopEditorOpenResponse, DesktopEditorTileResponse,
};

use crate::error::{DesktopError, DesktopResult};
use crate::preview::{ImportedImageInfo, PreviewDescriptor};
use crate::settings::{
    AppPathsInfo, DesktopOutputFormat, DesktopSettings, SettingsValidationReport,
};
use crate::state::{
    AppCapabilities, AppInfo, CreateJobInput, DesktopAppState, DesktopDiagnosticsBundle,
    DesktopJobDetail, DesktopModelEntry, DesktopStorageReport, ExportOutputReport,
    FontPreviewOutput, JobArtifactEntry, ModelStorageUsage, PreviewCacheClearReport,
    RuntimeStatusSummary, ShutdownReport, StageCacheClearReport, StartupStatus,
};

#[derive(Debug, Clone, Serialize)]
pub struct HardwareBundle {
    pub hardware: ExtendedHardwareInfo,
    pub recommendation: HardwareRecommendation,
    pub telemetry: TelemetrySample,
}

// ---------------------------------------------------------------------------
// Application commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_app_info(state: State<'_, Arc<DesktopAppState>>) -> AppInfo {
    state.app_info()
}

#[tauri::command]
pub fn get_startup_args() -> crate::StartupCliArgs {
    crate::parse_startup_cli_args()
}

#[tauri::command]
pub fn get_startup_status(state: State<'_, Arc<DesktopAppState>>) -> DesktopResult<StartupStatus> {
    state.startup_status()
}

#[tauri::command]
pub fn test_gpu_acceleration(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<crate::state::GpuAccelerationTestReport> {
    state.test_gpu_acceleration()
}

#[tauri::command]
pub fn get_app_paths(state: State<'_, Arc<DesktopAppState>>) -> AppPathsInfo {
    state.paths.clone()
}

#[tauri::command]
pub fn get_capabilities(state: State<'_, Arc<DesktopAppState>>) -> AppCapabilities {
    state.capabilities()
}

// ---------------------------------------------------------------------------
// File & Preview commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn import_input_images(
    state: State<'_, Arc<DesktopAppState>>,
    paths: Vec<PathBuf>,
) -> DesktopResult<Vec<ImportedImageInfo>> {
    state.import_input_images(&paths)
}

#[tauri::command]
pub fn get_image_metadata(
    state: State<'_, Arc<DesktopAppState>>,
    image_id: String,
) -> DesktopResult<ImportedImageInfo> {
    state.get_image_metadata(&image_id)
}

#[tauri::command]
pub fn get_image_preview(
    state: State<'_, Arc<DesktopAppState>>,
    image_id: String,
    max_edge: Option<u32>,
) -> DesktopResult<PreviewDescriptor> {
    state.get_image_preview(&image_id, max_edge)
}

#[tauri::command]
pub fn save_job_output(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
    destination: PathBuf,
    format: Option<DesktopOutputFormat>,
    jpeg_quality: Option<u8>,
) -> DesktopResult<ExportOutputReport> {
    state.save_job_output(&job_id, &destination, format, jpeg_quality)
}

/// Safely reveals an existing job's output file or workspace folder in Windows Explorer.
/// Strictly constrained to a validated `job_id` — NEVER accepts arbitrary user paths!
#[tauri::command]
pub fn reveal_job_output(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<PathBuf> {
    let detail = state.get_job_detail(&job_id)?;
    let target = detail
        .state
        .final_output_path
        .filter(|p| p.is_file())
        .or_else(|| {
            let job_dir = state.paths.jobs_dir.join(&detail.manifest.job_id);
            job_dir.is_dir().then_some(job_dir)
        })
        .ok_or_else(|| {
            DesktopError::not_found(
                "İşlem çıktı klasörü bulunamadı.",
                format!("no output file or folder for job `{job_id}`"),
            )
        })?;

    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("explorer.exe");
        if target.is_file() {
            cmd.arg(format!("/select,{}", target.display()));
        } else {
            cmd.arg(&target);
        }
        cmd.spawn()
            .map_err(|e| DesktopError::internal("Dosya Gezgini açılamadı.", e.to_string()))?;
    }

    Ok(target)
}

// ---------------------------------------------------------------------------
// Pipeline & Job commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn preflight_job(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateJobInput,
) -> DesktopResult<PreflightReport> {
    state.preflight_job(&input)
}

#[tauri::command]
pub fn create_and_start_job(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateJobInput,
) -> DesktopResult<String> {
    let app_evt = app.clone();
    let app_fin = app;
    state.inner().start_job(
        &input,
        move |evt| {
            let _ = app_evt.emit("pipeline://event", evt);
        },
        move |fin| {
            let _ = app_fin.emit("job://finished", fin);
        },
    )
}

#[tauri::command]
pub fn get_job(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<DesktopJobDetail> {
    state.get_job_detail(&job_id)
}

#[tauri::command]
pub fn list_jobs(state: State<'_, Arc<DesktopAppState>>) -> DesktopResult<Vec<JobListEntry>> {
    state.list_jobs()
}

#[tauri::command]
pub fn request_job_pause(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<()> {
    state.request_job_pause(&job_id)
}

#[tauri::command]
pub fn request_job_cancel(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<()> {
    state.request_job_cancel(&job_id)
}

#[tauri::command]
pub fn resume_job(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<String> {
    let app_evt = app.clone();
    let app_fin = app;
    state.inner().resume_or_retry_job(
        &job_id,
        None,
        move |evt| {
            let _ = app_evt.emit("pipeline://event", evt);
        },
        move |fin| {
            let _ = app_fin.emit("job://finished", fin);
        },
    )
}

#[tauri::command]
pub fn retry_job(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
    from_stage: Option<PipelineStage>,
) -> DesktopResult<String> {
    let app_evt = app.clone();
    let app_fin = app;
    state.inner().resume_or_retry_job(
        &job_id,
        from_stage,
        move |evt| {
            let _ = app_evt.emit("pipeline://event", evt);
        },
        move |fin| {
            let _ = app_fin.emit("job://finished", fin);
        },
    )
}

#[tauri::command]
pub fn get_job_result(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<Option<ruhmanga_pipeline::PipelineResult>> {
    Ok(state.get_job_detail(&job_id)?.result)
}

#[tauri::command]
pub fn get_job_artifacts(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<Vec<JobArtifactEntry>> {
    state.get_job_artifacts(&job_id)
}

#[tauri::command]
pub fn remove_job(state: State<'_, Arc<DesktopAppState>>, job_id: String) -> DesktopResult<()> {
    state.remove_job(&job_id)
}

#[tauri::command]
pub fn get_jobs_storage_summary(
    state: State<'_, Arc<DesktopAppState>>,
    job_ids: Vec<String>,
) -> DesktopResult<Vec<crate::state::JobStorageSummary>> {
    state.get_jobs_storage_summary(&job_ids)
}

#[tauri::command]
pub fn plan_bulk_job_delete(
    state: State<'_, Arc<DesktopAppState>>,
    job_ids: Vec<String>,
    mode: crate::state::BulkJobDeleteMode,
) -> DesktopResult<crate::state::BulkJobDeletePlan> {
    state.plan_bulk_job_delete(&job_ids, mode)
}

#[tauri::command]
pub fn execute_bulk_job_delete(
    state: State<'_, Arc<DesktopAppState>>,
    job_ids: Vec<String>,
    mode: crate::state::BulkJobDeleteMode,
) -> DesktopResult<crate::state::BulkJobDeleteReport> {
    state.execute_bulk_job_delete(&job_ids, mode)
}

// ---------------------------------------------------------------------------
// Model Management commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_models(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<Vec<DesktopModelEntry>> {
    state.list_models()
}

#[tauri::command]
pub fn get_model_info(
    state: State<'_, Arc<DesktopAppState>>,
    model_id: String,
) -> DesktopResult<DesktopModelEntry> {
    state.get_model_info(&model_id)
}

#[tauri::command]
pub fn download_model(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    model_id: String,
    force: Option<bool>,
) -> DesktopResult<()> {
    let app_prog = app.clone();
    let app_fin = app;
    state.inner().start_model_download(
        &model_id,
        force.unwrap_or(false),
        move |prog| {
            let _ = app_prog.emit("model://download-progress", prog);
        },
        move |fin| {
            let _ = app_fin.emit("model://download-finished", fin);
        },
    )
}

#[tauri::command]
pub fn cancel_model_download(
    state: State<'_, Arc<DesktopAppState>>,
    model_id: String,
) -> DesktopResult<()> {
    state.cancel_model_download(&model_id)
}

#[tauri::command]
pub fn plan_model_install(
    state: State<'_, Arc<DesktopAppState>>,
    source_language: Option<String>,
    scope: Option<String>,
    translation_model_id: Option<String>,
) -> DesktopResult<crate::state::ModelInstallPlan> {
    state.plan_model_install(
        source_language.as_deref(),
        scope.as_deref(),
        translation_model_id.as_deref(),
    )
}

#[tauri::command]
pub fn start_model_install_queue(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    model_ids: Vec<String>,
    force_corrupted: Option<bool>,
) -> DesktopResult<Vec<String>> {
    let app_prog = app.clone();
    let app_fin = app;
    state.inner().start_model_install_queue(
        model_ids,
        force_corrupted.unwrap_or(true),
        move |prog| {
            let _ = app_prog.emit("model://download-progress", prog);
        },
        move |fin| {
            let _ = app_fin.emit("model://download-finished", fin);
        },
    )
}

#[tauri::command]
pub fn cancel_all_model_downloads(state: State<'_, Arc<DesktopAppState>>) -> DesktopResult<usize> {
    state.cancel_all_model_downloads()
}

#[tauri::command]
pub fn verify_model(
    state: State<'_, Arc<DesktopAppState>>,
    model_id: String,
) -> DesktopResult<ModelVerificationReport> {
    state.verify_model(&model_id)
}

#[tauri::command]
pub fn remove_model(state: State<'_, Arc<DesktopAppState>>, model_id: String) -> DesktopResult<()> {
    state.remove_model(&model_id)
}

#[tauri::command]
pub fn get_model_storage_usage(state: State<'_, Arc<DesktopAppState>>) -> ModelStorageUsage {
    state.model_storage_usage()
}

#[tauri::command]
pub fn get_storage_report(state: State<'_, Arc<DesktopAppState>>) -> DesktopStorageReport {
    state.storage_report()
}

#[tauri::command]
pub fn clear_unreferenced_preview_cache(
    state: State<'_, Arc<DesktopAppState>>,
) -> PreviewCacheClearReport {
    state.clear_unreferenced_preview_cache()
}

#[tauri::command]
pub fn clear_pipeline_stage_cache(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<StageCacheClearReport> {
    state.clear_pipeline_stage_cache()
}

// ---------------------------------------------------------------------------
// Font Management commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_fonts(
    state: State<'_, Arc<DesktopAppState>>,
    include_system_fonts: Option<bool>,
) -> DesktopResult<Vec<FontDescriptor>> {
    state.list_fonts(include_system_fonts)
}

#[tauri::command]
pub fn inspect_font(
    state: State<'_, Arc<DesktopAppState>>,
    family: String,
) -> DesktopResult<Vec<FontDescriptor>> {
    state.inspect_font(&family)
}

#[tauri::command]
pub fn import_font(
    state: State<'_, Arc<DesktopAppState>>,
    source_path: PathBuf,
) -> DesktopResult<FontDescriptor> {
    state.import_font(&source_path)
}

#[tauri::command]
pub fn check_font_coverage(
    state: State<'_, Arc<DesktopAppState>>,
    family: String,
) -> DesktopResult<FontCoverageReport> {
    state.check_font_coverage(&family)
}

#[tauri::command]
pub fn render_font_preview(
    state: State<'_, Arc<DesktopAppState>>,
    family: String,
    sample_text: Option<String>,
    style_preset: Option<StylePreset>,
) -> DesktopResult<FontPreviewOutput> {
    state.render_font_preview(&family, sample_text.as_deref(), style_preset)
}

// ---------------------------------------------------------------------------
// Hardware, Telemetry & Diagnostics commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_hardware_info(state: State<'_, Arc<DesktopAppState>>) -> DesktopResult<HardwareBundle> {
    let (hardware, recommendation) = state.hardware_info()?;
    let telemetry = state.telemetry_sample(true)?;
    Ok(HardwareBundle {
        hardware,
        recommendation,
        telemetry,
    })
}

#[tauri::command]
pub fn get_resource_status(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<PerformanceDiagnosticsSnapshot> {
    state.resource_status()
}

#[tauri::command]
pub fn get_worker_status(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<WorkerSupervisorSnapshot> {
    state.worker_status()
}

#[tauri::command]
pub fn get_runtime_status(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<RuntimeStatusSummary> {
    state.runtime_status()
}

#[tauri::command]
pub fn get_diagnostics(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<DesktopDiagnosticsBundle> {
    state.diagnostics_bundle()
}

#[tauri::command]
pub fn export_diagnostics_report(
    state: State<'_, Arc<DesktopAppState>>,
    destination: PathBuf,
) -> DesktopResult<PathBuf> {
    state.export_diagnostics_report(&destination)
}

// ---------------------------------------------------------------------------
// Settings commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<'_, Arc<DesktopAppState>>) -> DesktopResult<DesktopSettings> {
    state.get_settings()
}

#[tauri::command]
pub fn validate_settings(
    state: State<'_, Arc<DesktopAppState>>,
    settings: DesktopSettings,
) -> SettingsValidationReport {
    state.validate_settings(&settings)
}

#[tauri::command]
pub fn update_settings(
    state: State<'_, Arc<DesktopAppState>>,
    settings: DesktopSettings,
) -> DesktopResult<DesktopSettings> {
    state.update_settings(settings)
}

#[tauri::command]
pub fn reset_settings(state: State<'_, Arc<DesktopAppState>>) -> DesktopResult<DesktopSettings> {
    state.reset_settings()
}

#[tauri::command]
pub fn get_effective_pipeline_config(
    state: State<'_, Arc<DesktopAppState>>,
    overrides: Option<CreateJobInput>,
) -> DesktopResult<PipelineConfig> {
    state.effective_pipeline_config(overrides.as_ref())
}

// ---------------------------------------------------------------------------
// Shutdown commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn has_active_job(state: State<'_, Arc<DesktopAppState>>) -> bool {
    state.has_any_active_work()
}

#[tauri::command]
pub fn pause_and_shutdown_application(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<ShutdownReport> {
    let report = state.pause_and_shutdown_application()?;
    app.exit(0);
    Ok(report)
}

#[tauri::command]
pub fn shutdown_application(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<ShutdownReport> {
    let report = state.shutdown_application()?;
    // Close app cleanly after releasing workers and resources.
    app.exit(0);
    Ok(report)
}

// ---------------------------------------------------------------------------
// Interactive Manga Editor commands (Task 013)
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn open_editor_document(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<DesktopEditorOpenResponse> {
    state.open_editor_job(&job_id)
}

#[tauri::command]
pub fn open_editor_image(
    state: State<'_, Arc<DesktopAppState>>,
    image_id: String,
) -> DesktopResult<DesktopEditorOpenResponse> {
    state.open_editor_image(&image_id)
}

#[tauri::command]
pub fn get_editor_snapshot(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
) -> DesktopResult<EditorSessionSnapshot> {
    state.get_editor_snapshot(&document_id)
}

#[tauri::command]
pub fn get_editor_history(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
) -> DesktopResult<DesktopEditorHistoryResponse> {
    state.get_editor_history(&document_id)
}

#[tauri::command]
pub fn apply_editor_command(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    expected_revision: u64,
    command: EditorCommand,
) -> DesktopResult<EditorSessionSnapshot> {
    state.apply_editor_command(&document_id, expected_revision, command)
}

#[tauri::command]
pub fn undo_editor_command(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
) -> DesktopResult<EditorSessionSnapshot> {
    state.undo_editor_command(&document_id)
}

#[tauri::command]
pub fn redo_editor_command(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
) -> DesktopResult<EditorSessionSnapshot> {
    state.redo_editor_command(&document_id)
}

#[tauri::command]
pub fn save_editor_document(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
) -> DesktopResult<EditorSessionSnapshot> {
    state.save_editor_document(&document_id)
}

#[tauri::command]
pub fn compose_editor_preview(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    max_edge: Option<u32>,
) -> DesktopResult<DesktopEditorComposeResponse> {
    state.compose_editor_preview(&document_id, max_edge)
}

#[tauri::command]
pub fn compose_editor_tile(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    tile_rect: ImageRect,
) -> DesktopResult<DesktopEditorTileResponse> {
    state.compose_editor_tile(&document_id, tile_rect)
}

#[tauri::command]
pub fn render_editor_mask_overlay(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    region_id: String,
) -> DesktopResult<DesktopEditorMaskOverlayResponse> {
    state.render_editor_mask_overlay(&document_id, &region_id)
}

#[tauri::command]
pub fn get_editor_asset_preview(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    relative_asset: String,
) -> DesktopResult<PreviewDescriptor> {
    state.get_editor_asset_preview(&document_id, &relative_asset)
}

#[tauri::command]
pub fn validate_editor_document(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
) -> DesktopResult<EditorValidationReport> {
    state.validate_editor_document(&document_id)
}

#[tauri::command]
pub fn export_editor_document(
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    destination: PathBuf,
    format: Option<DesktopOutputFormat>,
    jpeg_quality: Option<u8>,
    allow_review_warnings: Option<bool>,
) -> DesktopResult<EditorExportReport> {
    state.export_editor_document(
        &document_id,
        &destination,
        format,
        jpeg_quality,
        allow_review_warnings.unwrap_or(false),
    )
}

#[tauri::command]
pub fn request_region_ocr(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    region_id: String,
    language: Option<OcrLanguage>,
) -> DesktopResult<DesktopEditorAiRequestAck> {
    state
        .inner()
        .start_region_ocr_async(document_id, region_id, language, move |evt| {
            let _ = app.emit("editor://ai-candidate", evt);
        })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn request_region_translation(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    region_id: String,
    action: RetranslateAction,
    custom_instruction: Option<String>,
    profile: Option<TranslationProfile>,
    model_id: Option<String>,
) -> DesktopResult<DesktopEditorAiRequestAck> {
    state.inner().start_region_translation_async(
        document_id,
        region_id,
        action,
        custom_instruction,
        profile,
        model_id,
        move |evt| {
            let _ = app.emit("editor://ai-candidate", evt);
        },
    )
}

#[tauri::command]
pub fn request_region_cleaning(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    document_id: String,
    region_id: String,
    method: RegionCleanMethod,
) -> DesktopResult<DesktopEditorAiRequestAck> {
    state
        .inner()
        .start_region_cleaning_async(document_id, region_id, method, move |evt| {
            let _ = app.emit("editor://ai-candidate", evt);
        })
}
