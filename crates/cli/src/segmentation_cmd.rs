//! CLI handlers for `ruhmanga segment` and `ruhmanga segmentation {self-test, inspect}`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion,
    DetectionResult, DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary,
    ImageRefSummary, ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{ImageBuffer, ImageLimits, ImageSize, PixelFormat, decode_image_file};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{DEFAULT_SEGMENTATION_MODEL_ID, ModelRegistry, ModelStorage};
use ruhmanga_segmentation::{
    FreeTextPolicy, MaskPreset, PostprocessOrder, RegionSegmentationStatus, SegmentationConfig,
    SegmentationResult, SourceValidationPolicy, TextMaskSegmenter,
};
use serde::Serialize;

use crate::models_detect::CliDetectDevice;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliMaskPreset {
    Raw,
    Conservative,
    Balanced,
}

impl From<CliMaskPreset> for MaskPreset {
    fn from(v: CliMaskPreset) -> Self {
        match v {
            CliMaskPreset::Raw => Self::Raw,
            CliMaskPreset::Conservative => Self::Conservative,
            CliMaskPreset::Balanced => Self::Balanced,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliFreeTextPolicy {
    Preserve,
    Review,
    Conservative,
}

impl From<CliFreeTextPolicy> for FreeTextPolicy {
    fn from(v: CliFreeTextPolicy) -> Self {
        match v {
            CliFreeTextPolicy::Preserve => Self::Preserve,
            CliFreeTextPolicy::Review => Self::SegmentForReview,
            CliFreeTextPolicy::Conservative => Self::Conservative,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliPostprocessOrder {
    Upstream,
    ProbFirst,
}

impl From<CliPostprocessOrder> for PostprocessOrder {
    fn from(v: CliPostprocessOrder) -> Self {
        match v {
            CliPostprocessOrder::Upstream => Self::UpstreamMaskFirst,
            CliPostprocessOrder::ProbFirst => Self::ProbResizeFirst,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum SegmentationCommands {
    /// Run a real Comic Text Mask segmentation self-test (synthetic text + JSON + lossless PNG).
    SelfTest {
        #[arg(long, value_enum, default_value_t = CliDetectDevice::Cpu)]
        device: CliDetectDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,
        #[arg(long, default_value = DEFAULT_SEGMENTATION_MODEL_ID)]
        model_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Inspect and validate a saved segmentation `result.json` file.
    Inspect {
        #[arg(long, value_name = "PATH")]
        result: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct SegmentationSelfTestReport {
    passed: bool,
    model_id: String,
    requested_device: String,
    effective_provider: String,
    fallback_reason: Option<String>,
    text_mask_pixels: u64,
    blank_mask_pixels: u64,
    auto_clean_eligible: usize,
    review_required: usize,
    json_roundtrip_ok: bool,
    inference_ms: f64,
}

#[allow(clippy::too_many_arguments)]
pub fn handle_segment_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    input: PathBuf,
    detections_path: PathBuf,
    output_dir: PathBuf,
    device: CliDetectDevice,
    cuda_device: i32,
    model_id: String,
    threshold: Option<f32>,
    preset: CliMaskPreset,
    free_text_policy: CliFreeTextPolicy,
    postprocess_order: CliPostprocessOrder,
    debug: bool,
    heatmaps: bool,
    allow_unverified_source: bool,
    overwrite: bool,
    json: bool,
) -> ExitCode {
    let limits = ImageLimits::default();

    let det_raw = match std::fs::read_to_string(&detections_path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read detection JSON `{}`: {err}",
                detections_path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let detections = match DetectionResult::from_json_str(&det_raw) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: invalid detection JSON: {err}");
            return ExitCode::FAILURE;
        }
    };

    let decoded = match decode_image_file(&input, &limits) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed to decode image `{}`: {err}", input.display());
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
    let manifest = match registry.get(&model_id) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let storage = match ModelStorage::resolve(models_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let cfg = SegmentationConfig {
        device: device.into(),
        cuda_device_id: cuda_device,
        threshold,
        postprocess_order: postprocess_order.into(),
        preset: preset.into(),
        free_text_policy: free_text_policy.into(),
        source_validation: if allow_unverified_source {
            SourceValidationPolicy::AllowUnverifiedLegacy
        } else {
            SourceValidationPolicy::Strict
        },
        generate_debug_artifacts: debug,
        generate_heatmaps: debug && heatmaps,
        overwrite,
        ..SegmentationConfig::default()
    };

    let mut segmenter = match TextMaskSegmenter::load(manifest, &storage, runtime_config, cfg) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to initialize segmenter: {err}");
            return ExitCode::FAILURE;
        }
    };

    let result = match segmenter.segment(&decoded.buffer, &detections, Some(&output_dir), &limits) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: segmentation failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    let had_failures = result.statistics.failed_regions > 0;

    if json {
        match result.to_json_pretty() {
            Ok(out) => println!("{out}"),
            Err(err) => {
                eprintln!("error: failed to serialize segmentation JSON: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!(
            "{}",
            format_segmentation_summary(&result, Some(&output_dir))
        );
    }

    if had_failures {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub fn handle_segmentation_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: SegmentationCommands,
) -> ExitCode {
    match command {
        SegmentationCommands::SelfTest {
            device,
            cuda_device,
            model_id,
            json,
        } => handle_segmentation_self_test(
            runtime_config,
            models_dir,
            device.into(),
            cuda_device,
            &model_id,
            json,
        ),
        SegmentationCommands::Inspect { result, json } => {
            handle_segmentation_inspect(&result, json)
        }
    }
}

fn handle_segmentation_self_test(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    device: ComputeDevice,
    cuda_device: i32,
    model_id: &str,
    json: bool,
) -> ExitCode {
    let run = || -> Result<SegmentationSelfTestReport, Box<dyn std::error::Error>> {
        let registry = ModelRegistry::load_builtin()?;
        let manifest = registry.get(model_id)?;
        let storage = ModelStorage::resolve(models_dir)?;
        let limits = ImageLimits::default();

        let cfg = SegmentationConfig {
            device,
            cuda_device_id: cuda_device,
            ..SegmentationConfig::default()
        };
        let mut segmenter = TextMaskSegmenter::load(manifest, &storage, runtime_config, cfg)?;

        // Synthetic 400x300 page: top half has clear bold lettering in white bubble; bottom half blank.
        let size = ImageSize::new(400, 300)?;
        let mut bytes = vec![245u8; 400 * 300 * 3];
        for y in 40..130 {
            for x in 60..340 {
                let off = (y * 400 + x) * 3;
                bytes[off] = 255;
                bytes[off + 1] = 255;
                bytes[off + 2] = 255;
            }
        }
        // High-contrast lettering strokes inside [95..305, 58..112]
        for y in 58..112 {
            for x in 95..305 {
                let gx = (x - 95) % 28;
                let gy = y - 58;
                let stroke = gx < 7 || (gy < 8 && gx < 20) || ((24..32).contains(&gy) && gx < 18);
                if stroke {
                    let off = (y * 400 + x) * 3;
                    bytes[off] = 10;
                    bytes[off + 1] = 10;
                    bytes[off + 2] = 10;
                }
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
        let det = DetectionResult {
            schema_version: DETECTION_SCHEMA_VERSION,
            image: ImageRefSummary {
                width: 400,
                height: 300,
                source_fingerprint: Some(compute_image_fingerprint(&img)),
            },
            model: ModelRefSummary {
                id: "self-test-fixture".to_owned(),
                revision: "synthetic".to_owned(),
                sha256: "0".repeat(64),
                architecture: "synthetic".to_owned(),
            },
            config: DetectionConfig::default(),
            execution: ExecutionSummary {
                requested_device: device.to_string(),
                effective_provider: "synthetic".to_owned(),
                fallback_reason: None,
                tile_mode_requested: DetectionTileMode::FullImage,
                tile_mode_effective: DetectionTileMode::FullImage,
                tile_count: 1,
                reading_order_mode: ReadingOrderMode::Webtoon,
            },
            tiles: Vec::new(),
            statistics: DetectionStatistics::default(),
            timing_ms: DetectionTimingMs::default(),
            regions: vec![
                DetectionRegion {
                    id: "bubble-1".to_owned(),
                    class: DetectionClass::Bubble,
                    raw_class_id: 0,
                    confidence: 0.98,
                    bbox: DetectionBBox::new(55.0, 35.0, 345.0, 135.0)?,
                    source_tile_id: None,
                    model_id: "self-test".to_owned(),
                    model_revision: "synthetic".to_owned(),
                    parent_bubble_id: None,
                    association_confidence: None,
                    reading_order_index: None,
                    review_required: false,
                    review_reasons: Vec::new(),
                },
                DetectionRegion {
                    id: "text-1".to_owned(),
                    class: DetectionClass::TextInBubble,
                    raw_class_id: 1,
                    confidence: 0.95,
                    bbox: DetectionBBox::new(90.0, 52.0, 310.0, 118.0)?,
                    source_tile_id: None,
                    model_id: "self-test".to_owned(),
                    model_revision: "synthetic".to_owned(),
                    parent_bubble_id: Some("bubble-1".to_owned()),
                    association_confidence: Some(1.0),
                    reading_order_index: Some(0),
                    review_required: false,
                    review_reasons: Vec::new(),
                },
                DetectionRegion {
                    id: "blank-2".to_owned(),
                    class: DetectionClass::TextInBubble,
                    raw_class_id: 1,
                    confidence: 0.90,
                    bbox: DetectionBBox::new(80.0, 190.0, 300.0, 260.0)?,
                    source_tile_id: None,
                    model_id: "self-test".to_owned(),
                    model_revision: "synthetic".to_owned(),
                    parent_bubble_id: None,
                    association_confidence: None,
                    reading_order_index: Some(1),
                    review_required: false,
                    review_reasons: Vec::new(),
                },
            ],
        };

        let res = segmenter.segment(&img, &det, None, &limits)?;
        let json_str = res.to_json_pretty()?;
        let reparsed = SegmentationResult::from_json_str(&json_str)?;
        let json_roundtrip_ok = reparsed.regions.len() == res.regions.len();

        let text_mask_pixels = res
            .regions
            .iter()
            .find(|r| r.region_id == "text-1")
            .and_then(|r| r.quality.as_ref())
            .map(|q| q.mask_pixel_count)
            .unwrap_or(0);
        let blank_mask_pixels = res
            .regions
            .iter()
            .find(|r| r.region_id == "blank-2")
            .and_then(|r| r.quality.as_ref())
            .map(|q| q.mask_pixel_count)
            .unwrap_or(0);

        let passed = json_roundtrip_ok
            && res.statistics.failed_regions == 0
            && text_mask_pixels > 0
            && blank_mask_pixels == 0;

        Ok(SegmentationSelfTestReport {
            passed,
            model_id: manifest.model_id.clone(),
            requested_device: device.to_string(),
            effective_provider: segmenter.effective_provider(),
            fallback_reason: segmenter.fallback_reason().map(ToOwned::to_owned),
            text_mask_pixels,
            blank_mask_pixels,
            auto_clean_eligible: res.statistics.automatic_cleaning_eligible_regions,
            review_required: res.statistics.review_required_regions,
            json_roundtrip_ok,
            inference_ms: res.timing_ms.inference_ms,
        })
    };

    match run() {
        Ok(rep) => {
            if json {
                match serde_json::to_string_pretty(&rep) {
                    Ok(s) => println!("{s}"),
                    Err(err) => {
                        eprintln!("error: failed to serialize self-test JSON: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                println!("RuhManga AI Studio — Text Segmentation Self-Test");
                println!("================================================");
                println!("Model ID          : {}", rep.model_id);
                println!("Requested Device  : {}", rep.requested_device);
                println!("Effective EP      : {}", rep.effective_provider);
                if let Some(fb) = &rep.fallback_reason {
                    println!("Fallback Reason   : {fb}");
                }
                println!("Text Region Mask  : {} px", rep.text_mask_pixels);
                println!("Blank Region Mask : {} px", rep.blank_mask_pixels);
                println!(
                    "Policy Split      : {} auto-clean eligible / {} review required",
                    rep.auto_clean_eligible, rep.review_required
                );
                println!(
                    "JSON Round-Trip   : {}",
                    if rep.json_roundtrip_ok {
                        "PASS"
                    } else {
                        "FAIL"
                    }
                );
                println!("Inference Time    : {:.2} ms", rep.inference_ms);
                println!(
                    "Overall Status    : {}",
                    if rep.passed { "PASS" } else { "FAIL" }
                );
            }
            if rep.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            eprintln!("error: segmentation self-test failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn handle_segmentation_inspect(result_path: &Path, json: bool) -> ExitCode {
    let raw = match std::fs::read_to_string(result_path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read segmentation result `{}`: {err}",
                result_path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let parsed = match SegmentationResult::from_json_str(&raw) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: invalid segmentation result JSON: {err}");
            return ExitCode::FAILURE;
        }
    };
    if json {
        match parsed.to_json_pretty() {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error: failed to serialize JSON: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!(
            "{}",
            format_segmentation_summary(&parsed, result_path.parent())
        );
    }
    ExitCode::SUCCESS
}

fn format_segmentation_summary(res: &SegmentationResult, out_dir: Option<&Path>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "RuhManga AI Studio — Text Segmentation Result");
    let _ = writeln!(out, "=============================================");
    let _ = writeln!(
        out,
        "Source Image      : {}x{} ({}, fingerprint verified={})",
        res.image.width,
        res.image.height,
        res.image.pixel_format,
        res.image.detection_fingerprint_verified
    );
    let _ = writeln!(
        out,
        "Model             : {} (rev {}, license={}, input={}x{})",
        res.model.id,
        &res.model.revision[..12.min(res.model.revision.len())],
        res.model.license,
        res.model.input_size,
        res.model.input_size
    );
    let _ = writeln!(
        out,
        "Execution         : requested={} | effective={} | threshold={} ({:?}) | preset={:?} | free_text={:?}",
        res.execution.requested_device,
        res.execution.effective_provider,
        res.execution.threshold,
        res.execution.threshold_comparison,
        res.execution.preset,
        res.execution.free_text_policy
    );
    if let Some(fb) = &res.execution.fallback_reason {
        let _ = writeln!(out, "Fallback Reason   : {fb}");
    }
    let s = &res.statistics;
    let _ = writeln!(
        out,
        "Regions Summary   : total={} | segmented={} (auto_clean={}, review={}, empty={}) | preserved={} | skipped={} | failed={}",
        s.total_detection_regions,
        s.segmented_regions,
        s.automatic_cleaning_eligible_regions,
        s.review_required_regions,
        s.empty_masks,
        s.preserved_regions,
        s.skipped_regions,
        s.failed_regions
    );
    let t = &res.timing_ms;
    let _ = writeln!(
        out,
        "Timings (ms)      : total={:.2} (infer={:.2}, pre={:.2}, post={:.2}, ref={:.2}, qual={:.2}, comp={:.2}, io={:.2})",
        t.total_ms,
        t.inference_ms,
        t.preprocessing_ms,
        t.postprocessing_ms,
        t.refinement_ms,
        t.quality_analysis_ms,
        t.composition_ms,
        t.io_ms
    );
    if let Some(dir) = out_dir {
        let _ = writeln!(out, "Output Directory  : {}", dir.display());
    }
    let _ = writeln!(out);
    for r in &res.regions {
        if r.status == RegionSegmentationStatus::Segmented {
            let (px, cov, rev) = r
                .quality
                .as_ref()
                .map(|q| {
                    (
                        q.mask_pixel_count,
                        q.mask_coverage_ratio * 100.0,
                        q.requires_review,
                    )
                })
                .unwrap_or((0, 0.0, true));
            let _ = writeln!(
                out,
                "  - {:12} [{:?}] px={:<7} cov={:5.1}% auto_clean={:<5} review={:<5} ({:.1} ms)",
                r.region_id,
                r.source_class,
                px,
                cov,
                r.automatic_cleaning_eligible,
                rev,
                r.processing_ms
            );
        } else {
            let _ = writeln!(
                out,
                "  - {:12} [{:?}] status={:?} {}",
                r.region_id,
                r.source_class,
                r.status,
                r.error
                    .as_deref()
                    .or(r.skip_reason.as_deref())
                    .unwrap_or("")
            );
        }
    }
    out
}
