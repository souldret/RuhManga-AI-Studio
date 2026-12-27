//! Typed Tauri 2 IPC bridge for Advanced Chapter Batch Processing, Archive Import,
//! Persistent SQLite Queue, Resource-Aware Scheduling, Chapter Validation, Editor Navigation,
//! and Verified Folder / ZIP / CBZ Export (`ruhmanga-batch`, Task 015).
//!
//! Security boundary:
//! - NO generic filesystem or shell commands exposed to frontend.
//! - Archive scanning/extraction/export run on bounded worker threads so the WebView UI never blocks.
//! - Editor page lock prevents background batch workers from overwriting pages open in Task 013 Editor.

use std::path::PathBuf;
use std::sync::Arc;

use ruhmanga_batch::{
    BatchChapterRecord, BatchConfig, BatchDetail, BatchError, BatchEventRecord, BatchExportOutcome,
    BatchId, BatchProgress, BatchRecord, BatchReviewItem, BatchStatistics, ChapterEditorNavigation,
    ChapterValidationReport, CommitImportRequest, CommitImportResult, CreateBatchRequest,
    ExportPlan, ExportRequest, ExportResultRecord, ImportPlan, ImportPlanEdit, ImportPlanId,
    ImportScanRequest, ImportValidationReport, PageRetryRequest, PageTaskRecord, QueuePriority,
    QueueReorderAction, RealPipelinePageBackend, TaskAttemptRecord,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::editor_bridge::DesktopEditorOpenResponse;
use crate::error::{DesktopError, DesktopResult};
use crate::preview::PreviewDescriptor;
use crate::state::DesktopAppState;

impl DesktopError {
    #[must_use]
    pub fn from_batch(err: &BatchError) -> Self {
        let (code, message, action) = match err {
            BatchError::NotFound { .. } => (
                "not_found",
                "İstenen toplu işlem, bölüm, sayfa veya içe aktarma planı bulunamadı.",
                "Kuyruk listesini yenileyip tekrar deneyin.",
            ),
            BatchError::InvalidInput { .. } => (
                "invalid_input",
                "Geçersiz toplu işlem girdisi veya ayarı.",
                "Seçili dosya, bölüm ve ayarları kontrol edin.",
            ),
            BatchError::UnsafeArchiveEntry { .. } => (
                "unsafe_archive_entry",
                "Arşiv güvenlik doğrulamasından geçemedi (geçersiz yol veya sembolik bağlantı).",
                "Yalnızca güvenli manga/manhwa ZIP veya CBZ arşivleri kullanın.",
            ),
            BatchError::ArchiveLimitExceeded { .. } => (
                "archive_limit_exceeded",
                "Arşiv güvenlik boyut veya dosya sayısı limitlerini aştı.",
                "Daha küçük veya bölünmüş bir arşiv seçin.",
            ),
            BatchError::ArchiveRejected { .. } => (
                "archive_rejected",
                "Arşiv açılamadı, bozuk, boş veya desteklenmeyen (şifreli/RAR/7z) biçimde.",
                "Geçerli bir şifresiz ZIP veya CBZ arşivi seçin.",
            ),
            BatchError::SourceChanged { .. } => (
                "source_changed",
                "Kaynak dosya içe aktarma önizlemesinden sonra değişmiş veya silinmiş.",
                "Kaynakları yeniden tarayıp güncel planla onaylayın.",
            ),
            BatchError::RevisionConflict { .. } => (
                "revision_conflict",
                "İçe aktarma planı başka bir işlem tarafından güncellenmiş.",
                "Planı yenileyip işlemi tekrarlayın.",
            ),
            BatchError::InvalidStateTransition { .. } => (
                "invalid_state_transition",
                "Bu durum geçişine şu anda izin verilmiyor (ör. aktif çalışan sayfa veya toplu işlem).",
                "Mevcut işlemin güvenli sınıra ulaşmasını bekleyin.",
            ),
            BatchError::ManualEditConflict { .. } => (
                "manual_edit_conflict",
                "Bu sayfada onaylanmış manuel editör düzenlemeleri bulunuyor.",
                "Üzerine yazmak için açık onay verin veya yalnızca belirli bir aşamayı çalıştırın.",
            ),
            BatchError::InsufficientDiskSpace { .. } => (
                "insufficient_disk_space",
                "Yeterli boş disk alanı bulunamadı.",
                "Disk alanı açtıktan sonra işleme devam edin.",
            ),
            BatchError::ExportBlocked { .. } => (
                "export_blocked",
                "Bölüm eksik veya hatalı sayfalar içerdiği için standart dışa aktarma engellendi.",
                "Hatalı sayfaları inceleyip düzeltin veya açık kısmi dışa aktarma politikası seçin.",
            ),
            BatchError::Cancelled => (
                "cancelled",
                "İşlem kullanıcı isteğiyle iptal edildi.",
                "İsterseniz yeni bir işlem başlatabilirsiniz.",
            ),
            _ => (
                "batch_error",
                "Toplu işlem motorunda beklenmeyen bir hata oluştu.",
                "Sorun Giderme ve kuyruk olay günlüklerini kontrol edin.",
            ),
        };
        Self::new(
            code,
            message,
            Some(err.to_string()),
            true,
            Some(action.to_owned()),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchFinishedEvent {
    pub batch_id: String,
    pub status: String,
    pub detail: Option<BatchDetail>,
    pub error: Option<DesktopError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenBatchPageEditorResponse {
    pub editor: DesktopEditorOpenResponse,
    pub navigation: ChapterEditorNavigation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageStatusBundle {
    pub task: PageTaskRecord,
    pub attempts: Vec<TaskAttemptRecord>,
    pub source_preview: Option<PreviewDescriptor>,
    pub output_preview: Option<PreviewDescriptor>,
}

// ---------------------------------------------------------------------------
// Import Wizard Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn scan_import_sources(
    state: State<'_, Arc<DesktopAppState>>,
    request: ImportScanRequest,
) -> DesktopResult<ImportPlan> {
    let batch = Arc::clone(&state.batch);
    tauri::async_runtime::spawn_blocking(move || {
        batch
            .scan_import_sources(&request)
            .map_err(|e| DesktopError::from_batch(&e))
    })
    .await
    .map_err(|e| {
        DesktopError::internal("İçe aktarma tarama görevi başarısız oldu.", e.to_string())
    })?
}

#[tauri::command]
pub fn get_import_plan(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
) -> DesktopResult<ImportPlan> {
    state
        .batch
        .get_import_plan(&ImportPlanId::from_trusted_db(plan_id))
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn update_import_order(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
    expected_revision: u64,
    edit: ImportPlanEdit,
) -> DesktopResult<ImportPlan> {
    state
        .batch
        .edit_import_plan(
            &ImportPlanId::from_trusted_db(plan_id),
            expected_revision,
            edit,
        )
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub async fn validate_import_plan(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
) -> DesktopResult<ImportValidationReport> {
    let batch = Arc::clone(&state.batch);
    tauri::async_runtime::spawn_blocking(move || {
        batch
            .validate_import_plan(&ImportPlanId::from_trusted_db(plan_id))
            .map_err(|e| DesktopError::from_batch(&e))
    })
    .await
    .map_err(|e| DesktopError::internal("Plan doğrulama görevi başarısız oldu.", e.to_string()))?
}

#[tauri::command]
pub async fn commit_import_plan(
    state: State<'_, Arc<DesktopAppState>>,
    request: CommitImportRequest,
) -> DesktopResult<CommitImportResult> {
    let batch = Arc::clone(&state.batch);
    tauri::async_runtime::spawn_blocking(move || {
        batch
            .commit_import_plan(&request)
            .map_err(|e| DesktopError::from_batch(&e))
    })
    .await
    .map_err(|e| DesktopError::internal("İçe aktarma onay görevi başarısız oldu.", e.to_string()))?
}

#[tauri::command]
pub fn cancel_import(state: State<'_, Arc<DesktopAppState>>, plan_id: String) -> DesktopResult<()> {
    state
        .batch
        .cancel_import(&ImportPlanId::from_trusted_db(plan_id))
        .map_err(|e| DesktopError::from_batch(&e))
}

// ---------------------------------------------------------------------------
// Batch Lifecycle & Queue Control Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn create_batch(
    state: State<'_, Arc<DesktopAppState>>,
    request: CreateBatchRequest,
) -> DesktopResult<BatchRecord> {
    state
        .batch
        .create_batch_from_chapters(&request)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn get_batch(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchDetail> {
    state
        .batch
        .get_batch_detail(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn list_batches(
    state: State<'_, Arc<DesktopAppState>>,
    limit: Option<usize>,
) -> DesktopResult<Vec<BatchRecord>> {
    state
        .batch
        .list_batches(limit.unwrap_or(100))
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn list_interrupted_batches(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<Vec<BatchRecord>> {
    state
        .batch
        .list_interrupted_batches()
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn update_batch_config(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
    config: BatchConfig,
) -> DesktopResult<BatchRecord> {
    state
        .batch
        .update_batch_config(&batch_id, &config)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn start_batch(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchDetail> {
    spawn_batch_execution(app, Arc::clone(state.inner()), batch_id)
}

#[tauri::command]
pub fn resume_batch(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchDetail> {
    spawn_batch_execution(app, Arc::clone(state.inner()), batch_id)
}

fn spawn_batch_execution(
    app: AppHandle,
    state_arc: Arc<DesktopAppState>,
    batch_id: String,
) -> DesktopResult<BatchDetail> {
    if state_arc.has_active_job() {
        return Err(DesktopError::conflict(
            "Tekil çeviri işlemi çalışırken yeni toplu işlem başlatılamaz.",
            "active standalone job running",
        ));
    }
    if state_arc.has_active_batch() {
        return Err(DesktopError::conflict(
            "Zaten çalışan bir toplu işlem var.",
            "active batch already running",
        ));
    }

    // Validate batch exists before spawning background thread.
    let initial_detail = state_arc
        .batch
        .get_batch_detail(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))?;

    // Grab lock-free Arc<PipelineEngine> + ModelLifecycleManager so telemetry/UI never contend on controller mutex!
    let (engine_arc, lifecycle) = {
        let ctrl = state_arc.controller.lock().map_err(|_| {
            DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
        })?;
        (ctrl.engine_arc(), ctrl.lifecycle())
    };

    state_arc.set_active_batch_id(Some(batch_id.clone()));

    let bid_thread = batch_id.clone();
    std::thread::spawn(move || {
        let backend = RealPipelinePageBackend::from_engine_and_lifecycle(engine_arc, lifecycle);
        let app_ev = app.clone();
        let on_event = move |evt: &BatchEventRecord| {
            let _ = app_ev.emit("batch://event", evt);
        };
        let res = state_arc.batch.run_batch_with_backend_and_listener(
            &bid_thread,
            &backend,
            Some(&on_event),
        );
        state_arc.set_active_batch_id(None);

        let finished = match res {
            Ok(detail) => BatchFinishedEvent {
                batch_id: bid_thread.clone(),
                status: detail.batch.status.as_str().to_owned(),
                detail: Some(detail),
                error: None,
            },
            Err(err) => BatchFinishedEvent {
                batch_id: bid_thread.clone(),
                status: "failed".to_owned(),
                detail: state_arc.batch.get_batch_detail(&bid_thread).ok(),
                error: Some(DesktopError::from_batch(&err)),
            },
        };
        let _ = app.emit("batch://finished", &finished);
    });

    Ok(initial_detail)
}

#[tauri::command]
pub fn pause_batch(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchRecord> {
    state
        .batch
        .pause_batch(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn cancel_batch(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchRecord> {
    state
        .batch
        .cancel_batch(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

// ---------------------------------------------------------------------------
// Chapter & Page Queue Control Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_batch_chapters(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<Vec<BatchChapterRecord>> {
    state
        .batch
        .list_batch_chapters(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn list_chapter_pages(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
) -> DesktopResult<Vec<PageTaskRecord>> {
    state
        .batch
        .list_chapter_pages(&batch_chapter_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn reorder_queue_item(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
    action: QueueReorderAction,
) -> DesktopResult<Vec<BatchChapterRecord>> {
    state
        .batch
        .reorder_queue_chapter(&batch_chapter_id, action)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn update_queue_priority(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
    priority: QueuePriority,
) -> DesktopResult<BatchChapterRecord> {
    state
        .batch
        .update_chapter_priority(&batch_chapter_id, priority)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn pause_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
) -> DesktopResult<BatchChapterRecord> {
    state
        .batch
        .pause_chapter(&batch_chapter_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn resume_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
) -> DesktopResult<BatchChapterRecord> {
    state
        .batch
        .resume_chapter(&batch_chapter_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn cancel_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
) -> DesktopResult<BatchChapterRecord> {
    state
        .batch
        .cancel_chapter(&batch_chapter_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn retry_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
    failed_only: Option<bool>,
    allow_overwrite_manual_edits: Option<bool>,
) -> DesktopResult<usize> {
    state
        .batch
        .retry_chapter(
            &batch_chapter_id,
            failed_only.unwrap_or(true),
            allow_overwrite_manual_edits.unwrap_or(false),
        )
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn retry_failed_batch_pages(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<usize> {
    state
        .batch
        .retry_failed_pages(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn retry_page(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
    request: PageRetryRequest,
) -> DesktopResult<PageTaskRecord> {
    state
        .batch
        .retry_page(&task_id, &request)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn cancel_page(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
) -> DesktopResult<PageTaskRecord> {
    state
        .batch
        .cancel_page(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn get_page_processing_status(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
) -> DesktopResult<PageStatusBundle> {
    let task = state
        .batch
        .get_page_task(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))?;
    let attempts = state
        .batch
        .list_task_attempts(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))?;
    let src_p = PathBuf::from(&task.source_staged_path);
    let source_preview = if src_p.is_file() {
        state
            .preview
            .register_image_file_preview(&src_p, 384, "bsrc")
            .ok()
    } else {
        None
    };
    let output_preview = task.output_path.as_deref().and_then(|o| {
        let p = PathBuf::from(o);
        if p.is_file() {
            state
                .preview
                .register_image_file_preview(&p, 384, "bout")
                .ok()
        } else {
            None
        }
    });
    Ok(PageStatusBundle {
        task,
        attempts,
        source_preview,
        output_preview,
    })
}

#[tauri::command]
pub fn get_batch_page_thumbnail(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
    max_edge: Option<u32>,
) -> DesktopResult<PreviewDescriptor> {
    let task = state
        .batch
        .get_page_task(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))?;
    let edge = max_edge.unwrap_or(240).clamp(64, 512);
    let target = task
        .output_path
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(&task.source_staged_path));
    state
        .preview
        .register_image_file_preview(&target, edge, "bthumb")
}

// ---------------------------------------------------------------------------
// Editor Integration & Navigation Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn open_page_editor(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
) -> DesktopResult<OpenBatchPageEditorResponse> {
    let navigation = state
        .batch
        .acquire_editor_page_lock(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))?;
    let task = state
        .batch
        .get_page_task(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))?;

    let editor_res = if let Some(ref job_id) = task.pipeline_job_id {
        state.open_editor_job(job_id)
    } else {
        let info = state
            .preview
            .register_input_image(&PathBuf::from(&task.source_staged_path))?;
        state.open_editor_image(&info.image_id)
    };

    match editor_res {
        Ok(editor) => Ok(OpenBatchPageEditorResponse { editor, navigation }),
        Err(err) => {
            state.batch.release_editor_page_lock(&task_id);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn release_page_editor_lock(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
) -> DesktopResult<()> {
    state.batch.release_editor_page_lock(&task_id);
    Ok(())
}

#[tauri::command]
pub fn sync_batch_page_editor_save(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
    editor_document_id: String,
    editor_revision: i64,
) -> DesktopResult<PageTaskRecord> {
    let composed_path = state
        .paths
        .jobs_dir
        .join(&editor_document_id)
        .join("editor")
        .join("composed_latest.png");
    let (out_path_str, out_sha) = if composed_path.is_file() {
        let sha = ruhmanga_batch::util::sha256_file_capped(&composed_path, None)
            .ok()
            .map(|v| v.0);
        (Some(composed_path.display().to_string()), sha)
    } else {
        (None, None)
    };
    state
        .batch
        .record_editor_save_for_page(
            &task_id,
            &editor_document_id,
            editor_revision,
            out_path_str.as_deref(),
            out_sha.as_deref(),
        )
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn get_chapter_editor_navigation(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
) -> DesktopResult<ChapterEditorNavigation> {
    state
        .batch
        .get_chapter_editor_navigation(&task_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

// ---------------------------------------------------------------------------
// Progress, Statistics, Review & Validation Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_batch_progress(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchProgress> {
    state
        .batch
        .get_batch_progress(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn get_batch_statistics(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<BatchStatistics> {
    state
        .batch
        .get_batch_statistics(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn get_batch_review_items(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<Vec<BatchReviewItem>> {
    state
        .batch
        .get_batch_review_items(&batch_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn acknowledge_batch_page_review(
    state: State<'_, Arc<DesktopAppState>>,
    task_id: String,
    acknowledged: bool,
) -> DesktopResult<PageTaskRecord> {
    state
        .batch
        .acknowledge_page_review(&task_id, acknowledged)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn validate_chapter_output(
    state: State<'_, Arc<DesktopAppState>>,
    chapter_id: String,
) -> DesktopResult<ChapterValidationReport> {
    state
        .batch
        .validate_chapter(&chapter_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

// ---------------------------------------------------------------------------
// Chapter & Batch Export Commands (Non-Blocking)
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn plan_chapter_export(
    state: State<'_, Arc<DesktopAppState>>,
    request: ExportRequest,
) -> DesktopResult<ExportPlan> {
    state
        .batch
        .plan_export(&request)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub async fn export_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    request: ExportRequest,
) -> DesktopResult<BatchExportOutcome> {
    let batch = Arc::clone(&state.batch);
    tauri::async_runtime::spawn_blocking(move || {
        batch
            .export_batch(&request)
            .map_err(|e| DesktopError::from_batch(&e))
    })
    .await
    .map_err(|e| {
        DesktopError::internal("Bölüm dışa aktarma görevi başarısız oldu.", e.to_string())
    })?
}

#[tauri::command]
pub async fn export_batch(
    state: State<'_, Arc<DesktopAppState>>,
    request: ExportRequest,
) -> DesktopResult<BatchExportOutcome> {
    let batch = Arc::clone(&state.batch);
    tauri::async_runtime::spawn_blocking(move || {
        batch
            .export_batch(&request)
            .map_err(|e| DesktopError::from_batch(&e))
    })
    .await
    .map_err(|e| {
        DesktopError::internal("Toplu dışa aktarma görevi başarısız oldu.", e.to_string())
    })?
}

#[tauri::command]
pub fn cancel_export(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: String,
) -> DesktopResult<()> {
    state.batch.cancel_export(&batch_id);
    Ok(())
}

#[tauri::command]
pub fn get_export_result(
    state: State<'_, Arc<DesktopAppState>>,
    export_id: String,
) -> DesktopResult<ExportResultRecord> {
    state
        .batch
        .get_export_result(&export_id)
        .map_err(|e| DesktopError::from_batch(&e))
}

#[tauri::command]
pub fn list_export_results(
    state: State<'_, Arc<DesktopAppState>>,
    batch_id: Option<String>,
    chapter_id: Option<String>,
) -> DesktopResult<Vec<ExportResultRecord>> {
    let _ = BatchId::from_trusted_db(batch_id.clone().unwrap_or_default());
    state
        .batch
        .list_exports(batch_id.as_deref(), chapter_id.as_deref())
        .map_err(|e| DesktopError::from_batch(&e))
}
