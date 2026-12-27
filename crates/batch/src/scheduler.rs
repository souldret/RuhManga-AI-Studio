//! Resource-aware persistent batch scheduler and central `BatchService` coordinator.
//!
//! Architectural guarantees:
//! - Reuses Task 010/011 `StudioBackendController` (`PipelineEngine` + `WorkerSupervisor` +
//!   `ResourceScheduler` + `ModelLifecycleManager`) — ZERO duplicate pipeline or worker pool!
//! - Freezes an immutable point-in-time SQLite snapshot of Task 014 series memory at batch start
//!   (`MemorySnapshotPolicy::FrozenChapterSnapshot`) so mid-batch user glossary edits never
//!   corrupt in-flight translations.
//! - Protects pages actively open in Task 013 Editor from background worker overwrites.
//! - Enforces circuit breaker on global errors (missing runtime/model) and disk space reserves.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ruhmanga_memory::MemoryService;
use ruhmanga_pipeline::{
    CancellationToken, JobId, JobStatus, PipelineConfig, PipelineOverrides, PipelineRequest,
    PipelineStage, StudioBackendController,
};
use ruhmanga_storage::StorageDatabase;
use tracing::{info, warn};

use crate::config::{
    BatchConfig, BatchWorkspacePaths, ImportScanRequest, available_disk_space_bytes,
};
use crate::error::{BatchError, BatchResult};
use crate::export::{export_batch_chapters, plan_chapter_export};
use crate::import::{
    apply_import_plan_edit, cancel_import_plan, commit_import_plan, scan_and_create_import_plan,
    validate_import_plan,
};
use crate::queue::{
    ClaimedPageTask, CompletePageOutcome, NewBatchChapter, NewBatchEvent, NewBatchPage,
    NewBatchSpec, acknowledge_page_review, append_event, cancel_chapter_tasks, cancel_page_task,
    claim_next_eligible_task, complete_claimed_task, compute_batch_progress,
    compute_batch_statistics, fail_claimed_task, find_batch_chapter_by_canonical_id, get_batch,
    get_batch_chapter, get_export_manifest, get_page_task, insert_new_batch, list_batch_chapters,
    list_batches, list_chapter_pages, list_events, list_export_manifests, list_task_attempts,
    load_import_manifest, reclaim_stale_claims, record_checkpoint, record_page_context_snapshot,
    recover_interrupted_on_startup, reorder_batch_chapter, requeue_resumable_tasks,
    retry_chapter_tasks, retry_failed_batch_tasks, retry_page_task, set_batch_memory_snapshot,
    set_chapter_paused, transition_batch_status, update_batch_config, update_chapter_priority,
    update_claimed_stage, update_page_editor_revision,
};
use crate::state::{BatchFailurePolicy, BatchStatus, GroupingSource, QueuePriority, QueueStatus};
use crate::types::{
    BatchChapterId, BatchChapterRecord, BatchDetail, BatchExportOutcome, BatchId, BatchProgress,
    BatchRecord, BatchReviewItem, BatchStatistics, ChapterValidationReport, CommitImportRequest,
    CommitImportResult, CreateBatchRequest, ExportPlan, ExportRequest, ExportResultRecord,
    ImportPlan, ImportPlanEdit, ImportPlanId, ImportValidationReport, PageRetryRequest, PageTaskId,
    PageTaskRecord, QueueReorderAction, TaskAttemptRecord, generate_entity_id,
};
use crate::util::sha256_file_capped;
use crate::validation::{
    ChapterEditorNavigation, build_chapter_editor_navigation, collect_batch_review_items,
    validate_chapter_completeness,
};

const DEFAULT_CLAIM_LEASE_TTL_MS: u64 = 15 * 60 * 1000;

/// Execution context passed to a [`PageExecutionBackend`] for one claimed page.
#[derive(Debug, Clone)]
pub struct PageExecutionContext {
    pub batch: BatchRecord,
    pub claimed: ClaimedPageTask,
    pub jobs_dir: PathBuf,
    pub output_path: PathBuf,
    pub frozen_memory_db: Option<PathBuf>,
    pub cancel_token: CancellationToken,
}

/// Result returned by a [`PageExecutionBackend`].
#[derive(Debug, Clone)]
pub enum PageExecutionOutcome {
    Completed(CompletePageOutcome),
    Cancelled,
    Failed {
        code: String,
        message: String,
        is_global_blocker: bool,
        elapsed_ms: f64,
    },
}

/// Pluggable per-page execution backend.
/// Production code always uses [`RealPipelinePageBackend`] backed by Task 011
/// `StudioBackendController`; synthetic stress/recovery tests may inject a deterministic test backend.
pub trait PageExecutionBackend: Send + Sync {
    fn execute_page(
        &self,
        ctx: &PageExecutionContext,
        on_stage: &dyn Fn(&str, Option<&str>),
    ) -> PageExecutionOutcome;
}

/// Production backend delegating directly to Task 010/011 `PipelineEngine` + warm
/// `ruhmanga-vision-worker` + `llama-server` + `ResourceScheduler` (ZERO controller mutex contention).
#[derive(Debug)]
pub struct RealPipelinePageBackend {
    engine: Arc<ruhmanga_pipeline::PipelineEngine>,
    lifecycle: ruhmanga_resources::ModelLifecycleManager,
}

impl RealPipelinePageBackend {
    #[must_use]
    pub fn new(controller: Arc<StudioBackendController>) -> Self {
        Self {
            engine: controller.engine_arc(),
            lifecycle: controller.lifecycle(),
        }
    }

    #[must_use]
    pub fn from_engine_and_lifecycle(
        engine: Arc<ruhmanga_pipeline::PipelineEngine>,
        lifecycle: ruhmanga_resources::ModelLifecycleManager,
    ) -> Self {
        Self { engine, lifecycle }
    }
}

impl PageExecutionBackend for RealPipelinePageBackend {
    fn execute_page(
        &self,
        ctx: &PageExecutionContext,
        on_stage: &dyn Fn(&str, Option<&str>),
    ) -> PageExecutionOutcome {
        let start = Instant::now();
        let task = &ctx.claimed.task;
        let cfg = &ctx.batch.config;

        let mut base = PipelineConfig::for_preset(cfg.preset);
        base.cache_enabled = cfg.cache_enabled;
        base.checkpoint_enabled = cfg.checkpoint_enabled;
        base.debug_enabled = cfg.debug_enabled;
        base.overwrite_output = true;
        base.output_format = cfg.output_format;
        base.compute_device = cfg.compute_device;
        base.hardware_profile = cfg.hardware_profile;
        base.source_language = cfg.source_language;
        base.ocr.language = cfg.source_language;
        base.translation.profile = cfg.translation_profile;
        if let Some(ref model_id) = cfg.translation_model_id {
            base.translation.model_id = Some(model_id.clone());
        }
        base.series_id = if cfg.context.use_series_memory {
            ctx.batch.series_id.clone()
        } else {
            None
        };
        base.chapter_id = ctx.claimed.chapter.chapter_id.clone();
        base.memory_db_path = ctx.frozen_memory_db.clone();
        base.memory_page_id = task.page_id.clone();
        base.memory_reduced_context = ctx.claimed.reduced_context;
        base.apply_overrides(&PipelineOverrides {
            compute_device: Some(cfg.compute_device),
            source_language: Some(cfg.source_language),
            translation_profile: Some(cfg.translation_profile),
            translation_model_id: cfg.translation_model_id.clone(),
            series_id: base.series_id.clone(),
            chapter_id: base.chapter_id.clone(),
            overwrite_output: Some(true),
            ..PipelineOverrides::default()
        });

        let engine = self.engine.as_ref();
        let src_path = Path::new(&task.source_staged_path);
        let loads_before = self.lifecycle.statistics().total_loads;

        // If a previous pipeline job exists for this page and retry/resume is applicable, resume it!
        let run_res = if let Some(ref prev_job_id) = task.pipeline_job_id
            && ctx
                .jobs_dir
                .join(prev_job_id)
                .join("manifest.json")
                .is_file()
            && let Ok(parsed_job_id) = JobId::parse(prev_job_id)
        {
            if let Some(ref from_stage) = task.retry_from_stage
                && let Some(parsed_stage) = parse_pipeline_stage(from_stage)
            {
                let _ = engine.invalidate_stage(
                    &parsed_job_id,
                    parsed_stage,
                    "batch_retry_from_stage",
                    None,
                );
            }
            on_stage("resume", Some(prev_job_id));
            engine.resume_job(&parsed_job_id, &ctx.cancel_token, None)
        } else {
            on_stage("validate_input", None);
            let req = PipelineRequest {
                input_path: src_path.to_path_buf(),
                output_path: ctx.output_path.clone(),
                config: base,
            };
            engine.run_new_job(&req, &ctx.cancel_token, None)
        };

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        match run_res {
            Ok(result) => {
                if matches!(result.status, JobStatus::Cancelled | JobStatus::Paused) {
                    return PageExecutionOutcome::Cancelled;
                }
                let ok_status = matches!(
                    result.status,
                    JobStatus::Completed | JobStatus::CompletedWithReview
                );
                if !ok_status {
                    return PageExecutionOutcome::Failed {
                        code: format!("pipeline_{:?}", result.status).to_lowercase(),
                        message: result.warnings.join("; "),
                        is_global_blocker: result.status == JobStatus::Blocked,
                        elapsed_ms,
                    };
                }

                let output_path = result
                    .output
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| ctx.output_path.display().to_string());
                let output_sha256 = result.output.sha256.clone().or_else(|| {
                    sha256_file_capped(Path::new(&output_path), None)
                        .ok()
                        .map(|v| v.0)
                });

                let loads_after = self.lifecycle.statistics().total_loads;
                let measured_model_loads = loads_after.saturating_sub(loads_before) as u32;
                let mut cache_hits = 0u32;
                let mut executions = 0u32;
                let mut model_load_ms = 0.0f64;
                for st in result.stages.values() {
                    if st.cache_hit {
                        cache_hits += 1;
                    } else if st.invocation_count > 0 {
                        executions = executions.saturating_add(st.invocation_count as u32);
                        if st.model_identity.is_some() {
                            model_load_ms += st.duration_ms;
                        }
                    }
                }
                let model_load_count = measured_model_loads;
                let review_required = result.status == JobStatus::CompletedWithReview
                    || result.statistics.review_required_regions > 0
                    || result.statistics.rolled_back_regions > 0;
                let mut review_reasons = result.warnings.clone();
                if result.statistics.rolled_back_regions > 0 {
                    review_reasons.push(format!(
                        "{} bölge temizleme geri alması ile orijinal hâlinde korundu.",
                        result.statistics.rolled_back_regions
                    ));
                }

                // Read persisted memory_snapshot.json if written by the translate stage.
                let context_snapshot_id =
                    find_job_memory_snapshot_id(&ctx.jobs_dir, &result.job_id);
                let stages_json =
                    serde_json::to_string(&result.stages).unwrap_or_else(|_| "{}".to_owned());

                PageExecutionOutcome::Completed(CompletePageOutcome {
                    status: if review_required {
                        QueueStatus::CompletedWithReview
                    } else {
                        QueueStatus::Completed
                    },
                    pipeline_job_id: Some(result.job_id),
                    last_checkpoint_ref: Some("pipeline_finalized".to_owned()),
                    context_snapshot_id,
                    output_path: Some(output_path),
                    output_sha256,
                    output_revision: task.output_revision + 1,
                    review_required,
                    review_reasons,
                    elapsed_ms,
                    processed_regions: result.statistics.detected_text_regions,
                    stage_cache_hits: cache_hits,
                    stage_executions: executions,
                    model_load_ms,
                    model_load_count,
                    stages_json,
                })
            }
            Err(err) => {
                let msg = err.to_string();
                let lower = msg.to_ascii_lowercase();
                let is_global_blocker = lower.contains("model not installed")
                    || lower.contains("onnxruntime")
                    || lower.contains("llama-server")
                    || lower.contains("vision worker")
                    || lower.contains("database");
                PageExecutionOutcome::Failed {
                    code: if is_global_blocker {
                        "runtime_or_model_missing".to_owned()
                    } else {
                        "pipeline_error".to_owned()
                    },
                    message: msg,
                    is_global_blocker,
                    elapsed_ms,
                }
            }
        }
    }
}

fn find_job_memory_snapshot_id(jobs_dir: &Path, job_id: &str) -> Option<String> {
    let translate_dir = jobs_dir.join(job_id).join("stages").join("translate");
    let entries = fs::read_dir(&translate_dir).ok()?;
    let mut gens: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    gens.sort();
    for gen_dir in gens.into_iter().rev() {
        let snap_file = gen_dir.join("memory_snapshot.json");
        if snap_file.is_file()
            && let Ok(raw) = fs::read_to_string(&snap_file)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(id) = v.get("snapshot_id").and_then(serde_json::Value::as_str)
        {
            return Some(id.to_owned());
        }
    }
    None
}

fn parse_pipeline_stage(s: &str) -> Option<PipelineStage> {
    match s.trim().to_ascii_lowercase().as_str() {
        "validate_input" => Some(PipelineStage::ValidateInput),
        "detect" => Some(PipelineStage::Detect),
        "segment" => Some(PipelineStage::Segment),
        "recognize" | "ocr" => Some(PipelineStage::Recognize),
        "translate" => Some(PipelineStage::Translate),
        "clean" => Some(PipelineStage::Clean),
        "typeset" => Some(PipelineStage::Typeset),
        "validate_output" => Some(PipelineStage::ValidateOutput),
        "finalize" => Some(PipelineStage::Finalize),
        _ => None,
    }
}

/// Central thread-safe persistent batch service shared by CLI and Tauri 2 Desktop backend.
pub struct BatchService {
    db: Arc<StorageDatabase>,
    memory: Arc<MemoryService>,
    paths: BatchWorkspacePaths,
    jobs_dir: PathBuf,
    /// Active cancellation tokens keyed by `batch_id`.
    active_tokens: Mutex<HashMap<String, CancellationToken>>,
    /// Active page tasks currently locked by interactive Task 013 editing.
    editor_locked_tasks: Mutex<HashSet<String>>,
    /// Active export cancel flags keyed by `batch_id`.
    export_cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl std::fmt::Debug for BatchService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchService")
            .field("batch_root", &self.paths.batch_root)
            .field("jobs_dir", &self.jobs_dir)
            .finish()
    }
}

impl BatchService {
    /// Creates a new `BatchService` sharing the existing SQLite `StorageDatabase` & `MemoryService`,
    /// and reconciles any interrupted batches from an abnormal previous shutdown.
    pub fn new(
        memory: Arc<MemoryService>,
        workspace_root: &Path,
        jobs_dir: PathBuf,
    ) -> BatchResult<Self> {
        let db = Arc::clone(memory.database());
        let paths = BatchWorkspacePaths::under_root(workspace_root);
        paths.ensure_dirs()?;
        let recovered = recover_interrupted_on_startup(&db)?;
        for bid in &recovered {
            let _ = append_event(
                &db,
                &NewBatchEvent {
                    batch_id: Some(bid.clone()),
                    chapter_id: None,
                    page_id: None,
                    pipeline_job_id: None,
                    attempt_id: None,
                    event_kind: "batch_interrupted",
                    message: "Önceki oturumda yarım kalan toplu işlem tespit edildi; kaldığı yerden devam edilebilir.".to_owned(),
                    payload_json: "{}".to_owned(),
                },
            );
        }
        Ok(Self {
            db,
            memory,
            paths,
            jobs_dir,
            active_tokens: Mutex::new(HashMap::new()),
            editor_locked_tasks: Mutex::new(HashSet::new()),
            export_cancels: Mutex::new(HashMap::new()),
        })
    }

    #[must_use]
    pub fn paths(&self) -> &BatchWorkspacePaths {
        &self.paths
    }

    #[must_use]
    pub fn database(&self) -> &Arc<StorageDatabase> {
        &self.db
    }

    #[must_use]
    pub fn memory(&self) -> &Arc<MemoryService> {
        &self.memory
    }

    #[must_use]
    pub fn jobs_dir(&self) -> &Path {
        &self.jobs_dir
    }

    // -----------------------------------------------------------------------
    // Import Plan API
    // -----------------------------------------------------------------------

    pub fn scan_import_sources(&self, request: &ImportScanRequest) -> BatchResult<ImportPlan> {
        scan_and_create_import_plan(&self.db, &self.paths, request, &|| false)
    }

    pub fn get_import_plan(&self, plan_id: &ImportPlanId) -> BatchResult<ImportPlan> {
        let (plan, _) = load_import_manifest(&self.db, plan_id)?;
        Ok(plan)
    }

    pub fn edit_import_plan(
        &self,
        plan_id: &ImportPlanId,
        expected_revision: u64,
        edit: ImportPlanEdit,
    ) -> BatchResult<ImportPlan> {
        apply_import_plan_edit(&self.db, plan_id, expected_revision, edit)
    }

    pub fn validate_import_plan(
        &self,
        plan_id: &ImportPlanId,
    ) -> BatchResult<ImportValidationReport> {
        validate_import_plan(&self.db, &self.paths, plan_id)
    }

    pub fn commit_import_plan(
        &self,
        request: &CommitImportRequest,
    ) -> BatchResult<CommitImportResult> {
        commit_import_plan(&self.db, &self.memory, &self.paths, request)
    }

    pub fn cancel_import(&self, plan_id: &ImportPlanId) -> BatchResult<()> {
        cancel_import_plan(&self.db, plan_id)
    }

    // -----------------------------------------------------------------------
    // Batch Creation & Queue Query / Management API
    // -----------------------------------------------------------------------

    /// Creates a persistent batch directly from existing canonical SQLite chapters.
    pub fn create_batch_from_chapters(
        &self,
        request: &CreateBatchRequest,
    ) -> BatchResult<BatchRecord> {
        request.config.validate()?;
        if request.chapter_ids.is_empty() {
            return Err(BatchError::invalid_input(
                "at least one chapter_id is required to create a batch",
            ));
        }
        let batch_id = BatchId::generate();
        let mut new_chapters = Vec::new();

        for (c_idx, cid) in request.chapter_ids.iter().enumerate() {
            let pages = self.memory.list_chapter_pages(cid)?;
            if pages.is_empty() {
                continue;
            }
            let chapter_label = request
                .series_id
                .as_deref()
                .and_then(|sid| self.memory.list_chapters(sid).ok())
                .and_then(|chs| chs.into_iter().find(|c| c.chapter_id == *cid))
                .map(|c| (c.chapter_label, c.chronological_order))
                .unwrap_or_else(|| (cid.clone(), ((c_idx as i64) + 1) * 100));

            let batch_chapter_id = BatchChapterId::generate();
            let mut new_pages = Vec::new();
            for (p_idx, pg) in pages.into_iter().enumerate() {
                let p_path = Path::new(&pg.source_image_path);
                let (sha, size) = sha256_file_capped(p_path, None)
                    .unwrap_or_else(|_| (pg.source_fingerprint.clone(), 0));
                let meta = ruhmanga_image::inspect_image_file(
                    p_path,
                    &ruhmanga_image::ImageLimits::default(),
                )
                .ok();
                let file_name = p_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{:03}.png", p_idx + 1));
                new_pages.push(NewBatchPage {
                    task_id: PageTaskId::generate(),
                    page_id: Some(pg.page_id),
                    page_order: pg.page_order,
                    explicit_order: ((c_idx as i64 + 1) * 100_000) + pg.page_order,
                    priority: request.priority,
                    source_kind: "image".to_owned(),
                    source_origin: pg.source_image_path.clone(),
                    source_staged_path: pg.source_image_path,
                    source_file_name: file_name,
                    source_sha256: sha,
                    source_size_bytes: size,
                    image_width: meta.as_ref().map_or(0, |m| m.width),
                    image_height: meta.as_ref().map_or(0, |m| m.height),
                    image_format: meta
                        .as_ref()
                        .map_or("png", |m| match m.format {
                            ruhmanga_image::ImageFormat::Png => "png",
                            ruhmanga_image::ImageFormat::Jpeg => "jpeg",
                            ruhmanga_image::ImageFormat::Webp => "webp",
                        })
                        .to_owned(),
                    max_attempts: request.config.max_page_attempts as u32,
                });
            }
            new_chapters.push(NewBatchChapter {
                batch_chapter_id,
                chapter_id: Some(cid.clone()),
                chapter_label: chapter_label.0,
                group_label: cid.clone(),
                grouping_source: GroupingSource::ExistingChapter,
                grouping_ambiguous: false,
                chronological_order: chapter_label.1,
                explicit_order: (c_idx as i64) + 1,
                priority: request.priority,
                pages: new_pages,
            });
        }

        if new_chapters.is_empty() {
            return Err(BatchError::invalid_input(
                "selected chapters contain no pages to schedule",
            ));
        }
        let pipeline_cfg = PipelineConfig::for_preset(request.config.preset);
        let spec = NewBatchSpec {
            batch_id,
            name: request.name.clone(),
            series_id: request.series_id.clone(),
            source_import_id: None,
            status: BatchStatus::Queued,
            config: request.config.clone(),
            pipeline_config_json: serde_json::to_string(&pipeline_cfg)
                .map_err(BatchError::serialization)?,
            hardware_profile: format!("{:?}", request.config.hardware_profile).to_lowercase(),
            quality_preset: format!("{:?}", request.config.preset).to_lowercase(),
            context_policy_json: serde_json::to_string(&request.config.context)
                .map_err(BatchError::serialization)?,
            priority: request.priority,
            explicit_order: 0,
            chapters: new_chapters,
        };
        insert_new_batch(&self.db, &spec)
    }

    pub fn list_batches(&self, limit: usize) -> BatchResult<Vec<BatchRecord>> {
        list_batches(&self.db, limit)
    }

    pub fn get_batch_detail(&self, batch_id: &str) -> BatchResult<BatchDetail> {
        let batch = get_batch(&self.db, batch_id)?;
        let chapters = list_batch_chapters(&self.db, batch_id)?;
        let progress = compute_batch_progress(&self.db, batch_id)?;
        let statistics = compute_batch_statistics(&self.db, batch_id)?;
        let events = list_events(&self.db, batch_id, 200)?;
        Ok(BatchDetail {
            batch,
            chapters,
            progress,
            statistics,
            events,
        })
    }

    pub fn list_batch_chapters(&self, batch_id: &str) -> BatchResult<Vec<BatchChapterRecord>> {
        list_batch_chapters(&self.db, batch_id)
    }

    pub fn list_chapter_pages(&self, batch_chapter_id: &str) -> BatchResult<Vec<PageTaskRecord>> {
        list_chapter_pages(&self.db, batch_chapter_id)
    }

    pub fn get_page_task(&self, task_id: &str) -> BatchResult<PageTaskRecord> {
        get_page_task(&self.db, task_id)
    }

    pub fn list_task_attempts(&self, task_id: &str) -> BatchResult<Vec<TaskAttemptRecord>> {
        list_task_attempts(&self.db, task_id)
    }

    pub fn get_batch_progress(&self, batch_id: &str) -> BatchResult<BatchProgress> {
        compute_batch_progress(&self.db, batch_id)
    }

    pub fn get_batch_statistics(&self, batch_id: &str) -> BatchResult<BatchStatistics> {
        compute_batch_statistics(&self.db, batch_id)
    }

    pub fn get_batch_review_items(&self, batch_id: &str) -> BatchResult<Vec<BatchReviewItem>> {
        collect_batch_review_items(&self.db, batch_id)
    }

    pub fn acknowledge_page_review(
        &self,
        task_id: &str,
        acknowledged: bool,
    ) -> BatchResult<PageTaskRecord> {
        acknowledge_page_review(&self.db, task_id, acknowledged)
    }

    pub fn update_batch_config(
        &self,
        batch_id: &str,
        config: &BatchConfig,
    ) -> BatchResult<BatchRecord> {
        update_batch_config(&self.db, batch_id, config)
    }

    pub fn update_chapter_priority(
        &self,
        batch_chapter_id: &str,
        priority: QueuePriority,
    ) -> BatchResult<BatchChapterRecord> {
        let ch = update_chapter_priority(&self.db, batch_chapter_id, priority)?;
        let _ = append_event(
            &self.db,
            &NewBatchEvent {
                batch_id: Some(ch.batch_id.as_str().to_owned()),
                chapter_id: ch.chapter_id.clone(),
                page_id: None,
                pipeline_job_id: None,
                attempt_id: None,
                event_kind: "queue_reordered",
                message: format!(
                    "Chapter `{}` priority updated to `{}`.",
                    ch.chapter_label,
                    priority.as_str()
                ),
                payload_json: "{}".to_owned(),
            },
        );
        Ok(ch)
    }

    pub fn reorder_queue_chapter(
        &self,
        batch_chapter_id: &str,
        action: QueueReorderAction,
    ) -> BatchResult<Vec<BatchChapterRecord>> {
        let ch = get_batch_chapter(&self.db, batch_chapter_id)?;
        let next = reorder_batch_chapter(&self.db, batch_chapter_id, action)?;
        let _ = append_event(
            &self.db,
            &NewBatchEvent {
                batch_id: Some(ch.batch_id.as_str().to_owned()),
                chapter_id: ch.chapter_id,
                page_id: None,
                pipeline_job_id: None,
                attempt_id: None,
                event_kind: "queue_reordered",
                message: format!("Chapter `{}` reordered ({action:?}).", ch.chapter_label),
                payload_json: "{}".to_owned(),
            },
        );
        Ok(next)
    }

    pub fn pause_batch(&self, batch_id: &str) -> BatchResult<BatchRecord> {
        let current = get_batch(&self.db, batch_id)?;
        let next = if current.status == BatchStatus::Running {
            BatchStatus::PauseRequested
        } else {
            BatchStatus::Paused
        };
        if let Ok(guard) = self.active_tokens.lock()
            && let Some(tok) = guard.get(batch_id)
        {
            tok.request_pause();
        }
        let updated = transition_batch_status(&self.db, batch_id, next, None)?;
        let _ = append_event(
            &self.db,
            &NewBatchEvent {
                batch_id: Some(batch_id.to_owned()),
                chapter_id: None,
                page_id: None,
                pipeline_job_id: None,
                attempt_id: None,
                event_kind: "queue_paused",
                message: "Batch pause requested; active page will finish at safe boundary."
                    .to_owned(),
                payload_json: "{}".to_owned(),
            },
        );
        Ok(updated)
    }

    pub fn cancel_batch(&self, batch_id: &str) -> BatchResult<BatchRecord> {
        let current = get_batch(&self.db, batch_id)?;
        let next = if current.status == BatchStatus::Running {
            BatchStatus::CancelRequested
        } else {
            BatchStatus::Cancelled
        };
        if let Ok(guard) = self.active_tokens.lock()
            && let Some(tok) = guard.get(batch_id)
        {
            tok.request_cancel();
        }
        let updated = transition_batch_status(&self.db, batch_id, next, None)?;
        let _ = append_event(
            &self.db,
            &NewBatchEvent {
                batch_id: Some(batch_id.to_owned()),
                chapter_id: None,
                page_id: None,
                pipeline_job_id: None,
                attempt_id: None,
                event_kind: "batch_cancelled",
                message: "Batch cancellation requested; completed pages preserved.".to_owned(),
                payload_json: "{}".to_owned(),
            },
        );
        Ok(updated)
    }

    pub fn pause_chapter(&self, batch_chapter_id: &str) -> BatchResult<BatchChapterRecord> {
        set_chapter_paused(&self.db, batch_chapter_id, true)
    }

    pub fn resume_chapter(&self, batch_chapter_id: &str) -> BatchResult<BatchChapterRecord> {
        set_chapter_paused(&self.db, batch_chapter_id, false)
    }

    pub fn cancel_chapter(&self, batch_chapter_id: &str) -> BatchResult<BatchChapterRecord> {
        cancel_chapter_tasks(&self.db, batch_chapter_id)
    }

    pub fn retry_chapter(
        &self,
        batch_chapter_id: &str,
        failed_only: bool,
        allow_overwrite_manual_edits: bool,
    ) -> BatchResult<usize> {
        retry_chapter_tasks(
            &self.db,
            batch_chapter_id,
            failed_only,
            allow_overwrite_manual_edits,
        )
    }

    pub fn retry_page(&self, task_id: &str, req: &PageRetryRequest) -> BatchResult<PageTaskRecord> {
        let task = retry_page_task(
            &self.db,
            task_id,
            req.from_stage.as_deref(),
            req.allow_overwrite_manual_edits,
        )?;
        let _ = append_event(
            &self.db,
            &NewBatchEvent {
                batch_id: Some(task.batch_id.as_str().to_owned()),
                chapter_id: task.chapter_id.clone(),
                page_id: task.page_id.clone(),
                pipeline_job_id: task.pipeline_job_id.clone(),
                attempt_id: None,
                event_kind: "page_retried",
                message: format!("Page #{} requeued for retry.", task.page_order),
                payload_json: "{}".to_owned(),
            },
        );
        Ok(task)
    }

    pub fn retry_failed_pages(&self, batch_id: &str) -> BatchResult<usize> {
        retry_failed_batch_tasks(&self.db, batch_id)
    }

    pub fn cancel_page(&self, task_id: &str) -> BatchResult<PageTaskRecord> {
        cancel_page_task(&self.db, task_id)
    }

    /// Returns true if any batch is currently executing in this process.
    #[must_use]
    pub fn has_active_batch(&self) -> bool {
        self.active_tokens
            .lock()
            .map(|g| !g.is_empty())
            .unwrap_or(false)
    }

    /// Lists batches that were interrupted and can be resumed after restart.
    pub fn list_interrupted_batches(&self) -> BatchResult<Vec<BatchRecord>> {
        Ok(list_batches(&self.db, 200)?
            .into_iter()
            .filter(|b| matches!(b.status, BatchStatus::Interrupted | BatchStatus::Paused))
            .collect())
    }

    // -----------------------------------------------------------------------
    // Editor Ownership Lock & Navigation
    // -----------------------------------------------------------------------

    pub fn acquire_editor_page_lock(&self, task_id: &str) -> BatchResult<ChapterEditorNavigation> {
        let task = get_page_task(&self.db, task_id)?;
        if task.status == QueueStatus::Running {
            return Err(BatchError::InvalidStateTransition {
                entity: "page_task".to_owned(),
                id: task_id.to_owned(),
                from: "running".to_owned(),
                to: "editing".to_owned(),
            });
        }
        if let Ok(mut guard) = self.editor_locked_tasks.lock() {
            guard.insert(task_id.to_owned());
        }
        build_chapter_editor_navigation(&self.db, &task)
    }

    pub fn release_editor_page_lock(&self, task_id: &str) {
        if let Ok(mut guard) = self.editor_locked_tasks.lock() {
            guard.remove(task_id);
        }
    }

    pub fn record_editor_save_for_page(
        &self,
        task_id: &str,
        editor_document_id: &str,
        editor_revision: i64,
        composed_output_path: Option<&str>,
        composed_output_sha256: Option<&str>,
    ) -> BatchResult<PageTaskRecord> {
        update_page_editor_revision(
            &self.db,
            task_id,
            editor_document_id,
            editor_revision,
            composed_output_path,
            composed_output_sha256,
        )
    }

    pub fn get_chapter_editor_navigation(
        &self,
        task_id: &str,
    ) -> BatchResult<ChapterEditorNavigation> {
        let task = get_page_task(&self.db, task_id)?;
        build_chapter_editor_navigation(&self.db, &task)
    }

    // -----------------------------------------------------------------------
    // Chapter Validation & Export API
    // -----------------------------------------------------------------------

    pub fn validate_chapter(
        &self,
        chapter_or_batch_chapter_id: &str,
    ) -> BatchResult<ChapterValidationReport> {
        let ch = find_batch_chapter_by_canonical_id(&self.db, chapter_or_batch_chapter_id)?;
        validate_chapter_completeness(&self.db, ch.batch_chapter_id.as_str(), Some(&self.jobs_dir))
    }

    pub fn plan_export(&self, request: &ExportRequest) -> BatchResult<ExportPlan> {
        plan_chapter_export(&self.db, request, Some(&self.jobs_dir))
    }

    pub fn export_batch(&self, request: &ExportRequest) -> BatchResult<BatchExportOutcome> {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.export_cancels.lock() {
            guard.insert(
                request.batch_id.as_str().to_owned(),
                Arc::clone(&cancel_flag),
            );
        }
        let flag_ref = Arc::clone(&cancel_flag);
        let res = export_batch_chapters(&self.db, request, Some(&self.jobs_dir), &move || {
            flag_ref.load(Ordering::Relaxed)
        });
        if let Ok(mut guard) = self.export_cancels.lock() {
            guard.remove(request.batch_id.as_str());
        }
        res
    }

    pub fn cancel_export(&self, batch_id: &str) {
        if let Ok(guard) = self.export_cancels.lock()
            && let Some(flag) = guard.get(batch_id)
        {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn get_export_result(&self, export_id: &str) -> BatchResult<ExportResultRecord> {
        get_export_manifest(&self.db, export_id)
    }

    pub fn list_exports(
        &self,
        batch_id: Option<&str>,
        chapter_id: Option<&str>,
    ) -> BatchResult<Vec<ExportResultRecord>> {
        list_export_manifests(&self.db, batch_id, chapter_id)
    }

    // -----------------------------------------------------------------------
    // Batch Execution Engine (Synchronous loop — call on background thread in GUI)
    // -----------------------------------------------------------------------

    /// Executes or resumes a batch using the real Task 011 `StudioBackendController`.
    pub fn run_batch_with_controller(
        &self,
        batch_id: &str,
        controller: Arc<StudioBackendController>,
    ) -> BatchResult<BatchDetail> {
        let backend = RealPipelinePageBackend::new(controller);
        self.run_batch_with_backend_and_listener(batch_id, &backend, None)
    }

    /// Executes or resumes a batch using the real Task 011 `StudioBackendController` and emits
    /// live persisted [`crate::types::BatchEventRecord`] updates to `on_event`.
    pub fn run_batch_with_controller_and_listener(
        &self,
        batch_id: &str,
        controller: Arc<StudioBackendController>,
        on_event: &(dyn Fn(&crate::types::BatchEventRecord) + Send + Sync),
    ) -> BatchResult<BatchDetail> {
        let backend = RealPipelinePageBackend::new(controller);
        self.run_batch_with_backend_and_listener(batch_id, &backend, Some(on_event))
    }

    /// Executes or resumes a batch using any [`PageExecutionBackend`].
    pub fn run_batch_with_backend(
        &self,
        batch_id: &str,
        backend: &dyn PageExecutionBackend,
    ) -> BatchResult<BatchDetail> {
        self.run_batch_with_backend_and_listener(batch_id, backend, None)
    }

    /// Executes or resumes a batch using any [`PageExecutionBackend`] with an optional event callback.
    pub fn run_batch_with_backend_and_listener(
        &self,
        batch_id: &str,
        backend: &dyn PageExecutionBackend,
        on_event: Option<&(dyn Fn(&crate::types::BatchEventRecord) + Send + Sync)>,
    ) -> BatchResult<BatchDetail> {
        let batch = get_batch(&self.db, batch_id)?;
        batch.config.validate()?;

        let token = CancellationToken::new();
        {
            let mut guard = self
                .active_tokens
                .lock()
                .map_err(|_| BatchError::Internal {
                    detail: "active_tokens lock poisoned".to_owned(),
                })?;
            if guard.contains_key(batch_id) {
                return Err(BatchError::InvalidStateTransition {
                    entity: "batch".to_owned(),
                    id: batch_id.to_owned(),
                    from: "running".to_owned(),
                    to: "running".to_owned(),
                });
            }
            guard.insert(batch_id.to_owned(), token.clone());
        }

        let run_result = self.execute_batch_loop(batch_id, &token, backend, on_event);

        if let Ok(mut guard) = self.active_tokens.lock() {
            guard.remove(batch_id);
        }

        run_result
    }

    fn emit_event(
        &self,
        ev: &NewBatchEvent,
        on_event: Option<&(dyn Fn(&crate::types::BatchEventRecord) + Send + Sync)>,
    ) {
        if let Ok(event_seq) = append_event(&self.db, ev)
            && let Some(cb) = on_event
        {
            let rec = crate::types::BatchEventRecord {
                event_seq,
                batch_id: ev.batch_id.clone(),
                chapter_id: ev.chapter_id.clone(),
                page_id: ev.page_id.clone(),
                pipeline_job_id: ev.pipeline_job_id.clone(),
                attempt_id: ev.attempt_id.clone(),
                event_kind: ev.event_kind.to_owned(),
                message: ev.message.clone(),
                payload_json: ev.payload_json.clone(),
                timestamp_unix_ms: ruhmanga_storage::now_unix_ms(),
            };
            cb(&rec);
        }
    }

    fn execute_batch_loop(
        &self,
        batch_id: &str,
        token: &CancellationToken,
        backend: &dyn PageExecutionBackend,
        on_event: Option<&(dyn Fn(&crate::types::BatchEventRecord) + Send + Sync)>,
    ) -> BatchResult<BatchDetail> {
        // Reclaim expired claims & requeue paused/interrupted pages when resuming!
        let _ = reclaim_stale_claims(&self.db, batch_id)?;
        let _ = requeue_resumable_tasks(&self.db, batch_id)?;
        let mut batch = transition_batch_status(&self.db, batch_id, BatchStatus::Running, None)?;

        // Freeze immutable SQLite memory snapshot for this batch when series-bound!
        let frozen_memory_db = self.ensure_frozen_memory_snapshot(&batch)?;
        if let Some(ref snap_path) = frozen_memory_db {
            batch.memory_snapshot_ref = Some(snap_path.display().to_string());
        }

        self.emit_event(
            &NewBatchEvent {
                batch_id: Some(batch_id.to_owned()),
                chapter_id: None,
                page_id: None,
                pipeline_job_id: None,
                attempt_id: None,
                event_kind: "batch_started",
                message: format!(
                    "Batch `{}` started (mode: {:?}, window: {}).",
                    batch.name,
                    batch.config.effective_processing_mode(),
                    batch.config.page_window_size
                ),
                payload_json: serde_json::json!({
                    "mode": format!("{:?}", batch.config.effective_processing_mode()),
                    "window_size": batch.config.page_window_size,
                })
                .to_string(),
            },
            on_event,
        );

        let claim_owner = format!(
            "scheduler-pid-{}-{}",
            std::process::id(),
            generate_entity_id("run")
        );
        let mut consecutive_global_failures = 0usize;
        let max_global_failures = batch.config.max_consecutive_global_failures.max(1);
        let outputs_root = self.paths.batch_root.join("outputs").join(batch_id);
        fs::create_dir_all(&outputs_root).map_err(|e| BatchError::io(&outputs_root, &e))?;

        loop {
            let live_batch = get_batch(&self.db, batch_id)?;
            if token.is_cancel_requested() || live_batch.cancel_requested {
                let _ = transition_batch_status(&self.db, batch_id, BatchStatus::Cancelled, None);
                break;
            }
            if token.is_pause_requested() || live_batch.pause_requested {
                let _ = transition_batch_status(&self.db, batch_id, BatchStatus::Paused, None);
                break;
            }

            // Disk space reserve guard before claiming next page!
            if let Some(avail) = available_disk_space_bytes(&self.paths.batch_root)
                && avail < live_batch.config.archive_limits.min_free_disk_reserve_bytes
            {
                let msg = format!(
                    "Disk alanı kritik eşiğin altında ({avail} bayt kullanılabilir); yeni sayfa başlatılmadan duraklatıldı."
                );
                warn!("{msg}");
                let _ =
                    transition_batch_status(&self.db, batch_id, BatchStatus::Blocked, Some(&msg));
                break;
            }

            let locked_set: HashSet<String> = self
                .editor_locked_tasks
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();

            let Some(claimed) = claim_next_eligible_task(
                &self.db,
                batch_id,
                &claim_owner,
                DEFAULT_CLAIM_LEASE_TTL_MS,
                &locked_set,
            )?
            else {
                break;
            };

            let task = &claimed.task;
            self.emit_event(
                &NewBatchEvent {
                    batch_id: Some(batch_id.to_owned()),
                    chapter_id: claimed.chapter.chapter_id.clone(),
                    page_id: task.page_id.clone(),
                    pipeline_job_id: task.pipeline_job_id.clone(),
                    attempt_id: Some(claimed.attempt.attempt_id.clone()),
                    event_kind: "page_started",
                    message: format!(
                        "Bölüm `{}` Sayfa #{} başlatıldı (deneme #{}).",
                        claimed.chapter.chapter_label,
                        task.page_order,
                        claimed.attempt.attempt_number
                    ),
                    payload_json: "{}".to_owned(),
                },
                on_event,
            );

            let ext = match live_batch.config.output_format {
                ruhmanga_pipeline::PipelineOutputFormat::Jpeg { .. } => "jpg",
                ruhmanga_pipeline::PipelineOutputFormat::WebpLossless => "webp",
                ruhmanga_pipeline::PipelineOutputFormat::Png => "png",
            };
            let page_output_path = outputs_root
                .join(claimed.chapter.batch_chapter_id.as_str())
                .join(format!(
                    "{:05}_{}.{ext}",
                    task.page_order,
                    task.task_id.as_str()
                ));
            if let Some(parent) = page_output_path.parent() {
                fs::create_dir_all(parent).map_err(|e| BatchError::io(parent, &e))?;
            }

            let exec_ctx = PageExecutionContext {
                batch: live_batch.clone(),
                claimed: claimed.clone(),
                jobs_dir: self.jobs_dir.clone(),
                output_path: page_output_path,
                frozen_memory_db: frozen_memory_db.clone(),
                cancel_token: token.clone(),
            };

            let db_for_cb = Arc::clone(&self.db);
            let tid_for_cb = task.task_id.as_str().to_owned();
            let ctok_for_cb = claimed.claim_token.clone();
            let bid_for_cb = batch_id.to_owned();
            let cid_for_cb = claimed.chapter.chapter_id.clone();
            let pid_for_cb = task.page_id.clone();
            let aid_for_cb = claimed.attempt.attempt_id.clone();

            let outcome = backend.execute_page(&exec_ctx, &move |stage, job_id| {
                let _ = update_claimed_stage(&db_for_cb, &tid_for_cb, &ctok_for_cb, stage, job_id);
                let _ = append_event(
                    &db_for_cb,
                    &NewBatchEvent {
                        batch_id: Some(bid_for_cb.clone()),
                        chapter_id: cid_for_cb.clone(),
                        page_id: pid_for_cb.clone(),
                        pipeline_job_id: job_id.map(str::to_owned),
                        attempt_id: Some(aid_for_cb.clone()),
                        event_kind: "page_stage_changed",
                        message: format!("Stage: {stage}"),
                        payload_json: "{}".to_owned(),
                    },
                );
            });

            match outcome {
                PageExecutionOutcome::Completed(done) => {
                    consecutive_global_failures = 0;
                    if let Some(ref snap_id) = done.context_snapshot_id {
                        let _ = record_page_context_snapshot(
                            &self.db,
                            batch_id,
                            claimed.chapter.chapter_id.as_deref(),
                            task.task_id.as_str(),
                            task.page_id.as_deref(),
                            "frozen_chapter_snapshot",
                            snap_id,
                            None,
                        );
                    }
                    let _ = record_checkpoint(
                        &self.db,
                        batch_id,
                        task.task_id.as_str(),
                        "finalize",
                        done.pipeline_job_id.as_deref(),
                        None,
                        &task.source_sha256,
                        done.output_sha256.as_deref(),
                        done.output_path.as_deref().unwrap_or(""),
                    );
                    let completed_task = complete_claimed_task(
                        &self.db,
                        task.task_id.as_str(),
                        &claimed.claim_token,
                        &claimed.attempt.attempt_id,
                        &done,
                    )?;

                    // Link canonical series page to finished pipeline job idempotently!
                    if let (Some(sid), Some(cid), Some(job_id)) = (
                        live_batch.series_id.as_deref(),
                        claimed.chapter.chapter_id.as_deref(),
                        done.pipeline_job_id.as_deref(),
                    ) {
                        let _ =
                            self.memory
                                .assign_job_to_page(ruhmanga_memory::AssignJobToPageInput {
                                    series_id: sid.to_owned(),
                                    chapter_id: cid.to_owned(),
                                    job_id: job_id.to_owned(),
                                    source_fingerprint: task.source_sha256.clone(),
                                    source_image_path: task.source_staged_path.clone(),
                                    page_order: Some(task.page_order),
                                    translation_status: Some(
                                        completed_task.status.as_str().to_owned(),
                                    ),
                                    editor_document_id: completed_task.editor_document_id.clone(),
                                });
                    }

                    self.emit_event(
                        &NewBatchEvent {
                            batch_id: Some(batch_id.to_owned()),
                            chapter_id: claimed.chapter.chapter_id.clone(),
                            page_id: task.page_id.clone(),
                            pipeline_job_id: done.pipeline_job_id.clone(),
                            attempt_id: Some(claimed.attempt.attempt_id.clone()),
                            event_kind: "page_completed",
                            message: format!(
                                "Bölüm `{}` Sayfa #{} tamamlandı ({:.0} ms).",
                                claimed.chapter.chapter_label, task.page_order, done.elapsed_ms
                            ),
                            payload_json: serde_json::json!({
                                "review_required": done.review_required,
                                "elapsed_ms": done.elapsed_ms,
                            })
                            .to_string(),
                        },
                        on_event,
                    );
                }
                PageExecutionOutcome::Cancelled => {
                    let next_page_status =
                        if token.is_pause_requested() || live_batch.pause_requested {
                            QueueStatus::Paused
                        } else {
                            QueueStatus::Cancelled
                        };
                    let _ = fail_claimed_task(
                        &self.db,
                        task.task_id.as_str(),
                        &claimed.claim_token,
                        &claimed.attempt.attempt_id,
                        next_page_status,
                        "cancelled_or_paused",
                        "Sayfa işlemi kullanıcı isteğiyle durduruldu.",
                        0.0,
                    );
                }
                PageExecutionOutcome::Failed {
                    code,
                    message,
                    is_global_blocker,
                    elapsed_ms,
                } => {
                    let next_status = if is_global_blocker {
                        consecutive_global_failures += 1;
                        QueueStatus::Blocked
                    } else if task.attempt_count < task.max_attempts
                        && (task.attempt_count as usize) < live_batch.config.total_retry_budget
                    {
                        QueueStatus::Queued
                    } else {
                        QueueStatus::Failed
                    };

                    let _ = fail_claimed_task(
                        &self.db,
                        task.task_id.as_str(),
                        &claimed.claim_token,
                        &claimed.attempt.attempt_id,
                        next_status,
                        &code,
                        &message,
                        elapsed_ms,
                    );

                    self.emit_event(
                        &NewBatchEvent {
                            batch_id: Some(batch_id.to_owned()),
                            chapter_id: claimed.chapter.chapter_id.clone(),
                            page_id: task.page_id.clone(),
                            pipeline_job_id: task.pipeline_job_id.clone(),
                            attempt_id: Some(claimed.attempt.attempt_id.clone()),
                            event_kind: "page_failed",
                            message: format!(
                                "Bölüm `{}` Sayfa #{} hata verdi ({code}): {message}",
                                claimed.chapter.chapter_label, task.page_order
                            ),
                            payload_json: "{}".to_owned(),
                        },
                        on_event,
                    );

                    if consecutive_global_failures >= max_global_failures {
                        let _ = transition_batch_status(
                            &self.db,
                            batch_id,
                            BatchStatus::Blocked,
                            Some(&format!(
                                "Devre kesici etkinleşti ({code}): eksik model/runtime nedeniyle toplu işlem engellendi."
                            )),
                        );
                        break;
                    }

                    if next_status == QueueStatus::Failed {
                        match live_batch.config.failure_policy {
                            BatchFailurePolicy::StopEntireBatch => {
                                let _ = transition_batch_status(
                                    &self.db,
                                    batch_id,
                                    BatchStatus::Failed,
                                    Some(&message),
                                );
                                break;
                            }
                            BatchFailurePolicy::StopCurrentChapter => {
                                let _ = set_chapter_paused(
                                    &self.db,
                                    claimed.chapter.batch_chapter_id.as_str(),
                                    true,
                                );
                            }
                            BatchFailurePolicy::ContinueWithReview => {}
                        }
                    }
                }
            }
        }

        let detail = self.get_batch_detail(batch_id)?;
        let term_kind = match detail.batch.status {
            BatchStatus::Completed | BatchStatus::CompletedWithReview => "batch_completed",
            BatchStatus::Paused => "queue_paused",
            BatchStatus::Cancelled => "batch_cancelled",
            _ => "batch_failed",
        };
        self.emit_event(
            &NewBatchEvent {
                batch_id: Some(batch_id.to_owned()),
                chapter_id: None,
                page_id: None,
                pipeline_job_id: None,
                attempt_id: None,
                event_kind: term_kind,
                message: format!(
                    "Batch `{}` finished with status `{}` ({}/{} pages completed).",
                    detail.batch.name,
                    detail.batch.status.as_str(),
                    detail.progress.completed_pages,
                    detail.progress.total_pages
                ),
                payload_json: "{}".to_owned(),
            },
            on_event,
        );
        info!(
            batch_id = batch_id,
            status = detail.batch.status.as_str(),
            completed = detail.progress.completed_pages,
            total = detail.progress.total_pages,
            "batch scheduling loop exited"
        );
        Ok(detail)
    }

    fn ensure_frozen_memory_snapshot(&self, batch: &BatchRecord) -> BatchResult<Option<PathBuf>> {
        if !batch.config.context.use_series_memory || batch.series_id.is_none() {
            return Ok(None);
        }
        if let Some(ref existing) = batch.memory_snapshot_ref {
            let p = PathBuf::from(existing);
            if p.is_file() {
                return Ok(Some(p));
            }
        }
        let snap_dir = self.paths.snapshots_dir.join(batch.batch_id.as_str());
        fs::create_dir_all(&snap_dir).map_err(|e| BatchError::io(&snap_dir, &e))?;
        let bak = self
            .memory
            .create_backup(&format!("batch_{}", batch.batch_id.as_str()))?;
        let dest = snap_dir.join("frozen_memory.sqlite3");
        let _ = crate::util::copy_file_atomically(&bak.backup_path, &dest)?;
        let series_rev = batch
            .series_id
            .as_deref()
            .and_then(|sid| self.memory.get_series(sid).ok())
            .map(|d| d.series.memory_revision);
        let _ = set_batch_memory_snapshot(
            &self.db,
            batch.batch_id.as_str(),
            &dest.display().to_string(),
            "frozen_chapter_snapshot",
            series_rev,
            series_rev,
        )?;
        Ok(Some(dest))
    }
}
