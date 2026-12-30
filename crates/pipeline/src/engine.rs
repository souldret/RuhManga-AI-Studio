//! Central `PipelineEngine` orchestrating input validation, preflight, job management,
//! dependency-graph planning, sequential model lifecycle, checkpointing, crash recovery,
//! stage-level caching, incremental manual edits, cooperative cancel/pause, final validation,
//! transactional output publication, and GUI-ready background worker execution.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use ruhmanga_cleaner::{CleanerResult, CleaningRegionStatus};
use ruhmanga_core::APP_VERSION;
use ruhmanga_detection::{DetectionClass, DetectionResult, compute_image_fingerprint};
use ruhmanga_image::{
    OutputFormat, SaveOptions, decode_image_file, inspect_image_file, save_image_file,
};
use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{OcrRegionStatus, OcrResult};
use ruhmanga_segmentation::SegmentationResult;
use ruhmanga_translation::{TranslationResult, TranslationUnitStatus};
use ruhmanga_typesetting::{TextLayerStatus, TypesettingResult};

use crate::cache::{PipelineStageCache, StageCacheKeyInputs};
use crate::cancellation::CancellationToken;
use crate::checkpoint::{
    JobLockGuard, artifact_hash_map, collect_generation_artifacts, commit_stage_checkpoint,
    load_job_manifest, load_job_state, load_latest_valid_checkpoint, next_stage_generation,
    save_job_manifest, save_job_state, sha256_file, stage_generation_dir, write_bytes_atomically,
};
use crate::config::{
    FailurePolicy, PipelineConfig, PipelineOutputFormat, SourceStoragePolicy, sha256_hex,
};
use crate::error::{ErrorSeverity, PipelineError, PipelineErrorCode, PipelineResultError};
use crate::executor::{RealStageExecutor, StageExecutionMeta, StageExecutor};
use crate::preflight::run_preflight;
use crate::progress::{EtaEstimate, EventBus, PipelineEventKind, now_unix_ms};
use crate::stage::{
    DependencyGraph, InvalidationPlan, PipelineStage, StageStatus, plan_incremental_invalidation,
};
use crate::types::{
    CheckpointRecord, FinalValidationReport, JobId, JobManifest, JobState, JobStatus,
    ManualEditRecord, PIPELINE_SCHEMA_VERSION, PipelineOutputInfo, PipelinePlan, PipelineRequest,
    PipelineResult, PipelineStatistics, PreflightReport, StageExecutionRecord,
};
use crate::validation::{build_region_summaries, validate_final_output};

static JOB_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Default workspace locations for local jobs and stage cache (never inside Git repo by default).
#[derive(Debug, Clone)]
pub struct PipelineWorkspacePaths {
    pub jobs_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl PipelineWorkspacePaths {
    /// Resolves local per-user storage paths (`%LOCALAPPDATA%\RuhMangaAIStudio\{jobs,cache\pipeline}`).
    #[must_use]
    pub fn discover_default() -> Self {
        let base = directories::ProjectDirs::from("com", "RuhManga", "RuhMangaAIStudio")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| std::env::temp_dir().join("ruhmanga-ai-studio"));
        Self {
            jobs_dir: base.join("jobs"),
            cache_dir: base.join("cache").join("pipeline"),
        }
    }

    #[must_use]
    pub fn under_root(root: &Path) -> Self {
        Self {
            jobs_dir: root.join("jobs"),
            cache_dir: root.join("cache"),
        }
    }
}

/// GUI-compatible handle to a running background worker job (Phase AC).
#[derive(Debug)]
pub struct BackgroundJobHandle {
    pub job_id: JobId,
    pub cancel_token: CancellationToken,
    pub events: Arc<EventBus>,
    join_handle: JoinHandle<PipelineResultError<PipelineResult>>,
}

impl BackgroundJobHandle {
    pub fn request_pause(&self) {
        self.cancel_token.request_pause();
    }

    pub fn request_cancel(&self) {
        self.cancel_token.request_cancel();
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.join_handle.is_finished()
    }

    pub fn join(self) -> PipelineResultError<PipelineResult> {
        self.join_handle.join().map_err(|_| {
            PipelineError::new(
                PipelineErrorCode::InternalError,
                ErrorSeverity::Fatal,
                false,
                "background pipeline worker thread panicked unexpectedly",
                "Inspect logs and resume the job from the last valid checkpoint.",
            )
            .with_job_id(self.job_id.as_str())
        })?
    }
}

/// Summary row returned by `PipelineEngine::list_jobs`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JobListEntry {
    pub job_id: String,
    pub status: JobStatus,
    pub source_input_path: PathBuf,
    pub target_output_path: PathBuf,
    pub image_width: u32,
    pub image_height: u32,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

/// Orchestration self-test summary (clearly distinguishing fixture orchestration vs real AI models).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PipelineSelfTestReport {
    pub passed: bool,
    pub real_models_used: bool,
    pub mode_label: String,
    pub job_id: String,
    pub final_status: JobStatus,
    pub validation_passed: bool,
    pub outside_allowed_changed_pixels: u64,
    pub resume_verified: bool,
    pub cache_reuse_verified: bool,
    pub total_ms: f64,
}

/// Central end-to-end orchestration engine for RuhManga AI Studio.
pub struct PipelineEngine {
    paths: PipelineWorkspacePaths,
    registry: ModelRegistry,
    storage: ModelStorage,
    runtime_config: RuntimeConfig,
    cache: PipelineStageCache,
    executor: Arc<dyn StageExecutor>,
}

impl std::fmt::Debug for PipelineEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineEngine")
            .field("jobs_dir", &self.paths.jobs_dir)
            .field("cache_dir", &self.paths.cache_dir)
            .finish()
    }
}

impl PipelineEngine {
    /// Creates a production `PipelineEngine` backed by `RealStageExecutor`.
    #[must_use]
    pub fn new(
        paths: PipelineWorkspacePaths,
        registry: ModelRegistry,
        storage: ModelStorage,
        runtime_config: RuntimeConfig,
    ) -> Self {
        let executor: Arc<dyn StageExecutor> = Arc::new(RealStageExecutor::new(
            registry.clone(),
            storage.clone(),
            runtime_config.clone(),
        ));
        Self::with_executor(paths, registry, storage, runtime_config, executor)
    }

    /// Creates a `PipelineEngine` with an explicit `StageExecutor` (used by unit/recovery tests).
    #[must_use]
    pub fn with_executor(
        paths: PipelineWorkspacePaths,
        registry: ModelRegistry,
        storage: ModelStorage,
        runtime_config: RuntimeConfig,
        executor: Arc<dyn StageExecutor>,
    ) -> Self {
        let cache = PipelineStageCache::new(paths.cache_dir.clone());
        Self {
            paths,
            registry,
            storage,
            runtime_config,
            cache,
            executor,
        }
    }

    #[must_use]
    pub fn workspace_paths(&self) -> &PipelineWorkspacePaths {
        &self.paths
    }

    #[must_use]
    pub fn job_dir(&self, job_id: &JobId) -> PathBuf {
        self.paths.jobs_dir.join(job_id.as_str())
    }

    /// Runs model/runtime/font preflight for `config` without loading heavy models into VRAM.
    pub fn preflight(
        &self,
        config: &PipelineConfig,
        stages_needed: Option<&BTreeSet<PipelineStage>>,
    ) -> PipelineResultError<PreflightReport> {
        config.validate()?;
        let default_all: BTreeSet<PipelineStage> = PipelineStage::ALL_ORDERED.into_iter().collect();
        let needed = stages_needed.unwrap_or(&default_all);
        Ok(run_preflight(
            config,
            &self.registry,
            &self.storage,
            &self.runtime_config,
            needed,
            &self.paths.jobs_dir,
        ))
    }

    /// Computes a dry-run `PipelinePlan` (validating input image, DAG order, cache hits, and preflight).
    pub fn plan(&self, req: &PipelineRequest) -> PipelineResultError<PipelinePlan> {
        let mut cfg = req.config.clone();
        cfg.sync_downstream_engine_configs();
        cfg.validate()?;

        let (meta, file_sha, _size) = validate_source_input(&req.input_path, &cfg)?;
        let graph = DependencyGraph::build_default(cfg.ocr_uses_segmentation_masks);
        let ordered = graph.topological_order()?;
        let effective_hash = cfg.effective_fingerprint_sha256()?;

        // Check whether input + detection already exists in cache (metadata-only check if possible).
        let cached_stages = Vec::new();
        let stages_to_execute = ordered.clone();
        let needed: BTreeSet<PipelineStage> = stages_to_execute.iter().copied().collect();
        let preflight = run_preflight(
            &cfg,
            &self.registry,
            &self.storage,
            &self.runtime_config,
            &needed,
            &self.paths.jobs_dir,
        );

        Ok(PipelinePlan {
            schema_version: PIPELINE_SCHEMA_VERSION,
            input_path: req.input_path.clone(),
            image_width: meta.width,
            image_height: meta.height,
            source_file_sha256: file_sha,
            effective_configuration_hash: effective_hash,
            preset: cfg.preset,
            dependency_graph: graph,
            ordered_stages: ordered,
            cached_stages,
            stages_to_execute,
            preflight,
        })
    }

    /// Creates a new persistent job workspace (`jobs/<job-id>/`) with validated source identity.
    pub fn create_job(
        &self,
        req: &PipelineRequest,
        events: Option<&EventBus>,
    ) -> PipelineResultError<(JobId, JobManifest, JobState)> {
        let mut cfg = req.config.clone();
        cfg.sync_downstream_engine_configs();
        cfg.validate()?;

        validate_safe_output_path(&req.input_path, &req.output_path, cfg.overwrite_output)?;
        let (meta, file_sha, file_size) = validate_source_input(&req.input_path, &cfg)?;
        let decoded = decode_image_file(&req.input_path, &cfg.image_limits()).map_err(|e| {
            PipelineError::invalid_input(format!(
                "failed to decode `{}`: {e}",
                req.input_path.display()
            ))
        })?;
        let source_fp = compute_image_fingerprint(&decoded.buffer);

        let counter = JOB_COUNTER.fetch_add(1, Ordering::SeqCst);
        let job_id = JobId::generate(&file_sha, counter);
        let job_dir = self.job_dir(&job_id);
        fs::create_dir_all(job_dir.join("checkpoints"))
            .map_err(|e| PipelineError::from_io(&job_dir, &e))?;
        fs::create_dir_all(job_dir.join("artifacts"))
            .map_err(|e| PipelineError::from_io(&job_dir, &e))?;
        fs::create_dir_all(job_dir.join("output"))
            .map_err(|e| PipelineError::from_io(&job_dir, &e))?;
        fs::create_dir_all(job_dir.join("reports"))
            .map_err(|e| PipelineError::from_io(&job_dir, &e))?;

        let source_local_copy_path =
            if cfg.source_storage_policy == SourceStoragePolicy::ImmutableLocalCopy {
                let ext = req
                    .input_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("img");
                let dst = job_dir.join(format!("source.{ext}"));
                fs::copy(&req.input_path, &dst).map_err(|e| PipelineError::from_io(&dst, &e))?;
                Some(dst)
            } else {
                None
            };

        let graph = DependencyGraph::build_default(cfg.ocr_uses_segmentation_masks);
        let _ = graph.topological_order()?;
        let eff_hash = cfg.effective_fingerprint_sha256()?;
        let now = now_unix_ms();

        let manifest = JobManifest {
            schema_version: PIPELINE_SCHEMA_VERSION,
            job_id: job_id.as_str().to_owned(),
            engine_version: APP_VERSION.to_owned(),
            created_unix_ms: now,
            updated_unix_ms: now,
            source_input_path: req.input_path.clone(),
            source_local_copy_path,
            target_output_path: req.output_path.clone(),
            source_file_sha256: file_sha,
            source_image_fingerprint: source_fp,
            image_width: meta.width,
            image_height: meta.height,
            source_pixel_format: format!("{:?}", decoded.buffer.format()),
            source_file_size_bytes: file_size,
            effective_configuration_hash: eff_hash,
            preset: cfg.preset,
            dependency_graph: graph,
            manual_edits: Vec::new(),
        };

        let mut stages = BTreeMap::new();
        for s in PipelineStage::ALL_ORDERED {
            stages.insert(s, StageExecutionRecord::pending(s));
        }
        let state = JobState {
            schema_version: PIPELINE_SCHEMA_VERSION,
            job_id: job_id.as_str().to_owned(),
            status: JobStatus::Created,
            current_stage: None,
            updated_unix_ms: now,
            total_retries: 0,
            stages,
            final_output_path: None,
            final_output_sha256: None,
            warnings: Vec::new(),
            errors: Vec::new(),
        };

        let scrubbed_cfg = cfg.scrubbed_for_persistence();
        let cfg_bytes = serde_json::to_vec_pretty(&scrubbed_cfg)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&job_dir.join("config.json"), &cfg_bytes)?;
        save_job_manifest(&job_dir, &manifest)?;
        save_job_state(&job_dir, &state)?;

        if let Some(bus) = events {
            bus.emit(
                job_id.as_str(),
                None,
                PipelineEventKind::JobCreated,
                None,
                None,
                Some(0.0),
                None,
                None,
                None,
                format!(
                    "Created job {} for {} ({}x{})",
                    job_id,
                    req.input_path.display(),
                    meta.width,
                    meta.height
                ),
                serde_json::Map::new(),
            );
        }

        Ok((job_id, manifest, state))
    }

    /// Creates AND runs a complete end-to-end job synchronously (`ruhmanga run`).
    pub fn run_new_job(
        &self,
        req: &PipelineRequest,
        cancel: &CancellationToken,
        events: Option<&EventBus>,
    ) -> PipelineResultError<PipelineResult> {
        let (job_id, _, _) = self.create_job(req, events)?;
        self.execute_or_resume_job(&job_id, cancel, events, false)
    }

    /// GUI-compatible non-blocking background execution (Phase AC): runs off the UI thread!
    pub fn run_job_in_background(
        &self,
        req: PipelineRequest,
        events: Arc<EventBus>,
    ) -> PipelineResultError<BackgroundJobHandle> {
        let (job_id, _, _) = self.create_job(&req, Some(&events))?;
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let events_clone = Arc::clone(&events);
        let job_id_clone = job_id.clone();

        let engine_clone = Self {
            paths: self.paths.clone(),
            registry: self.registry.clone(),
            storage: self.storage.clone(),
            runtime_config: self.runtime_config.clone(),
            cache: self.cache.clone(),
            executor: Arc::clone(&self.executor),
        };

        let join_handle = thread::spawn(move || {
            engine_clone.execute_or_resume_job(
                &job_id_clone,
                &cancel_clone,
                Some(&events_clone),
                false,
            )
        });

        Ok(BackgroundJobHandle {
            job_id,
            cancel_token: cancel,
            events,
            join_handle,
        })
    }

    /// Resumes an existing job on a background worker thread (GUI-compatible non-blocking API).
    pub fn resume_job_in_background(
        &self,
        job_id: JobId,
        retry_from_stage: Option<PipelineStage>,
        events: Arc<EventBus>,
    ) -> PipelineResultError<BackgroundJobHandle> {
        if let Some(stage) = retry_from_stage {
            let _ = self.invalidate_stage(
                &job_id,
                stage,
                "explicit_retry_in_background",
                Some(&events),
            )?;
        }
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let events_clone = Arc::clone(&events);
        let job_id_clone = job_id.clone();

        let engine_clone = Self {
            paths: self.paths.clone(),
            registry: self.registry.clone(),
            storage: self.storage.clone(),
            runtime_config: self.runtime_config.clone(),
            cache: self.cache.clone(),
            executor: Arc::clone(&self.executor),
        };

        let join_handle = thread::spawn(move || {
            engine_clone.resume_job(&job_id_clone, &cancel_clone, Some(&events_clone))
        });

        Ok(BackgroundJobHandle {
            job_id,
            cancel_token: cancel,
            events,
            join_handle,
        })
    }

    /// Resumes an existing paused, interrupted, partially completed, failed, or invalidated job!
    pub fn resume_job(
        &self,
        job_id: &JobId,
        cancel: &CancellationToken,
        events: Option<&EventBus>,
    ) -> PipelineResultError<PipelineResult> {
        cancel.clear_pause();
        self.execute_or_resume_job(job_id, cancel, events, true)
    }

    /// Explicitly invalidates `stage` and all its transitive DAG dependents inside `job_id`,
    /// preserving all unaffected upstream stages and checkpoints!
    pub fn invalidate_stage(
        &self,
        job_id: &JobId,
        stage: PipelineStage,
        reason: &str,
        events: Option<&EventBus>,
    ) -> PipelineResultError<InvalidationPlan> {
        let job_dir = self.job_dir(job_id);
        let _lock = JobLockGuard::acquire(
            &job_dir,
            job_id.as_str(),
            JobLockGuard::DEFAULT_STALE_TTL_MS,
        )?;
        let manifest = load_job_manifest(&job_dir)?;
        let mut state = load_job_state(&job_dir)?;

        let plan = plan_incremental_invalidation(
            &manifest.dependency_graph,
            reason,
            &[stage],
            Vec::new(),
            vec![format!("explicit stage invalidation starting at `{stage}`")],
        );

        for &s in &plan.invalidated_stages {
            if let Some(rec) = state.stages.get_mut(&s) {
                rec.status = StageStatus::Invalidated;
                rec.output_verified = false;
                rec.cache_hit = false;
            }
            // Remove latest pointer for invalidated stages so resume won't mistakenly reuse stale latest.
            let latest_ptr = job_dir
                .join("checkpoints")
                .join(format!("{}-latest.json", s.as_str()));
            let _ = fs::remove_file(latest_ptr);

            if let Some(bus) = events {
                bus.emit(
                    job_id.as_str(),
                    Some(s),
                    PipelineEventKind::StageInvalidated,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    format!("Invalidated stage `{s}`: {reason}"),
                    serde_json::Map::new(),
                );
            }
        }

        state.updated_unix_ms = now_unix_ms();
        save_job_state(&job_dir, &state)?;
        Ok(plan)
    }

    /// Updates a job's effective configuration (e.g. changing font family or detection threshold)
    /// and computes & applies the exact minimal DAG invalidation plan (Phase P)!
    pub fn update_job_config_and_invalidate(
        &self,
        job_id: &JobId,
        new_config: &PipelineConfig,
        events: Option<&EventBus>,
    ) -> PipelineResultError<InvalidationPlan> {
        let mut cfg = new_config.clone();
        cfg.sync_downstream_engine_configs();
        cfg.validate()?;

        let job_dir = self.job_dir(job_id);
        let _lock = JobLockGuard::acquire(
            &job_dir,
            job_id.as_str(),
            JobLockGuard::DEFAULT_STALE_TTL_MS,
        )?;
        let mut manifest = load_job_manifest(&job_dir)?;
        let old_cfg = load_job_config(&job_dir)?;
        let mut state = load_job_state(&job_dir)?;

        let mut roots = Vec::new();
        let mut notes = Vec::new();
        if old_cfg.detection != cfg.detection
            || old_cfg.detection_model_id != cfg.detection_model_id
        {
            roots.push(PipelineStage::Detect);
            notes.push(
                "detection config or model changed -> invalidating Detect + all downstream"
                    .to_owned(),
            );
        }
        if old_cfg.segmentation != cfg.segmentation
            || old_cfg.segmentation_model_id != cfg.segmentation_model_id
        {
            roots.push(PipelineStage::Segment);
            notes.push(
                "segmentation config or model changed -> invalidating Segment + dependent stages"
                    .to_owned(),
            );
        }
        if old_cfg.ocr != cfg.ocr || old_cfg.source_language != cfg.source_language {
            roots.push(PipelineStage::Recognize);
            notes.push(
                "OCR config or source language changed -> invalidating Recognize + downstream"
                    .to_owned(),
            );
        }
        let scrubbed_new = cfg.scrubbed_for_persistence();
        let scrubbed_old = old_cfg.scrubbed_for_persistence();
        if scrubbed_old.translation != scrubbed_new.translation
            || scrubbed_old.glossary_path != scrubbed_new.glossary_path
            || scrubbed_old.series_context_path != scrubbed_new.series_context_path
            || scrubbed_old.memory_db_path != scrubbed_new.memory_db_path
            || scrubbed_old.memory_reduced_context != scrubbed_new.memory_reduced_context
            || scrubbed_old.memory_page_id != scrubbed_new.memory_page_id
        {
            roots.push(PipelineStage::Translate);
            notes.push("translation/glossary/context config changed -> invalidating Translate + downstream".to_owned());
        }
        if old_cfg.cleaner != cfg.cleaner {
            roots.push(PipelineStage::Clean);
            notes.push(
                "cleaner config changed -> invalidating Clean + Typeset + Validation".to_owned(),
            );
        }
        if old_cfg.typesetting != cfg.typesetting {
            roots.push(PipelineStage::Typeset);
            notes.push("typesetting/font config changed -> invalidating ONLY Typeset + Validation + Finalize".to_owned());
        }
        if old_cfg.output_format != cfg.output_format {
            roots.push(PipelineStage::ValidateOutput);
            notes
                .push("output format changed -> invalidating ValidateOutput + Finalize".to_owned());
        }

        let new_graph = DependencyGraph::build_default(cfg.ocr_uses_segmentation_masks);
        let plan = plan_incremental_invalidation(
            &new_graph,
            "configuration_update",
            &roots,
            Vec::new(),
            notes,
        );

        for &s in &plan.invalidated_stages {
            if let Some(rec) = state.stages.get_mut(&s) {
                rec.status = StageStatus::Invalidated;
                rec.output_verified = false;
                rec.cache_hit = false;
            }
            if let Some(bus) = events {
                bus.emit(
                    job_id.as_str(),
                    Some(s),
                    PipelineEventKind::StageInvalidated,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    format!("Stage `{s}` invalidated by configuration update"),
                    serde_json::Map::new(),
                );
            }
        }

        // If detection changed, mark any existing manual edits on downstream stages as stale!
        if roots.contains(&PipelineStage::Detect) {
            for edit in &mut manifest.manual_edits {
                if edit.stage != PipelineStage::Detect {
                    edit.stale = true;
                    edit.stale_reason = Some(
                        "upstream detection model/config changed; region IDs may have shifted"
                            .to_owned(),
                    );
                }
            }
        }

        manifest.dependency_graph = new_graph;
        manifest.preset = cfg.preset;
        manifest.effective_configuration_hash = cfg.effective_fingerprint_sha256()?;
        manifest.updated_unix_ms = now_unix_ms();

        let scrubbed = cfg.scrubbed_for_persistence();
        let cfg_bytes = serde_json::to_vec_pretty(&scrubbed)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&job_dir.join("config.json"), &cfg_bytes)?;
        save_job_manifest(&job_dir, &manifest)?;
        state.updated_unix_ms = now_unix_ms();
        save_job_state(&job_dir, &state)?;

        Ok(plan)
    }

    /// Applies an explicit manual Turkish translation edit to ONE `region_id`, preserving
    /// Detection, Segmentation, and OCR untouched, recording manual provenance, and invalidating
    /// ONLY Clean (for authorization revalidation) -> Typeset -> ValidateOutput -> Finalize (Phase P)!
    pub fn apply_manual_translation_edit(
        &self,
        job_id: &JobId,
        source_detection_id: &str,
        new_turkish_text: &str,
    ) -> PipelineResultError<InvalidationPlan> {
        let job_dir = self.job_dir(job_id);
        let _lock = JobLockGuard::acquire(
            &job_dir,
            job_id.as_str(),
            JobLockGuard::DEFAULT_STALE_TTL_MS,
        )?;
        let mut manifest = load_job_manifest(&job_dir)?;
        let mut state = load_job_state(&job_dir)?;

        let prev_gen = state
            .stages
            .get(&PipelineStage::Translate)
            .and_then(|r| r.active_generation)
            .ok_or_else(|| {
                PipelineError::invalid_input(
                    "cannot edit translation before Translate stage has completed",
                )
            })?;
        let prev_path =
            stage_generation_dir(&job_dir, PipelineStage::Translate, prev_gen).join("result.json");
        let raw =
            fs::read_to_string(&prev_path).map_err(|e| PipelineError::from_io(&prev_path, &e))?;
        let mut tr: TranslationResult = serde_json::from_str(&raw)
            .map_err(|e| PipelineError::checkpoint_corrupted(e.to_string()))?;

        let Some(unit) = tr
            .regions
            .iter_mut()
            .find(|u| u.source_detection_id == source_detection_id)
        else {
            return Err(PipelineError::invalid_input(format!(
                "translation region `{source_detection_id}` not found in job `{job_id}`"
            )));
        };

        unit.edited_translation = Some(new_turkish_text.to_owned());
        unit.translated_text = Some(new_turkish_text.to_owned());
        unit.status = TranslationUnitStatus::Success;
        unit.requires_review = false;

        let new_gen = next_stage_generation(&job_dir, PipelineStage::Translate);
        let new_dir = stage_generation_dir(&job_dir, PipelineStage::Translate, new_gen);
        fs::create_dir_all(&new_dir).map_err(|e| PipelineError::from_io(&new_dir, &e))?;
        let bytes = serde_json::to_vec_pretty(&tr)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&new_dir.join("result.json"), &bytes)?;

        let arts = collect_generation_artifacts(&job_dir, &new_dir)?;
        let cp = CheckpointRecord {
            schema_version: PIPELINE_SCHEMA_VERSION,
            checkpoint_id: format!("cp-translate-manual-{new_gen:04}"),
            generation: new_gen,
            job_id: job_id.as_str().to_owned(),
            stage: PipelineStage::Translate,
            engine_version: APP_VERSION.to_owned(),
            stage_version: PipelineStage::Translate.implementation_version().to_owned(),
            source_fingerprint: manifest.source_image_fingerprint.clone(),
            source_file_sha256: manifest.source_file_sha256.clone(),
            effective_configuration_hash: manifest.effective_configuration_hash.clone(),
            cache_key: format!("manual-edit-{new_gen:04}"),
            input_artifact_hashes: BTreeMap::new(),
            output_artifacts: arts.clone(),
            model_identity: Some("manual_operator_edit".to_owned()),
            model_revision: Some("manual".to_owned()),
            font_identity: None,
            completion_status: StageStatus::Completed,
            review_required_regions: tr.regions.iter().filter(|u| u.requires_review).count(),
            timestamp_unix_ms: now_unix_ms(),
        };
        commit_stage_checkpoint(&job_dir, &cp)?;

        if let Some(rec) = state.stages.get_mut(&PipelineStage::Translate) {
            rec.active_generation = Some(new_gen);
            rec.checkpoint_id = Some(cp.checkpoint_id);
            rec.status = StageStatus::Completed;
            rec.manual_provenance = true;
            rec.output_verified = true;
            rec.output_artifacts = arts;
        }

        manifest.manual_edits.push(ManualEditRecord {
            edit_id: format!("edit-tr-{}", now_unix_ms()),
            stage: PipelineStage::Translate,
            region_id: Some(source_detection_id.to_owned()),
            description: "operator updated Turkish translation text".to_owned(),
            timestamp_unix_ms: now_unix_ms(),
            stale: false,
            stale_reason: None,
        });

        let plan = plan_incremental_invalidation(
            &manifest.dependency_graph,
            "manual_translation_edit",
            &[PipelineStage::Clean],
            vec![source_detection_id.to_owned()],
            vec![
                "Preserved Detection, Segmentation, OCR, and manual Turkish translation".to_owned(),
                "Invalidated Clean (re-validate authorization), Typeset, ValidateOutput, Finalize"
                    .to_owned(),
            ],
        );
        for &s in &plan.invalidated_stages {
            if let Some(rec) = state.stages.get_mut(&s) {
                rec.status = StageStatus::Invalidated;
                rec.output_verified = false;
            }
        }

        manifest.updated_unix_ms = now_unix_ms();
        state.updated_unix_ms = now_unix_ms();
        save_job_manifest(&job_dir, &manifest)?;
        save_job_state(&job_dir, &state)?;
        Ok(plan)
    }

    /// Applies an explicit manual OCR source-text correction, preserving Detection & Segmentation,
    /// recording manual provenance, and invalidating Translate (including contextual neighbors) + downstream!
    pub fn apply_manual_ocr_edit(
        &self,
        job_id: &JobId,
        source_detection_id: &str,
        corrected_source_text: &str,
    ) -> PipelineResultError<InvalidationPlan> {
        let job_dir = self.job_dir(job_id);
        let _lock = JobLockGuard::acquire(
            &job_dir,
            job_id.as_str(),
            JobLockGuard::DEFAULT_STALE_TTL_MS,
        )?;
        let mut manifest = load_job_manifest(&job_dir)?;
        let mut state = load_job_state(&job_dir)?;

        let prev_gen = state
            .stages
            .get(&PipelineStage::Recognize)
            .and_then(|r| r.active_generation)
            .ok_or_else(|| PipelineError::invalid_input("OCR stage has not completed yet"))?;
        let prev_path =
            stage_generation_dir(&job_dir, PipelineStage::Recognize, prev_gen).join("result.json");
        let raw =
            fs::read_to_string(&prev_path).map_err(|e| PipelineError::from_io(&prev_path, &e))?;
        let mut ocr: OcrResult = serde_json::from_str(&raw)
            .map_err(|e| PipelineError::checkpoint_corrupted(e.to_string()))?;

        let pos = ocr
            .regions
            .iter()
            .position(|r| r.source_detection_id == source_detection_id)
            .ok_or_else(|| {
                PipelineError::invalid_input(format!(
                    "OCR region `{source_detection_id}` not found in job `{job_id}`"
                ))
            })?;

        // Collect contextual neighbors in reading order that depend on this OCR region.
        let mut affected = vec![source_detection_id.to_owned()];
        if pos > 0 {
            affected.push(ocr.regions[pos - 1].source_detection_id.clone());
        }
        if pos + 1 < ocr.regions.len() {
            affected.push(ocr.regions[pos + 1].source_detection_id.clone());
        }

        ocr.regions[pos].raw_text = corrected_source_text.to_owned();
        ocr.regions[pos].normalized_text = corrected_source_text.to_owned();
        ocr.regions[pos].status = OcrRegionStatus::Recognized;
        ocr.regions[pos].quality.requires_review = false;

        let new_gen = next_stage_generation(&job_dir, PipelineStage::Recognize);
        let new_dir = stage_generation_dir(&job_dir, PipelineStage::Recognize, new_gen);
        fs::create_dir_all(&new_dir).map_err(|e| PipelineError::from_io(&new_dir, &e))?;
        let bytes = serde_json::to_vec_pretty(&ocr)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&new_dir.join("result.json"), &bytes)?;

        let arts = collect_generation_artifacts(&job_dir, &new_dir)?;
        let cp = CheckpointRecord {
            schema_version: PIPELINE_SCHEMA_VERSION,
            checkpoint_id: format!("cp-ocr-manual-{new_gen:04}"),
            generation: new_gen,
            job_id: job_id.as_str().to_owned(),
            stage: PipelineStage::Recognize,
            engine_version: APP_VERSION.to_owned(),
            stage_version: PipelineStage::Recognize.implementation_version().to_owned(),
            source_fingerprint: manifest.source_image_fingerprint.clone(),
            source_file_sha256: manifest.source_file_sha256.clone(),
            effective_configuration_hash: manifest.effective_configuration_hash.clone(),
            cache_key: format!("manual-ocr-edit-{new_gen:04}"),
            input_artifact_hashes: BTreeMap::new(),
            output_artifacts: arts.clone(),
            model_identity: Some("manual_operator_ocr_edit".to_owned()),
            model_revision: Some("manual".to_owned()),
            font_identity: None,
            completion_status: StageStatus::Completed,
            review_required_regions: ocr
                .regions
                .iter()
                .filter(|r| r.quality.requires_review)
                .count(),
            timestamp_unix_ms: now_unix_ms(),
        };
        commit_stage_checkpoint(&job_dir, &cp)?;

        if let Some(rec) = state.stages.get_mut(&PipelineStage::Recognize) {
            rec.active_generation = Some(new_gen);
            rec.checkpoint_id = Some(cp.checkpoint_id);
            rec.status = StageStatus::Completed;
            rec.manual_provenance = true;
            rec.output_verified = true;
            rec.output_artifacts = arts;
        }

        manifest.manual_edits.push(ManualEditRecord {
            edit_id: format!("edit-ocr-{}", now_unix_ms()),
            stage: PipelineStage::Recognize,
            region_id: Some(source_detection_id.to_owned()),
            description: "operator corrected OCR source text".to_owned(),
            timestamp_unix_ms: now_unix_ms(),
            stale: false,
            stale_reason: None,
        });

        let plan = plan_incremental_invalidation(
            &manifest.dependency_graph,
            "manual_ocr_edit",
            &[PipelineStage::Translate],
            affected,
            vec![
                "Preserved Detection, Segmentation, and manually corrected OCR text".to_owned(),
                "Invalidated Translate (including contextual neighbors), Clean, Typeset, ValidateOutput, Finalize".to_owned(),
            ],
        );
        for &s in &plan.invalidated_stages {
            if let Some(rec) = state.stages.get_mut(&s) {
                rec.status = StageStatus::Invalidated;
                rec.output_verified = false;
                rec.manual_provenance = false;
            }
        }

        manifest.updated_unix_ms = now_unix_ms();
        state.updated_unix_ms = now_unix_ms();
        save_job_manifest(&job_dir, &manifest)?;
        save_job_state(&job_dir, &state)?;
        Ok(plan)
    }

    /// Retries a specific failed/invalidated stage (and its downstream dependents) inside `job_id`.
    pub fn retry_stage(
        &self,
        job_id: &JobId,
        stage: PipelineStage,
        cancel: &CancellationToken,
        events: Option<&EventBus>,
    ) -> PipelineResultError<PipelineResult> {
        let _ = self.invalidate_stage(job_id, stage, "explicit_stage_retry", events)?;
        self.resume_job(job_id, cancel, events)
    }

    /// Lists all jobs discovered from filesystem `jobs/` storage cleanly (survives app restarts!).
    pub fn list_jobs(&self) -> PipelineResultError<Vec<JobListEntry>> {
        if !self.paths.jobs_dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.paths.jobs_dir)
            .map_err(|e| PipelineError::from_io(&self.paths.jobs_dir, &e))?
        {
            let entry = entry.map_err(|e| PipelineError::from_io(&self.paths.jobs_dir, &e))?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let (Ok(m), Ok(s)) = (load_job_manifest(&path), load_job_state(&path)) {
                out.push(JobListEntry {
                    job_id: m.job_id,
                    status: s.status,
                    source_input_path: m.source_input_path,
                    target_output_path: m.target_output_path,
                    image_width: m.image_width,
                    image_height: m.image_height,
                    created_unix_ms: m.created_unix_ms,
                    updated_unix_ms: s.updated_unix_ms,
                });
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.created_unix_ms));
        Ok(out)
    }

    /// Inspects a single job's manifest, live state, and optional saved `PipelineResult`.
    pub fn inspect_job(
        &self,
        job_id: &JobId,
    ) -> PipelineResultError<(JobManifest, JobState, Option<PipelineResult>)> {
        let job_dir = self.job_dir(job_id);
        let manifest = load_job_manifest(&job_dir)?;
        let state = load_job_state(&job_dir)?;
        let res_path = job_dir.join("reports").join("pipeline-result.json");
        let res = if res_path.is_file() {
            fs::read_to_string(&res_path)
                .ok()
                .and_then(|s| PipelineResult::from_json_str(&s).ok())
        } else {
            None
        };
        Ok((manifest, state, res))
    }

    /// Verifies a completed job's final output & invariants directly from disk (`ruhmanga pipeline verify`).
    pub fn verify_job(&self, job_id: &JobId) -> PipelineResultError<FinalValidationReport> {
        let job_dir = self.job_dir(job_id);
        let manifest = load_job_manifest(&job_dir)?;
        let cfg = load_job_config(&job_dir)?;
        let state = load_job_state(&job_dir)?;

        let source_path = manifest
            .source_local_copy_path
            .as_deref()
            .unwrap_or(&manifest.source_input_path);
        let orig = decode_image_file(source_path, &cfg.image_limits())
            .map_err(|e| PipelineError::invalid_input(format!("decode source failed: {e}")))?
            .buffer;

        let det: DetectionResult = load_stage_result(&job_dir, &state, PipelineStage::Detect)?;
        let ocr: OcrResult = load_stage_result(&job_dir, &state, PipelineStage::Recognize)?;
        let tr: TranslationResult = load_stage_result(&job_dir, &state, PipelineStage::Translate)?;
        let cln: CleanerResult = load_stage_result(&job_dir, &state, PipelineStage::Clean)?;
        let ts: TypesettingResult = load_stage_result(&job_dir, &state, PipelineStage::Typeset)?;
        let ts_gen = state
            .stages
            .get(&PipelineStage::Typeset)
            .and_then(|r| r.active_generation)
            .ok_or_else(|| {
                PipelineError::checkpoint_corrupted("Typeset stage has no active generation")
            })?;
        let ts_dir = stage_generation_dir(&job_dir, PipelineStage::Typeset, ts_gen);

        let final_path = state
            .final_output_path
            .as_deref()
            .unwrap_or(&manifest.target_output_path);

        Ok(validate_final_output(
            source_path,
            &manifest.source_file_sha256,
            &orig,
            final_path,
            cfg.output_format,
            &det,
            &ocr,
            &tr,
            &cln,
            &ts,
            &ts_dir,
            &cfg.image_limits(),
        ))
    }

    /// Explicitly removes a job's workspace artifacts (NEVER deletes original source input file!).
    pub fn remove_job_artifacts(&self, job_id: &JobId) -> PipelineResultError<()> {
        let job_dir = self.job_dir(job_id);
        if !job_dir.exists() {
            return Err(PipelineError::invalid_input(format!(
                "job `{job_id}` does not exist"
            )));
        }
        // Acquire exclusive lock first so we never delete an actively running job!
        let lock = JobLockGuard::acquire(
            &job_dir,
            job_id.as_str(),
            JobLockGuard::DEFAULT_STALE_TTL_MS,
        )?;
        drop(lock);
        fs::remove_dir_all(&job_dir).map_err(|e| PipelineError::from_io(&job_dir, &e))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Core transactional execution / resume loop
    // -----------------------------------------------------------------------

    fn execute_or_resume_job(
        &self,
        job_id: &JobId,
        cancel: &CancellationToken,
        events: Option<&EventBus>,
        is_resume: bool,
    ) -> PipelineResultError<PipelineResult> {
        let wall_started = Instant::now();
        let job_dir = self.job_dir(job_id);
        let _lock = JobLockGuard::acquire(
            &job_dir,
            job_id.as_str(),
            JobLockGuard::DEFAULT_STALE_TTL_MS,
        )?;

        let manifest = load_job_manifest(&job_dir)?;
        let config = load_job_config(&job_dir)?;
        let mut state = load_job_state(&job_dir)?;

        // Verify source file immutability before resuming or executing!
        let source_path = manifest
            .source_local_copy_path
            .as_deref()
            .unwrap_or(&manifest.source_input_path);
        let (actual_file_sha, _) = sha256_file(source_path)?;
        if actual_file_sha != manifest.source_file_sha256 {
            let err = PipelineError::source_mismatch(format!(
                "source file `{}` SHA-256 changed since job creation (expected {}, got {actual_file_sha})",
                source_path.display(),
                manifest.source_file_sha256
            ))
            .with_job_id(job_id.as_str());
            let _ = transition_job_status(&mut state, JobStatus::Blocked);
            state.errors.push(err.to_record());
            let _ = save_job_state(&job_dir, &state);
            return Err(err);
        }

        let original_img = decode_image_file(source_path, &config.image_limits())
            .map_err(|e| PipelineError::invalid_input(format!("decode source failed: {e}")))?
            .buffer;
        let actual_fp = compute_image_fingerprint(&original_img);
        if actual_fp != manifest.source_image_fingerprint {
            return Err(PipelineError::source_mismatch(
                "decoded source pixel fingerprint does not match job manifest",
            ));
        }

        // Verify existing checkpoints on resume: recover previous valid generation if newest was corrupted,
        // or invalidate ONLY the corrupted stage and its downstream dependents (never wipe the whole job!).
        let ordered = manifest.dependency_graph.topological_order()?;
        if is_resume {
            let mut corrupted_roots = Vec::new();
            for &stage in &ordered {
                let Some(rec) = state.stages.get_mut(&stage) else {
                    continue;
                };
                if rec.status.is_usable() {
                    if let Some((valid_cp, note)) = load_latest_valid_checkpoint(
                        &job_dir,
                        stage,
                        &manifest.source_image_fingerprint,
                        &manifest.source_file_sha256,
                    ) {
                        rec.active_generation = Some(valid_cp.generation);
                        rec.checkpoint_id = Some(valid_cp.checkpoint_id);
                        rec.output_artifacts = valid_cp.output_artifacts;
                        rec.output_verified = true;
                        if let Some(n) = note {
                            state.warnings.push(format!("[recovery:{stage}] {n}"));
                        }
                    } else {
                        state.warnings.push(format!(
                            "[recovery:{stage}] checkpoint/artifact verification failed; invalidating `{stage}` and downstream dependents"
                        ));
                        corrupted_roots.push(stage);
                    }
                } else if matches!(rec.status, StageStatus::Running | StageStatus::Interrupted) {
                    rec.status = StageStatus::Pending;
                }
            }
            for root in corrupted_roots {
                for inv in manifest.dependency_graph.downstream_invalidation_set(root) {
                    if let Some(r) = state.stages.get_mut(&inv) {
                        r.status = StageStatus::Invalidated;
                        r.output_verified = false;
                        r.cache_hit = false;
                    }
                }
            }
            if let Some(bus) = events {
                bus.emit(
                    job_id.as_str(),
                    None,
                    PipelineEventKind::JobResumed,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    format!("Resuming job {}", job_id),
                    serde_json::Map::new(),
                );
            }
        }

        // Transition to Running.
        transition_job_status(&mut state, JobStatus::Running)?;
        save_job_state(&job_dir, &state)?;
        if let Some(bus) = events {
            bus.emit(
                job_id.as_str(),
                None,
                PipelineEventKind::JobStarted,
                None,
                None,
                Some(0.01),
                None,
                None,
                None,
                format!("Started job {} ({:?} preset)", job_id, config.preset),
                serde_json::Map::new(),
            );
        }

        // In-memory typed stage artifacts (avoids redundant JSON/image decode between stages!).
        let mut det_res: Option<DetectionResult> = None;
        let mut seg_res: Option<(SegmentationResult, PathBuf)> = None;
        let mut ocr_res: Option<OcrResult> = None;
        let mut tr_res: Option<TranslationResult> = None;
        let mut cln_res: Option<(CleanerResult, PathBuf)> = None;
        let mut ts_res: Option<(TypesettingResult, PathBuf)> = None;
        let mut final_val: Option<FinalValidationReport> = None;
        let mut cumulative_weight = 0.0f32;

        for &stage in &ordered {
            // Check cooperative cancel BEFORE every stage!
            if cancel.is_cancel_requested() {
                return self.handle_cancelled_exit(
                    &job_dir,
                    &manifest,
                    &config,
                    &mut state,
                    stage,
                    events,
                    wall_started,
                );
            }
            // Check cooperative pause BEFORE every stage (safe checkpoint boundary)!
            if cancel.is_pause_requested() {
                return self.handle_paused_exit(
                    &job_dir,
                    &manifest,
                    &config,
                    &mut state,
                    stage,
                    events,
                    wall_started,
                );
            }

            // Compute exact dependency-scoped cache key for this stage!
            let cache_key = self.compute_stage_cache_key(stage, &manifest, &config, &state)?;

            // Reuse verified in-job checkpoint if usable AND (either manual provenance OR cache_key matches)!
            let already_valid_in_job = state.stages.get(&stage).is_some_and(|r| {
                r.status.is_usable()
                    && r.output_verified
                    && (r.manual_provenance || r.cache_key.as_deref() == Some(cache_key.as_str()))
            });

            if already_valid_in_job {
                self.hydrate_stage_from_job(
                    &job_dir,
                    &state,
                    stage,
                    &mut det_res,
                    &mut seg_res,
                    &mut ocr_res,
                    &mut tr_res,
                    &mut cln_res,
                    &mut ts_res,
                )?;
                cumulative_weight += stage.estimated_weight();
                if let Some(bus) = events {
                    bus.emit(
                        job_id.as_str(),
                        Some(stage),
                        PipelineEventKind::StageCacheHit,
                        Some(1),
                        Some(1),
                        Some(cumulative_weight),
                        None,
                        None,
                        Some(EtaEstimate::unavailable("reused verified job checkpoint")),
                        format!("Reused verified checkpoint for stage `{stage}`"),
                        serde_json::Map::new(),
                    );
                }
                continue;
            }

            // Check persistent cross-job stage cache (when cache_enabled && not ValidateInput/ValidateOutput/Finalize)!
            let cacheable = config.cache_enabled
                && !matches!(
                    stage,
                    PipelineStage::ValidateInput
                        | PipelineStage::ValidateOutput
                        | PipelineStage::Finalize
                );
            if cacheable
                && let Some((entry, files_dir)) = self.cache.lookup_verified(
                    stage,
                    &cache_key,
                    &manifest.source_image_fingerprint,
                )?
            {
                let gen_num = next_stage_generation(&job_dir, stage);
                let gen_dir = stage_generation_dir(&job_dir, stage, gen_num);
                PipelineStageCache::restore_hit_to_generation(&entry, &files_dir, &gen_dir)?;
                let arts = collect_generation_artifacts(&job_dir, &gen_dir)?;
                let cp_start = Instant::now();
                let cp = CheckpointRecord {
                    schema_version: PIPELINE_SCHEMA_VERSION,
                    checkpoint_id: format!("cp-{}-cache-{gen_num:04}", stage.as_str()),
                    generation: gen_num,
                    job_id: job_id.as_str().to_owned(),
                    stage,
                    engine_version: APP_VERSION.to_owned(),
                    stage_version: stage.implementation_version().to_owned(),
                    source_fingerprint: manifest.source_image_fingerprint.clone(),
                    source_file_sha256: manifest.source_file_sha256.clone(),
                    effective_configuration_hash: manifest.effective_configuration_hash.clone(),
                    cache_key: cache_key.clone(),
                    input_artifact_hashes: upstream_hashes(
                        &manifest.dependency_graph,
                        &state,
                        stage,
                    ),
                    output_artifacts: arts.clone(),
                    model_identity: entry.model_identity.clone(),
                    model_revision: entry.model_revision.clone(),
                    font_identity: entry.font_identity.clone(),
                    completion_status: StageStatus::CacheHit,
                    review_required_regions: entry.review_required_regions,
                    timestamp_unix_ms: now_unix_ms(),
                };
                if config.checkpoint_enabled {
                    commit_stage_checkpoint(&job_dir, &cp)?;
                }
                let cp_ms = cp_start.elapsed().as_secs_f64() * 1000.0;

                if let Some(rec) = state.stages.get_mut(&stage) {
                    rec.status = StageStatus::CacheHit;
                    rec.cache_hit = true;
                    rec.cache_key = Some(cache_key);
                    rec.active_generation = Some(gen_num);
                    rec.checkpoint_id = Some(cp.checkpoint_id);
                    rec.model_identity = entry.model_identity;
                    rec.model_revision = entry.model_revision;
                    rec.review_required_regions = entry.review_required_regions;
                    rec.checkpoint_write_ms = cp_ms;
                    rec.output_verified = true;
                    rec.output_artifacts = arts;
                    rec.completion_unix_ms = Some(now_unix_ms());
                }
                save_job_state(&job_dir, &state)?;
                self.hydrate_stage_from_job(
                    &job_dir,
                    &state,
                    stage,
                    &mut det_res,
                    &mut seg_res,
                    &mut ocr_res,
                    &mut tr_res,
                    &mut cln_res,
                    &mut ts_res,
                )?;
                cumulative_weight += stage.estimated_weight();
                if let Some(bus) = events {
                    bus.emit(
                        job_id.as_str(),
                        Some(stage),
                        PipelineEventKind::StageCacheHit,
                        Some(1),
                        Some(1),
                        Some(cumulative_weight),
                        None,
                        None,
                        None,
                        format!("Cache hit for stage `{stage}` (gen-{gen_num:04})"),
                        serde_json::Map::new(),
                    );
                }
                continue;
            }

            // Execute the stage with controlled retry budget (never retries MissingModel/InvalidConfig!).
            let stage_start = Instant::now();
            let start_ms = now_unix_ms();
            state.current_stage = Some(stage);
            if let Some(rec) = state.stages.get_mut(&stage) {
                rec.status = StageStatus::Running;
                rec.start_unix_ms = Some(start_ms);
                rec.cache_hit = false;
            }
            save_job_state(&job_dir, &state)?;

            if let Some(bus) = events {
                bus.emit(
                    job_id.as_str(),
                    Some(stage),
                    PipelineEventKind::StageStarted,
                    Some(0),
                    Some(1),
                    Some(cumulative_weight),
                    None,
                    None,
                    Some(EtaEstimate::unavailable("stage execution started")),
                    format!("Starting stage `{stage}`"),
                    serde_json::Map::new(),
                );
            }

            let mut attempt = 0usize;
            let exec_outcome: PipelineResultError<(u64, StageExecutionMeta)> = loop {
                let gen_num = next_stage_generation(&job_dir, stage);
                let gen_dir = stage_generation_dir(&job_dir, stage, gen_num);
                fs::create_dir_all(&gen_dir).map_err(|e| PipelineError::from_io(&gen_dir, &e))?;

                if let Some(rec) = state.stages.get_mut(&stage) {
                    rec.invocation_count += 1;
                }

                let res = match stage {
                    PipelineStage::ValidateInput => {
                        let meta_payload = serde_json::json!({
                            "schema_version": PIPELINE_SCHEMA_VERSION,
                            "source_file_sha256": manifest.source_file_sha256,
                            "source_image_fingerprint": manifest.source_image_fingerprint,
                            "width": manifest.image_width,
                            "height": manifest.image_height,
                        });
                        let bytes = serde_json::to_vec_pretty(&meta_payload)
                            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
                        write_bytes_atomically(&gen_dir.join("input_validation.json"), &bytes)?;
                        Ok(StageExecutionMeta {
                            model_identity: None,
                            model_revision: None,
                            runtime_identity: Some("ruhmanga-image".to_owned()),
                            effective_provider: Some("cpu_pure_rust".to_owned()),
                            fallback_reason: None,
                            font_identity: None,
                            model_load_ms: 0.0,
                            review_required_regions: 0,
                            warnings: Vec::new(),
                        })
                    }
                    PipelineStage::Detect => self
                        .executor
                        .run_detect(&original_img, &config, &gen_dir, cancel)
                        .map(|(r, m)| {
                            det_res = Some(r);
                            m
                        }),
                    PipelineStage::Segment => {
                        let det = det_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing DetectionResult for Segment",
                            )
                        })?;
                        self.executor
                            .run_segment(&original_img, det, &config, &gen_dir, cancel)
                            .map(|(r, m)| {
                                seg_res = Some((r, gen_dir.clone()));
                                m
                            })
                    }
                    PipelineStage::Recognize => {
                        let det = det_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted("missing DetectionResult for OCR")
                        })?;
                        let seg_opt = if config.ocr_uses_segmentation_masks {
                            seg_res.as_ref().map(|(s, d)| (s, d.as_path()))
                        } else {
                            None
                        };
                        self.executor
                            .run_ocr(&original_img, det, seg_opt, &config, &gen_dir, cancel)
                            .map(|(r, m)| {
                                ocr_res = Some(r);
                                m
                            })
                    }
                    PipelineStage::Translate => {
                        let ocr = ocr_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted("missing OcrResult for Translate")
                        })?;
                        self.executor
                            .run_translate(ocr, &config, &gen_dir, cancel)
                            .map(|(r, m)| {
                                tr_res = Some(r);
                                m
                            })
                    }
                    PipelineStage::Clean => {
                        let det = det_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted("missing DetectionResult for Clean")
                        })?;
                        let (seg, seg_dir) = seg_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing SegmentationResult for Clean",
                            )
                        })?;
                        let ocr = ocr_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted("missing OcrResult for Clean")
                        })?;
                        let tr = tr_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing TranslationResult for Clean",
                            )
                        })?;
                        self.executor
                            .run_clean(
                                &original_img,
                                &manifest.source_file_sha256,
                                det,
                                seg,
                                seg_dir,
                                ocr,
                                tr,
                                &config,
                                &gen_dir,
                                cancel,
                            )
                            .map(|(r, m)| {
                                cln_res = Some((r, gen_dir.clone()));
                                m
                            })
                    }
                    PipelineStage::Typeset => {
                        let det = det_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing DetectionResult for Typeset",
                            )
                        })?;
                        let tr = tr_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing TranslationResult for Typeset",
                            )
                        })?;
                        let (cln, cln_dir) = cln_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted("missing CleanerResult for Typeset")
                        })?;
                        self.executor
                            .run_typeset(
                                &original_img,
                                &manifest.source_file_sha256,
                                det,
                                tr,
                                cln,
                                cln_dir,
                                &config,
                                &gen_dir,
                                cancel,
                            )
                            .map(|(r, m)| {
                                ts_res = Some((r, gen_dir.clone()));
                                m
                            })
                    }
                    PipelineStage::ValidateOutput => {
                        let det = det_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing DetectionResult for ValidateOutput",
                            )
                        })?;
                        let ocr = ocr_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing OcrResult for ValidateOutput",
                            )
                        })?;
                        let tr = tr_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing TranslationResult for ValidateOutput",
                            )
                        })?;
                        let (cln, _) = cln_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing CleanerResult for ValidateOutput",
                            )
                        })?;
                        let (ts, ts_dir) = ts_res.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "missing TypesettingResult for ValidateOutput",
                            )
                        })?;

                        // Encode staged candidate final image inside `gen_dir` according to `config.output_format`.
                        let ts_final_png = ts_dir.join("final.png");
                        let candidate_path = stage_candidate_final_image(
                            &ts_final_png,
                            &gen_dir,
                            config.output_format,
                            &config.image_limits(),
                        )?;

                        let rep = validate_final_output(
                            source_path,
                            &manifest.source_file_sha256,
                            &original_img,
                            &candidate_path,
                            config.output_format,
                            det,
                            ocr,
                            tr,
                            cln,
                            ts,
                            ts_dir,
                            &config.image_limits(),
                        );
                        let bytes = serde_json::to_vec_pretty(&rep)
                            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
                        write_bytes_atomically(&gen_dir.join("validation.json"), &bytes)?;
                        let passed = rep.passed;
                        let issues = rep.issues.clone();
                        final_val = Some(rep);
                        if !passed {
                            Err(PipelineError::new(
                                PipelineErrorCode::OutputValidationFailed,
                                ErrorSeverity::Fatal,
                                false,
                                format!("final technical validation failed: {}", issues.join("; ")),
                                "Inspect validation.json and typesetting pixel integrity before publishing output.",
                            )
                            .with_stage(PipelineStage::ValidateOutput))
                        } else {
                            Ok(StageExecutionMeta {
                                model_identity: None,
                                model_revision: None,
                                runtime_identity: Some("ruhmanga-pipeline-validator".to_owned()),
                                effective_provider: Some("cpu_pure_rust".to_owned()),
                                fallback_reason: None,
                                font_identity: None,
                                model_load_ms: 0.0,
                                review_required_regions: 0,
                                warnings: Vec::new(),
                            })
                        }
                    }
                    PipelineStage::Finalize => {
                        // Transactional output commit: check cancellation right before publishing!
                        if cancel.is_cancel_requested() {
                            return self.handle_cancelled_exit(
                                &job_dir,
                                &manifest,
                                &config,
                                &mut state,
                                stage,
                                events,
                                wall_started,
                            );
                        }
                        let val = final_val.as_ref().ok_or_else(|| {
                            PipelineError::checkpoint_corrupted(
                                "cannot finalize without passed FinalValidationReport",
                            )
                        })?;
                        if !val.passed {
                            return Err(PipelineError::new(
                                PipelineErrorCode::OutputValidationFailed,
                                ErrorSeverity::Fatal,
                                false,
                                "refusing to publish final output because validation did not pass",
                                "Fix validation failures before committing output.",
                            ));
                        }
                        let val_gen = state
                            .stages
                            .get(&PipelineStage::ValidateOutput)
                            .and_then(|r| r.active_generation)
                            .ok_or_else(|| {
                                PipelineError::checkpoint_corrupted(
                                    "missing ValidateOutput generation",
                                )
                            })?;
                        let val_dir =
                            stage_generation_dir(&job_dir, PipelineStage::ValidateOutput, val_gen);
                        let staged_final = val_dir.join(candidate_filename(config.output_format));

                        // Publish inside job workspace `output/final.<ext>` AND target `--output` atomically!
                        let staged_bytes = fs::read(&staged_final)
                            .map_err(|e| PipelineError::from_io(&staged_final, &e))?;
                        let job_out = job_dir
                            .join("output")
                            .join(candidate_filename(config.output_format));
                        write_bytes_atomically(&job_out, &staged_bytes)?;

                        validate_safe_output_path(
                            &manifest.source_input_path,
                            &manifest.target_output_path,
                            config.overwrite_output || is_resume,
                        )?;
                        write_bytes_atomically(&manifest.target_output_path, &staged_bytes)?;

                        let (pub_sha, _) = sha256_file(&manifest.target_output_path)?;
                        state.final_output_path = Some(manifest.target_output_path.clone());
                        state.final_output_sha256 = Some(pub_sha.clone());

                        let marker = serde_json::json!({
                            "schema_version": PIPELINE_SCHEMA_VERSION,
                            "published_path": manifest.target_output_path,
                            "published_sha256": pub_sha,
                            "timestamp_unix_ms": now_unix_ms(),
                        });
                        let mbytes = serde_json::to_vec_pretty(&marker)
                            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
                        write_bytes_atomically(&gen_dir.join("finalize.json"), &mbytes)?;

                        Ok(StageExecutionMeta {
                            model_identity: None,
                            model_revision: None,
                            runtime_identity: Some("ruhmanga-pipeline-commit".to_owned()),
                            effective_provider: Some("cpu_pure_rust".to_owned()),
                            fallback_reason: None,
                            font_identity: None,
                            model_load_ms: 0.0,
                            review_required_regions: 0,
                            warnings: Vec::new(),
                        })
                    }
                };

                match res {
                    Ok(meta) => break Ok((gen_num, meta)),
                    Err(err) => {
                        if err.code == PipelineErrorCode::Cancelled || cancel.is_cancel_requested()
                        {
                            return self.handle_cancelled_exit(
                                &job_dir,
                                &manifest,
                                &config,
                                &mut state,
                                stage,
                                events,
                                wall_started,
                            );
                        }
                        let can_retry = err.retryable
                            && !err.is_non_ignorable_global_error()
                            && attempt < config.retry_policy.max_stage_retries
                            && state.total_retries < config.retry_policy.max_total_pipeline_retries;
                        if can_retry {
                            attempt += 1;
                            state.total_retries += 1;
                            if let Some(rec) = state.stages.get_mut(&stage) {
                                rec.retry_count += 1;
                            }
                            if let Some(bus) = events {
                                bus.emit(
                                    job_id.as_str(),
                                    Some(stage),
                                    PipelineEventKind::RetryScheduled,
                                    None,
                                    None,
                                    Some(cumulative_weight),
                                    None,
                                    None,
                                    None,
                                    format!("Retrying stage `{stage}` (attempt {attempt}): {err}"),
                                    serde_json::Map::new(),
                                );
                            }
                            if config.retry_policy.retry_delay_ms > 0 {
                                thread::sleep(std::time::Duration::from_millis(
                                    config.retry_policy.retry_delay_ms,
                                ));
                            }
                            continue;
                        }
                        break Err(err);
                    }
                }
            };

            match exec_outcome {
                Ok((gen_num, meta)) => {
                    let gen_dir = stage_generation_dir(&job_dir, stage, gen_num);
                    let arts = collect_generation_artifacts(&job_dir, &gen_dir)?;
                    let cp_start = Instant::now();
                    let cp = CheckpointRecord {
                        schema_version: PIPELINE_SCHEMA_VERSION,
                        checkpoint_id: format!("cp-{}-{gen_num:04}", stage.as_str()),
                        generation: gen_num,
                        job_id: job_id.as_str().to_owned(),
                        stage,
                        engine_version: APP_VERSION.to_owned(),
                        stage_version: stage.implementation_version().to_owned(),
                        source_fingerprint: manifest.source_image_fingerprint.clone(),
                        source_file_sha256: manifest.source_file_sha256.clone(),
                        effective_configuration_hash: manifest.effective_configuration_hash.clone(),
                        cache_key: cache_key.clone(),
                        input_artifact_hashes: upstream_hashes(
                            &manifest.dependency_graph,
                            &state,
                            stage,
                        ),
                        output_artifacts: arts.clone(),
                        model_identity: meta.model_identity.clone(),
                        model_revision: meta.model_revision.clone(),
                        font_identity: meta.font_identity.clone(),
                        completion_status: StageStatus::Completed,
                        review_required_regions: meta.review_required_regions,
                        timestamp_unix_ms: now_unix_ms(),
                    };
                    if config.checkpoint_enabled {
                        commit_stage_checkpoint(&job_dir, &cp)?;
                    }
                    let cp_ms = cp_start.elapsed().as_secs_f64() * 1000.0;

                    if cacheable {
                        let _ = self.cache.store_from_generation(
                            stage,
                            &cache_key,
                            &manifest.source_image_fingerprint,
                            StageStatus::Completed,
                            meta.review_required_regions,
                            meta.model_identity.clone(),
                            meta.model_revision.clone(),
                            meta.font_identity.clone(),
                            &gen_dir,
                        );
                    }

                    let stage_dur_ms = stage_start.elapsed().as_secs_f64() * 1000.0;
                    if let Some(rec) = state.stages.get_mut(&stage) {
                        rec.status = StageStatus::Completed;
                        rec.cache_hit = false;
                        rec.cache_key = Some(cache_key);
                        rec.active_generation = Some(gen_num);
                        rec.checkpoint_id = Some(cp.checkpoint_id.clone());
                        rec.model_identity = meta.model_identity;
                        rec.model_revision = meta.model_revision;
                        rec.runtime_identity = meta.runtime_identity;
                        rec.requested_device = Some(format!("{:?}", config.compute_device));
                        rec.effective_provider = meta.effective_provider;
                        rec.fallback_reason = meta.fallback_reason;
                        rec.completion_unix_ms = Some(now_unix_ms());
                        rec.duration_ms = stage_dur_ms;
                        rec.model_load_ms = meta.model_load_ms;
                        rec.checkpoint_write_ms = cp_ms;
                        rec.warning_count = meta.warnings.len();
                        rec.review_required_regions = meta.review_required_regions;
                        rec.output_verified = true;
                        rec.output_artifacts = arts;
                        rec.last_error = None;
                    }
                    state.warnings.extend(meta.warnings);
                    state.updated_unix_ms = now_unix_ms();
                    save_job_state(&job_dir, &state)?;

                    cumulative_weight += stage.estimated_weight();
                    if let Some(bus) = events {
                        bus.emit(
                            job_id.as_str(),
                            Some(stage),
                            PipelineEventKind::CheckpointSaved,
                            Some(1),
                            Some(1),
                            Some(cumulative_weight),
                            None,
                            None,
                            None,
                            format!(
                                "Committed checkpoint {} ({:.1} ms)",
                                cp.checkpoint_id, cp_ms
                            ),
                            serde_json::Map::new(),
                        );
                        bus.emit(
                            job_id.as_str(),
                            Some(stage),
                            PipelineEventKind::StageCompleted,
                            Some(1),
                            Some(1),
                            Some(cumulative_weight),
                            None,
                            None,
                            None,
                            format!("Completed stage `{stage}` in {:.1} ms", stage_dur_ms),
                            serde_json::Map::new(),
                        );
                    }
                }
                Err(err) => {
                    let rec_err = err.to_record();
                    let next_stage_status = if err.code == PipelineErrorCode::Interrupted {
                        StageStatus::Interrupted
                    } else {
                        StageStatus::Failed
                    };
                    if let Some(rec) = state.stages.get_mut(&stage) {
                        rec.status = next_stage_status;
                        rec.error_count += 1;
                        rec.last_error = Some(rec_err.clone());
                        rec.duration_ms = stage_start.elapsed().as_secs_f64() * 1000.0;
                    }
                    state.errors.push(rec_err);
                    let next_job_status = if err.code == PipelineErrorCode::Interrupted {
                        JobStatus::Interrupted
                    } else {
                        JobStatus::Failed
                    };
                    let _ = transition_job_status(&mut state, next_job_status);
                    state.updated_unix_ms = now_unix_ms();
                    let _ = save_job_state(&job_dir, &state);
                    if let Some(bus) = events {
                        bus.emit(
                            job_id.as_str(),
                            Some(stage),
                            if next_job_status == JobStatus::Interrupted {
                                PipelineEventKind::JobInterrupted
                            } else {
                                PipelineEventKind::JobFailed
                            },
                            None,
                            None,
                            Some(cumulative_weight),
                            None,
                            None,
                            None,
                            format!("Stage `{stage}` failed: {err}"),
                            serde_json::Map::new(),
                        );
                    }
                    return Err(err);
                }
            }
        }

        // Compute honest final job status (Completed vs CompletedWithReview vs PartiallyCompleted)!
        let stats = compute_pipeline_statistics(
            det_res.as_ref(),
            seg_res.as_ref().map(|(s, _)| s),
            ocr_res.as_ref(),
            tr_res.as_ref(),
            cln_res.as_ref().map(|(c, _)| c),
            ts_res.as_ref().map(|(t, _)| t),
            &state,
            wall_started.elapsed().as_secs_f64() * 1000.0,
        );

        let final_status = determine_final_job_status(&stats, &config);
        transition_job_status(&mut state, final_status)?;
        state.current_stage = None;
        state.updated_unix_ms = now_unix_ms();
        save_job_state(&job_dir, &state)?;

        let regions = det_res
            .as_ref()
            .map(|d| {
                build_region_summaries(
                    d,
                    ocr_res.as_ref(),
                    tr_res.as_ref(),
                    cln_res.as_ref().map(|(c, _)| c),
                    ts_res.as_ref().map(|(t, _)| t),
                )
            })
            .unwrap_or_default();

        let out_size = state
            .final_output_path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok().map(|m| m.len()));
        let result = PipelineResult {
            schema_version: PIPELINE_SCHEMA_VERSION,
            pipeline_version: APP_VERSION.to_owned(),
            job_id: job_id.as_str().to_owned(),
            status: final_status,
            source_language: format!("{:?}", config.source_language).to_ascii_lowercase(),
            target_language: config.target_language.clone(),
            preset: config.preset,
            source_image_fingerprint: manifest.source_image_fingerprint.clone(),
            source_file_sha256: manifest.source_file_sha256.clone(),
            effective_configuration_hash: manifest.effective_configuration_hash.clone(),
            effective_config: config.scrubbed_for_persistence(),
            statistics: stats,
            stages: state.stages.clone(),
            regions,
            validation: final_val,
            output: PipelineOutputInfo {
                path: state.final_output_path.clone(),
                format: config.output_format,
                width: manifest.image_width,
                height: manifest.image_height,
                sha256: state.final_output_sha256.clone(),
                size_bytes: out_size,
                committed: state.final_output_path.is_some(),
            },
            warnings: state.warnings.clone(),
            errors: state.errors.clone(),
            known_coverage_note: "Coverage metrics reflect only detected target text regions; undetected text regions are a known system limitation and cannot be claimed as 100% translated.".to_owned(),
        };

        let res_bytes = result.to_pretty_json()?.into_bytes();
        write_bytes_atomically(
            &job_dir.join("reports").join("pipeline-result.json"),
            &res_bytes,
        )?;

        if let Some(bus) = events {
            bus.emit(
                job_id.as_str(),
                None,
                PipelineEventKind::JobCompleted,
                Some(1),
                Some(1),
                Some(1.0),
                None,
                None,
                Some(EtaEstimate::measured(0.0, "job complete")),
                format!("Job {} finished with status {:?}", job_id, final_status),
                serde_json::Map::new(),
            );
        }

        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_cancelled_exit(
        &self,
        job_dir: &Path,
        manifest: &JobManifest,
        config: &PipelineConfig,
        state: &mut JobState,
        stage: PipelineStage,
        events: Option<&EventBus>,
        wall_started: Instant,
    ) -> PipelineResultError<PipelineResult> {
        let _ = transition_job_status(state, JobStatus::CancelRequested);
        if let Some(rec) = state.stages.get_mut(&stage) {
            rec.status = StageStatus::Cancelled;
        }
        let _ = transition_job_status(state, JobStatus::Cancelled);
        state.updated_unix_ms = now_unix_ms();
        save_job_state(job_dir, state)?;
        if let Some(bus) = events {
            bus.emit(
                manifest.job_id.as_str(),
                Some(stage),
                PipelineEventKind::JobCancelled,
                None,
                None,
                None,
                None,
                None,
                None,
                format!(
                    "Job {} cancelled cleanly at stage `{stage}`",
                    manifest.job_id
                ),
                serde_json::Map::new(),
            );
        }
        Ok(build_non_terminal_result(
            manifest,
            config,
            state,
            JobStatus::Cancelled,
            wall_started.elapsed().as_secs_f64() * 1000.0,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_paused_exit(
        &self,
        job_dir: &Path,
        manifest: &JobManifest,
        config: &PipelineConfig,
        state: &mut JobState,
        stage: PipelineStage,
        events: Option<&EventBus>,
        wall_started: Instant,
    ) -> PipelineResultError<PipelineResult> {
        let _ = transition_job_status(state, JobStatus::PauseRequested);
        let _ = transition_job_status(state, JobStatus::Paused);
        state.current_stage = Some(stage);
        state.updated_unix_ms = now_unix_ms();
        save_job_state(job_dir, state)?;
        if let Some(bus) = events {
            bus.emit(
                manifest.job_id.as_str(),
                Some(stage),
                PipelineEventKind::JobPaused,
                None,
                None,
                None,
                None,
                None,
                None,
                format!(
                    "Job {} paused safely before stage `{stage}` (all prior checkpoints preserved)",
                    manifest.job_id
                ),
                serde_json::Map::new(),
            );
        }
        Ok(build_non_terminal_result(
            manifest,
            config,
            state,
            JobStatus::Paused,
            wall_started.elapsed().as_secs_f64() * 1000.0,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn hydrate_stage_from_job(
        &self,
        job_dir: &Path,
        state: &JobState,
        stage: PipelineStage,
        det_res: &mut Option<DetectionResult>,
        seg_res: &mut Option<(SegmentationResult, PathBuf)>,
        ocr_res: &mut Option<OcrResult>,
        tr_res: &mut Option<TranslationResult>,
        cln_res: &mut Option<(CleanerResult, PathBuf)>,
        ts_res: &mut Option<(TypesettingResult, PathBuf)>,
    ) -> PipelineResultError<()> {
        let gen_num = state
            .stages
            .get(&stage)
            .and_then(|r| r.active_generation)
            .ok_or_else(|| {
                PipelineError::checkpoint_corrupted(format!(
                    "stage `{stage}` missing active_generation"
                ))
            })?;
        let gen_dir = stage_generation_dir(job_dir, stage, gen_num);
        match stage {
            PipelineStage::Detect => *det_res = Some(load_stage_result(job_dir, state, stage)?),
            PipelineStage::Segment => {
                let s: SegmentationResult = load_stage_result(job_dir, state, stage)?;
                *seg_res = Some((s, gen_dir));
            }
            PipelineStage::Recognize => *ocr_res = Some(load_stage_result(job_dir, state, stage)?),
            PipelineStage::Translate => *tr_res = Some(load_stage_result(job_dir, state, stage)?),
            PipelineStage::Clean => {
                let c: CleanerResult = load_stage_result(job_dir, state, stage)?;
                *cln_res = Some((c, gen_dir));
            }
            PipelineStage::Typeset => {
                let t: TypesettingResult = load_stage_result(job_dir, state, stage)?;
                *ts_res = Some((t, gen_dir));
            }
            PipelineStage::ValidateInput
            | PipelineStage::ValidateOutput
            | PipelineStage::Finalize => {}
        }
        Ok(())
    }

    fn compute_stage_cache_key(
        &self,
        stage: PipelineStage,
        manifest: &JobManifest,
        config: &PipelineConfig,
        state: &JobState,
    ) -> PipelineResultError<String> {
        let input_hashes = upstream_hashes(&manifest.dependency_graph, state, stage);
        let (cfg_json, model_id, model_rev, model_sha, prompt_ver, glossary_sha, ctx_fp, font_id) =
            match stage {
                PipelineStage::ValidateInput => (
                    format!("{}x{}", manifest.image_width, manifest.image_height),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                ),
                PipelineStage::Detect => {
                    let m = self.registry.get(&config.detection_model_id).ok();
                    (
                        serde_json::to_string(&config.detection).unwrap_or_default(),
                        Some(config.detection_model_id.clone()),
                        m.map(|x| x.revision.clone()),
                        m.map(|x| x.sha256.clone()),
                        None,
                        None,
                        None,
                        None,
                    )
                }
                PipelineStage::Segment => {
                    let m = self.registry.get(&config.segmentation_model_id).ok();
                    (
                        serde_json::to_string(&config.segmentation).unwrap_or_default(),
                        Some(config.segmentation_model_id.clone()),
                        m.map(|x| x.revision.clone()),
                        m.map(|x| x.sha256.clone()),
                        None,
                        None,
                        None,
                        None,
                    )
                }
                PipelineStage::Recognize => {
                    let ids = crate::preflight::required_ocr_model_ids(config);
                    let rev_str = ids
                        .iter()
                        .filter_map(|id| {
                            self.registry
                                .get(id)
                                .ok()
                                .map(|m| format!("{id}@{}", m.revision))
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    (
                        format!(
                            "{}|line_ext={}",
                            serde_json::to_string(&config.ocr).unwrap_or_default(),
                            ruhmanga_ocr::OCR_LINE_EXTRACTION_VERSION
                        ),
                        Some(ids.join(",")),
                        Some(rev_str),
                        None,
                        None,
                        None,
                        None,
                        None,
                    )
                }
                PipelineStage::Translate => {
                    let mid = config.translation.effective_model_id().to_owned();
                    let m = self.registry.get(&mid).ok();
                    let gsha = config
                        .glossary_path
                        .as_deref()
                        .and_then(|p| sha256_file(p).ok().map(|(s, _)| s));
                    let csha = config
                        .series_context_path
                        .as_deref()
                        .and_then(|p| sha256_file(p).ok().map(|(s, _)| s));
                    let scrubbed_tr = config.scrubbed_for_persistence().translation;
                    (
                        serde_json::to_string(&scrubbed_tr).unwrap_or_default(),
                        Some(mid),
                        m.map(|x| x.revision.clone()),
                        m.map(|x| x.sha256.clone()),
                        Some(format!(
                            "{:?}:{:?}",
                            config.translation.preset, config.translation.profile
                        )),
                        gsha,
                        csha,
                        None,
                    )
                }
                PipelineStage::Clean => {
                    let mid = config.cleaner.inpainting.model_id.clone();
                    let m = self.registry.get(&mid).ok();
                    (
                        serde_json::to_string(&config.cleaner).unwrap_or_default(),
                        Some(mid),
                        m.map(|x| x.revision.clone()),
                        m.map(|x| x.sha256.clone()),
                        None,
                        None,
                        None,
                        None,
                    )
                }
                PipelineStage::Typeset => {
                    let font_sig = serde_json::to_string(&config.typesetting.default_style)
                        .unwrap_or_default();
                    (
                        serde_json::to_string(&config.typesetting).unwrap_or_default(),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some(sha256_hex(font_sig.as_bytes())),
                    )
                }
                PipelineStage::ValidateOutput | PipelineStage::Finalize => (
                    serde_json::to_string(&config.output_format).unwrap_or_default(),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                ),
            };

        let key_inputs = StageCacheKeyInputs {
            schema_version: PIPELINE_SCHEMA_VERSION,
            stage,
            stage_impl_version: stage.implementation_version().to_owned(),
            engine_version: APP_VERSION.to_owned(),
            source_image_fingerprint: manifest.source_image_fingerprint.clone(),
            stage_config_json: cfg_json,
            input_artifact_hashes: input_hashes,
            model_identity: model_id,
            model_revision: model_rev,
            model_sha256: model_sha,
            runtime_compat: Some(format!("{:?}", config.compute_device)),
            prompt_version: prompt_ver,
            glossary_sha256: glossary_sha,
            context_fingerprint: ctx_fp,
            font_identity: font_id,
        };
        key_inputs.compute_key()
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn validate_source_input(
    input_path: &Path,
    config: &PipelineConfig,
) -> PipelineResultError<(ruhmanga_image::ImageMetadata, String, u64)> {
    if !input_path.is_file() {
        return Err(PipelineError::invalid_input(format!(
            "source image `{}` does not exist or is not a file",
            input_path.display()
        )));
    }
    let (sha, size) = sha256_file(input_path)?;
    let limits = config.image_limits();
    let meta = inspect_image_file(input_path, &limits).map_err(|e| {
        PipelineError::invalid_input(format!(
            "source image `{}` failed content inspection / limits: {e}",
            input_path.display()
        ))
    })?;
    Ok((meta, sha, size))
}

fn validate_safe_output_path(
    input_path: &Path,
    output_path: &Path,
    overwrite: bool,
) -> PipelineResultError<()> {
    if output_path.as_os_str().is_empty() {
        return Err(PipelineError::invalid_input("output path cannot be empty"));
    }
    if let Ok(canon_in) = fs::canonicalize(input_path)
        && let Ok(canon_out) = fs::canonicalize(output_path)
        && canon_in == canon_out
    {
        return Err(PipelineError::invalid_input(
            "output path resolves to the same file as the original input image (overwriting source is forbidden)",
        ));
    }
    if output_path == input_path {
        return Err(PipelineError::invalid_input(
            "output path must differ from original source input path",
        ));
    }
    if output_path.exists() && !overwrite {
        return Err(PipelineError::invalid_input(format!(
            "output file `{}` already exists (pass `--overwrite` to replace)",
            output_path.display()
        )));
    }
    Ok(())
}

fn load_job_config(job_dir: &Path) -> PipelineResultError<PipelineConfig> {
    let path = job_dir.join("config.json");
    let raw = fs::read_to_string(&path).map_err(|e| PipelineError::from_io(&path, &e))?;
    PipelineConfig::from_json_str(&raw)
}

fn load_stage_result<T: serde::de::DeserializeOwned>(
    job_dir: &Path,
    state: &JobState,
    stage: PipelineStage,
) -> PipelineResultError<T> {
    let gen_num = state
        .stages
        .get(&stage)
        .and_then(|r| r.active_generation)
        .ok_or_else(|| {
            PipelineError::checkpoint_corrupted(format!(
                "stage `{stage}` has no committed generation"
            ))
        })?;
    let path = stage_generation_dir(job_dir, stage, gen_num).join("result.json");
    let raw = fs::read_to_string(&path).map_err(|e| PipelineError::from_io(&path, &e))?;
    serde_json::from_str(&raw).map_err(|e| {
        PipelineError::checkpoint_corrupted(format!(
            "failed to parse `{}` result JSON: {e}",
            path.display()
        ))
    })
}

fn transition_job_status(state: &mut JobState, next: JobStatus) -> PipelineResultError<()> {
    if !state.status.can_transition_to(next) {
        return Err(PipelineError::new(
            PipelineErrorCode::InternalError,
            ErrorSeverity::Fatal,
            false,
            format!(
                "illegal job state transition: {:?} -> {:?}",
                state.status, next
            ),
            "Inspect job state.json for corruption before retrying.",
        ));
    }
    state.status = next;
    Ok(())
}

fn upstream_hashes(
    graph: &DependencyGraph,
    state: &JobState,
    stage: PipelineStage,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for &dep in graph.dependencies_of(stage) {
        if let Some(rec) = state.stages.get(&dep) {
            for (k, v) in artifact_hash_map(&rec.output_artifacts) {
                map.insert(format!("{}:{k}", dep.as_str()), v);
            }
        }
    }
    map
}

fn candidate_filename(fmt: PipelineOutputFormat) -> &'static str {
    match fmt {
        PipelineOutputFormat::Png => "final.png",
        PipelineOutputFormat::Jpeg { .. } => "final.jpg",
        PipelineOutputFormat::WebpLossless => "final.webp",
    }
}

fn stage_candidate_final_image(
    typeset_final_png: &Path,
    val_gen_dir: &Path,
    fmt: PipelineOutputFormat,
    limits: &ruhmanga_image::ImageLimits,
) -> PipelineResultError<PathBuf> {
    let dst = val_gen_dir.join(candidate_filename(fmt));
    match fmt {
        PipelineOutputFormat::Png => {
            fs::copy(typeset_final_png, &dst).map_err(|e| PipelineError::from_io(&dst, &e))?;
            Ok(dst)
        }
        PipelineOutputFormat::Jpeg { quality } => {
            let img = decode_image_file(typeset_final_png, limits)
                .map_err(|e| PipelineError::invalid_input(e.to_string()))?
                .buffer;
            let opts = SaveOptions::new(OutputFormat::Jpeg { quality }).with_overwrite(true);
            save_image_file(&img, &dst, None, &opts, limits)
                .map_err(|e| PipelineError::invalid_input(e.to_string()))?;
            Ok(dst)
        }
        PipelineOutputFormat::WebpLossless => {
            let img = decode_image_file(typeset_final_png, limits)
                .map_err(|e| PipelineError::invalid_input(e.to_string()))?
                .buffer;
            let opts = SaveOptions::new(OutputFormat::WebpLossless).with_overwrite(true);
            save_image_file(&img, &dst, None, &opts, limits)
                .map_err(|e| PipelineError::invalid_input(e.to_string()))?;
            Ok(dst)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_pipeline_statistics(
    det: Option<&DetectionResult>,
    seg: Option<&SegmentationResult>,
    ocr: Option<&OcrResult>,
    tr: Option<&TranslationResult>,
    cln: Option<&CleanerResult>,
    ts: Option<&TypesettingResult>,
    state: &JobState,
    wall_ms: f64,
) -> PipelineStatistics {
    let mut s = PipelineStatistics {
        total_wall_ms: wall_ms,
        total_retries: state.total_retries,
        ..PipelineStatistics::default()
    };

    if let Some(d) = det {
        s.detected_bubble_regions = d
            .regions
            .iter()
            .filter(|r| r.class == DetectionClass::Bubble)
            .count();
        s.detected_text_regions = d
            .regions
            .iter()
            .filter(|r| r.class != DetectionClass::Bubble)
            .count();
    }
    if let Some(sg) = seg {
        s.segmented_regions = sg.statistics.segmented_regions;
    }
    if let Some(o) = ocr {
        s.recognized_regions = o
            .regions
            .iter()
            .filter(|r| r.status == OcrRegionStatus::Recognized)
            .count();
        s.failed_ocr_regions = o
            .regions
            .iter()
            .filter(|r| r.status == OcrRegionStatus::Failed)
            .count();
    }
    if let Some(t) = tr {
        s.translated_regions = t
            .regions
            .iter()
            .filter(|u| {
                matches!(
                    u.status,
                    TranslationUnitStatus::Success | TranslationUnitStatus::ReviewRequired
                )
            })
            .count();
        s.intentionally_preserved_regions = t
            .regions
            .iter()
            .filter(|u| {
                u.status == TranslationUnitStatus::Skipped
                    && u.skip_reason
                        .as_deref()
                        .is_some_and(|m| m.contains("punctuation-only silence"))
            })
            .count();
        s.failed_translation_regions = t
            .regions
            .iter()
            .filter(|u| u.status == TranslationUnitStatus::Failed)
            .count();
    }
    if let Some(c) = cln {
        s.cleaned_regions = c
            .regions
            .iter()
            .filter(|r| {
                matches!(
                    r.status,
                    CleaningRegionStatus::Cleaned | CleaningRegionStatus::CleanedReviewRequired
                )
            })
            .count();
        s.failed_cleaning_regions = c
            .regions
            .iter()
            .filter(|r| r.status == CleaningRegionStatus::Failed)
            .count();
    }
    if let Some(t) = ts {
        s.rendered_regions = t
            .layers
            .iter()
            .filter(|l| {
                matches!(
                    l.status,
                    TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
                )
            })
            .count();
        s.preserved_regions = t
            .layers
            .iter()
            .filter(|l| l.status == TextLayerStatus::Preserved)
            .count();
        s.rolled_back_regions = t
            .layers
            .iter()
            .filter(|l| l.status == TextLayerStatus::RolledBack)
            .count();
        s.failed_rendering_regions = t
            .layers
            .iter()
            .filter(|l| l.status == TextLayerStatus::Failed)
            .count();
        s.review_required_regions = t.layers.iter().filter(|l| l.requires_review).count();
    }

    let translatable_regions = s
        .detected_text_regions
        .saturating_sub(s.intentionally_preserved_regions);
    if translatable_regions > 0 {
        s.detected_text_coverage_percent =
            ((s.rendered_regions as f64) * 100.0 / (translatable_regions as f64)).min(100.0);
    } else {
        s.detected_text_coverage_percent = 100.0;
    }

    for rec in state.stages.values() {
        s.sum_stage_ms += rec.duration_ms;
        s.total_model_load_ms += rec.model_load_ms;
        s.total_checkpoint_write_ms += rec.checkpoint_write_ms;
        if rec.cache_hit {
            s.stage_cache_hits += 1;
        } else if rec.invocation_count > 0 {
            s.stage_executions += 1;
        }
    }

    s
}

fn determine_final_job_status(stats: &PipelineStatistics, config: &PipelineConfig) -> JobStatus {
    let any_missing_or_failed = stats.failed_ocr_regions > 0
        || stats.failed_translation_regions > 0
        || stats.failed_cleaning_regions > 0
        || stats.failed_rendering_regions > 0
        || stats.rolled_back_regions > 0;
    if any_missing_or_failed {
        return match config.failure_policy {
            FailurePolicy::FailFast => JobStatus::Failed,
            FailurePolicy::PreserveAndReview => {
                if stats.rendered_regions > 0 || stats.detected_text_regions == 0 {
                    JobStatus::PartiallyCompleted
                } else {
                    JobStatus::CompletedWithReview
                }
            }
        };
    }
    let unresolved_preserved = stats
        .preserved_regions
        .saturating_sub(stats.intentionally_preserved_regions);
    if stats.review_required_regions > 0 || unresolved_preserved > 0 {
        return JobStatus::CompletedWithReview;
    }
    JobStatus::Completed
}

fn build_non_terminal_result(
    manifest: &JobManifest,
    config: &PipelineConfig,
    state: &JobState,
    status: JobStatus,
    wall_ms: f64,
) -> PipelineResult {
    let stats = compute_pipeline_statistics(None, None, None, None, None, None, state, wall_ms);
    PipelineResult {
        schema_version: PIPELINE_SCHEMA_VERSION,
        pipeline_version: APP_VERSION.to_owned(),
        job_id: manifest.job_id.clone(),
        status,
        source_language: format!("{:?}", config.source_language).to_ascii_lowercase(),
        target_language: config.target_language.clone(),
        preset: config.preset,
        source_image_fingerprint: manifest.source_image_fingerprint.clone(),
        source_file_sha256: manifest.source_file_sha256.clone(),
        effective_configuration_hash: manifest.effective_configuration_hash.clone(),
        effective_config: config.scrubbed_for_persistence(),
        statistics: stats,
        stages: state.stages.clone(),
        regions: Vec::new(),
        validation: None,
        output: PipelineOutputInfo {
            path: None,
            format: config.output_format,
            width: manifest.image_width,
            height: manifest.image_height,
            sha256: None,
            size_bytes: None,
            committed: false,
        },
        warnings: state.warnings.clone(),
        errors: state.errors.clone(),
        known_coverage_note: "Job did not complete full translation; partial/intermediate checkpoints are preserved for resume.".to_owned(),
    }
}
