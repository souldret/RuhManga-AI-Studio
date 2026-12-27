//! CLI handlers for `ruhmanga ocr` (page OCR, single-crop `recognize`, real `self-test`, and `inspect`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand, ValueEnum};
use ruhmanga_detection::DetectionResult;
use ruhmanga_image::{ImageBuffer, ImageLimits, ImageSize, PixelFormat, decode_image_file};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{
    OcrConfig, OcrEngine, OcrFreeTextPolicy, OcrLanguage, OcrPreset, OcrRegionRecord, OcrResult,
    OcrReviewReason, TextOrientation,
};
use ruhmanga_segmentation::{SegmentationResult, SourceValidationPolicy};
use serde::Serialize;

use crate::models_detect::CliDetectDevice;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOcrLanguage {
    Auto,
    Japanese,
    Korean,
    #[value(name = "chinese-simplified")]
    ChineseSimplified,
    #[value(name = "chinese-traditional")]
    ChineseTraditional,
    English,
}

impl From<CliOcrLanguage> for OcrLanguage {
    fn from(v: CliOcrLanguage) -> Self {
        match v {
            CliOcrLanguage::Auto => Self::Auto,
            CliOcrLanguage::Japanese => Self::Japanese,
            CliOcrLanguage::Korean => Self::Korean,
            CliOcrLanguage::ChineseSimplified => Self::ChineseSimplified,
            CliOcrLanguage::ChineseTraditional => Self::ChineseTraditional,
            CliOcrLanguage::English => Self::English,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOcrOrientation {
    Auto,
    Horizontal,
    Vertical,
}

impl From<CliOcrOrientation> for TextOrientation {
    fn from(v: CliOcrOrientation) -> Self {
        match v {
            CliOcrOrientation::Auto => Self::Auto,
            CliOcrOrientation::Horizontal => Self::Horizontal,
            CliOcrOrientation::Vertical => Self::Vertical,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOcrPreset {
    Fast,
    Balanced,
    Accurate,
}

impl From<CliOcrPreset> for OcrPreset {
    fn from(v: CliOcrPreset) -> Self {
        match v {
            CliOcrPreset::Fast => Self::Fast,
            CliOcrPreset::Balanced => Self::Balanced,
            CliOcrPreset::Accurate => Self::Accurate,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliOcrFreeTextPolicy {
    Recognize,
    Skip,
}

impl From<CliOcrFreeTextPolicy> for OcrFreeTextPolicy {
    fn from(v: CliOcrFreeTextPolicy) -> Self {
        match v {
            CliOcrFreeTextPolicy::Recognize => Self::Recognize,
            CliOcrFreeTextPolicy::Skip => Self::Skip,
        }
    }
}

/// Top-level `ruhmanga ocr` arguments and subcommands (`recognize`, `self-test`, `inspect`).
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct OcrArgs {
    #[command(subcommand)]
    pub command: Option<OcrSubcommand>,

    /// Source page image path (read-only; original image is never modified).
    #[arg(long, value_name = "PATH")]
    pub input: Option<PathBuf>,

    /// Task 004 detection result JSON path.
    #[arg(long, value_name = "PATH")]
    pub detections: Option<PathBuf>,

    /// Optional Task 005 segmentation `result.json` path (provides mask-guided line extraction).
    #[arg(long, value_name = "PATH")]
    pub segmentation: Option<PathBuf>,

    /// Source text language (`auto`, `japanese`, `korean`, `chinese-simplified`, `chinese-traditional`, `english`).
    #[arg(long, value_enum, default_value_t = CliOcrLanguage::Auto)]
    pub language: CliOcrLanguage,

    /// Optional series-level language hint used when `--language auto`.
    #[arg(long, value_enum)]
    pub series_language: Option<CliOcrLanguage>,

    /// Optional page-level language hint used when `--language auto`.
    #[arg(long, value_enum)]
    pub page_language: Option<CliOcrLanguage>,

    /// Text orientation hint (`auto`, `horizontal`, `vertical`).
    #[arg(long, value_enum, default_value_t = CliOcrOrientation::Auto)]
    pub orientation: CliOcrOrientation,

    /// OCR quality/speed preset (`fast`, `balanced`, `accurate`).
    #[arg(long, value_enum, default_value_t = CliOcrPreset::Balanced)]
    pub preset: CliOcrPreset,

    /// Policy for `FreeText` regions (`recognize` or `skip`).
    #[arg(long, value_enum, default_value_t = CliOcrFreeTextPolicy::Recognize)]
    pub free_text_policy: CliOcrFreeTextPolicy,

    /// Compute device policy (`auto`, `cpu`, or strict `cuda`).
    #[arg(long, value_enum, default_value_t = CliDetectDevice::Auto)]
    pub device: CliDetectDevice,

    /// NVIDIA CUDA device index (0-based).
    #[arg(long, default_value_t = 0)]
    pub cuda_device: i32,

    /// Optional explicit OCR model ID override (e.g. `manga-ocr-2025-onnx`).
    #[arg(long)]
    pub model_id: Option<String>,

    /// Maximum autoregressive tokens for Manga OCR (default: 160, max: 300).
    #[arg(long, default_value_t = 160)]
    pub max_tokens: usize,

    /// Apply optional NFKC compatibility normalization (default: NFC only).
    #[arg(long)]
    pub nfkc: bool,

    /// Output JSON file path for the versioned `OcrResult`.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Optional directory to export per-region debug crops, line/reading-order overlays, and `report.txt`.
    #[arg(long, value_name = "DIR")]
    pub debug_dir: Option<PathBuf>,

    /// Explicitly allow legacy detection JSON files lacking a `source_fingerprint`.
    #[arg(long)]
    pub allow_unverified_source: bool,

    /// Allow overwriting existing output files (never overwrites `--input`).
    #[arg(long)]
    pub overwrite: bool,

    /// Emit full `OcrResult` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum OcrSubcommand {
    /// Recognize text from a single standalone cropped text image.
    Recognize {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_enum, default_value_t = CliOcrLanguage::Auto)]
        language: CliOcrLanguage,
        #[arg(long, value_enum, default_value_t = CliOcrOrientation::Auto)]
        orientation: CliOcrOrientation,
        #[arg(long, value_enum, default_value_t = CliOcrPreset::Balanced)]
        preset: CliOcrPreset,
        #[arg(long, value_enum, default_value_t = CliDetectDevice::Auto)]
        device: CliDetectDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,
        #[arg(long)]
        model_id: Option<String>,
        #[arg(long, default_value_t = 160)]
        max_tokens: usize,
        #[arg(long)]
        nfkc: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run a real offline OCR model self-test for the requested language and compute device.
    SelfTest {
        #[arg(long, value_enum, default_value_t = CliOcrLanguage::English)]
        language: CliOcrLanguage,
        #[arg(long, value_enum, default_value_t = CliDetectDevice::Cpu)]
        device: CliDetectDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,
        #[arg(long)]
        model_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect and validate a saved OCR result JSON file.
    Inspect {
        #[arg(long, value_name = "PATH")]
        result: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct OcrSelfTestReport {
    passed: bool,
    language: String,
    model_id: String,
    model_revision: String,
    requested_device: String,
    effective_provider: String,
    fallback_reason: Option<String>,
    model_load_ms: f64,
    synthetic_text_recognized: String,
    synthetic_confidence: Option<f32>,
    blank_crop_hallucination_guarded: bool,
    json_roundtrip_ok: bool,
    inference_ms: f64,
}

pub fn handle_ocr_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    args: OcrArgs,
) -> ExitCode {
    match args.command {
        Some(OcrSubcommand::Recognize {
            input,
            language,
            orientation,
            preset,
            device,
            cuda_device,
            model_id,
            max_tokens,
            nfkc,
            json,
        }) => handle_recognize(
            runtime_config,
            models_dir,
            &input,
            language.into(),
            orientation.into(),
            preset.into(),
            device.into(),
            cuda_device,
            model_id,
            max_tokens,
            nfkc,
            json,
        ),
        Some(OcrSubcommand::SelfTest {
            language,
            device,
            cuda_device,
            model_id,
            json,
        }) => handle_self_test(
            runtime_config,
            models_dir,
            language.into(),
            device.into(),
            cuda_device,
            model_id,
            json,
        ),
        Some(OcrSubcommand::Inspect { result, json }) => handle_inspect(&result, json),
        None => handle_page_ocr(runtime_config, models_dir, args),
    }
}

fn handle_page_ocr(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    args: OcrArgs,
) -> ExitCode {
    let (Some(input), Some(detections_path)) = (args.input, args.detections) else {
        eprintln!(
            "error: page OCR requires both `--input <IMAGE>` and `--detections <DETECTIONS.JSON>` (or use `ruhmanga ocr recognize|self-test|inspect`)"
        );
        return ExitCode::FAILURE;
    };

    if let Some(ref out_path) = args.output {
        if out_path == &input {
            eprintln!(
                "error: `--output` must not point to `--input` (original image is immutable)"
            );
            return ExitCode::FAILURE;
        }
        if out_path.exists() && !args.overwrite {
            eprintln!(
                "error: output file `{}` already exists; pass `--overwrite` to replace it",
                out_path.display()
            );
            return ExitCode::FAILURE;
        }
    }

    let registry = match ModelRegistry::load_builtin() {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: failed to load model registry: {err}");
            return ExitCode::FAILURE;
        }
    };
    let storage = match ModelStorage::resolve(models_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to resolve model storage: {err}");
            return ExitCode::FAILURE;
        }
    };

    let limits = ImageLimits::default();
    let decoded = match decode_image_file(&input, &limits) {
        Ok(d) => d,
        Err(err) => {
            eprintln!(
                "error: failed to decode input image `{}`: {err}",
                input.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let det_raw = match std::fs::read_to_string(&detections_path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read detections file `{}`: {err}",
                detections_path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let detections = match DetectionResult::from_json_str(&det_raw) {
        Ok(d) => d,
        Err(err) => {
            eprintln!(
                "error: invalid detection result JSON `{}`: {err}",
                detections_path.display()
            );
            return ExitCode::FAILURE;
        }
    };

    let loaded_seg: Option<(SegmentationResult, Option<PathBuf>)> =
        if let Some(seg_path) = args.segmentation {
            let seg_raw = match std::fs::read_to_string(&seg_path) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!(
                        "error: failed to read segmentation file `{}`: {err}",
                        seg_path.display()
                    );
                    return ExitCode::FAILURE;
                }
            };
            match SegmentationResult::from_json_str(&seg_raw) {
                Ok(seg) => Some((seg, seg_path.parent().map(Path::to_path_buf))),
                Err(err) => {
                    eprintln!(
                        "error: invalid segmentation JSON `{}`: {err}",
                        seg_path.display()
                    );
                    return ExitCode::FAILURE;
                }
            }
        } else {
            None
        };

    let config = OcrConfig {
        device: args.device.into(),
        cuda_device_id: args.cuda_device,
        language: args.language.into(),
        series_language_hint: args.series_language.map(Into::into),
        page_language_hint: args.page_language.map(Into::into),
        orientation: args.orientation.into(),
        preset: args.preset.into(),
        free_text_policy: args.free_text_policy.into(),
        source_validation: if args.allow_unverified_source {
            SourceValidationPolicy::AllowUnverifiedLegacy
        } else {
            SourceValidationPolicy::Strict
        },
        model_id_override: args.model_id,
        max_manga_ocr_tokens: args.max_tokens,
        apply_nfkc: args.nfkc,
        debug_dir: args.debug_dir,
        overwrite: args.overwrite,
        ..OcrConfig::default()
    };

    let mut engine = match OcrEngine::new(registry, storage, runtime_config.clone(), config) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: invalid OCR configuration: {err}");
            return ExitCode::FAILURE;
        }
    };

    let seg_arg = loaded_seg.as_ref().map(|(res, dir)| (res, dir.as_deref()));

    let result = match engine.recognize_page(&decoded.buffer, &detections, seg_arg, &limits) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: OCR failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(ref out_path) = args.output
        && let Err(err) = write_json_atomic(out_path, &result, args.overwrite)
    {
        eprintln!(
            "error: failed to write OCR JSON `{}`: {err}",
            out_path.display()
        );
        return ExitCode::FAILURE;
    }

    if args.json {
        return emit_json(&result);
    }

    print!("{}", format_ocr_summary(&result, args.output.as_deref()));
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
fn handle_recognize(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    input: &Path,
    language: OcrLanguage,
    orientation: TextOrientation,
    preset: OcrPreset,
    device: ComputeDevice,
    cuda_device_id: i32,
    model_id_override: Option<String>,
    max_tokens: usize,
    apply_nfkc: bool,
    json: bool,
) -> ExitCode {
    let registry = match ModelRegistry::load_builtin() {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: failed to load model registry: {err}");
            return ExitCode::FAILURE;
        }
    };
    let storage = match ModelStorage::resolve(models_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to resolve model storage: {err}");
            return ExitCode::FAILURE;
        }
    };
    let limits = ImageLimits::default();
    let decoded = match decode_image_file(input, &limits) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed to decode crop `{}`: {err}", input.display());
            return ExitCode::FAILURE;
        }
    };

    let config = OcrConfig {
        device,
        cuda_device_id,
        language,
        orientation,
        preset,
        model_id_override,
        max_manga_ocr_tokens: max_tokens,
        apply_nfkc,
        ..OcrConfig::default()
    };
    let mut engine = match OcrEngine::new(registry, storage, runtime_config.clone(), config) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: invalid OCR config: {err}");
            return ExitCode::FAILURE;
        }
    };
    let rec = match engine.recognize_single_crop(&decoded.buffer, &limits) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: single-crop OCR failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    if json {
        return emit_json(&rec);
    }

    print!("{}", format_single_crop_summary(&rec));
    ExitCode::SUCCESS
}

fn handle_self_test(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    language: OcrLanguage,
    device: ComputeDevice,
    cuda_device_id: i32,
    model_id_override: Option<String>,
    json: bool,
) -> ExitCode {
    let effective_lang = match language {
        OcrLanguage::Auto => OcrLanguage::English,
        other => other,
    };
    let model_id = model_id_override.clone().unwrap_or_else(|| {
        effective_lang
            .default_model_id()
            .unwrap_or(ruhmanga_models::DEFAULT_ENGLISH_OCR_MODEL_ID)
            .to_owned()
    });

    let registry = match ModelRegistry::load_builtin() {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: failed to load model registry: {err}");
            return ExitCode::FAILURE;
        }
    };
    let storage = match ModelStorage::resolve(models_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to resolve model storage: {err}");
            return ExitCode::FAILURE;
        }
    };

    let config = OcrConfig {
        device,
        cuda_device_id,
        language: effective_lang,
        preset: OcrPreset::Fast,
        model_id_override: Some(model_id.clone()),
        ..OcrConfig::default()
    };
    let mut engine = match OcrEngine::new(registry, storage, runtime_config.clone(), config) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: invalid OCR config: {err}");
            return ExitCode::FAILURE;
        }
    };

    let model_load_ms = match engine.ensure_model_loaded(&model_id) {
        Ok(ms) => ms,
        Err(err) => {
            eprintln!("error: OCR self-test failed while loading `{model_id}` ({device}): {err}");
            return ExitCode::FAILURE;
        }
    };

    let loaded = engine.loaded_models();
    let Some(model_summary) = loaded.first() else {
        eprintln!("error: OCR self-test internal error: loaded model summary missing");
        return ExitCode::FAILURE;
    };

    let limits = ImageLimits::default();
    let synthetic_text_img = match build_synthetic_block_word_crop() {
        Ok(img) => img,
        Err(err) => {
            eprintln!("error: failed to create synthetic OCR self-test crop: {err}");
            return ExitCode::FAILURE;
        }
    };
    let blank_img = match ImageBuffer::from_raw(
        match ImageSize::new(160, 64) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("error: invalid blank self-test image size: {err}");
                return ExitCode::FAILURE;
            }
        },
        PixelFormat::Rgb8,
        vec![255u8; 160 * 64 * 3],
    ) {
        Ok(img) => img,
        Err(err) => {
            eprintln!("error: failed to create blank crop: {err}");
            return ExitCode::FAILURE;
        }
    };

    let rec = match engine.recognize_single_crop(&synthetic_text_img, &limits) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: OCR self-test recognition failed: {err}");
            return ExitCode::FAILURE;
        }
    };
    let blank_rec = match engine.recognize_single_crop(&blank_img, &limits) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: OCR self-test blank guard check failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    let blank_guarded = blank_rec.raw_text.is_empty()
        && blank_rec
            .quality
            .review_reasons
            .contains(&OcrReviewReason::BlankOrTextFreeCrop);

    let json_roundtrip_ok = serde_json::to_string(&rec)
        .and_then(|s| serde_json::from_str::<OcrRegionRecord>(&s))
        .is_ok();

    let passed = rec.status == ruhmanga_ocr::OcrRegionStatus::Recognized
        && blank_guarded
        && json_roundtrip_ok;

    let report = OcrSelfTestReport {
        passed,
        language: effective_lang.as_str().to_owned(),
        model_id: model_summary.model_id.clone(),
        model_revision: model_summary.revision.clone(),
        requested_device: device.to_string(),
        effective_provider: model_summary.effective_provider.clone(),
        fallback_reason: model_summary.fallback_reason.clone(),
        model_load_ms,
        synthetic_text_recognized: rec.normalized_text.clone(),
        synthetic_confidence: rec.confidence,
        blank_crop_hallucination_guarded: blank_guarded,
        json_roundtrip_ok,
        inference_ms: rec.processing_ms,
    };

    if json {
        let code = emit_json(&report);
        return if passed { code } else { ExitCode::FAILURE };
    }

    println!("RuhManga OCR Self-Test");
    println!("======================");
    println!(
        "Status                  : {}",
        if passed { "PASS" } else { "FAIL" }
    );
    println!("Language                : {}", report.language);
    println!(
        "Model                   : {} ({})",
        report.model_id, report.model_revision
    );
    println!("Requested Device        : {}", report.requested_device);
    println!("Effective Provider      : {}", report.effective_provider);
    if let Some(ref fb) = report.fallback_reason {
        println!("Fallback Reason         : {fb}");
    }
    println!("Model Load              : {:.2} ms", report.model_load_ms);
    println!(
        "Synthetic Crop Result   : {:?}",
        report.synthetic_text_recognized
    );
    println!(
        "Synthetic Confidence    : {}",
        report
            .synthetic_confidence
            .map(|c| format!("{c:.4}"))
            .unwrap_or_else(|| "N/A".to_owned())
    );
    println!(
        "Blank Crop Guard        : {}",
        if report.blank_crop_hallucination_guarded {
            "PASS (0 hallucinated chars)"
        } else {
            "FAIL"
        }
    );
    println!(
        "JSON Round-Trip         : {}",
        if report.json_roundtrip_ok {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!("Inference Time          : {:.2} ms", report.inference_ms);

    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn handle_inspect(result_path: &Path, json: bool) -> ExitCode {
    let raw = match std::fs::read_to_string(result_path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to read `{}`: {err}", result_path.display());
            return ExitCode::FAILURE;
        }
    };
    let parsed = match OcrResult::from_json_str(&raw) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: invalid OCR JSON `{}`: {err}", result_path.display());
            return ExitCode::FAILURE;
        }
    };
    if json {
        return emit_json(&parsed);
    }
    print!("{}", format_ocr_summary(&parsed, Some(result_path)));
    ExitCode::SUCCESS
}

/// Generates a crisp 240x72 white crop containing bold high-contrast block letters `"HI"`
/// so every language model executes a real non-blank forward pass during self-test without
/// relying on external font files.
fn build_synthetic_block_word_crop() -> Result<ImageBuffer, ruhmanga_image::ImageError> {
    let w = 240usize;
    let h = 72usize;
    let mut rgb = vec![255u8; w * h * 3];
    let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize| {
        for y in y0..y1 {
            for x in x0..x1 {
                let o = (y * w + x) * 3;
                rgb[o..o + 3].copy_from_slice(&[15, 15, 15]);
            }
        }
    };
    // Letter 'H'
    fill(60, 14, 70, 58);
    fill(92, 14, 102, 58);
    fill(70, 32, 92, 40);
    // Letter 'I'
    fill(124, 14, 154, 22);
    fill(134, 22, 144, 50);
    fill(124, 50, 154, 58);
    // Exclamation '!'
    fill(170, 14, 178, 44);
    fill(170, 50, 178, 58);

    ImageBuffer::from_raw(ImageSize::new(w as u32, h as u32)?, PixelFormat::Rgb8, rgb)
}

fn write_json_atomic(path: &Path, result: &OcrResult, overwrite: bool) -> Result<(), String> {
    if path.exists() && !overwrite {
        return Err(format!("file `{}` already exists", path.display()));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = result.to_json_pretty().map_err(|e| e.to_string())?;
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("ocr"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, json.as_bytes()).map_err(|e| e.to_string())?;
    if path.exists() && overwrite {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        e.to_string()
    })
}

fn emit_json<T: Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: failed to serialize JSON: {err}");
            ExitCode::FAILURE
        }
    }
}

fn format_single_crop_summary(rec: &OcrRegionRecord) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "RuhManga Single-Crop OCR");
    let _ = writeln!(out, "========================");
    let _ = writeln!(out, "Status             : {:?}", rec.status);
    let _ = writeln!(
        out,
        "Model              : {} ({})",
        rec.model_id, rec.model_revision
    );
    let _ = writeln!(
        out,
        "Language           : requested={} effective={} script={:?}",
        rec.requested_language.as_str(),
        rec.effective_language.as_str(),
        rec.detected_script
    );
    let _ = writeln!(out, "Orientation        : {:?}", rec.orientation);
    let _ = writeln!(
        out,
        "Confidence         : {} ({:?})",
        rec.confidence
            .map(|c| format!("{c:.4}"))
            .unwrap_or_else(|| "N/A".to_owned()),
        rec.confidence_kind
    );
    let _ = writeln!(
        out,
        "Lines              : {} (line_boxes={})",
        rec.lines.len(),
        rec.has_line_boxes
    );
    let _ = writeln!(
        out,
        "Review Required    : {} ({:?})",
        rec.quality.requires_review, rec.quality.review_reasons
    );
    let _ = writeln!(out, "Processing Time    : {:.2} ms", rec.processing_ms);
    let _ = writeln!(out, "Raw Text           : {:?}", rec.raw_text);
    let _ = writeln!(out, "Normalized Text    : {:?}", rec.normalized_text);
    out
}

fn format_ocr_summary(result: &OcrResult, saved_path: Option<&Path>) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "RuhManga OCR Result (schema v{})",
        result.schema_version
    );
    let _ = writeln!(out, "================================");
    let _ = writeln!(
        out,
        "Image              : {}x{} ({}, det_fp_verified={})",
        result.image.width,
        result.image.height,
        result.image.pixel_format,
        result.image.detection_fingerprint_verified
    );
    let _ = writeln!(
        out,
        "Language           : requested={} effective={}",
        result.language.requested.as_str(),
        result.language.effective.as_str()
    );
    let _ = writeln!(out, "Preset             : {:?}", result.preset);
    let _ = writeln!(
        out,
        "Segmentation Input : {}",
        if result.upstream.segmentation_used {
            result
                .upstream
                .segmentation_model_id
                .as_deref()
                .unwrap_or("yes")
        } else {
            "not used"
        }
    );
    for m in &result.models_used {
        let _ = writeln!(
            out,
            "Model Loaded       : {} ({}) via {}",
            m.model_id, m.revision, m.effective_provider
        );
        if let Some(ref fb) = m.fallback_reason {
            let _ = writeln!(out, "  Fallback Reason  : {fb}");
        }
    }
    let _ = writeln!(
        out,
        "Regions            : total={} recognized={} lines={} review={} skipped={} failed={} retries={}",
        result.statistics.total_input_regions,
        result.statistics.recognized_regions,
        result.statistics.total_lines_recognized,
        result.statistics.review_required_regions,
        result.statistics.skipped_regions,
        result.statistics.failed_regions,
        result.statistics.retries_executed
    );
    let _ = writeln!(
        out,
        "Timing             : total={:.2}ms load={:.2}ms lines={:.2}ms enc={:.2}ms dec={:.2}ms ctc={:.2}ms",
        result.timing_ms.total_ms,
        result.timing_ms.model_load_ms,
        result.timing_ms.line_extraction_ms,
        result.timing_ms.encoder_ms,
        result.timing_ms.decoder_ms,
        result.timing_ms.ctc_recognition_ms
    );
    if let Some(p) = saved_path {
        let _ = writeln!(out, "Saved JSON         : {}", p.display());
    }
    let _ = writeln!(out);
    for r in &result.regions {
        if r.status == ruhmanga_ocr::OcrRegionStatus::Skipped {
            continue;
        }
        let conf = r
            .confidence
            .map(|c| format!("{c:.3}"))
            .unwrap_or_else(|| "N/A".to_owned());
        let flag = if r.quality.requires_review {
            " [REVIEW]"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "  [ord={:?}] {} (det={} bubble={:?}) lang={} conf={}{flag}: {:?}",
            r.reading_order_index,
            r.ocr_region_id,
            r.source_detection_id,
            r.parent_bubble_id,
            r.effective_language.as_str(),
            conf,
            r.normalized_text
        );
    }
    out
}
