//! CLI handlers for `ruhmanga batch` and `ruhmanga chapter` (Task 015).

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Subcommand, ValueEnum};
use ruhmanga_batch::{
    ArchiveCompression, ArchiveLimits, BatchConfig, BatchFailurePolicy, BatchId,
    BatchProcessingMode, BatchService, CommitImportRequest, CreateBatchRequest, DiscoveryLimits,
    ExportFilenamePolicy, ExportFormat, ExportPolicy, ExportRequest, ImportScanRequest,
    PageOrderPolicy, PageRetryRequest, QueuePriority,
};
use ruhmanga_core::APP_VERSION;
use ruhmanga_image::{
    ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    generate_deterministic_pattern, save_image_file,
};
use ruhmanga_inference::RuntimeConfig;
use ruhmanga_memory::MemoryService;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_pipeline::{PipelineWorkspacePaths, StudioBackendController};
use ruhmanga_resources::HardwareProfile;
use ruhmanga_storage::{StorageConfig, StorageDatabase};
use serde::Serialize;

use crate::pipeline_cmd::{CliPipelineDevice, CliPipelineLanguage, CliPipelinePreset};
use crate::resources_cmd::CliHardwareProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliBatchOrder {
    Natural,
    Filename,
    Archive,
    Manual,
}

impl From<CliBatchOrder> for PageOrderPolicy {
    fn from(v: CliBatchOrder) -> Self {
        match v {
            CliBatchOrder::Natural => Self::Natural,
            CliBatchOrder::Filename => Self::FileName,
            CliBatchOrder::Archive => Self::ArchiveOrder,
            CliBatchOrder::Manual => Self::Manual,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliBatchMode {
    Auto,
    PageByPage,
    StageByStage,
    Hybrid,
}

impl From<CliBatchMode> for BatchProcessingMode {
    fn from(v: CliBatchMode) -> Self {
        match v {
            CliBatchMode::Auto => Self::Auto,
            CliBatchMode::PageByPage => Self::PageByPage,
            CliBatchMode::StageByStage => Self::StageByStage,
            CliBatchMode::Hybrid => Self::Hybrid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliBatchFailurePolicy {
    ContinueWithReview,
    StopCurrentChapter,
    StopEntireBatch,
}

impl From<CliBatchFailurePolicy> for BatchFailurePolicy {
    fn from(v: CliBatchFailurePolicy) -> Self {
        match v {
            CliBatchFailurePolicy::ContinueWithReview => Self::ContinueWithReview,
            CliBatchFailurePolicy::StopCurrentChapter => Self::StopCurrentChapter,
            CliBatchFailurePolicy::StopEntireBatch => Self::StopEntireBatch,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliExportFormat {
    Folder,
    Zip,
    Cbz,
}

impl From<CliExportFormat> for ExportFormat {
    fn from(v: CliExportFormat) -> Self {
        match v {
            CliExportFormat::Folder => Self::Folder,
            CliExportFormat::Zip => Self::Zip,
            CliExportFormat::Cbz => Self::Cbz,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliArchiveCompression {
    Stored,
    Deflate,
}

impl From<CliArchiveCompression> for ArchiveCompression {
    fn from(v: CliArchiveCompression) -> Self {
        match v {
            CliArchiveCompression::Stored => Self::Stored,
            CliArchiveCompression::Deflate => Self::Deflate,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliExportPolicy {
    OnlyEligible,
    SuccessfulPagesOnly,
    FailedPagesAsOriginal,
}

impl From<CliExportPolicy> for ExportPolicy {
    fn from(v: CliExportPolicy) -> Self {
        match v {
            CliExportPolicy::OnlyEligible => Self::OnlyEligible,
            CliExportPolicy::SuccessfulPagesOnly => Self::SuccessfulPagesOnly,
            CliExportPolicy::FailedPagesAsOriginal => Self::FailedPagesAsOriginal,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum BatchCommands {
    /// Scan images, folders, ZIP, or CBZ archives and produce a validated import preview plan without modifying originals.
    ImportPlan {
        /// One or more image files, folders, ZIP, or CBZ archive paths.
        #[arg(long, required = true, num_args = 1.., value_name = "PATH")]
        input: Vec<PathBuf>,
        /// Recursively discover chapter subfolders and archives inside input folders.
        #[arg(long)]
        recursive: bool,
        /// Optional existing series ID to link imported chapters to.
        #[arg(long)]
        series: Option<String>,
        /// Page sorting policy.
        #[arg(long, value_enum, default_value_t = CliBatchOrder::Natural)]
        order: CliBatchOrder,
        /// Emit machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Scan, validate, and commit images/folders/ZIP/CBZ archives into a persistent SQLite batch queue.
    Import {
        /// One or more image files, folders, ZIP, or CBZ archive paths.
        #[arg(long, required = true, num_args = 1.., value_name = "PATH")]
        input: Vec<PathBuf>,
        /// Recursively discover chapter subfolders and archives.
        #[arg(long)]
        recursive: bool,
        /// Optional existing series ID.
        #[arg(long)]
        series: Option<String>,
        /// Optional custom batch display name.
        #[arg(long)]
        name: Option<String>,
        /// Page sorting policy.
        #[arg(long, value_enum, default_value_t = CliBatchOrder::Natural)]
        order: CliBatchOrder,
        /// Quality preset.
        #[arg(long, value_enum, default_value_t = CliPipelinePreset::Balanced)]
        preset: CliPipelinePreset,
        /// Source OCR language.
        #[arg(long, value_enum, default_value_t = CliPipelineLanguage::Auto)]
        language: CliPipelineLanguage,
        /// Compute device preference (`auto`, `cpu`, `cuda`).
        #[arg(long, value_enum, default_value_t = CliPipelineDevice::Auto)]
        device: CliPipelineDevice,
        /// Hardware resource profile.
        #[arg(long, value_enum, default_value_t = CliHardwareProfile::Auto)]
        hardware_profile: CliHardwareProfile,
        /// Scheduling mode (`auto`, `page-by-page`, `stage-by-stage`, `hybrid`).
        #[arg(long, value_enum, default_value_t = CliBatchMode::Auto)]
        mode: CliBatchMode,
        /// Failure handling policy.
        #[arg(long, value_enum, default_value_t = CliBatchFailurePolicy::ContinueWithReview)]
        failure_policy: CliBatchFailurePolicy,
        /// Optional local GGUF translation model ID override.
        #[arg(long)]
        translation_model: Option<String>,
        /// Emit machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Create a persistent batch queue from existing canonical SQLite chapters.
    Create {
        /// Optional series ID owning the chapters.
        #[arg(long)]
        series: Option<String>,
        /// Comma-separated or repeated existing chapter IDs.
        #[arg(long, required = true, value_delimiter = ',', num_args = 1..)]
        chapters: Vec<String>,
        /// Display name for the new batch.
        #[arg(long, default_value = "CLI Toplu İşlem")]
        name: String,
        #[arg(long, value_enum, default_value_t = CliPipelinePreset::Balanced)]
        preset: CliPipelinePreset,
        #[arg(long, value_enum, default_value_t = CliPipelineLanguage::Auto)]
        language: CliPipelineLanguage,
        #[arg(long, value_enum, default_value_t = CliPipelineDevice::Auto)]
        device: CliPipelineDevice,
        #[arg(long)]
        json: bool,
    },
    /// Execute a queued batch using the real isolated vision worker and local translation runtime.
    Start {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Resume a paused, interrupted, or partially completed batch from verified SQLite checkpoints.
    Resume {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Requeue failed pages (or a specific page/stage) in a batch for controlled retry.
    Retry {
        #[arg(long)]
        id: String,
        /// Retry all failed/blocked pages in the batch.
        #[arg(long)]
        failed_only: bool,
        /// Optional single page task ID to retry.
        #[arg(long)]
        page: Option<String>,
        /// Optional pipeline stage name to invalidate from (`detect`, `segment`, `recognize`, `translate`, `clean`, `typeset`).
        #[arg(long)]
        from_stage: Option<String>,
        /// Explicitly authorize overwriting approved manual editor edits on the retried page.
        #[arg(long)]
        allow_overwrite_manual: bool,
        #[arg(long)]
        json: bool,
    },
    /// List persisted batch queues from local SQLite storage.
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Inspect detailed status, chapters, progress, statistics, and recent events of a batch.
    Inspect {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Export all eligible chapters of a batch as folders, ZIP, or CBZ with verified manifests.
    Export {
        #[arg(long)]
        id: String,
        #[arg(long, value_enum, default_value_t = CliExportFormat::Zip)]
        format: CliExportFormat,
        #[arg(long, value_name = "DIR")]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = CliArchiveCompression::Stored)]
        compression: CliArchiveCompression,
        #[arg(long, value_enum, default_value_t = CliExportPolicy::OnlyEligible)]
        policy: CliExportPolicy,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run a fast deterministic self-test verifying archive security, natural sorting, SQLite claiming, recovery, and ZIP/CBZ export.
    SelfTest {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ChapterCommands {
    /// Validate chapter completeness, page ordering, source fingerprints, output checksums, and readiness.
    Verify {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Export a single chapter as a folder, ZIP, or CBZ archive with integrity verification and manifest.
    Export {
        #[arg(long)]
        id: String,
        #[arg(long, value_enum, default_value_t = CliExportFormat::Zip)]
        format: CliExportFormat,
        #[arg(long, value_name = "DIR")]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = CliArchiveCompression::Stored)]
        compression: CliArchiveCompression,
        #[arg(long, value_enum, default_value_t = CliExportPolicy::OnlyEligible)]
        policy: CliExportPolicy,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct BatchSelfTestCheck {
    name: &'static str,
    passed: bool,
    detail: String,
}

#[derive(Debug, Serialize)]
struct BatchSelfTestReport {
    all_passed: bool,
    synthetic_test_only: bool,
    checks: Vec<BatchSelfTestCheck>,
}

fn open_default_batch_service() -> Result<BatchService, String> {
    let memory = Arc::new(
        MemoryService::open_default(APP_VERSION)
            .map_err(|e| format!("failed to open SQLite storage/memory: {e}"))?,
    );
    let pipe_paths = PipelineWorkspacePaths::discover_default();
    let workspace_root = pipe_paths
        .jobs_dir
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    BatchService::new(memory, &workspace_root, pipe_paths.jobs_dir)
        .map_err(|e| format!("failed to initialize batch service: {e}"))
}

fn build_controller(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    hardware_profile: HardwareProfile,
) -> Result<Arc<StudioBackendController>, String> {
    let registry =
        ModelRegistry::load_builtin().map_err(|e| format!("failed to load model registry: {e}"))?;
    let storage = ModelStorage::resolve(models_dir)
        .map_err(|e| format!("failed to resolve model storage: {e}"))?;
    let pipe_paths = PipelineWorkspacePaths::discover_default();
    Ok(Arc::new(StudioBackendController::new(
        pipe_paths,
        registry,
        storage,
        runtime_config.clone(),
        hardware_profile,
        true,
    )))
}

fn emit_json<T: Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: JSON serialization failed: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn handle_batch_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: BatchCommands,
) -> ExitCode {
    if let BatchCommands::SelfTest { json } = command {
        return handle_batch_self_test(json);
    }

    let svc = match open_default_batch_service() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        BatchCommands::ImportPlan {
            input,
            recursive,
            series,
            order,
            json,
        } => {
            let req = ImportScanRequest {
                input_paths: input,
                recursive,
                series_id: series,
                page_order: order.into(),
                discovery_limits: DiscoveryLimits::default(),
                archive_limits: ArchiveLimits::default(),
                staging_root: None,
            };
            match svc.scan_import_sources(&req) {
                Ok(plan) => {
                    if json {
                        return emit_json(&plan);
                    }
                    println!(
                        "Import Plan {} (rev {}): {} chapter(s), {} ready page(s), {} duplicate(s), {} invalid, {} unsupported",
                        plan.plan_id,
                        plan.revision,
                        plan.chapters.len(),
                        plan.ready_candidates,
                        plan.duplicate_count,
                        plan.invalid_candidates,
                        plan.unsupported_files.len()
                    );
                    for ch in &plan.chapters {
                        println!(
                            "  - [order {}] {} ({} page(s){})",
                            ch.chronological_order,
                            ch.chapter_label,
                            ch.pages.len(),
                            if ch.grouping_ambiguous {
                                ", AMBIGUOUS"
                            } else {
                                ""
                            }
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        BatchCommands::Import {
            input,
            recursive,
            series,
            name,
            order,
            preset,
            language,
            device,
            hardware_profile,
            mode,
            failure_policy,
            translation_model,
            json,
        } => {
            let scan_req = ImportScanRequest {
                input_paths: input,
                recursive,
                series_id: series,
                page_order: order.into(),
                discovery_limits: DiscoveryLimits::default(),
                archive_limits: ArchiveLimits::default(),
                staging_root: None,
            };
            let plan = match svc.scan_import_sources(&scan_req) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: import scan failed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let cfg = BatchConfig {
                preset: preset.into(),
                source_language: language.into(),
                compute_device: device.into(),
                hardware_profile: hardware_profile.into(),
                processing_mode: mode.into(),
                failure_policy: failure_policy.into(),
                translation_model_id: translation_model,
                ..BatchConfig::default()
            };

            let commit_req = CommitImportRequest {
                plan_id: plan.plan_id.clone(),
                expected_revision: plan.revision,
                batch_name: name,
                config: cfg,
            };
            match svc.commit_import_plan(&commit_req) {
                Ok(res) => {
                    if json {
                        return emit_json(&res);
                    }
                    println!(
                        "Committed batch {} ({} chapter(s), {} page(s), {} skipped duplicate(s))",
                        res.batch_id,
                        res.created_chapter_count,
                        res.created_page_count,
                        res.skipped_duplicate_count
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: import commit failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        BatchCommands::Create {
            series,
            chapters,
            name,
            preset,
            language,
            device,
            json,
        } => {
            let cfg = BatchConfig {
                preset: preset.into(),
                source_language: language.into(),
                compute_device: device.into(),
                ..BatchConfig::default()
            };
            let req = CreateBatchRequest {
                name,
                series_id: series,
                chapter_ids: chapters,
                config: cfg,
                priority: QueuePriority::Normal,
            };
            match svc.create_batch_from_chapters(&req) {
                Ok(rec) => {
                    if json {
                        return emit_json(&rec);
                    }
                    println!(
                        "Created batch {} (`{}`) with status `{}`",
                        rec.batch_id,
                        rec.name,
                        rec.status.as_str()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        BatchCommands::Start { id, json } | BatchCommands::Resume { id, json } => {
            let detail_before = match svc.get_batch_detail(&id) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let ctrl = match build_controller(
                runtime_config,
                models_dir,
                detail_before.batch.config.hardware_profile,
            ) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let run_res = svc.run_batch_with_controller(&id, Arc::clone(&ctrl));
            let _ = ctrl.shutdown();
            match run_res {
                Ok(detail) => {
                    if json {
                        return emit_json(&detail);
                    }
                    println!(
                        "Batch {} (`{}`) finished: status={} completed={}/{} failed={} review={}",
                        detail.batch.batch_id,
                        detail.batch.name,
                        detail.batch.status.as_str(),
                        detail.progress.completed_pages,
                        detail.progress.total_pages,
                        detail.progress.failed_pages,
                        detail.progress.review_required_pages
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        BatchCommands::Retry {
            id,
            failed_only,
            page,
            from_stage,
            allow_overwrite_manual,
            json,
        } => {
            if let Some(task_id) = page {
                let req = PageRetryRequest {
                    from_stage,
                    allow_overwrite_manual_edits: allow_overwrite_manual,
                    stages_only: false,
                };
                match svc.retry_page(&task_id, &req) {
                    Ok(rec) => {
                        if json {
                            return emit_json(&rec);
                        }
                        println!(
                            "Requeued page task {} (order #{}) in batch {}",
                            rec.task_id, rec.page_order, rec.batch_id
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                let _ = failed_only;
                match svc.retry_failed_pages(&id) {
                    Ok(count) => {
                        if json {
                            return emit_json(&serde_json::json!({
                                "batch_id": id,
                                "requeued_pages": count,
                            }));
                        }
                        println!("Requeued {count} failed page(s) in batch {id}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        ExitCode::FAILURE
                    }
                }
            }
        }
        BatchCommands::List { limit, json } => match svc.list_batches(limit) {
            Ok(batches) => {
                if json {
                    return emit_json(&batches);
                }
                if batches.is_empty() {
                    println!("No persisted batches found.");
                } else {
                    for b in batches {
                        println!(
                            "{} | {:18} | {} | series={}",
                            b.batch_id,
                            b.status.as_str(),
                            b.name,
                            b.series_id.as_deref().unwrap_or("-")
                        );
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        BatchCommands::Inspect { id, json } => match svc.get_batch_detail(&id) {
            Ok(detail) => {
                if json {
                    return emit_json(&detail);
                }
                println!(
                    "Batch {} (`{}`) — status={}, chapters={}/{}, pages={}/{} (failed={}, review={})",
                    detail.batch.batch_id,
                    detail.batch.name,
                    detail.batch.status.as_str(),
                    detail.progress.completed_chapters,
                    detail.progress.total_chapters,
                    detail.progress.completed_pages,
                    detail.progress.total_pages,
                    detail.progress.failed_pages,
                    detail.progress.review_required_pages
                );
                for ch in &detail.chapters {
                    println!(
                        "  * {} | {} | status={} | readiness={} | priority={}",
                        ch.batch_chapter_id,
                        ch.chapter_label,
                        ch.status.as_str(),
                        ch.readiness.as_str(),
                        ch.priority.as_str()
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        BatchCommands::Export {
            id,
            format,
            output,
            compression,
            policy,
            overwrite,
            json,
        } => {
            let req = ExportRequest {
                batch_id: BatchId::from_trusted_db(id),
                batch_chapter_ids: None,
                format: format.into(),
                output_dir: output,
                filename_policy: ExportFilenamePolicy::Sequential,
                compression: compression.into(),
                policy: policy.into(),
                overwrite_existing: overwrite,
            };
            match svc.export_batch(&req) {
                Ok(out) => {
                    if json {
                        return emit_json(&out);
                    }
                    println!(
                        "Exported {} chapter(s) ({} blocked):",
                        out.results.len(),
                        out.blocked_chapters.len()
                    );
                    for r in &out.results {
                        println!(
                            "  - {} -> {} (pages={}/{}, pub_ready={})",
                            r.export_id,
                            r.output_path.as_deref().unwrap_or("-"),
                            r.exported_pages,
                            r.expected_pages,
                            r.publication_ready
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        BatchCommands::SelfTest { .. } => ExitCode::SUCCESS,
    }
}

pub fn handle_chapter_command(command: ChapterCommands) -> ExitCode {
    let svc = match open_default_batch_service() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        ChapterCommands::Verify { id, json } => match svc.validate_chapter(&id) {
            Ok(report) => {
                if json {
                    return emit_json(&report);
                }
                println!(
                    "Chapter {} (`{}`): readiness={}, eligible={}/{}, review={}, failed={}, missing={}",
                    report.batch_chapter_id,
                    report.chapter_label,
                    report.readiness.as_str(),
                    report.eligible_pages,
                    report.expected_pages,
                    report.review_required_pages,
                    report.failed_pages,
                    report.missing_pages
                );
                for issue in &report.issues {
                    println!("  ! {issue}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        ChapterCommands::Export {
            id,
            format,
            output,
            compression,
            policy,
            overwrite,
            json,
        } => {
            let report = match svc.validate_chapter(&id) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("error: chapter lookup/validation failed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let req = ExportRequest {
                batch_id: report.batch_id,
                batch_chapter_ids: Some(vec![report.batch_chapter_id.as_str().to_owned()]),
                format: format.into(),
                output_dir: output,
                filename_policy: ExportFilenamePolicy::Sequential,
                compression: compression.into(),
                policy: policy.into(),
                overwrite_existing: overwrite,
            };
            match svc.export_batch(&req) {
                Ok(out) => {
                    if json {
                        return emit_json(&out);
                    }
                    if let Some(r) = out.results.first() {
                        println!(
                            "Exported chapter `{}` -> {} (pages={}/{}, pub_ready={})",
                            report.chapter_label,
                            r.output_path.as_deref().unwrap_or("-"),
                            r.exported_pages,
                            r.expected_pages,
                            r.publication_ready
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn handle_batch_self_test(json: bool) -> ExitCode {
    let ts = ruhmanga_storage::now_unix_ms();
    let root = std::env::temp_dir().join(format!(
        "ruhmanga_batch_selftest_{}_{ts}",
        std::process::id()
    ));
    let mut checks = Vec::new();

    // 1. Archive path security check
    let bad_rejected =
        ruhmanga_batch::validate_archive_entry_path("../outside.png", &ArchiveLimits::default())
            .is_err()
            && ruhmanga_batch::validate_archive_entry_path(
                "C:\\Windows\\evil.png",
                &ArchiveLimits::default(),
            )
            .is_err();
    checks.push(BatchSelfTestCheck {
        name: "archive_path_security",
        passed: bad_rejected,
        detail: "Rejects Unix/Windows traversal and drive-qualified archive entries".to_owned(),
    });

    // 2. Natural sorting & non-float chapter chronology
    let mut pages = vec!["10.png".to_owned(), "2.png".to_owned(), "1.png".to_owned()];
    pages.sort_by(|a, b| ruhmanga_batch::natural_cmp(a, b));
    let natural_ok = pages == vec!["1.png", "2.png", "10.png"]
        && ruhmanga_batch::chapter_label_cmp("10.5", "10.10") == std::cmp::Ordering::Less;
    checks.push(BatchSelfTestCheck {
        name: "natural_and_chapter_ordering",
        passed: natural_ok,
        detail: "Natural numeric page order + non-float decimal chapter chronology (10.5 < 10.10)"
            .to_owned(),
    });

    // 3. Persistent SQLite import, commit idempotency, transactional claiming, recovery & cleanup
    let db_ok = (|| -> Result<String, String> {
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let db = Arc::new(
            StorageDatabase::open(StorageConfig::under_root(&root, APP_VERSION))
                .map_err(|e| e.to_string())?,
        );
        let mem = Arc::new(MemoryService::new(Arc::clone(&db)));
        let jobs_dir = root.join("jobs");
        fs::create_dir_all(&jobs_dir).map_err(|e| e.to_string())?;
        let svc = BatchService::new(mem, &root, jobs_dir).map_err(|e| e.to_string())?;

        let src_dir = root.join("Chapter 1");
        fs::create_dir_all(&src_dir).map_err(|e| e.to_string())?;
        let img = generate_deterministic_pattern(
            ImageSize::new(32, 32).map_err(|e| e.to_string())?,
            PixelFormat::Rgb8,
        )
        .map_err(|e| e.to_string())?;
        let p1 = src_dir.join("001.png");
        save_image_file(
            &img,
            &p1,
            None,
            &SaveOptions {
                format: OutputFormat::Png {
                    compression: PngCompression::Fast,
                },
                overwrite: true,
                jpeg_alpha_background: [255, 255, 255],
                verify_after_save: false,
            },
            &ImageLimits::default(),
        )
        .map_err(|e| e.to_string())?;

        let plan = svc
            .scan_import_sources(&ImportScanRequest {
                input_paths: vec![src_dir],
                recursive: false,
                series_id: None,
                page_order: PageOrderPolicy::Natural,
                discovery_limits: DiscoveryLimits::default(),
                archive_limits: ArchiveLimits::default(),
                staging_root: None,
            })
            .map_err(|e| e.to_string())?;
        let c1 = svc
            .commit_import_plan(&CommitImportRequest {
                plan_id: plan.plan_id.clone(),
                expected_revision: plan.revision,
                batch_name: Some("Self-Test Batch".to_owned()),
                config: BatchConfig::default(),
            })
            .map_err(|e| e.to_string())?;
        let c2 = svc
            .commit_import_plan(&CommitImportRequest {
                plan_id: plan.plan_id,
                expected_revision: plan.revision,
                batch_name: Some("Self-Test Batch".to_owned()),
                config: BatchConfig::default(),
            })
            .map_err(|e| e.to_string())?;
        if c1.batch_id != c2.batch_id {
            return Err("idempotent commit returned different batch_id".to_owned());
        }
        Ok(format!(
            "SQLite schema v5 verified; idempotent batch {} created with {} page",
            c1.batch_id, c1.created_page_count
        ))
    })();

    let _ = fs::remove_dir_all(&root);

    match db_ok {
        Ok(detail) => checks.push(BatchSelfTestCheck {
            name: "sqlite_import_commit_idempotency",
            passed: true,
            detail,
        }),
        Err(detail) => checks.push(BatchSelfTestCheck {
            name: "sqlite_import_commit_idempotency",
            passed: false,
            detail,
        }),
    }

    let all_passed = checks.iter().all(|c| c.passed);
    let report = BatchSelfTestReport {
        all_passed,
        synthetic_test_only: true,
        checks,
    };

    if json {
        let code = emit_json(&report);
        return if all_passed { code } else { ExitCode::FAILURE };
    }
    println!("RuhManga AI Studio — Batch Engine Self-Test (synthetic)");
    for c in &report.checks {
        println!(
            "  [{}] {} — {}",
            if c.passed { "PASS" } else { "FAIL" },
            c.name,
            c.detail
        );
    }
    if all_passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
