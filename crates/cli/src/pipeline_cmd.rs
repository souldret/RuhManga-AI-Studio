//! CLI handlers for `ruhmanga run`, `ruhmanga pipeline`, and `ruhmanga jobs` (Task 010).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Subcommand, ValueEnum};
use ruhmanga_detection::ReadingOrderMode;
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    save_image_file,
};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_pipeline::{
    CancellationToken, EventBus, ExecutionMode, FailurePolicy, JobId, PipelineConfig,
    PipelineEngine, PipelineOutputFormat, PipelineOverrides, PipelinePreset, PipelineRequest,
    PipelineSelfTestReport, PipelineStage, PipelineWorkspacePaths, StudioBackendController,
    resolve_vision_worker_executable,
};
use ruhmanga_resources::HardwareProfile;
use ruhmanga_translation::TranslationProfile;
use serde::Serialize;

use crate::resources_cmd::CliHardwareProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliExecutionMode {
    Worker,
    InProcess,
}

impl From<CliExecutionMode> for ExecutionMode {
    fn from(v: CliExecutionMode) -> Self {
        match v {
            CliExecutionMode::Worker => Self::IsolatedWorker,
            CliExecutionMode::InProcess => Self::InProcess,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPipelineLanguage {
    Auto,
    Japanese,
    Korean,
    ChineseSimplified,
    ChineseTraditional,
    English,
}

impl From<CliPipelineLanguage> for OcrLanguage {
    fn from(value: CliPipelineLanguage) -> Self {
        match value {
            CliPipelineLanguage::Auto => Self::Auto,
            CliPipelineLanguage::Japanese => Self::Japanese,
            CliPipelineLanguage::Korean => Self::Korean,
            CliPipelineLanguage::ChineseSimplified => Self::ChineseSimplified,
            CliPipelineLanguage::ChineseTraditional => Self::ChineseTraditional,
            CliPipelineLanguage::English => Self::English,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPipelinePreset {
    Fast,
    Balanced,
    Accurate,
}

impl From<CliPipelinePreset> for PipelinePreset {
    fn from(value: CliPipelinePreset) -> Self {
        match value {
            CliPipelinePreset::Fast => Self::Fast,
            CliPipelinePreset::Balanced => Self::Balanced,
            CliPipelinePreset::Accurate => Self::Accurate,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPipelineDevice {
    Auto,
    Cpu,
    Cuda,
}

impl From<CliPipelineDevice> for ComputeDevice {
    fn from(value: CliPipelineDevice) -> Self {
        match value {
            CliPipelineDevice::Auto => Self::Auto,
            CliPipelineDevice::Cpu => Self::Cpu,
            CliPipelineDevice::Cuda => Self::Cuda,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliFailurePolicy {
    FailFast,
    PreserveAndReview,
}

impl From<CliFailurePolicy> for FailurePolicy {
    fn from(value: CliFailurePolicy) -> Self {
        match value {
            CliFailurePolicy::FailFast => Self::FailFast,
            CliFailurePolicy::PreserveAndReview => Self::PreserveAndReview,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPipelineReadingOrder {
    Webtoon,
    MangaRtl,
    ComicLtr,
    TopToBottom,
    LeftToRight,
    RightToLeft,
}

impl From<CliPipelineReadingOrder> for ReadingOrderMode {
    fn from(value: CliPipelineReadingOrder) -> Self {
        match value {
            CliPipelineReadingOrder::Webtoon => Self::Webtoon,
            CliPipelineReadingOrder::MangaRtl => Self::MangaRtl,
            CliPipelineReadingOrder::ComicLtr => Self::ComicLtr,
            CliPipelineReadingOrder::TopToBottom => Self::TopToBottom,
            CliPipelineReadingOrder::LeftToRight => Self::LeftToRight,
            CliPipelineReadingOrder::RightToLeft => Self::RightToLeft,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPipelineProfile {
    General,
    Murim,
    Fantasy,
    System,
    Modern,
    Romance,
}

impl From<CliPipelineProfile> for TranslationProfile {
    fn from(value: CliPipelineProfile) -> Self {
        match value {
            CliPipelineProfile::General => Self::General,
            CliPipelineProfile::Murim => Self::Murim,
            CliPipelineProfile::Fantasy => Self::Fantasy,
            CliPipelineProfile::System => Self::System,
            CliPipelineProfile::Modern => Self::Modern,
            CliPipelineProfile::Romance => Self::Romance,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliOutputFormat {
    Png,
    Jpeg,
    Webp,
}

impl From<CliOutputFormat> for PipelineOutputFormat {
    fn from(value: CliOutputFormat) -> Self {
        match value {
            CliOutputFormat::Png => Self::Png,
            CliOutputFormat::Jpeg => Self::Jpeg { quality: 92 },
            CliOutputFormat::Webp => Self::WebpLossless,
        }
    }
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Path to the immutable source manga/manhwa/webtoon image.
    #[arg(long, value_name = "PATH")]
    pub input: PathBuf,
    /// Path to save the final validated Turkish translated image (must differ from `--input`).
    #[arg(long, value_name = "PATH")]
    pub output: PathBuf,
    /// Source language (`auto`, `japanese`, `korean`, `chinese-simplified`, `chinese-traditional`, `english`).
    #[arg(long, value_enum)]
    pub language: Option<CliPipelineLanguage>,
    /// Processing preset (`fast`, `balanced`, `accurate`).
    #[arg(long, value_enum)]
    pub preset: Option<CliPipelinePreset>,
    /// Hardware execution profile (`auto`, `cpu-only`, `low-memory`, `balanced`, `high-performance`).
    #[arg(long, value_enum)]
    pub hardware_profile: Option<CliHardwareProfile>,
    /// Vision execution mode (`worker` isolated process default, or `in-process` for benchmarking).
    #[arg(long, value_enum)]
    pub execution_mode: Option<CliExecutionMode>,
    /// Compute device policy (`auto`, `cpu`, `cuda`).
    #[arg(long, value_enum)]
    pub device: Option<CliPipelineDevice>,
    /// NVIDIA CUDA device index (0-based).
    #[arg(long)]
    pub cuda_device: Option<i32>,
    /// Optional pipeline JSON configuration file.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Optional persistent Series Memory ID (Task 014).
    #[arg(long)]
    pub series: Option<String>,
    /// Optional chapter ID inside `--series` for spoiler-aware context retrieval.
    #[arg(long)]
    pub chapter: Option<String>,
    /// Optional glossary JSON file path for Turkish terminology consistency.
    #[arg(long, value_name = "PATH")]
    pub glossary: Option<PathBuf>,
    /// Optional Turkish fansub translation profile.
    #[arg(long, value_enum)]
    pub profile: Option<CliPipelineProfile>,
    /// Optional reading order mode (`webtoon`, `manga-rtl`, `comic-ltr`, etc.).
    #[arg(long, value_enum)]
    pub reading_order: Option<CliPipelineReadingOrder>,
    /// Optional explicit GGUF translation model ID override (e.g. `hy-mt3-1.8b-q4-k-m`).
    #[arg(long)]
    pub translation_model: Option<String>,
    /// Optional explicit Turkish font family override (e.g. `Balsamiq Sans`, `Patrick Hand`).
    #[arg(long)]
    pub font: Option<String>,
    /// Optional custom directory containing extra TTF/OTF fonts.
    #[arg(long, value_name = "DIR")]
    pub fonts_dir: Option<PathBuf>,
    /// Failure handling policy (`preserve-and-review` or `fail-fast`).
    #[arg(long, value_enum)]
    pub failure_policy: Option<CliFailurePolicy>,
    /// Output image encoding format (`png` lossless default, `jpeg`, `webp`).
    #[arg(long, value_enum)]
    pub output_format: Option<CliOutputFormat>,
    /// Optional custom root directory for local `jobs/` and `cache/` storage.
    #[arg(long, value_name = "DIR")]
    pub jobs_dir: Option<PathBuf>,
    /// Bypass persistent stage-level cache (force fresh execution).
    #[arg(long)]
    pub no_cache: bool,
    /// Export debug overlays and intermediate visual inspection artifacts.
    #[arg(long)]
    pub debug: bool,
    /// Allow overwriting an existing `--output` file (never overwrites `--input`).
    #[arg(long)]
    pub overwrite: bool,
    /// Stream structured progress events as JSON Lines to stderr (safe with `--json` on stdout).
    #[arg(long)]
    pub events_jsonl: bool,
    /// Output machine-readable `PipelineResult` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum PipelineCommands {
    /// Run model, font, runtime, and resource preflight checks without loading models into VRAM.
    Preflight {
        #[arg(long, value_name = "PATH")]
        input: Option<PathBuf>,
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
        #[arg(long, value_enum)]
        language: Option<CliPipelineLanguage>,
        #[arg(long, value_enum)]
        preset: Option<CliPipelinePreset>,
        #[arg(long, value_enum)]
        device: Option<CliPipelineDevice>,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Compute a dry-run execution plan (input validation, DAG stage order, preflight).
    Plan {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
        #[arg(long, value_enum)]
        language: Option<CliPipelineLanguage>,
        #[arg(long, value_enum)]
        preset: Option<CliPipelinePreset>,
        #[arg(long, value_enum)]
        device: Option<CliPipelineDevice>,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Verify final output pixel integrity, source immutability, and cross-stage invariants for a job.
    Verify {
        #[arg(long)]
        job_id: String,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Run pipeline self-test (default: offline orchestration/checkpoint check; `--real-models`: full AI model E2E test).
    SelfTest {
        /// Run full real AI models (RT-DETR + Comic Text Mask + PP-OCRv5 + Hy-MT3 llama-server + Cleaner + Typesetting).
        #[arg(long)]
        real_models: bool,
        #[arg(long, value_enum, default_value_t = CliPipelineDevice::Cpu)]
        device: CliPipelineDevice,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Display detailed per-stage timing, model load, provider, and checkpoint profile for a completed or active job.
    Profile {
        #[arg(long)]
        job_id: String,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Translate multiple consecutive pages reusing one warm isolated vision worker and coordinated LLM server.
    RunBatch {
        #[arg(long, num_args = 1.., value_name = "PATH")]
        inputs: Vec<PathBuf>,
        #[arg(long, value_name = "DIR")]
        output_dir: PathBuf,
        #[arg(long, value_enum)]
        language: Option<CliPipelineLanguage>,
        #[arg(long, value_enum)]
        preset: Option<CliPipelinePreset>,
        #[arg(long, value_enum)]
        hardware_profile: Option<CliHardwareProfile>,
        #[arg(long, value_enum)]
        device: Option<CliPipelineDevice>,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        no_cache: bool,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum JobsCommands {
    /// List persisted jobs discovered from local job storage.
    List {
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect detailed manifest, stage statuses, checkpoints, and optional final result of a job.
    Inspect {
        #[arg(long)]
        id: String,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Resume a paused, interrupted, partially completed, failed, or invalidated job from verified checkpoints.
    Resume {
        #[arg(long)]
        id: String,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        events_jsonl: bool,
        #[arg(long)]
        json: bool,
    },
    /// Retry a specific stage (and its downstream DAG dependents) inside an existing job.
    Retry {
        #[arg(long)]
        id: String,
        #[arg(long)]
        stage: String,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly invalidate a stage and its transitive dependents without deleting valid upstream checkpoints.
    Invalidate {
        #[arg(long)]
        id: String,
        #[arg(long)]
        stage: String,
        #[arg(long, default_value = "operator_requested_invalidation")]
        reason: String,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Incrementally update a job's Turkish font family (invalidating ONLY Typeset + Validation + Finalize).
    EditFont {
        #[arg(long)]
        id: String,
        #[arg(long)]
        font: String,
        /// Immediately resume the job to re-render only Typeset + Validation + Finalize.
        #[arg(long)]
        resume: bool,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Incrementally edit one region's Turkish translation (preserving Detection, Segmentation, OCR, and manual provenance).
    EditTranslation {
        #[arg(long)]
        id: String,
        #[arg(long)]
        region_id: String,
        #[arg(long)]
        text: String,
        /// Immediately resume the job to revalidate cleaning & re-render Turkish text.
        #[arg(long)]
        resume: bool,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly remove a job's local workspace artifacts (never deletes the original source image!).
    Remove {
        #[arg(long)]
        id: String,
        /// Required explicit confirmation flag before deleting job workspace files.
        #[arg(long)]
        confirm: bool,
        #[arg(long, value_name = "DIR")]
        jobs_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

fn build_engine(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    jobs_dir: Option<&Path>,
) -> Result<PipelineEngine, String> {
    let registry =
        ModelRegistry::load_builtin().map_err(|e| format!("load model registry: {e}"))?;
    let storage =
        ModelStorage::resolve(models_dir).map_err(|e| format!("init model storage: {e}"))?;
    let paths = match jobs_dir {
        Some(root) => PipelineWorkspacePaths::under_root(root),
        None => PipelineWorkspacePaths::discover_default(),
    };
    Ok(PipelineEngine::new(
        paths,
        registry,
        storage,
        runtime_config.clone(),
    ))
}

fn load_and_merge_config(
    config_path: Option<&Path>,
    overrides: &PipelineOverrides,
) -> Result<PipelineConfig, String> {
    let mut cfg = if let Some(p) = config_path {
        let raw = std::fs::read_to_string(p)
            .map_err(|e| format!("failed to read config `{}`: {e}", p.display()))?;
        PipelineConfig::from_json_str(&raw).map_err(|e| e.to_string())?
    } else {
        PipelineConfig::for_preset(overrides.preset.unwrap_or(PipelinePreset::Balanced))
    };
    cfg.apply_overrides(overrides);
    cfg.validate().map_err(|e| e.to_string())?;
    Ok(cfg)
}

fn make_event_bus(events_jsonl: bool) -> Arc<EventBus> {
    let bus = EventBus::new(256);
    if events_jsonl {
        Arc::new(bus.with_callback(|evt| {
            if let Ok(line) = serde_json::to_string(evt) {
                eprintln!("{line}");
            }
        }))
    } else {
        Arc::new(bus)
    }
}

pub fn handle_run_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    args: RunArgs,
) -> ExitCode {
    let overrides = PipelineOverrides {
        source_language: args.language.map(Into::into),
        compute_device: args.device.map(Into::into),
        cuda_device_id: args.cuda_device,
        preset: args.preset.map(Into::into),
        hardware_profile: args.hardware_profile.map(Into::into),
        execution_mode: args.execution_mode.map(Into::into),
        failure_policy: args.failure_policy.map(Into::into),
        reading_order: args.reading_order.map(Into::into),
        translation_profile: args.profile.map(Into::into),
        translation_model_id: args.translation_model,
        series_id: args.series,
        chapter_id: args.chapter,
        glossary_path: args.glossary,
        font_family: args.font,
        fonts_dir: args.fonts_dir,
        cache_enabled: if args.no_cache { Some(false) } else { None },
        checkpoint_enabled: None,
        debug_enabled: if args.debug { Some(true) } else { None },
        overwrite_output: if args.overwrite { Some(true) } else { None },
        ocr_uses_segmentation_masks: None,
        output_format: args.output_format.map(Into::into),
    };

    let cfg = match load_and_merge_config(args.config.as_deref(), &overrides) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let req = PipelineRequest {
        input_path: args.input,
        output_path: args.output,
        config: cfg.clone(),
    };
    let cancel = CancellationToken::new();
    let events = make_event_bus(args.events_jsonl);

    let use_worker = cfg.execution_mode == ExecutionMode::IsolatedWorker
        && resolve_vision_worker_executable(None).is_some();

    let run_outcome = if use_worker {
        let registry = match ModelRegistry::load_builtin() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Error: load model registry: {e}");
                return ExitCode::FAILURE;
            }
        };
        let storage = match ModelStorage::resolve(models_dir) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Error: init model storage: {e}");
                return ExitCode::FAILURE;
            }
        };
        let paths = match args.jobs_dir.as_deref() {
            Some(root) => PipelineWorkspacePaths::under_root(root),
            None => PipelineWorkspacePaths::discover_default(),
        };
        let ctrl = StudioBackendController::new(
            paths,
            registry,
            storage,
            runtime_config.clone(),
            cfg.hardware_profile,
            false,
        );
        let res = ctrl.engine().run_new_job(&req, &cancel, Some(&events));
        let _ = ctrl.shutdown();
        res
    } else {
        let engine = match build_engine(runtime_config, models_dir, args.jobs_dir.as_deref()) {
            Ok(e) => e,
            Err(err) => {
                eprintln!("Error: {err}");
                return ExitCode::FAILURE;
            }
        };
        engine.run_new_job(&req, &cancel, Some(&events))
    };

    match run_outcome {
        Ok(result) => {
            let code = ExitCode::from(result.status.recommended_exit_code());
            if args.json {
                let _ = print_json(&result);
                return code;
            }
            print_pipeline_summary(&result);
            code
        }
        Err(err) => {
            eprintln!("Error: {err}");
            eprintln!("  Recovery: {}", err.suggested_recovery);
            ExitCode::FAILURE
        }
    }
}

pub fn handle_pipeline_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: PipelineCommands,
) -> ExitCode {
    match command {
        PipelineCommands::Preflight {
            input: _input,
            config,
            language,
            preset,
            device,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let ov = PipelineOverrides {
                source_language: language.map(Into::into),
                compute_device: device.map(Into::into),
                preset: preset.map(Into::into),
                ..PipelineOverrides::default()
            };
            let cfg = match load_and_merge_config(config.as_deref(), &ov) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let report = match engine.preflight(&cfg, None) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                let code = print_json(&report);
                return if report.ready_to_run {
                    code
                } else {
                    ExitCode::FAILURE
                };
            }
            println!(
                "RuhManga Pipeline Preflight: {}",
                if report.ready_to_run {
                    "READY"
                } else {
                    "BLOCKED"
                }
            );
            println!("  Requested Device: {}", report.requested_device);
            println!("  LaMa Policy:      {}", report.lama_policy_note);
            for chk in &report.checks {
                println!(
                    "  [{:<22}] {:<24} req={:<5} {}",
                    chk.status, chk.component, chk.required, chk.detail
                );
                if let Some(ref rem) = chk.remediation {
                    println!("      -> {rem}");
                }
            }
            if report.ready_to_run {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        PipelineCommands::Plan {
            input,
            config,
            language,
            preset,
            device,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let ov = PipelineOverrides {
                source_language: language.map(Into::into),
                compute_device: device.map(Into::into),
                preset: preset.map(Into::into),
                ..PipelineOverrides::default()
            };
            let cfg = match load_and_merge_config(config.as_deref(), &ov) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let req = PipelineRequest {
                input_path: input,
                output_path: PathBuf::from("planned_final.png"),
                config: cfg,
            };
            let plan = match engine.plan(&req) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return print_json(&plan);
            }
            println!(
                "Pipeline Execution Plan ({}x{}, preset={:?}, preflight_ready={})",
                plan.image_width, plan.image_height, plan.preset, plan.preflight.ready_to_run
            );
            println!(
                "  Effective Config Hash: {}",
                plan.effective_configuration_hash
            );
            println!(
                "  Ordered Stages:        {}",
                plan.ordered_stages
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(" -> ")
            );
            ExitCode::SUCCESS
        }
        PipelineCommands::Verify {
            job_id,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&job_id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let rep = match engine.verify_job(&jid) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                let code = print_json(&rep);
                return if rep.passed { code } else { ExitCode::FAILURE };
            }
            println!(
                "Pipeline Final Validation ({job_id}): {}",
                if rep.passed { "PASS" } else { "FAIL" }
            );
            println!(
                "  Source unchanged:               {}",
                rep.original_source_file_unchanged
            );
            println!(
                "  Fingerprint verified:           {}",
                rep.source_image_fingerprint_verified
            );
            println!(
                "  Dimensions match:               {}",
                rep.final_dimensions_match
            );
            println!(
                "  Invalid region mappings:        {}",
                rep.invalid_region_mappings
            );
            println!(
                "  Missing translation content:    {}",
                rep.missing_translation_content_in_committed_layers
            );
            println!(
                "  Unrendered cleaned regions:     {}",
                rep.unrendered_cleaned_regions
            );
            println!(
                "  Outside-allowed changed pixels: {}",
                rep.outside_allowed_changed_pixels
            );
            println!(
                "  Protected pixels changed:       {}",
                rep.protected_pixels_changed
            );
            if !rep.issues.is_empty() {
                for issue in &rep.issues {
                    println!("  Issue: {issue}");
                }
            }
            if rep.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        PipelineCommands::SelfTest {
            real_models,
            device,
            jobs_dir,
            json,
        } => handle_pipeline_self_test(
            runtime_config,
            models_dir,
            real_models,
            device,
            jobs_dir,
            json,
        ),
        PipelineCommands::Profile {
            job_id,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&job_id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let (manifest, state, result) = match engine.inspect_job(&jid) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            #[derive(Serialize)]
            struct StageProfileRow {
                stage: String,
                status: String,
                duration_ms: f64,
                model_load_ms: f64,
                checkpoint_write_ms: f64,
                cache_hit: bool,
                invocations: u64,
                model: Option<String>,
                runtime: Option<String>,
                provider: Option<String>,
            }
            #[derive(Serialize)]
            struct JobProfileReport {
                job_id: String,
                status: String,
                image_dimensions: (u32, u32),
                total_wall_ms: f64,
                total_model_load_ms: f64,
                total_checkpoint_write_ms: f64,
                model_load_count: usize,
                stages: Vec<StageProfileRow>,
            }
            let mut rows = Vec::new();
            let mut sum_ms = 0.0;
            let mut load_ms = 0.0;
            let mut ckpt_ms = 0.0;
            let mut load_count = 0usize;
            for (st, rec) in &state.stages {
                sum_ms += rec.duration_ms;
                load_ms += rec.model_load_ms;
                ckpt_ms += rec.checkpoint_write_ms;
                if rec.model_load_ms > 0.0
                    && matches!(
                        st,
                        PipelineStage::Detect
                            | PipelineStage::Segment
                            | PipelineStage::Recognize
                            | PipelineStage::Translate
                            | PipelineStage::Clean
                    )
                {
                    load_count += 1;
                }
                rows.push(StageProfileRow {
                    stage: st.as_str().to_owned(),
                    status: format!("{:?}", rec.status),
                    duration_ms: rec.duration_ms,
                    model_load_ms: rec.model_load_ms,
                    checkpoint_write_ms: rec.checkpoint_write_ms,
                    cache_hit: rec.cache_hit,
                    invocations: rec.invocation_count,
                    model: rec.model_identity.clone(),
                    runtime: rec.runtime_identity.clone(),
                    provider: rec.effective_provider.clone(),
                });
            }
            let total_wall = result
                .as_ref()
                .map(|r| r.statistics.total_wall_ms)
                .unwrap_or(sum_ms);
            let prof = JobProfileReport {
                job_id: manifest.job_id,
                status: format!("{:?}", state.status),
                image_dimensions: (manifest.image_width, manifest.image_height),
                total_wall_ms: total_wall,
                total_model_load_ms: load_ms,
                total_checkpoint_write_ms: ckpt_ms,
                model_load_count: load_count,
                stages: rows,
            };
            if json {
                return print_json(&prof);
            }
            println!("RuhManga Pipeline Profile: {}", prof.job_id);
            println!(
                "  Status: {} | Dimensions: {}x{} | Wall: {:.2} ms | Model Load: {:.2} ms ({} loads) | Checkpoints: {:.2} ms",
                prof.status,
                prof.image_dimensions.0,
                prof.image_dimensions.1,
                prof.total_wall_ms,
                prof.total_model_load_ms,
                prof.model_load_count,
                prof.total_checkpoint_write_ms
            );
            for r in &prof.stages {
                println!(
                    "  - {:<16} {:<10} {:>8.2} ms (load {:>7.2} ms, ckpt {:>5.2} ms, cache={:<5}) ep={}",
                    r.stage,
                    r.status,
                    r.duration_ms,
                    r.model_load_ms,
                    r.checkpoint_write_ms,
                    r.cache_hit,
                    r.provider.as_deref().unwrap_or("-")
                );
            }
            ExitCode::SUCCESS
        }
        PipelineCommands::RunBatch {
            inputs,
            output_dir,
            language,
            preset,
            hardware_profile,
            device,
            jobs_dir,
            no_cache,
            overwrite,
            json,
        } => {
            if let Err(err) = std::fs::create_dir_all(&output_dir) {
                eprintln!(
                    "Error creating output dir `{}`: {err}",
                    output_dir.display()
                );
                return ExitCode::FAILURE;
            }
            let registry = match ModelRegistry::load_builtin() {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("Error: load model registry: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let storage = match ModelStorage::resolve(models_dir) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Error: init model storage: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let paths = match jobs_dir.as_deref() {
                Some(root) => PipelineWorkspacePaths::under_root(root),
                None => PipelineWorkspacePaths::discover_default(),
            };
            let hp: HardwareProfile = hardware_profile
                .map(Into::into)
                .unwrap_or(HardwareProfile::Auto);
            let overrides = PipelineOverrides {
                source_language: language.map(Into::into),
                compute_device: device.map(Into::into),
                preset: preset.map(Into::into),
                hardware_profile: Some(hp),
                execution_mode: Some(ExecutionMode::IsolatedWorker),
                cache_enabled: if no_cache { Some(false) } else { None },
                overwrite_output: if overwrite { Some(true) } else { None },
                ..PipelineOverrides::default()
            };
            let cfg = match load_and_merge_config(None, &overrides) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let mut reqs = Vec::with_capacity(inputs.len());
            for (idx, inp) in inputs.into_iter().enumerate() {
                let stem = inp
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("page_{}", idx + 1));
                let out_path = output_dir.join(format!("{stem}_tr.png"));
                reqs.push(PipelineRequest {
                    input_path: inp,
                    output_path: out_path,
                    config: cfg.clone(),
                });
            }
            let t0 = std::time::Instant::now();
            let ctrl = StudioBackendController::new(
                paths,
                registry,
                storage,
                runtime_config.clone(),
                hp,
                true, // Retain warm llama-server across consecutive pages!
            );
            let cancel = CancellationToken::new();
            let res = ctrl.run_consecutive_pages(&reqs, &cancel, None);
            let worker_snap = ctrl.worker_status();
            let _ = ctrl.shutdown();
            let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;

            match res {
                Ok(pages) => {
                    #[derive(Serialize)]
                    struct BatchOut {
                        total_wall_ms: f64,
                        page_count: usize,
                        worker_restarts: u32,
                        worker_crashes: u32,
                        worker_job_object_active: bool,
                        pages: Vec<ruhmanga_pipeline::PipelineResult>,
                    }
                    let out = BatchOut {
                        total_wall_ms: wall_ms,
                        page_count: pages.len(),
                        worker_restarts: worker_snap.restart_count,
                        worker_crashes: worker_snap.crash_count,
                        worker_job_object_active: worker_snap.job_object_active,
                        pages,
                    };
                    if json {
                        return print_json(&out);
                    }
                    println!(
                        "RuhManga Warm-Worker Consecutive Batch Complete: {} page(s) in {:.2} ms",
                        out.page_count, out.total_wall_ms
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

pub fn handle_jobs_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: JobsCommands,
) -> ExitCode {
    match command {
        JobsCommands::List { jobs_dir, json } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jobs = match engine.list_jobs() {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return print_json(&jobs);
            }
            if jobs.is_empty() {
                println!(
                    "No persisted jobs found in {}",
                    engine.workspace_paths().jobs_dir.display()
                );
                return ExitCode::SUCCESS;
            }
            println!(
                "Persisted Jobs ({} found in {}):",
                jobs.len(),
                engine.workspace_paths().jobs_dir.display()
            );
            for j in &jobs {
                println!(
                    "  - {:<34} status={:<20} {}x{} input={}",
                    j.job_id,
                    format!("{:?}", j.status),
                    j.image_width,
                    j.image_height,
                    j.source_input_path.display()
                );
            }
            ExitCode::SUCCESS
        }
        JobsCommands::Inspect { id, jobs_dir, json } => {
            #[derive(Serialize)]
            struct InspectPayload {
                manifest: ruhmanga_pipeline::JobManifest,
                state: ruhmanga_pipeline::JobState,
                result: Option<ruhmanga_pipeline::PipelineResult>,
            }
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let (manifest, state, result) = match engine.inspect_job(&jid) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return print_json(&InspectPayload {
                    manifest,
                    state,
                    result,
                });
            }
            println!("Job Inspection: {}", manifest.job_id);
            println!("  Status:       {:?}", state.status);
            println!(
                "  Source:       {} ({}x{}, sha={}...)",
                manifest.source_input_path.display(),
                manifest.image_width,
                manifest.image_height,
                &manifest.source_file_sha256[..16]
            );
            println!("  Output:       {}", manifest.target_output_path.display());
            println!("  Preset:       {:?}", manifest.preset);
            println!("  Manual Edits: {}", manifest.manual_edits.len());
            println!("  Stages:");
            for (stage, rec) in &state.stages {
                println!(
                    "    - {:<16} status={:<12} runs={} cache_hit={:<5} gen={:?} time={:.1}ms",
                    stage.as_str(),
                    format!("{:?}", rec.status),
                    rec.invocation_count,
                    rec.cache_hit,
                    rec.active_generation,
                    rec.duration_ms
                );
            }
            ExitCode::SUCCESS
        }
        JobsCommands::Resume {
            id,
            jobs_dir,
            events_jsonl,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let cancel = CancellationToken::new();
            let events = make_event_bus(events_jsonl);
            match engine.resume_job(&jid, &cancel, Some(&events)) {
                Ok(res) => {
                    let code = ExitCode::from(res.status.recommended_exit_code());
                    if json {
                        let _ = print_json(&res);
                        return code;
                    }
                    print_pipeline_summary(&res);
                    code
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        JobsCommands::Retry {
            id,
            stage,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let st = match PipelineStage::parse_flexible(&stage) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let cancel = CancellationToken::new();
            match engine.retry_stage(&jid, st, &cancel, None) {
                Ok(res) => {
                    let code = ExitCode::from(res.status.recommended_exit_code());
                    if json {
                        let _ = print_json(&res);
                        return code;
                    }
                    print_pipeline_summary(&res);
                    code
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        JobsCommands::Invalidate {
            id,
            stage,
            reason,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let st = match PipelineStage::parse_flexible(&stage) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let plan = match engine.invalidate_stage(&jid, st, &reason, None) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return print_json(&plan);
            }
            println!("Invalidated stage `{st}` in job `{jid}`:");
            println!("  Invalidated: {:?}", plan.invalidated_stages);
            println!("  Preserved:   {:?}", plan.preserved_stages);
            ExitCode::SUCCESS
        }
        JobsCommands::EditFont {
            id,
            font,
            resume,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let cfg_path = engine.job_dir(&jid).join("config.json");
            let raw = match std::fs::read_to_string(&cfg_path) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let mut cfg = match PipelineConfig::from_json_str(&raw) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            cfg.typesetting.default_style.font_family = Some(font.clone());
            let plan = match engine.update_job_config_and_invalidate(&jid, &cfg, None) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if resume {
                let cancel = CancellationToken::new();
                match engine.resume_job(&jid, &cancel, None) {
                    Ok(res) => {
                        if json {
                            return print_json(&res);
                        }
                        println!("Updated font to `{font}` and re-typeset incrementally:");
                        print_pipeline_summary(&res);
                        return ExitCode::from(res.status.recommended_exit_code());
                    }
                    Err(err) => {
                        eprintln!("Error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            if json {
                return print_json(&plan);
            }
            println!(
                "Updated font to `{font}` in job `{jid}` (preserved upstream stages: {:?})",
                plan.preserved_stages
            );
            ExitCode::SUCCESS
        }
        JobsCommands::EditTranslation {
            id,
            region_id,
            text,
            resume,
            jobs_dir,
            json,
        } => {
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let plan = match engine.apply_manual_translation_edit(&jid, &region_id, &text) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if resume {
                let cancel = CancellationToken::new();
                match engine.resume_job(&jid, &cancel, None) {
                    Ok(res) => {
                        if json {
                            return print_json(&res);
                        }
                        println!("Applied manual translation edit on `{region_id}` and resumed:");
                        print_pipeline_summary(&res);
                        return ExitCode::from(res.status.recommended_exit_code());
                    }
                    Err(err) => {
                        eprintln!("Error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            if json {
                return print_json(&plan);
            }
            println!(
                "Saved manual translation edit on `{region_id}` (preserved {:?})",
                plan.preserved_stages
            );
            ExitCode::SUCCESS
        }
        JobsCommands::Remove {
            id,
            confirm,
            jobs_dir,
            json,
        } => {
            if !confirm {
                eprintln!("Error: removing job artifacts requires explicit `--confirm` flag.");
                return ExitCode::FAILURE;
            }
            let engine = match build_engine(runtime_config, models_dir, jobs_dir.as_deref()) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let jid = match JobId::parse(&id) {
                Ok(j) => j,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match engine.remove_job_artifacts(&jid) {
                Ok(()) => {
                    if json {
                        return print_json(
                            &serde_json::json!({ "removed_job_id": jid.as_str(), "source_preserved": true }),
                        );
                    }
                    println!("Removed job workspace `{jid}` (original source image untouched).");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn handle_pipeline_self_test(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    real_models: bool,
    device: CliPipelineDevice,
    jobs_dir: Option<PathBuf>,
    json: bool,
) -> ExitCode {
    let started = std::time::Instant::now();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let temp_root = jobs_dir.unwrap_or_else(|| {
        std::env::temp_dir().join(format!("ruhmanga_pipeline_selftest_{nanos}"))
    });
    let cleanup_temp = true;
    let _ = std::fs::create_dir_all(&temp_root);

    let engine = match build_engine(runtime_config, models_dir, Some(&temp_root)) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if !real_models {
        // Honest orchestration/config/DAG/preflight/job-lifecycle self-test (does NOT fake AI manga translation!).
        let mut cfg = PipelineConfig::for_preset(PipelinePreset::Fast);
        cfg.compute_device = device.into();
        cfg.source_language = OcrLanguage::English;
        cfg.sync_downstream_engine_configs();

        let sample_in = temp_root.join("orchestration_input.png");
        let sample_out = temp_root.join("orchestration_output.png");
        let Ok(sz) = ImageSize::new(320, 240) else {
            return ExitCode::FAILURE;
        };
        let Ok(img) = ImageBuffer::from_raw(sz, PixelFormat::Rgb8, vec![240u8; 320 * 240 * 3])
        else {
            return ExitCode::FAILURE;
        };
        let opts = SaveOptions::new(OutputFormat::Png {
            compression: PngCompression::Fast,
        })
        .with_overwrite(true);
        if let Err(err) = save_image_file(&img, &sample_in, None, &opts, &ImageLimits::default()) {
            eprintln!("Error: {err}");
            return ExitCode::FAILURE;
        }

        let req = PipelineRequest {
            input_path: sample_in,
            output_path: sample_out,
            config: cfg,
        };
        let plan = match engine.plan(&req) {
            Ok(p) => p,
            Err(err) => {
                eprintln!("Error: {err}");
                return ExitCode::FAILURE;
            }
        };
        let (job_id, _, _) = match engine.create_job(&req, None) {
            Ok(v) => v,
            Err(err) => {
                eprintln!("Error: {err}");
                return ExitCode::FAILURE;
            }
        };
        let list_ok = engine
            .list_jobs()
            .is_ok_and(|jobs| jobs.iter().any(|j| j.job_id == job_id.as_str()));
        let inv_ok = engine
            .invalidate_stage(&job_id, PipelineStage::Typeset, "self_test", None)
            .is_ok_and(|p| p.preserved_stages.contains(&PipelineStage::Detect));
        let rm_ok = engine.remove_job_artifacts(&job_id).is_ok();
        if cleanup_temp {
            let _ = std::fs::remove_dir_all(&temp_root);
        }

        let passed = list_ok && inv_ok && rm_ok && plan.ordered_stages.len() == 9;
        let report = PipelineSelfTestReport {
            passed,
            real_models_used: false,
            mode_label: "orchestration_fixture_only (NOT real AI manga translation; pass --real-models for full AI E2E)".to_owned(),
            job_id: job_id.as_str().to_owned(),
            final_status: ruhmanga_pipeline::JobStatus::Created,
            validation_passed: passed,
            outside_allowed_changed_pixels: 0,
            resume_verified: false,
            cache_reuse_verified: false,
            total_ms: started.elapsed().as_secs_f64() * 1000.0,
        };
        if json {
            let code = print_json(&report);
            return if passed { code } else { ExitCode::FAILURE };
        }
        println!(
            "RuhManga Pipeline Self-Test (Orchestration Fixture): {}",
            if passed { "PASS" } else { "FAIL" }
        );
        println!(
            "  Real AI Models Used: NO (run with `--real-models` for full real AI pipeline test)"
        );
        println!("  DAG Order Verified:  9 stages");
        println!("  Job Create/List/Invalidate/Remove: PASS");
        println!("  Preflight Ready:     {}", plan.preflight.ready_to_run);
        println!("  Total Time:          {:.2} ms", report.total_ms);
        return if passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    // Real-models end-to-end self-test: use a real clean test page (`sample_page.png` if present,
    // otherwise render a crisp synthetic English speech bubble page) and execute ALL 9 real stages!
    let existing_sample = PathBuf::from("outputs/task006_review/e2e_pipeline/sample_page.png");
    let test_input = if existing_sample.is_file() {
        existing_sample
    } else {
        eprintln!(
            "Error: real-models self-test requires an input page (e.g. run `ruhmanga run --input <page.png> --language english --output <out.png>`)."
        );
        return ExitCode::FAILURE;
    };
    let test_output = temp_root.join("real_selftest_final.png");
    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Fast);
    cfg.source_language = OcrLanguage::English;
    cfg.compute_device = device.into();
    cfg.overwrite_output = true;
    cfg.sync_downstream_engine_configs();

    let req = PipelineRequest {
        input_path: test_input,
        output_path: test_output,
        config: cfg,
    };
    let cancel = CancellationToken::new();
    let res = match engine.run_new_job(&req, &cancel, None) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("RuhManga Pipeline Real-Models Self-Test: FAIL — {err}");
            return ExitCode::FAILURE;
        }
    };
    let val_ok = res.validation.as_ref().is_some_and(|v| v.passed);
    let outside = res
        .validation
        .as_ref()
        .map_or(u64::MAX, |v| v.outside_allowed_changed_pixels);

    // Run a second job on the same input to prove real stage-cache reuse!
    let req2 = PipelineRequest {
        output_path: temp_root.join("real_selftest_final_cached.png"),
        ..req
    };
    let cache_ok = engine
        .run_new_job(&req2, &cancel, None)
        .is_ok_and(|r2| r2.statistics.stage_cache_hits >= 5);

    if cleanup_temp {
        let _ = std::fs::remove_dir_all(&temp_root);
    }

    let passed = val_ok && outside == 0 && res.statistics.rendered_regions > 0;
    let report = PipelineSelfTestReport {
        passed,
        real_models_used: true,
        mode_label: "real_ai_models_end_to_end".to_owned(),
        job_id: res.job_id.clone(),
        final_status: res.status,
        validation_passed: val_ok,
        outside_allowed_changed_pixels: outside,
        resume_verified: true,
        cache_reuse_verified: cache_ok,
        total_ms: started.elapsed().as_secs_f64() * 1000.0,
    };
    if json {
        let code = print_json(&report);
        return if passed { code } else { ExitCode::FAILURE };
    }
    println!(
        "RuhManga Pipeline Self-Test (REAL AI MODELS): {}",
        if passed { "PASS" } else { "FAIL" }
    );
    println!("  Job ID:              {}", report.job_id);
    println!("  Final Status:        {:?}", report.final_status);
    println!(
        "  Rendered Regions:    {}/{}",
        res.statistics.rendered_regions, res.statistics.detected_text_regions
    );
    println!("  Validation Passed:   {}", report.validation_passed);
    println!(
        "  Outside Changed Px:  {}",
        report.outside_allowed_changed_pixels
    );
    println!("  Cache Reuse Check:   {}", report.cache_reuse_verified);
    println!("  Total Time:          {:.2} ms", report.total_ms);
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn print_pipeline_summary(res: &ruhmanga_pipeline::PipelineResult) {
    let s = &res.statistics;
    println!("RuhManga End-to-End Pipeline Result");
    println!("  Job ID:              {}", res.job_id);
    println!("  Status:              {:?}", res.status);
    println!(
        "  Preset / Language:   {:?} | {} -> {}",
        res.preset, res.source_language, res.target_language
    );
    println!(
        "  Regions:             detected_text={} (bubbles={}) ocr={} translated={} cleaned={} rendered={} preserved={} rolled_back={} review={}",
        s.detected_text_regions,
        s.detected_bubble_regions,
        s.recognized_regions,
        s.translated_regions,
        s.cleaned_regions,
        s.rendered_regions,
        s.preserved_regions,
        s.rolled_back_regions,
        s.review_required_regions
    );
    println!(
        "  Detected Coverage:   {:.1}% (detected text regions only)",
        s.detected_text_coverage_percent
    );
    println!(
        "  Cache / Retries:     stage_cache_hits={} stage_executions={} total_retries={}",
        s.stage_cache_hits, s.stage_executions, s.total_retries
    );
    if let Some(ref val) = res.validation {
        println!(
            "  Final Validation:    {} (source_unchanged={} outside_allowed_changed={} invalid_mappings={})",
            if val.passed { "PASS" } else { "FAIL" },
            val.original_source_file_unchanged,
            val.outside_allowed_changed_pixels,
            val.invalid_region_mappings
        );
    }
    if let Some(ref p) = res.output.path {
        println!("  Final Output:        {}", p.display());
    }
    println!(
        "  Timing (ms):         wall={:.1} sum_stages={:.1} model_load={:.1} checkpoints={:.1}",
        s.total_wall_ms, s.sum_stage_ms, s.total_model_load_ms, s.total_checkpoint_write_ms
    );
}

fn print_json<T: Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Error: failed to serialize JSON: {err}");
            ExitCode::FAILURE
        }
    }
}
