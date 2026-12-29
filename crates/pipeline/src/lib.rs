//! End-to-End Pipeline Orchestration, Job Management, Checkpoint Recovery,
//! Stage-Level Caching, and Incremental Processing for RuhManga AI Studio (`ruhmanga-pipeline`).

pub mod backend;
pub mod cache;
pub mod cancellation;
pub mod checkpoint;
pub mod config;
pub mod engine;
pub mod error;
pub mod executor;
pub mod preflight;
pub mod progress;
pub mod stage;
pub mod types;
pub mod validation;
pub mod worker_executor;
pub mod worker_supervisor;

pub use backend::StudioBackendController;
pub use cache::{
    DEFAULT_STAGE_CACHE_MAX_AGE_DAYS, DEFAULT_STAGE_CACHE_MAX_BYTES, PipelineStageCache,
    StageCacheEntry, StageCacheKeyInputs, StageCacheRetentionPolicy,
};
pub use cancellation::CancellationToken;
pub use checkpoint::{
    JobLockGuard, JobLockInfo, collect_generation_artifacts, commit_stage_checkpoint,
    load_job_manifest, load_job_state, load_latest_valid_checkpoint, next_stage_generation,
    save_job_manifest, save_job_state, sha256_file, stage_checkpoint_path, stage_generation_dir,
    verify_stage_checkpoint, write_bytes_atomically,
};
pub use config::{
    ExecutionMode, FailurePolicy, PIPELINE_CONFIG_SCHEMA_VERSION, PipelineConfig,
    PipelineOutputFormat, PipelineOverrides, PipelinePreset, ResourceBudget, RetryPolicy,
    SourceStoragePolicy, ocr_lang_to_translation_lang, sha256_hex,
};
pub use engine::{
    BackgroundJobHandle, JobListEntry, PipelineEngine, PipelineSelfTestReport,
    PipelineWorkspacePaths,
};
pub use error::{
    ErrorSeverity, PipelineError, PipelineErrorCode, PipelineErrorRecord, PipelineResultError,
};
pub use executor::{RealStageExecutor, StageExecutionMeta, StageExecutor};
pub use preflight::{required_ocr_model_ids, run_preflight};
pub use progress::{EtaEstimate, EtaEstimator, EventBus, PipelineEvent, PipelineEventKind};
pub use stage::{
    DependencyGraph, InvalidationPlan, PipelineStage, StageDependency, StageStatus,
    plan_incremental_invalidation,
};
pub use types::{
    CheckpointRecord, FinalValidationReport, JobId, JobManifest, JobState, JobStatus,
    ManualEditRecord, PIPELINE_SCHEMA_VERSION, PipelineOutputInfo, PipelinePlan,
    PipelineRegionSummary, PipelineRequest, PipelineResult, PipelineStatistics, PreflightCheckItem,
    PreflightReport, StageArtifactRef, StageExecutionRecord, validate_safe_relative_path,
};
pub use validation::{build_region_summaries, validate_final_output};
pub use worker_executor::{IsolatedWorkerStageExecutor, sample_memory_pressure};
pub use worker_supervisor::{
    WorkerHealthState, WorkerSupervisor, WorkerSupervisorConfig, WorkerSupervisorSnapshot,
    resolve_vision_worker_executable,
};
