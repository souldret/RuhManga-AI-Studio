//! CLI handlers for `ruhmanga models`, `ruhmanga detect`, and `ruhmanga detection self-test`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use ruhmanga_core::{APP_NAME, format_bytes_mib};
use ruhmanga_detection::{
    ClassThresholds, DetectionConfig, DetectionResult, DetectionTileMode, OverlayConfig,
    ReadingOrderMode, RtdetrDetector, render_detection_overlay,
};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, SaveOptions, decode_image_file,
    save_image_file,
};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{
    DEFAULT_DETECTOR_MODEL_ID, DownloadOptions, ModelFormat, ModelKind, ModelPrecision,
    ModelRegistry, ModelStatus, ModelStorage, download_model,
};
use serde::Serialize;

#[derive(Debug, Subcommand)]
pub enum ModelsCommands {
    /// List registered trusted models and their local install/verification status.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show detailed manifest, input/output contract, and license metadata for a model.
    Info {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly download and SHA-256 verify a registered model from upstream HTTPS.
    Download {
        #[arg(long)]
        id: String,
        /// Re-download even if a verified local copy already exists.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Perform a full streaming SHA-256 verification of a locally installed model.
    Verify {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Print the resolved local file path for a registered model.
    Path {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DetectionCommands {
    /// Run a real RT-DETR self-test using the locally installed & verified model (never auto-downloads).
    SelfTest {
        #[arg(long, value_enum, default_value_t = CliDetectDevice::Cpu)]
        device: CliDetectDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,
        #[arg(long, default_value = DEFAULT_DETECTOR_MODEL_ID)]
        model_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliDetectDevice {
    Auto,
    Cpu,
    Cuda,
}

impl From<CliDetectDevice> for ComputeDevice {
    fn from(v: CliDetectDevice) -> Self {
        match v {
            CliDetectDevice::Auto => Self::Auto,
            CliDetectDevice::Cpu => Self::Cpu,
            CliDetectDevice::Cuda => Self::Cuda,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliDetectTileMode {
    Auto,
    FullImage,
    Vertical,
    Grid,
}

impl From<CliDetectTileMode> for DetectionTileMode {
    fn from(v: CliDetectTileMode) -> Self {
        match v {
            CliDetectTileMode::Auto => Self::Auto,
            CliDetectTileMode::FullImage => Self::FullImage,
            CliDetectTileMode::Vertical => Self::VerticalTiles,
            CliDetectTileMode::Grid => Self::GridTiles,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliReadingOrder {
    Webtoon,
    MangaRtl,
    ComicLtr,
    TopToBottom,
    LeftToRight,
    RightToLeft,
}

impl From<CliReadingOrder> for ReadingOrderMode {
    fn from(v: CliReadingOrder) -> Self {
        match v {
            CliReadingOrder::Webtoon => Self::Webtoon,
            CliReadingOrder::MangaRtl => Self::MangaRtl,
            CliReadingOrder::ComicLtr => Self::ComicLtr,
            CliReadingOrder::TopToBottom => Self::TopToBottom,
            CliReadingOrder::LeftToRight => Self::LeftToRight,
            CliReadingOrder::RightToLeft => Self::RightToLeft,
        }
    }
}

#[derive(Debug, Serialize)]
struct ModelListItem {
    model_id: String,
    display_name: String,
    model_kind: ModelKind,
    architecture: String,
    version: String,
    revision: String,
    format: ModelFormat,
    precision: ModelPrecision,
    expected_size_bytes: u64,
    license: String,
    status: ModelStatus,
    contract_verified: bool,
    local_path: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct ModelPathPayload {
    model_id: String,
    status: ModelStatus,
    path: PathBuf,
    exists: bool,
}

#[derive(Debug, Serialize)]
struct ModelDownloadPayload {
    model_id: String,
    revision: String,
    primary_path: PathBuf,
    total_bytes: u64,
    already_verified: bool,
}

#[derive(Debug, Serialize)]
struct DetectSelfTestPayload {
    model_id: String,
    requested_device: String,
    effective_provider: String,
    fallback_reason: Option<String>,
    synthetic_bubble_page_passed: bool,
    blank_page_regions: usize,
    bubble_page_regions: usize,
    bubble_count: usize,
    text_in_bubble_count: usize,
    free_text_count: usize,
    json_roundtrip_passed: bool,
    overlay_rendered_passed: bool,
    inference_ms: f64,
}

pub fn handle_models_command(command: ModelsCommands, models_dir: Option<PathBuf>) -> ExitCode {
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

    match command {
        ModelsCommands::List { json } => {
            let items: Vec<ModelListItem> = registry
                .list()
                .into_iter()
                .map(|m| {
                    let status = storage.inspect_status(m);
                    let local_path = storage.primary_model_path(m).ok();
                    ModelListItem {
                        model_id: m.model_id.clone(),
                        display_name: m.display_name.clone(),
                        model_kind: m.model_kind,
                        architecture: m.architecture.clone(),
                        version: m.version.clone(),
                        revision: m.revision.clone(),
                        format: m.model_format,
                        precision: m.precision,
                        expected_size_bytes: m.file_size_bytes,
                        license: m.license.clone(),
                        status,
                        contract_verified: m.contract_verified,
                        local_path,
                    }
                })
                .collect();

            if json {
                return emit_json(&items);
            }
            print!("{}", format_models_list(&storage, &items));
            ExitCode::SUCCESS
        }
        ModelsCommands::Info { id, json } => match registry.get(&id) {
            Ok(manifest) => {
                if json {
                    return emit_json(manifest);
                }
                let status = storage.inspect_status(manifest);
                let path = storage.primary_model_path(manifest).ok();
                print!("{}", format_model_info(manifest, status, path.as_deref()));
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        },
        ModelsCommands::Download { id, force, json } => {
            let manifest = match registry.get(&id) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let opts = DownloadOptions {
                force,
                ..DownloadOptions::default()
            };
            let mut last_pct: u64 = 101;
            match download_model(manifest, &storage, &opts, |file, prog| {
                // Always write progress to stderr so `--json` stdout stays strictly valid JSON.
                if let Some(pct) = prog
                    .downloaded_bytes
                    .saturating_mul(100)
                    .checked_div(prog.total_bytes)
                    && pct != last_pct
                    && (pct % 10 == 0 || pct == 100)
                {
                    last_pct = pct;
                    eprintln!(
                        "downloading {file}: {pct}% ({} / {})",
                        format_bytes_mib(prog.downloaded_bytes),
                        format_bytes_mib(prog.total_bytes)
                    );
                }
            }) {
                Ok(rep) => {
                    let payload = ModelDownloadPayload {
                        model_id: rep.model_id,
                        revision: rep.revision,
                        primary_path: rep.primary_path,
                        total_bytes: rep.total_bytes,
                        already_verified: rep.already_verified,
                    };
                    if json {
                        return emit_json(&payload);
                    }
                    println!(
                        "Model `{}` ({}) ready at {} ({}, already_verified={})",
                        payload.model_id,
                        payload.revision,
                        payload.primary_path.display(),
                        format_bytes_mib(payload.total_bytes),
                        payload.already_verified
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: model download failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ModelsCommands::Verify { id, json } => {
            let manifest = match registry.get(&id) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            // Explicit `models verify` always runs a fresh streaming SHA-256 check (`force_rehash = true`).
            match storage.verify_model(manifest, true) {
                Ok(report) => {
                    if json {
                        return emit_json(&report);
                    }
                    println!(
                        "VERIFIED `{}` (revision {}): {} file(s) matched exact size and SHA-256",
                        report.model_id,
                        report.revision,
                        report.files.len()
                    );
                    for f in &report.files {
                        println!(
                            "  - {} : {} bytes | sha256={}",
                            f.filename, f.actual_size_bytes, f.actual_sha256
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: model verification failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ModelsCommands::Path { id, json } => {
            let manifest = match registry.get(&id) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match storage.primary_model_path(manifest) {
                Ok(path) => {
                    let status = storage.inspect_status(manifest);
                    let exists = path.is_file();
                    if json {
                        return emit_json(&ModelPathPayload {
                            model_id: manifest.model_id.clone(),
                            status,
                            path,
                            exists,
                        });
                    }
                    println!("{}", path.display());
                    if !exists {
                        eprintln!(
                            "note: file does not exist yet (status: {status}); run `ruhmanga models download --id {}`",
                            manifest.model_id
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn handle_detect_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    input: PathBuf,
    output: PathBuf,
    device: CliDetectDevice,
    cuda_device: i32,
    model_id: String,
    confidence: f32,
    tile_mode: CliDetectTileMode,
    tile_width: u32,
    tile_height: u32,
    overlap_x: u32,
    overlap_y: u32,
    reading_order: CliReadingOrder,
    overlay: Option<PathBuf>,
    draw_tiles: bool,
    draw_links: bool,
    overwrite: bool,
    json_stdout: bool,
) -> ExitCode {
    if same_path(&input, &output) {
        eprintln!("error: output path cannot be the same as input path");
        return ExitCode::FAILURE;
    }
    if let Some(ref ov) = overlay
        && same_path(&input, ov)
    {
        eprintln!("error: overlay path cannot be the same as input path");
        return ExitCode::FAILURE;
    }
    if output.exists() && !overwrite {
        eprintln!(
            "error: refusing to overwrite existing output `{}` (pass `--overwrite` to allow)",
            output.display()
        );
        return ExitCode::FAILURE;
    }
    if let Some(ref ov) = overlay
        && ov.exists()
        && !overwrite
    {
        eprintln!(
            "error: refusing to overwrite existing overlay `{}` (pass `--overwrite` to allow)",
            ov.display()
        );
        return ExitCode::FAILURE;
    }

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

    let limits = ImageLimits::default();
    let decoded = match decode_image_file(&input, &limits) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed to load input image: {err}");
            return ExitCode::FAILURE;
        }
    };

    let review_floor = if confidence > 0.15 {
        Some((confidence - 0.10).max(0.10))
    } else {
        None
    };

    let detect_cfg = DetectionConfig {
        device: device.into(),
        cuda_device_id: cuda_device,
        thresholds: ClassThresholds {
            bubble: confidence,
            text_in_bubble: confidence,
            free_text: confidence,
            review_floor,
        },
        tile_mode: tile_mode.into(),
        tile_width,
        tile_height,
        overlap_x,
        overlap_y,
        reading_order: reading_order.into(),
        ..DetectionConfig::default()
    };

    let mut detector = match RtdetrDetector::load(manifest, &storage, runtime_config, detect_cfg) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: failed to initialize detector: {err}");
            return ExitCode::FAILURE;
        }
    };

    let result = match detector.detect(&decoded.buffer, &limits) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: detection failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    let json_text = match result.to_json_pretty() {
        Ok(j) => j,
        Err(err) => {
            eprintln!("error: failed to serialize detection JSON: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty())
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        eprintln!("error: failed to create output directory: {err}");
        return ExitCode::FAILURE;
    }
    if let Err(err) = std::fs::write(&output, &json_text) {
        eprintln!("error: failed to write `{}`: {err}", output.display());
        return ExitCode::FAILURE;
    }

    if let Some(ref ov_path) = overlay {
        let ov_cfg = OverlayConfig {
            draw_tile_boundaries: draw_tiles,
            draw_parent_links: draw_links,
            ..OverlayConfig::default()
        };
        let overlay_buf = match render_detection_overlay(&decoded.buffer, &result, &ov_cfg) {
            Ok(b) => b,
            Err(err) => {
                eprintln!("error: failed to render overlay: {err}");
                return ExitCode::FAILURE;
            }
        };
        let out_fmt = match OutputFormat::from_extension(ov_path) {
            Ok(f) => f,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        };
        let save_opts = SaveOptions::new(out_fmt).with_overwrite(overwrite);
        if let Err(err) = save_image_file(&overlay_buf, ov_path, Some(&input), &save_opts, &limits)
        {
            eprintln!("error: failed to save overlay: {err}");
            return ExitCode::FAILURE;
        }
    }

    if json_stdout {
        println!("{json_text}");
        return ExitCode::SUCCESS;
    }

    print!(
        "{}",
        format_detection_summary(&result, &output, overlay.as_deref())
    );
    ExitCode::SUCCESS
}

pub fn handle_detection_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: DetectionCommands,
) -> ExitCode {
    match command {
        DetectionCommands::SelfTest {
            device,
            cuda_device,
            model_id,
            json,
        } => {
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

            let cfg = DetectionConfig {
                device: device.into(),
                cuda_device_id: cuda_device,
                tile_mode: DetectionTileMode::FullImage,
                ..DetectionConfig::default()
            };

            let mut detector = match RtdetrDetector::load(manifest, &storage, runtime_config, cfg) {
                Ok(d) => d,
                Err(err) => {
                    eprintln!("error: detection self-test failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let limits = ImageLimits::default();
            let size = match ImageSize::new(800, 1200) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let blank = match ImageBuffer::filled(size, PixelFormat::Rgb8, &[255, 255, 255]) {
                Ok(b) => b,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let blank_res = match detector.detect(&blank, &limits) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: blank-page inference failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let comic_page = match make_synthetic_bubble_page(size) {
                Ok(img) => img,
                Err(err) => {
                    eprintln!("error: failed to construct synthetic comic page: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let res = match detector.detect(&comic_page, &limits) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("error: synthetic comic page inference failed: {err}");
                    return ExitCode::FAILURE;
                }
            };

            let json_ok = res
                .to_json_pretty()
                .and_then(|s| DetectionResult::from_json_str(&s))
                .is_ok();
            let overlay_ok = render_detection_overlay(&comic_page, &res, &OverlayConfig::default())
                .map(|ov| ov.size() == comic_page.size())
                .unwrap_or(false);

            let synthetic_passed = res.statistics.accepted_detections > 0 && json_ok && overlay_ok;
            let payload = DetectSelfTestPayload {
                model_id: manifest.model_id.clone(),
                requested_device: res.execution.requested_device.clone(),
                effective_provider: res.execution.effective_provider.clone(),
                fallback_reason: res.execution.fallback_reason.clone(),
                synthetic_bubble_page_passed: synthetic_passed,
                blank_page_regions: blank_res.regions.len(),
                bubble_page_regions: res.regions.len(),
                bubble_count: res.statistics.bubble_count,
                text_in_bubble_count: res.statistics.text_in_bubble_count,
                free_text_count: res.statistics.free_text_count,
                json_roundtrip_passed: json_ok,
                overlay_rendered_passed: overlay_ok,
                inference_ms: res.timing_ms.inference_ms,
            };

            if json {
                let code = emit_json(&payload);
                return if synthetic_passed {
                    code
                } else {
                    ExitCode::FAILURE
                };
            }

            println!("{APP_NAME} — RT-DETR Detection Self-Test");
            println!("==============================================");
            println!("Model ID          : {}", payload.model_id);
            println!("Requested Device  : {}", payload.requested_device);
            println!("Effective EP      : {}", payload.effective_provider);
            if let Some(ref fb) = payload.fallback_reason {
                println!("Fallback Reason   : {fb}");
            }
            println!(
                "Blank Page Test   : {} region(s)",
                payload.blank_page_regions
            );
            println!(
                "Comic Fixture Test: {} region(s) (bubble={}, text_in_bubble={}, free_text={})",
                payload.bubble_page_regions,
                payload.bubble_count,
                payload.text_in_bubble_count,
                payload.free_text_count
            );
            println!(
                "JSON Round-Trip   : {}",
                if json_ok { "PASS" } else { "FAIL" }
            );
            println!(
                "Overlay Render    : {}",
                if overlay_ok { "PASS" } else { "FAIL" }
            );
            println!("Inference Time    : {:.2} ms", payload.inference_ms);
            println!(
                "Overall Status    : {}",
                if synthetic_passed { "PASS" } else { "FAIL" }
            );

            if synthetic_passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn format_models_list(storage: &ModelStorage, items: &[ModelListItem]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — Registered Models");
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(out, "Storage Root : {}", storage.root_dir().display());
    let _ = writeln!(out);
    for item in items {
        let _ = writeln!(out, "* {} [{}]", item.model_id, item.status);
        let _ = writeln!(out, "    Name      : {}", item.display_name);
        let _ = writeln!(
            out,
            "    Kind/Arch : {:?} / {} ({:?}, {:?})",
            item.model_kind, item.architecture, item.format, item.precision
        );
        let _ = writeln!(
            out,
            "    Rev/Size  : {} | {} | License: {} | Contract Verified: {}",
            &item.revision[..item.revision.len().min(12)],
            format_bytes_mib(item.expected_size_bytes),
            item.license,
            item.contract_verified
        );
        if let Some(ref p) = item.local_path {
            let _ = writeln!(out, "    Local Path: {}", p.display());
        }
    }
    out
}

fn format_model_info(
    m: &ruhmanga_models::ModelManifest,
    status: ModelStatus,
    path: Option<&Path>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — Model Information");
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(out, "Model ID          : {}", m.model_id);
    let _ = writeln!(out, "Display Name      : {}", m.display_name);
    let _ = writeln!(
        out,
        "Kind / Format     : {:?} / {:?}",
        m.model_kind, m.model_format
    );
    let _ = writeln!(
        out,
        "Architecture      : {} ({:?})",
        m.architecture, m.precision
    );
    let _ = writeln!(out, "Version / Rev     : {} / {}", m.version, m.revision);
    let _ = writeln!(out, "License           : {}", m.license);
    let _ = writeln!(out, "Source Repository : {}", m.source_repository);
    let _ = writeln!(out, "Source URL        : {}", m.source_url);
    let _ = writeln!(
        out,
        "Expected Size     : {} ({} bytes)",
        format_bytes_mib(m.file_size_bytes),
        m.file_size_bytes
    );
    let _ = writeln!(out, "Expected SHA-256  : {}", m.sha256);
    let _ = writeln!(out, "Local Status      : {status}");
    if let Some(p) = path {
        let _ = writeln!(out, "Local Path        : {}", p.display());
    }
    let _ = writeln!(out, "Contract Verified : {}", m.contract_verified);
    if let Some(opset) = m.onnx_opset {
        let _ = writeln!(out, "ONNX Opset        : {opset}");
    }
    if !m.class_mapping.is_empty() {
        let classes = m
            .class_mapping
            .iter()
            .map(|c| format!("{}={}", c.class_id, c.label))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "Classes           : {classes}");
    }
    out
}

fn format_detection_summary(
    r: &DetectionResult,
    output_json: &Path,
    overlay: Option<&Path>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — RT-DETR Detection Summary");
    let _ = writeln!(out, "==============================================");
    let _ = writeln!(
        out,
        "Image            : {} x {}",
        r.image.width, r.image.height
    );
    let _ = writeln!(
        out,
        "Model            : {} ({})",
        r.model.id,
        &r.model.revision[..r.model.revision.len().min(12)]
    );
    let _ = writeln!(
        out,
        "Execution        : requested={} | effective={}",
        r.execution.requested_device, r.execution.effective_provider
    );
    if let Some(ref fb) = r.execution.fallback_reason {
        let _ = writeln!(out, "Fallback Reason  : {fb}");
    }
    let _ = writeln!(
        out,
        "Tiling           : mode={:?} | tiles={}",
        r.execution.tile_mode_effective, r.execution.tile_count
    );
    let _ = writeln!(
        out,
        "Detections       : accepted={} (bubble={}, text_in_bubble={}, free_text={}, review={})",
        r.statistics.accepted_detections,
        r.statistics.bubble_count,
        r.statistics.text_in_bubble_count,
        r.statistics.free_text_count,
        r.statistics.review_candidates
    );
    let _ = writeln!(
        out,
        "Dedup & Assoc    : dups_removed={} | merged={} | associated={} | orphan={} | ambiguous={}",
        r.statistics.duplicate_detections_removed,
        r.statistics.merged_partial_detections,
        r.statistics.associated_text_count,
        r.statistics.orphan_text_count,
        r.statistics.ambiguous_associations
    );
    let _ = writeln!(
        out,
        "Timings (ms)     : total={:.2} (pre={:.2}, inf={:.2}, post={:.3}, dedup={:.3}, assoc={:.3}, order={:.3})",
        r.timing_ms.total_ms,
        r.timing_ms.preprocessing_ms,
        r.timing_ms.inference_ms,
        r.timing_ms.postprocessing_ms,
        r.timing_ms.deduplication_ms,
        r.timing_ms.association_ms,
        r.timing_ms.reading_order_ms
    );
    let _ = writeln!(out, "JSON Saved       : {}", output_json.display());
    if let Some(ov) = overlay {
        let _ = writeln!(out, "Overlay Saved    : {}", ov.display());
    }
    out
}

fn make_synthetic_bubble_page(size: ImageSize) -> ruhmanga_image::ImageResult<ImageBuffer> {
    let mut img = ImageBuffer::filled(size, PixelFormat::Rgb8, &[245, 245, 245])?;
    let w = size.width() as i64;
    let h = size.height() as i64;
    let bytes = img.as_bytes_mut();

    // Panel border
    for y in 20..(h - 20) {
        for x in 20..(w - 20) {
            if y < 26 || y >= h - 26 || x < 26 || x >= w - 26 {
                let off = ((y as usize) * (w as usize) + (x as usize)) * 3;
                bytes[off..off + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    }

    // Speech bubble with dark text bars in bottom-right quadrant
    let (cx, cy, rx, ry) = (620_i64, 960_i64, 140_i64, 140_i64);
    for y in (cy - ry - 8)..=(cy + ry + 8) {
        let dy = (y - cy) as f64 / (ry as f64);
        for x in (cx - rx - 8)..=(cx + rx + 8) {
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let dx = (x - cx) as f64 / (rx as f64);
            let dist = dx * dx + dy * dy;
            let color = if dist <= 1.0 {
                let in_x = (x - cx).abs() < 88;
                let rel_y = y - (cy - 70);
                if in_x && (0..140).contains(&rel_y) && (rel_y % 28) < 14 {
                    Some([10_u8, 10, 10])
                } else {
                    Some([255, 255, 255])
                }
            } else if dist <= 1.12 {
                Some([0, 0, 0])
            } else {
                None
            };
            if let Some(rgb) = color {
                let off = ((y as usize) * (w as usize) + (x as usize)) * 3;
                bytes[off..off + 3].copy_from_slice(&rgb);
            }
        }
    }

    Ok(img)
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn emit_json<T: Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: failed to serialize JSON output: {err}");
            ExitCode::FAILURE
        }
    }
}
