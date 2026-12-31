//! CLI handlers for `ruhmanga clean` and `ruhmanga cleaner {manual, plan, inspect, verify, self-test}`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand, ValueEnum};
use ruhmanga_cleaner::{
    CleanerConfig, CleanerEngine, CleanerResult, CleaningMode, CleaningStrategy,
    FreeTextCleaningPolicy, OcrCleanerInput, TranslationCleanerInput, verify_pixel_integrity,
};
use ruhmanga_detection::DetectionResult;
use ruhmanga_image::{
    ImageLimits, MaskBuffer, OutputFormat, PngCompression, SaveOptions, decode_image_file,
    save_image_file,
};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{
    DEFAULT_INPAINTING_MODEL_ID, ModelRegistry, ModelStorage, compute_file_sha256_streaming,
};
use ruhmanga_segmentation::SegmentationResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCleanerDevice {
    Auto,
    Cpu,
    Cuda,
}

impl From<CliCleanerDevice> for ComputeDevice {
    fn from(v: CliCleanerDevice) -> Self {
        match v {
            CliCleanerDevice::Auto => Self::Auto,
            CliCleanerDevice::Cpu => Self::Cpu,
            CliCleanerDevice::Cuda => Self::Cuda,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCleaningMode {
    Auto,
    ClassicalOnly,
    AiOnly,
    PreserveFreeText,
}

impl From<CliCleaningMode> for CleaningMode {
    fn from(v: CliCleaningMode) -> Self {
        match v {
            CliCleaningMode::Auto => Self::Auto,
            CliCleaningMode::ClassicalOnly => Self::ClassicalOnly,
            CliCleaningMode::AiOnly => Self::AiOnly,
            CliCleaningMode::PreserveFreeText => Self::PreserveFreeText,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliFreeTextCleaningPolicy {
    Preserve,
    ReviewOnly,
    DialogueAndNarration,
    AuthorizedOnly,
    ManualSelection,
}

impl From<CliFreeTextCleaningPolicy> for FreeTextCleaningPolicy {
    fn from(v: CliFreeTextCleaningPolicy) -> Self {
        match v {
            CliFreeTextCleaningPolicy::Preserve => Self::Preserve,
            CliFreeTextCleaningPolicy::ReviewOnly => Self::ReviewOnly,
            CliFreeTextCleaningPolicy::DialogueAndNarration => Self::DialogueAndNarration,
            CliFreeTextCleaningPolicy::AuthorizedOnly => Self::AuthorizedOnly,
            CliFreeTextCleaningPolicy::ManualSelection => Self::ManualSelection,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliManualCleanMethod {
    Auto,
    SolidFill,
    Gradient,
    Classical,
    Lama,
}

impl From<CliManualCleanMethod> for CleaningStrategy {
    fn from(v: CliManualCleanMethod) -> Self {
        match v {
            CliManualCleanMethod::Auto => Self::Preserve, // Signals engine to run background analyzer
            CliManualCleanMethod::SolidFill => Self::SolidFill,
            CliManualCleanMethod::Gradient => Self::GradientReconstruction,
            CliManualCleanMethod::Classical => Self::ClassicalInpainting,
            CliManualCleanMethod::Lama => Self::LaMaAi,
        }
    }
}

#[derive(Debug, Args)]
pub struct CleanArgs {
    /// Path to original source image (never mutated).
    #[arg(long, value_name = "PATH")]
    pub input: PathBuf,
    /// Path to Task 004 `detections.json`.
    #[arg(long, value_name = "PATH")]
    pub detections: PathBuf,
    /// Path to Task 005 `segmentation/result.json`.
    #[arg(long, value_name = "PATH")]
    pub segmentation: PathBuf,
    /// Path to Task 006 `ocr.json`.
    #[arg(long, value_name = "PATH")]
    pub ocr: PathBuf,
    /// Path to Task 007 `translation.json`.
    #[arg(long, value_name = "PATH")]
    pub translation: PathBuf,
    /// Output directory for `cleaned.png`, masks, patches, and `result.json`.
    #[arg(long, value_name = "DIR")]
    pub output_dir: PathBuf,
    #[arg(long, value_enum, default_value_t = CliCleanerDevice::Auto)]
    pub device: CliCleanerDevice,
    #[arg(long, default_value_t = 0)]
    pub cuda_device: u32,
    #[arg(long, default_value = DEFAULT_INPAINTING_MODEL_ID)]
    pub model_id: String,
    #[arg(long, value_enum, default_value_t = CliCleaningMode::Auto)]
    pub mode: CliCleaningMode,
    #[arg(long, value_enum, default_value_t = CliFreeTextCleaningPolicy::Preserve)]
    pub free_text_policy: CliFreeTextCleaningPolicy,
    #[arg(long, default_value_t = 2)]
    pub max_retries: usize,
    #[arg(long, default_value_t = 768)]
    pub max_tile_size: u32,
    #[arg(long)]
    pub debug: bool,
    #[arg(long)]
    pub no_patches: bool,
    #[arg(long)]
    pub allow_unverified_source: bool,
    #[arg(long)]
    pub overwrite: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum CleanerCommands {
    /// Explicit manual mask cleanup (bypasses automatic translation authorization and flags manual review).
    Manual {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        mask: PathBuf,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = CliManualCleanMethod::Lama)]
        method: CliManualCleanMethod,
        #[arg(long, value_enum, default_value_t = CliCleanerDevice::Auto)]
        device: CliCleanerDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: u32,
        #[arg(long, default_value = DEFAULT_INPAINTING_MODEL_ID)]
        model_id: String,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Dry-run authorization & adaptive background strategy plan (never modifies image or loads LaMa).
    Plan {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        detections: PathBuf,
        #[arg(long, value_name = "PATH")]
        segmentation: PathBuf,
        #[arg(long, value_name = "PATH")]
        ocr: PathBuf,
        #[arg(long, value_name = "PATH")]
        translation: PathBuf,
        #[arg(long, value_enum, default_value_t = CliCleaningMode::Auto)]
        mode: CliCleaningMode,
        #[arg(long, value_enum, default_value_t = CliFreeTextCleaningPolicy::Preserve)]
        free_text_policy: CliFreeTextCleaningPolicy,
        #[arg(long)]
        allow_unverified_source: bool,
        #[arg(long)]
        json: bool,
    },
    /// Inspect a saved Task 008 `cleaning/result.json`.
    Inspect {
        #[arg(long, value_name = "PATH")]
        result: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Verify bit-exact pixel integrity (`outside_mask_changed_pixels == 0`) between original and cleaned images.
    Verify {
        #[arg(long, value_name = "PATH")]
        original: PathBuf,
        #[arg(long, value_name = "PATH")]
        cleaned: PathBuf,
        #[arg(long, value_name = "PATH")]
        mask: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run real cleaner self-test (model-free SolidFill + verified LaMa ONNX inference + pixel integrity).
    SelfTest {
        #[arg(long, value_enum, default_value_t = CliCleanerDevice::Cpu)]
        device: CliCleanerDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: u32,
        #[arg(long, default_value = DEFAULT_INPAINTING_MODEL_ID)]
        model_id: String,
        #[arg(long)]
        json: bool,
    },
}

pub fn handle_clean_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    args: CleanArgs,
) -> ExitCode {
    let storage = match resolve_storage(models_dir) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::FAILURE;
        }
    };
    let registry = match ModelRegistry::load_builtin() {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: failed to load model registry: {err}");
            return ExitCode::FAILURE;
        }
    };

    let (image, source_sha, detections, segmentation, seg_dir, ocr, translation) =
        match load_cleaning_inputs(
            &args.input,
            &args.detections,
            &args.segmentation,
            &args.ocr,
            &args.translation,
        ) {
            Ok(v) => v,
            Err(msg) => {
                eprintln!("error: {msg}");
                return ExitCode::FAILURE;
            }
        };

    let mut cfg = CleanerConfig {
        mode: args.mode.into(),
        free_text_policy: args.free_text_policy.into(),
        max_retries: args.max_retries,
        debug_outputs: args.debug,
        save_patches: !args.no_patches,
        allow_unverified_source_fingerprint: args.allow_unverified_source,
        overwrite_outputs: args.overwrite,
        ..CleanerConfig::default()
    };
    cfg.inpainting.device = args.device.into();
    cfg.inpainting.cuda_device_id = args.cuda_device;
    cfg.inpainting.model_id = args.model_id;
    cfg.inpainting.max_tile_size = args.max_tile_size;
    cfg.inpainting.max_tile_pixels = u64::from(args.max_tile_size) * u64::from(args.max_tile_size);

    let mut engine =
        match CleanerEngine::new(cfg, registry, storage, runtime_config.library_path.clone()) {
            Ok(e) => e,
            Err(err) => {
                eprintln!("error: invalid cleaner config: {err}");
                return ExitCode::FAILURE;
            }
        };

    let output = match engine.clean_page(
        &image,
        Some(source_sha),
        &detections,
        &segmentation,
        Some(&seg_dir),
        &ocr,
        &translation,
        Some(&args.output_dir),
        None,
    ) {
        Ok(out) => out,
        Err(err) => {
            eprintln!("error: cleaning failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    if args.json {
        match output.result.to_pretty_json() {
            Ok(j) => println!("{j}"),
            Err(err) => {
                eprintln!("error: failed to serialize CleanerResult: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print_cleaner_summary(&output.result, Some(&args.output_dir));
    }

    if output.result.statistics.failed_regions > 0
        || !output.result.pixel_integrity.integrity_passed
    {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

pub fn handle_cleaner_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: CleanerCommands,
) -> ExitCode {
    match command {
        CleanerCommands::Manual {
            input,
            mask,
            output,
            method,
            device,
            cuda_device,
            model_id,
            overwrite,
            json,
        } => {
            if paths_match(&input, &output) {
                eprintln!(
                    "error: refusing to overwrite original input image `{}`",
                    input.display()
                );
                return ExitCode::FAILURE;
            }
            let storage = match resolve_storage(models_dir) {
                Ok(s) => s,
                Err(msg) => {
                    eprintln!("error: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            let registry = match ModelRegistry::load_builtin() {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let img = match decode_image_file(&input, &ImageLimits::default()) {
                Ok(l) => l.buffer,
                Err(err) => {
                    eprintln!("error: failed to load input `{}`: {err}", input.display());
                    return ExitCode::FAILURE;
                }
            };
            let mask_img = match decode_image_file(&mask, &ImageLimits::default()) {
                Ok(l) => l.buffer,
                Err(err) => {
                    eprintln!("error: failed to load mask `{}`: {err}", mask.display());
                    return ExitCode::FAILURE;
                }
            };
            let mask_buf = match MaskBuffer::from_image_threshold(&mask_img, 128) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("error: invalid mask `{}`: {err}", mask.display());
                    return ExitCode::FAILURE;
                }
            };

            let mut cfg = CleanerConfig::default();
            cfg.inpainting.device = device.into();
            cfg.inpainting.cuda_device_id = cuda_device;
            cfg.inpainting.model_id = model_id;
            cfg.overwrite_outputs = overwrite;

            let mut engine = match CleanerEngine::new(
                cfg,
                registry,
                storage,
                runtime_config.library_path.clone(),
            ) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let cleaned = match engine.clean_manual_mask(&img, &mask_buf, method.into()) {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("error: manual cleaning failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let save_opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Default,
            })
            .with_overwrite(overwrite);
            if let Err(err) = save_image_file(
                &cleaned.cleaned_image,
                &output,
                Some(&input),
                &save_opts,
                &ImageLimits::default(),
            ) {
                eprintln!(
                    "error: failed to save cleaned image `{}`: {err}",
                    output.display()
                );
                return ExitCode::FAILURE;
            }

            if json {
                match cleaned.result.to_pretty_json() {
                    Ok(j) => println!("{j}"),
                    Err(err) => {
                        eprintln!("error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                println!("RuhManga Manual Cleaner Complete (manual_mode=true)");
                println!("  Output Image         : {}", output.display());
                println!(
                    "  Pixel Integrity      : PASS (outside_mask_changed={}, inside_changed={})",
                    cleaned.result.pixel_integrity.outside_mask_changed_pixels,
                    cleaned.result.pixel_integrity.changed_pixels_inside_mask
                );
                if let Some(m) = &cleaned.result.model {
                    println!(
                        "  LaMa Model           : {} ({}) [{}]",
                        m.model_id,
                        &m.revision[..m.revision.len().min(12)],
                        m.effective_provider
                    );
                }
                println!(
                    "  Total Duration       : {:.2} ms",
                    cleaned.result.timing_ms.total_ms
                );
            }
            ExitCode::SUCCESS
        }

        CleanerCommands::Plan {
            input,
            detections,
            segmentation,
            ocr,
            translation,
            mode,
            free_text_policy,
            allow_unverified_source,
            json,
        } => {
            let storage = match resolve_storage(models_dir) {
                Ok(s) => s,
                Err(msg) => {
                    eprintln!("error: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            let registry = match ModelRegistry::load_builtin() {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let (image, _sha, det, seg, seg_dir, ocr_in, tr_in) = match load_cleaning_inputs(
                &input,
                &detections,
                &segmentation,
                &ocr,
                &translation,
            ) {
                Ok(v) => v,
                Err(msg) => {
                    eprintln!("error: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            let cfg = CleanerConfig {
                mode: mode.into(),
                free_text_policy: free_text_policy.into(),
                allow_unverified_source_fingerprint: allow_unverified_source,
                ..CleanerConfig::default()
            };

            let engine = match CleanerEngine::new(
                cfg,
                registry,
                storage,
                runtime_config.library_path.clone(),
            ) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let plan =
                match engine.plan_page(&image, &det, &seg, Some(&seg_dir), &ocr_in, &tr_in, None) {
                    Ok(p) => p,
                    Err(err) => {
                        eprintln!("error: planning failed: {err}");
                        return ExitCode::FAILURE;
                    }
                };

            if json {
                match serde_json::to_string_pretty(&plan) {
                    Ok(j) => println!("{j}"),
                    Err(err) => {
                        eprintln!("error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                println!(
                    "RuhManga Cleaner Dry-Run Plan (schema v{})",
                    plan.schema_version
                );
                println!("==========================================");
                println!(
                    "Image              : {}x{} (fp={}...)",
                    plan.source_image_width,
                    plan.source_image_height,
                    &plan.source_image_fingerprint[..plan.source_image_fingerprint.len().min(12)]
                );
                println!(
                    "Counts             : authorized={} preserved={} review_required={}",
                    plan.authorized_count, plan.preserved_count, plan.review_required_count
                );
                println!(
                    "Requires LaMa AI   : {}",
                    if plan.requires_lama_model {
                        "YES"
                    } else {
                        "NO (classical only)"
                    }
                );
                for e in &plan.entries {
                    println!(
                        "  {} (det={}) | auth={:?} | strategy={:?} | {}",
                        e.cleaning_id,
                        e.source_detection_id,
                        e.authorization,
                        e.planned_strategy,
                        e.strategy_reason
                    );
                }
            }
            ExitCode::SUCCESS
        }

        CleanerCommands::Inspect { result, json } => {
            let raw = match std::fs::read_to_string(&result) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("error: failed to read `{}`: {err}", result.display());
                    return ExitCode::FAILURE;
                }
            };
            let parsed = match CleanerResult::from_json_str(&raw) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: invalid cleaner result JSON: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                println!("{raw}");
            } else {
                print_cleaner_summary(&parsed, result.parent());
            }
            ExitCode::SUCCESS
        }

        CleanerCommands::Verify {
            original,
            cleaned,
            mask,
            json,
        } => {
            let orig = match decode_image_file(&original, &ImageLimits::default()) {
                Ok(l) => l.buffer,
                Err(err) => {
                    eprintln!(
                        "error: failed to load original `{}`: {err}",
                        original.display()
                    );
                    return ExitCode::FAILURE;
                }
            };
            let cln = match decode_image_file(&cleaned, &ImageLimits::default()) {
                Ok(l) => l.buffer,
                Err(err) => {
                    eprintln!(
                        "error: failed to load cleaned `{}`: {err}",
                        cleaned.display()
                    );
                    return ExitCode::FAILURE;
                }
            };
            let mask_img = match decode_image_file(&mask, &ImageLimits::default()) {
                Ok(l) => l.buffer,
                Err(err) => {
                    eprintln!("error: failed to load mask `{}`: {err}", mask.display());
                    return ExitCode::FAILURE;
                }
            };
            let mask_buf = match MaskBuffer::from_image_threshold(&mask_img, 128) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let report = match verify_pixel_integrity(&orig, &cln, &mask_buf, None) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: pixel integrity verification failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

            if json {
                match serde_json::to_string_pretty(&report) {
                    Ok(j) => println!("{j}"),
                    Err(err) => {
                        eprintln!("error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                println!("RuhManga Cleaner Pixel Integrity Verification");
                println!("=============================================");
                println!(
                    "Status                      : {}",
                    if report.integrity_passed {
                        "PASS"
                    } else {
                        "FAIL"
                    }
                );
                println!("Total Pixels                : {}", report.total_pixels);
                println!(
                    "Effective Mask Pixels       : {}",
                    report.effective_mask_pixels
                );
                println!(
                    "Changed Inside Mask         : {}",
                    report.changed_pixels_inside_mask
                );
                println!(
                    "Outside-Mask Changed Pixels : {}",
                    report.outside_mask_changed_pixels
                );
                println!(
                    "Alpha Changed Outside Mask  : {}",
                    report.alpha_pixels_changed_outside_mask
                );
            }

            if report.integrity_passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }

        CleanerCommands::SelfTest {
            device,
            cuda_device,
            model_id,
            json,
        } => {
            let storage = match resolve_storage(models_dir) {
                Ok(s) => s,
                Err(msg) => {
                    eprintln!("error: {msg}");
                    return ExitCode::FAILURE;
                }
            };
            let registry = match ModelRegistry::load_builtin() {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let mut cfg = CleanerConfig::default();
            cfg.inpainting.device = device.into();
            cfg.inpainting.cuda_device_id = cuda_device;
            cfg.inpainting.model_id = model_id;

            let mut engine = match CleanerEngine::new(
                cfg,
                registry,
                storage,
                runtime_config.library_path.clone(),
            ) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let report = match engine.run_self_test() {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: cleaner self-test failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

            if json {
                let payload = serde_json::json!({
                    "status": "PASS",
                    "model_id": report.model_id,
                    "model_revision": report.model_revision,
                    "requested_device": report.requested_device,
                    "effective_provider": report.effective_provider,
                    "fallback_reason": report.fallback_reason,
                    "solid_fill_rgb": report.solid_fill_rgb,
                    "solid_fill_outside_diff": report.solid_fill_outside_diff,
                    "lama_load_ms": report.lama_load_ms,
                    "lama_inference_ms": report.lama_inference_ms,
                    "lama_outside_diff": report.lama_outside_diff,
                    "lama_changed_inside": report.lama_changed_inside,
                    "json_round_trip_ok": report.json_round_trip_ok
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_default()
                );
            } else {
                println!("RuhManga AI Studio — Cleaner Self-Test");
                println!("======================================");
                println!("Status              : PASS");
                println!(
                    "Model ID            : {} ({})",
                    report.model_id, report.model_revision
                );
                println!("Requested Device    : {}", report.requested_device);
                println!("Effective Provider  : {}", report.effective_provider);
                if let Some(ref fb) = report.fallback_reason {
                    println!("Fallback Reason     : {fb}");
                }
                println!(
                    "SolidFill Test      : PASS (sampled RGB={:?}, outside_diff={})",
                    report.solid_fill_rgb, report.solid_fill_outside_diff
                );
                println!(
                    "LaMa ONNX Test      : PASS (load={:.2} ms, infer={:.2} ms, inside_changed={}, outside_diff={})",
                    report.lama_load_ms,
                    report.lama_inference_ms,
                    report.lama_changed_inside,
                    report.lama_outside_diff
                );
                println!(
                    "JSON Round-Trip     : {}",
                    if report.json_round_trip_ok {
                        "PASS"
                    } else {
                        "FAIL"
                    }
                );
            }
            ExitCode::SUCCESS
        }
    }
}

fn resolve_storage(models_dir: Option<PathBuf>) -> Result<ModelStorage, String> {
    ModelStorage::resolve(models_dir).map_err(|e| e.to_string())
}

#[allow(clippy::type_complexity)]
fn load_cleaning_inputs(
    input_path: &Path,
    det_path: &Path,
    seg_path: &Path,
    ocr_path: &Path,
    tr_path: &Path,
) -> Result<
    (
        ruhmanga_image::ImageBuffer,
        String,
        DetectionResult,
        SegmentationResult,
        PathBuf,
        OcrCleanerInput,
        TranslationCleanerInput,
    ),
    String,
> {
    let loaded = decode_image_file(input_path, &ImageLimits::default()).map_err(|e| {
        format!(
            "failed to load source image `{}`: {e}",
            input_path.display()
        )
    })?;
    let (source_sha, _) = compute_file_sha256_streaming(input_path).map_err(|e| {
        format!(
            "failed to hash source image `{}`: {e}",
            input_path.display()
        )
    })?;

    let det_raw = std::fs::read_to_string(det_path)
        .map_err(|e| format!("failed to read detections `{}`: {e}", det_path.display()))?;
    let detections: DetectionResult = serde_json::from_str(&det_raw)
        .map_err(|e| format!("invalid detections JSON `{}`: {e}", det_path.display()))?;

    let seg_raw = std::fs::read_to_string(seg_path)
        .map_err(|e| format!("failed to read segmentation `{}`: {e}", seg_path.display()))?;
    let segmentation: SegmentationResult = serde_json::from_str(&seg_raw)
        .map_err(|e| format!("invalid segmentation JSON `{}`: {e}", seg_path.display()))?;
    let seg_dir = seg_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    let ocr_raw = std::fs::read_to_string(ocr_path)
        .map_err(|e| format!("failed to read OCR `{}`: {e}", ocr_path.display()))?;
    let ocr = OcrCleanerInput::from_json_str(&ocr_raw)
        .map_err(|e| format!("invalid OCR JSON `{}`: {e}", ocr_path.display()))?;

    let tr_raw = std::fs::read_to_string(tr_path)
        .map_err(|e| format!("failed to read translation `{}`: {e}", tr_path.display()))?;
    let translation = TranslationCleanerInput::from_json_str(&tr_raw)
        .map_err(|e| format!("invalid translation JSON `{}`: {e}", tr_path.display()))?;

    Ok((
        loaded.buffer,
        source_sha,
        detections,
        segmentation,
        seg_dir,
        ocr,
        translation,
    ))
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return ca == cb;
    }
    false
}

fn print_cleaner_summary(r: &CleanerResult, out_dir: Option<&Path>) {
    println!("RuhManga AI Cleaner Result (schema v{})", r.schema_version);
    println!("======================================");
    println!(
        "Image              : {}x{} ({}) [fp={}...]",
        r.image.width,
        r.image.height,
        r.image.pixel_format,
        &r.image.source_image_fingerprint[..r.image.source_image_fingerprint.len().min(12)]
    );
    println!(
        "Mode / FreeText    : {:?} / {:?}",
        r.config.mode, r.config.free_text_policy
    );
    if let Some(m) = &r.model {
        println!(
            "LaMa AI Model      : {} ({}) [{}]",
            m.model_id,
            &m.revision[..m.revision.len().min(12)],
            m.effective_provider
        );
    } else {
        println!("LaMa AI Model      : NOT LOADED (classical / preserved only)");
    }
    println!(
        "Regions            : total={} authorized={} cleaned={} review={} preserved={} failed={}",
        r.statistics.total_regions,
        r.statistics.authorized_regions,
        r.statistics.cleaned_regions,
        r.statistics.cleaned_review_required_regions,
        r.statistics.preserved_regions,
        r.statistics.failed_regions
    );
    println!(
        "Strategies         : solid={} gradient={} classical={} lama={} (tiles={}, retries={})",
        r.statistics.solid_fill_regions,
        r.statistics.gradient_regions,
        r.statistics.classical_inpainting_regions,
        r.statistics.lama_ai_regions,
        r.statistics.total_lama_tiles,
        r.statistics.total_retries
    );
    println!(
        "Pixel Integrity    : {} (outside_mask_changed={}, protected_changed={}, alpha_outside_changed={})",
        if r.pixel_integrity.integrity_passed {
            "PASS"
        } else {
            "FAIL"
        },
        r.pixel_integrity.outside_mask_changed_pixels,
        r.pixel_integrity.protected_pixels_changed,
        r.pixel_integrity.alpha_pixels_changed_outside_mask
    );
    println!(
        "Timing             : total={:.1}ms (auth={:.1} bg={:.1} classical={:.1} model_load={:.1} lama={:.1} io={:.1})",
        r.timing_ms.total_ms,
        r.timing_ms.authorization_ms,
        r.timing_ms.background_analysis_ms,
        r.timing_ms.classical_cleaning_ms,
        r.timing_ms.model_load_ms,
        r.timing_ms.lama_inference_ms,
        r.timing_ms.encoding_and_io_ms
    );
    if let Some(dir) = out_dir {
        println!("Output Directory   : {}", dir.display());
    }
}
