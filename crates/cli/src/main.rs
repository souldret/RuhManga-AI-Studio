//! Command-line entrypoint for RuhManga AI Studio (`ruhmanga`).

mod batch_cmd;
mod cleaner_cmd;
mod memory_cmd;
mod models_detect;
mod ocr_cmd;
mod pipeline_cmd;
mod publication_cmd;
mod quality_cmd;
mod resources_cmd;
mod segmentation_cmd;
mod translation_cmd;
mod typesetting_cmd;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use batch_cmd::{BatchCommands, ChapterCommands, handle_batch_command, handle_chapter_command};
use clap::{Parser, Subcommand, ValueEnum};
use cleaner_cmd::{CleanArgs, CleanerCommands, handle_clean_command, handle_cleaner_command};
use memory_cmd::{
    DatabaseCommands, GlossaryCommands, MemoryCommands, SeriesCommands, handle_database_command,
    handle_glossary_command, handle_memory_command, handle_series_command,
};
use models_detect::{
    CliDetectDevice, CliDetectTileMode, CliReadingOrder, DetectionCommands, ModelsCommands,
    handle_detect_command, handle_detection_command, handle_models_command,
};
use ocr_cmd::{OcrArgs, handle_ocr_command};
use pipeline_cmd::{
    JobsCommands, PipelineCommands, RunArgs, handle_jobs_command, handle_pipeline_command,
    handle_run_command,
};
use publication_cmd::{PublicationCommands, handle_publication_command};
use quality_cmd::{QualityCommands, handle_quality_command};
use resources_cmd::{
    HardwareCommands, ResourcesCommands, WorkersCommands, handle_hardware_command,
    handle_resources_command, handle_workers_command,
};
use ruhmanga_core::{
    APP_DESCRIPTION, APP_NAME, APP_VERSION, AppMetadata, GpuProbeStatus, RuntimeInformation,
    SystemInformation, app_metadata, collect_system_information, format_bytes_gib,
    format_bytes_mib,
};
use ruhmanga_image::{
    AlphaPolicy, ChannelOrder, CropBoundsPolicy, FloatRect, ImageBuffer, ImageLimits,
    ImageMetadata, ImageSize, Interpolation, MaskBuffer, Normalization, OutputFormat, PixelFormat,
    PixelRect, PngCompression, ResizeMode, SaveOptions, SavedImageInfo, TensorLayout,
    TensorPreprocessConfig, TileConfig, TilePlan, TileStitcher, TilingMode, composite_with_mask,
    decode_image_bytes, decode_image_file, encode_image_to_bytes, extract_tiles_to_dir,
    generate_deterministic_pattern, image_to_tensor_f32, inspect_image_file, letterbox_resize,
    resize_with_mode, save_image_file, stitch_from_manifest,
};
use ruhmanga_inference::{
    ComputeDevice, DEFAULT_WARM_ITERATIONS, ModelMetadataInfo, ORT_CRATE_VERSION, RuntimeConfig,
    SelfTestReport, TARGET_ORT_API_VERSION, TensorDimension, collect_runtime_information,
    initialize_runtime, inspect_model_file, is_cuda_compiled, run_self_test,
};
use ruhmanga_models::{DEFAULT_DETECTOR_MODEL_ID, DEFAULT_SEGMENTATION_MODEL_ID};
use segmentation_cmd::{
    CliFreeTextPolicy, CliMaskPreset, CliPostprocessOrder, SegmentationCommands,
    handle_segment_command, handle_segmentation_command,
};
use serde::Serialize;
use tracing_subscriber::EnvFilter;
use translation_cmd::{
    TranslateArgs, TranslationCommands, handle_translate_command, handle_translation_command,
};
use typesetting_cmd::{
    FontsCommands, TypesetArgs, TypesettingCommands, handle_fonts_command, handle_typeset_command,
    handle_typesetting_command,
};

#[derive(Debug, Parser)]
#[command(
    name = "ruhmanga",
    version = APP_VERSION,
    about = APP_DESCRIPTION,
    long_about = "RuhManga AI Studio CLI.\n\nProduction-hardened local-first Rust manga/manhwa/webtoon Turkish translation studio: isolated ONNX vision worker (`ruhmanga-vision-worker`), Windows Job Objects, live hardware telemetry, bounded cache & storage retention, SQLite v7 series memory & batch queue, interactive non-destructive editor, publication pipeline (`ruhmanga.net` profiles/watermarks/WebP/ZIP), quality assurance engine (`ruhmanga quality`), and standalone Tauri 2 desktop GUI (`ruhmanga-desktop`)."
)]
struct Cli {
    /// Optional explicit path to the ONNX Runtime dynamic library (`onnxruntime.dll`).
    #[arg(long, global = true, value_name = "PATH")]
    runtime_path: Option<PathBuf>,

    /// Optional explicit directory override for local AI model storage.
    #[arg(long, global = true, value_name = "DIR")]
    models_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Inspect observable host hardware, native dependencies, and runtime readiness.
    Doctor {
        /// Output machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Inspect ONNX Runtime status, run smoke self-tests, or inspect local ONNX models.
    Inference {
        #[command(subcommand)]
        command: InferenceCommands,
    },
    /// Runtime-independent image inspection, resizing, cropping, tiling, stitching, and self-test.
    Image {
        #[command(subcommand)]
        command: ImageCommands,
    },
    /// Manage trusted AI models (list, info, download, verify, path).
    Models {
        #[command(subcommand)]
        command: ModelsCommands,
    },
    /// Run real RT-DETR manga/webtoon text and speech bubble detection on a local image.
    Detect {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = CliDetectDevice::Auto)]
        device: CliDetectDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,
        #[arg(long, default_value = DEFAULT_DETECTOR_MODEL_ID)]
        model_id: String,
        #[arg(long, default_value_t = 0.30)]
        confidence: f32,
        #[arg(long, value_enum, default_value_t = CliDetectTileMode::Auto)]
        tile_mode: CliDetectTileMode,
        #[arg(long, default_value_t = 1080)]
        tile_width: u32,
        #[arg(long, default_value_t = 2048)]
        tile_height: u32,
        #[arg(long, default_value_t = 192)]
        overlap_x: u32,
        #[arg(long, default_value_t = 256)]
        overlap_y: u32,
        #[arg(long, value_enum, default_value_t = CliReadingOrder::Webtoon)]
        reading_order: CliReadingOrder,
        /// Optional output path for a debug overlay image (original input is never mutated).
        #[arg(long, value_name = "PATH")]
        overlay: Option<PathBuf>,
        /// Draw tile boundaries on the debug overlay image.
        #[arg(long)]
        draw_tiles: bool,
        /// Draw parent-bubble association links on the debug overlay image.
        #[arg(long)]
        draw_links: bool,
        /// Allow overwriting existing output or overlay files (never overwrites input).
        #[arg(long)]
        overwrite: bool,
        /// Emit the full DetectionResult JSON to stdout as well as saving `--output`.
        #[arg(long)]
        json: bool,
    },
    /// Detection engine diagnostics and real-model self-test.
    Detection {
        #[command(subcommand)]
        command: DetectionCommands,
    },
    /// Run real AI pixel-level text segmentation (Comic Text Mask ONNX) using a detection JSON.
    Segment {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        detections: PathBuf,
        #[arg(long, value_name = "DIR")]
        output_dir: PathBuf,
        #[arg(long, value_enum, default_value_t = CliDetectDevice::Auto)]
        device: CliDetectDevice,
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,
        #[arg(long, default_value = DEFAULT_SEGMENTATION_MODEL_ID)]
        model_id: String,
        #[arg(long)]
        threshold: Option<f32>,
        #[arg(long, value_enum, default_value_t = CliMaskPreset::Balanced)]
        preset: CliMaskPreset,
        #[arg(long, value_enum, default_value_t = CliFreeTextPolicy::Review)]
        free_text_policy: CliFreeTextPolicy,
        #[arg(long, value_enum, default_value_t = CliPostprocessOrder::Upstream)]
        postprocess_order: CliPostprocessOrder,
        /// Export per-region debug crops, raw/refined masks, and review overlays.
        #[arg(long)]
        debug: bool,
        /// Export per-region probability heatmaps (requires `--debug`).
        #[arg(long)]
        heatmaps: bool,
        /// Explicitly allow legacy detection JSON files that lack a `source_fingerprint`.
        #[arg(long)]
        allow_unverified_source: bool,
        /// Allow overwriting existing files inside `--output-dir` (never overwrites `--input`).
        #[arg(long)]
        overwrite: bool,
        /// Emit the full SegmentationResult JSON to stdout as well as saving `result.json`.
        #[arg(long)]
        json: bool,
    },
    /// Segmentation engine self-test and saved result inspection.
    Segmentation {
        #[command(subcommand)]
        command: SegmentationCommands,
    },
    /// Run multilingual local OCR on detected text regions, a single crop, self-test, or inspect OCR JSON.
    Ocr(OcrArgs),
    /// Translate OCR JSON results or standalone source text into Turkish using local GGUF / llama.cpp models.
    Translate(TranslateArgs),
    /// Local LLM translation runtime diagnostics, real translation self-tests, and saved JSON inspection.
    Translation {
        #[command(subcommand)]
        command: TranslationCommands,
    },
    /// Run translation-aware adaptive AI cleaning (SolidFill, Gradient, Classical, LaMa ONNX) on a page.
    Clean(CleanArgs),
    /// Cleaner utilities: explicit manual cleanup, dry-run plan, result inspect, pixel-integrity verify, and self-test.
    Cleaner {
        #[command(subcommand)]
        command: CleanerCommands,
    },
    /// Discover, inspect, check Turkish glyph coverage, and import local TTF/OTF fonts.
    Fonts {
        #[command(subcommand)]
        command: FontsCommands,
    },
    /// Run pure-Rust shape-aware Turkish typesetting with transactional cleaning rollback and non-destructive layers.
    Typeset(TypesetArgs),
    /// Typesetting utilities: dry-run plan, standalone text render, incremental layer update, deterministic compose, inspect, verify, and self-test.
    Typesetting {
        #[command(subcommand)]
        command: TypesettingCommands,
    },
    /// Run single-command end-to-end automated manga/manhwa/webtoon translation into Turkish.
    Run(RunArgs),
    /// Pipeline preflight, dry-run plan, final output verification, and orchestration/real-model self-test.
    Pipeline {
        #[command(subcommand)]
        command: PipelineCommands,
    },
    /// Manage persisted pipeline jobs (list, inspect, resume, retry, invalidate, incremental edits, remove).
    Jobs {
        #[command(subcommand)]
        command: JobsCommands,
    },
    /// Extended hardware detection and CUDA/Job Object compatibility diagnostics.
    Hardware {
        #[command(subcommand)]
        command: HardwareCommands,
    },
    /// Live hardware telemetry, hardware profile recommendation, resource budget planning, and self-test.
    Resources {
        #[command(subcommand)]
        command: ResourcesCommands,
    },
    /// Isolated native vision worker diagnostics and self-test.
    Workers {
        #[command(subcommand)]
        command: WorkersCommands,
    },
    /// Manage persistent manga/manhwa series in local SQLite storage (Task 014).
    Series {
        #[command(subcommand)]
        command: SeriesCommands,
    },
    /// Manage persistent global and series glossaries (list, add, import, export).
    Glossary {
        #[command(subcommand)]
        command: GlossaryCommands,
    },
    /// Search approved Translation Memory and inspect immutable ContextSnapshots.
    Memory {
        #[command(subcommand)]
        command: MemoryCommands,
    },
    /// Inspect, verify, back up, and restore the local SQLite memory database.
    Database {
        #[command(subcommand)]
        command: DatabaseCommands,
    },
    /// Advanced multi-chapter batch import, persistent SQLite queue, resume, retry, export, and self-test (Task 015).
    Batch {
        #[command(subcommand)]
        command: BatchCommands,
    },
    /// Verify chapter completeness and export chapters as Folder, ZIP, or CBZ (Task 015).
    Chapter {
        #[command(subcommand)]
        command: ChapterCommands,
    },
    /// Non-destructive publication pipeline: profiles, branding assets, watermarking, WebP/PNG/JPEG optimization, and verified ZIP export (Task 016).
    Publication {
        #[command(subcommand)]
        command: PublicationCommands,
    },
    /// Centralized Quality Assurance Engine: profiles, stage/chapter/publication checks, issues, recheck, reports, quality gates, and self-test (Task 017).
    Quality {
        #[command(subcommand)]
        command: QualityCommands,
    },
}

#[derive(Debug, Subcommand)]
enum InferenceCommands {
    /// Display ONNX Runtime version, library loading status, and execution provider states.
    Info {
        /// Output machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Run a real deterministic ONNX smoke-test (`Y = X + X`) and measure timings.
    SelfTest {
        /// Target compute device policy (`auto`, `cpu`, or strict `cuda`).
        #[arg(long, value_enum, default_value_t = CliComputeDevice::Auto)]
        device: CliComputeDevice,

        /// NVIDIA CUDA device index (0-based) used when `--device cuda` or `--device auto`.
        #[arg(long, default_value_t = 0)]
        cuda_device: i32,

        /// Number of warm inference iterations to average for timing statistics.
        #[arg(long, default_value_t = DEFAULT_WARM_ITERATIONS)]
        iterations: usize,

        /// Optional local ONNX smoke-test model file path (defaults to built-in deterministic fixture).
        #[arg(long, value_name = "PATH")]
        model: Option<PathBuf>,

        /// Output machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Inspect metadata, inputs, outputs, data types, and shapes of a local ONNX model.
    Inspect {
        /// Path to a local `.onnx` model file.
        #[arg(long, value_name = "PATH")]
        model: PathBuf,

        /// Output machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ImageCommands {
    /// Inspect image header metadata, format, pixel count, orientation, and safety limits.
    Info {
        /// Path to a local PNG, JPEG, or WebP image file.
        #[arg(long, value_name = "PATH")]
        input: PathBuf,

        /// Output machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Resize or letterbox an image and save it safely without modifying the original.
    Resize {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum, default_value_t = CliResizeMode::Letterbox)]
        mode: CliResizeMode,
        #[arg(long, value_enum, default_value_t = CliInterpolation::Bilinear)]
        interpolation: CliInterpolation,
        /// Allow overwriting an existing output file (never overwrites input).
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Crop a rectangular region `[x, x+width) x [y, y+height)` and save safely.
    Crop {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long)]
        x: i64,
        #[arg(long)]
        y: i64,
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long, value_enum, default_value_t = CliCropBounds::Strict)]
        bounds: CliCropBounds,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Compute a lightweight smart tiling plan (metadata only, no tile extraction).
    TilePlan {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, default_value_t = 1080)]
        tile_width: u32,
        #[arg(long, default_value_t = 2048)]
        tile_height: u32,
        #[arg(long, default_value_t = 0)]
        overlap_x: u32,
        #[arg(long, default_value_t = 256)]
        overlap_y: u32,
        #[arg(long, value_enum, default_value_t = CliTilingMode::Vertical)]
        mode: CliTilingMode,
        #[arg(long)]
        json: bool,
    },
    /// Extract tiles sequentially to an output directory with a validated `manifest.json`.
    Tile {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "DIR")]
        output_dir: PathBuf,
        #[arg(long, default_value_t = 1080)]
        tile_width: u32,
        #[arg(long, default_value_t = 2048)]
        tile_height: u32,
        #[arg(long, default_value_t = 0)]
        overlap_x: u32,
        #[arg(long, default_value_t = 256)]
        overlap_y: u32,
        #[arg(long, value_enum, default_value_t = CliTilingMode::Vertical)]
        mode: CliTilingMode,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Deterministically stitch tiles from a validated `manifest.json` back into a single image.
    Stitch {
        #[arg(long, value_name = "PATH")]
        manifest: PathBuf,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run a real end-to-end self-test of the image engine (independent of ONNX Runtime).
    SelfTest {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliComputeDevice {
    Auto,
    Cpu,
    Cuda,
}

impl From<CliComputeDevice> for ComputeDevice {
    fn from(value: CliComputeDevice) -> Self {
        match value {
            CliComputeDevice::Auto => Self::Auto,
            CliComputeDevice::Cpu => Self::Cpu,
            CliComputeDevice::Cuda => Self::Cuda,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliResizeMode {
    Exact,
    FitAspect,
    Letterbox,
}

impl From<CliResizeMode> for ResizeMode {
    fn from(value: CliResizeMode) -> Self {
        match value {
            CliResizeMode::Exact => Self::Exact,
            CliResizeMode::FitAspect => Self::FitAspect,
            CliResizeMode::Letterbox => Self::Letterbox,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliInterpolation {
    Nearest,
    Bilinear,
    Bicubic,
    Lanczos3,
}

impl From<CliInterpolation> for Interpolation {
    fn from(value: CliInterpolation) -> Self {
        match value {
            CliInterpolation::Nearest => Self::Nearest,
            CliInterpolation::Bilinear => Self::Bilinear,
            CliInterpolation::Bicubic => Self::Bicubic,
            CliInterpolation::Lanczos3 => Self::Lanczos3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliCropBounds {
    Strict,
    Clamped,
}

impl From<CliCropBounds> for CropBoundsPolicy {
    fn from(value: CliCropBounds) -> Self {
        match value {
            CliCropBounds::Strict => Self::Strict,
            CliCropBounds::Clamped => Self::Clamped,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliTilingMode {
    Single,
    Vertical,
    Grid2d,
}

impl From<CliTilingMode> for TilingMode {
    fn from(value: CliTilingMode) -> Self {
        match value {
            CliTilingMode::Single => Self::Single,
            CliTilingMode::Vertical => Self::Vertical,
            CliTilingMode::Grid2d => Self::Grid2D,
        }
    }
}

#[derive(Debug, Serialize)]
struct DoctorPayload {
    application: AppMetadata,
    hardware: SystemInformation,
    runtime: RuntimeInformation,
    inference_build: InferenceBuildInfo,
    capabilities_status: CapabilitiesStatus,
}

#[derive(Debug, Serialize)]
struct InferenceBuildInfo {
    ort_crate_version: &'static str,
    target_ort_api_version: u32,
    loading_strategy: &'static str,
    cuda_feature_compiled: bool,
}

#[derive(Debug, Serialize)]
struct CapabilitiesStatus {
    cli_bootstrap: &'static str,
    hardware_detection: &'static str,
    inference_foundation: &'static str,
    image_processing: &'static str,
    detection: &'static str,
    segmentation: &'static str,
    ocr: &'static str,
    inpainting: &'static str,
    translation: &'static str,
    typesetting: &'static str,
    pipeline: &'static str,
    resources_and_worker: &'static str,
    editor: &'static str,
    storage_and_memory: &'static str,
    batch_processing: &'static str,
    publication: &'static str,
    quality_assurance: &'static str,
    desktop_gui: &'static str,
}

#[derive(Debug, Serialize)]
struct InferenceInfoPayload {
    application: AppMetadata,
    inference_build: InferenceBuildInfo,
    runtime: RuntimeInformation,
}

#[derive(Debug, Serialize)]
struct ImageResizeOutputPayload {
    original_size: ImageSize,
    resized_size: ImageSize,
    target_size: ImageSize,
    actual_scale_x: f64,
    actual_scale_y: f64,
    pad_left: u32,
    pad_right: u32,
    pad_top: u32,
    pad_bottom: u32,
    saved: SavedImageInfo,
}

#[derive(Debug, Serialize)]
struct ImageCropOutputPayload {
    source_size: ImageSize,
    resolved_rect: PixelRect,
    saved: SavedImageInfo,
}

#[derive(Debug, Serialize)]
struct ImageTileExtractPayload {
    manifest_path: PathBuf,
    source_size: ImageSize,
    tile_count: usize,
    rows: usize,
    cols: usize,
}

#[derive(Debug, Serialize)]
struct ImageSelfTestCheck {
    name: &'static str,
    passed: bool,
    detail: String,
}

#[derive(Debug, Serialize)]
struct ImageSelfTestReport {
    all_passed: bool,
    runtime_independent: bool,
    checks: Vec<ImageSelfTestCheck>,
}

fn main() -> ExitCode {
    init_tracing();
    let cli = Cli::parse();
    let runtime_config = match cli.runtime_path {
        Some(path) => RuntimeConfig::with_library_path(path),
        None => RuntimeConfig::discover(),
    };
    if let Ok(lib_path) = ruhmanga_inference::resolve_runtime_library_path(&runtime_config)
        && let Some(lib_dir) = lib_path.parent()
    {
        let _ = ruhmanga_resources::register_process_dll_directory(lib_dir);
    }

    match cli.command {
        Commands::Doctor { json } => handle_doctor(&runtime_config, json),
        Commands::Inference { command } => match command {
            InferenceCommands::Info { json } => handle_inference_info(&runtime_config, json),
            InferenceCommands::SelfTest {
                device,
                cuda_device,
                iterations,
                model,
                json,
            } => handle_self_test(
                &runtime_config,
                device.into(),
                cuda_device,
                iterations,
                model.as_deref(),
                json,
            ),
            InferenceCommands::Inspect { model, json } => {
                handle_inspect(&runtime_config, &model, json)
            }
        },
        Commands::Image { command } => handle_image_command(command),
        Commands::Models { command } => handle_models_command(command, cli.models_dir),
        Commands::Detect {
            input,
            output,
            device,
            cuda_device,
            model_id,
            confidence,
            tile_mode,
            tile_width,
            tile_height,
            overlap_x,
            overlap_y,
            reading_order,
            overlay,
            draw_tiles,
            draw_links,
            overwrite,
            json,
        } => handle_detect_command(
            &runtime_config,
            cli.models_dir,
            input,
            output,
            device,
            cuda_device,
            model_id,
            confidence,
            tile_mode,
            tile_width,
            tile_height,
            overlap_x,
            overlap_y,
            reading_order,
            overlay,
            draw_tiles,
            draw_links,
            overwrite,
            json,
        ),
        Commands::Detection { command } => {
            handle_detection_command(&runtime_config, cli.models_dir, command)
        }
        Commands::Segment {
            input,
            detections,
            output_dir,
            device,
            cuda_device,
            model_id,
            threshold,
            preset,
            free_text_policy,
            postprocess_order,
            debug,
            heatmaps,
            allow_unverified_source,
            overwrite,
            json,
        } => handle_segment_command(
            &runtime_config,
            cli.models_dir,
            input,
            detections,
            output_dir,
            device,
            cuda_device,
            model_id,
            threshold,
            preset,
            free_text_policy,
            postprocess_order,
            debug,
            heatmaps,
            allow_unverified_source,
            overwrite,
            json,
        ),
        Commands::Segmentation { command } => {
            handle_segmentation_command(&runtime_config, cli.models_dir, command)
        }
        Commands::Ocr(args) => handle_ocr_command(&runtime_config, cli.models_dir, args),
        Commands::Translate(args) => handle_translate_command(cli.models_dir, args),
        Commands::Translation { command } => handle_translation_command(cli.models_dir, command),
        Commands::Clean(args) => handle_clean_command(&runtime_config, cli.models_dir, args),
        Commands::Cleaner { command } => {
            handle_cleaner_command(&runtime_config, cli.models_dir, command)
        }
        Commands::Fonts { command } => handle_fonts_command(command),
        Commands::Typeset(args) => handle_typeset_command(args),
        Commands::Typesetting { command } => handle_typesetting_command(command),
        Commands::Run(args) => handle_run_command(&runtime_config, cli.models_dir, args),
        Commands::Pipeline { command } => {
            handle_pipeline_command(&runtime_config, cli.models_dir, command)
        }
        Commands::Jobs { command } => handle_jobs_command(&runtime_config, cli.models_dir, command),
        Commands::Hardware { command } => handle_hardware_command(&runtime_config, command),
        Commands::Resources { command } => handle_resources_command(&runtime_config, command),
        Commands::Workers { command } => {
            handle_workers_command(&runtime_config, cli.models_dir, command)
        }
        Commands::Series { command } => handle_series_command(command),
        Commands::Glossary { command } => handle_glossary_command(command),
        Commands::Memory { command } => handle_memory_command(command),
        Commands::Database { command } => handle_database_command(command),
        Commands::Batch { command } => {
            handle_batch_command(&runtime_config, cli.models_dir, command)
        }
        Commands::Chapter { command } => handle_chapter_command(command),
        Commands::Publication { command } => handle_publication_command(command),
        Commands::Quality { command } => handle_quality_command(command, cli.models_dir),
    }
}

fn init_tracing() {
    // Always route logs to stderr so stdout remains clean for structured `--json` output.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}

fn inference_build_info() -> InferenceBuildInfo {
    InferenceBuildInfo {
        ort_crate_version: ORT_CRATE_VERSION,
        target_ort_api_version: TARGET_ORT_API_VERSION,
        loading_strategy: "load-dynamic",
        cuda_feature_compiled: is_cuda_compiled(),
    }
}

fn capabilities_status() -> CapabilitiesStatus {
    CapabilitiesStatus {
        cli_bootstrap: "READY",
        hardware_detection: "READY",
        inference_foundation: "READY (ONNX Runtime dynamic loader + self-test + inspect)",
        image_processing: "READY (decode/encode, transforms, smart tiling, stitching, masks, tensor prep)",
        detection: "READY (RT-DETR-v2 model manager, tiled detection, dedup, association, reading order, overlay)",
        segmentation: "READY (Comic Text Mask ONNX, mask refinement, artwork protection, quality control, page masks)",
        ocr: "READY (Japanese Manga OCR + Korean/Simplified-Traditional Chinese/English PP-OCRv5, line extraction, language routing, quality control)",
        inpainting: "READY (translation-aware authorization, adaptive SolidFill/Gradient/Classical/LaMa ONNX inpainting, pixel integrity, reversible patches)",
        translation: "READY (local GGUF / llama.cpp Hy-MT3 & Qwen3.5, Turkish fansub profiles, glossary, context, quality control, cache)",
        typesetting: "READY (pure-Rust Cosmic Text + tiny-skia Turkish typesetting, bundled OFL fonts, shape-aware layout, transactional rollback, non-destructive layers)",
        pipeline: "READY (end-to-end single-command orchestration, job checkpoints, crash recovery, bounded stage cache, incremental edits, final validation)",
        resources_and_worker: "READY (isolated ruhmanga-vision-worker, Windows Job Objects, live telemetry, GPU/CPU scheduler, model lifecycle, OOM recovery)",
        editor: "READY (non-destructive revisioned editor, original-resolution masks, clone stamp, bounded undo/redo, long-webtoon tiles, authoritative Rust export)",
        storage_and_memory: "READY (bundled SQLite 3.55.0 WAL/FK/FTS5 schema v7, series/chapter/page hierarchy, locked glossary, translation memory, online backup/restore)",
        batch_processing: "READY (multi-chapter folder/ZIP/CBZ import, archive security, natural sorting, persistent SQLite queue, crash recovery, verified ZIP/CBZ export)",
        publication: "READY (3-layer non-destructive publication pipeline, PNG/Turkish watermarks, encoder-aware webtoon slicing, libwebp/PNG/JPEG, verified ZIP, LocalExportOnly)",
        quality_assurance: "READY (8-stage deterministic & measured QA engine, SuggestOnly auto-correction with Undo rollback, incremental cache, non-bypassable publication quality gate)",
        desktop_gui: "READY (Tauri 2 + React 19 + Konva.js Turkish desktop studio, 13 screens, bounded preview protocol, storage management, zero in-process ONNX)",
    }
}

fn handle_doctor(runtime_config: &RuntimeConfig, json: bool) -> ExitCode {
    let hardware = collect_system_information();
    let runtime = collect_runtime_information(&hardware, runtime_config);
    let payload = DoctorPayload {
        application: app_metadata(),
        hardware,
        runtime,
        inference_build: inference_build_info(),
        capabilities_status: capabilities_status(),
    };

    if json {
        return print_json(&payload);
    }

    print!("{}", format_doctor_report(&payload));
    ExitCode::SUCCESS
}

fn handle_inference_info(runtime_config: &RuntimeConfig, json: bool) -> ExitCode {
    let hardware = collect_system_information();
    let runtime = collect_runtime_information(&hardware, runtime_config);
    let payload = InferenceInfoPayload {
        application: app_metadata(),
        inference_build: inference_build_info(),
        runtime,
    };

    if json {
        return print_json(&payload);
    }

    print!("{}", format_inference_info(&payload));
    ExitCode::SUCCESS
}

fn handle_self_test(
    runtime_config: &RuntimeConfig,
    device: ComputeDevice,
    cuda_device_id: i32,
    iterations: usize,
    model_path: Option<&Path>,
    json: bool,
) -> ExitCode {
    match run_self_test(
        runtime_config,
        device,
        cuda_device_id,
        iterations,
        model_path,
    ) {
        Ok(report) => {
            if json {
                return print_json(&report);
            }
            print!("{}", format_self_test_report(&report));
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: inference self-test failed ({device}): {err}");
            ExitCode::FAILURE
        }
    }
}

fn handle_inspect(runtime_config: &RuntimeConfig, model_path: &Path, json: bool) -> ExitCode {
    let runtime = match initialize_runtime(runtime_config) {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("error: failed to initialize ONNX Runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    match inspect_model_file(&runtime, model_path) {
        Ok(metadata) => {
            if json {
                return print_json(&metadata);
            }
            print!("{}", format_model_metadata(&metadata));
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: failed to inspect model: {err}");
            ExitCode::FAILURE
        }
    }
}

fn handle_image_command(command: ImageCommands) -> ExitCode {
    // Notice: no ONNX Runtime initialization occurs anywhere in image commands.
    let limits = ImageLimits::default();

    match command {
        ImageCommands::Info { input, json } => match inspect_image_file(&input, &limits) {
            Ok(meta) => {
                if json {
                    return print_json(&meta);
                }
                print!("{}", format_image_info(&input, &meta));
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: image info failed: {err}");
                ExitCode::FAILURE
            }
        },
        ImageCommands::Resize {
            input,
            output,
            width,
            height,
            mode,
            interpolation,
            overwrite,
            json,
        } => {
            let result = (|| -> ruhmanga_image::ImageResult<ImageResizeOutputPayload> {
                let decoded = decode_image_file(&input, &limits)?;
                let target = ImageSize::new(width, height)?;
                let resized = resize_with_mode(
                    &decoded.buffer,
                    target,
                    mode.into(),
                    interpolation.into(),
                    [114, 114, 114, 255],
                )?;
                let out_fmt = OutputFormat::from_extension(&output)?;
                let save_opts = SaveOptions::new(out_fmt).with_overwrite(overwrite);
                let saved =
                    save_image_file(&resized.image, &output, Some(&input), &save_opts, &limits)?;
                Ok(ImageResizeOutputPayload {
                    original_size: resized.original_size,
                    resized_size: resized.resized_size,
                    target_size: resized.target_size,
                    actual_scale_x: resized.actual_scale_x,
                    actual_scale_y: resized.actual_scale_y,
                    pad_left: resized.padding.left,
                    pad_right: resized.padding.right,
                    pad_top: resized.padding.top,
                    pad_bottom: resized.padding.bottom,
                    saved,
                })
            })();
            match result {
                Ok(payload) => {
                    if json {
                        return print_json(&payload);
                    }
                    println!(
                        "Resized {}x{} -> {}x{} (target {}x{}, pad L/R/T/B={}/{}/{}/{}) => {} ({} bytes)",
                        payload.original_size.width(),
                        payload.original_size.height(),
                        payload.resized_size.width(),
                        payload.resized_size.height(),
                        payload.target_size.width(),
                        payload.target_size.height(),
                        payload.pad_left,
                        payload.pad_right,
                        payload.pad_top,
                        payload.pad_bottom,
                        payload.saved.path.display(),
                        payload.saved.bytes_written
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: image resize failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ImageCommands::Crop {
            input,
            output,
            x,
            y,
            width,
            height,
            bounds,
            overwrite,
            json,
        } => {
            let result = (|| -> ruhmanga_image::ImageResult<ImageCropOutputPayload> {
                let decoded = decode_image_file(&input, &limits)?;
                let rect = PixelRect::from_signed_xywh(
                    x,
                    y,
                    width,
                    height,
                    decoded.buffer.size(),
                    bounds.into(),
                )?;
                let cropped = decoded.buffer.crop(rect, CropBoundsPolicy::Strict)?;
                let out_fmt = OutputFormat::from_extension(&output)?;
                let save_opts = SaveOptions::new(out_fmt).with_overwrite(overwrite);
                let saved = save_image_file(&cropped, &output, Some(&input), &save_opts, &limits)?;
                Ok(ImageCropOutputPayload {
                    source_size: decoded.buffer.size(),
                    resolved_rect: rect,
                    saved,
                })
            })();
            match result {
                Ok(payload) => {
                    if json {
                        return print_json(&payload);
                    }
                    println!(
                        "Cropped [{}, {}) x [{}, {}) ({}x{}) from {}x{} => {} ({} bytes)",
                        payload.resolved_rect.x0(),
                        payload.resolved_rect.x1(),
                        payload.resolved_rect.y0(),
                        payload.resolved_rect.y1(),
                        payload.resolved_rect.width(),
                        payload.resolved_rect.height(),
                        payload.source_size.width(),
                        payload.source_size.height(),
                        payload.saved.path.display(),
                        payload.saved.bytes_written
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: image crop failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ImageCommands::TilePlan {
            input,
            tile_width,
            tile_height,
            overlap_x,
            overlap_y,
            mode,
            json,
        } => {
            let result = (|| -> ruhmanga_image::ImageResult<TilePlan> {
                let meta = inspect_image_file(&input, &limits)?;
                let size = ImageSize::new(meta.width, meta.height)?;
                let cfg = TileConfig {
                    mode: mode.into(),
                    max_tile_width: tile_width,
                    max_tile_height: tile_height,
                    overlap_x,
                    overlap_y,
                };
                TilePlan::build(
                    size,
                    meta.canonical_pixel_format.bytes_per_pixel(),
                    cfg,
                    &limits,
                )
            })();
            match result {
                Ok(plan) => {
                    if json {
                        return print_json(&plan);
                    }
                    print!("{}", format_tile_plan(&plan));
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: image tile-plan failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ImageCommands::Tile {
            input,
            output_dir,
            tile_width,
            tile_height,
            overlap_x,
            overlap_y,
            mode,
            overwrite,
            json,
        } => {
            let result = (|| -> ruhmanga_image::ImageResult<ImageTileExtractPayload> {
                let decoded = decode_image_file(&input, &limits)?;
                let cfg = TileConfig {
                    mode: mode.into(),
                    max_tile_width: tile_width,
                    max_tile_height: tile_height,
                    overlap_x,
                    overlap_y,
                };
                let plan = TilePlan::build(
                    decoded.buffer.size(),
                    decoded.buffer.format().bytes_per_pixel(),
                    cfg,
                    &limits,
                )?;
                let (manifest_path, manifest) =
                    extract_tiles_to_dir(&decoded.buffer, &plan, &output_dir, overwrite, &limits)?;
                Ok(ImageTileExtractPayload {
                    manifest_path,
                    source_size: manifest.source_size,
                    tile_count: manifest.tiles.len(),
                    rows: manifest.rows,
                    cols: manifest.cols,
                })
            })();
            match result {
                Ok(payload) => {
                    if json {
                        return print_json(&payload);
                    }
                    println!(
                        "Extracted {} tile(s) ({}x{} grid) from {}x{} => manifest {}",
                        payload.tile_count,
                        payload.cols,
                        payload.rows,
                        payload.source_size.width(),
                        payload.source_size.height(),
                        payload.manifest_path.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: image tile extraction failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ImageCommands::Stitch {
            manifest,
            output,
            overwrite,
            json,
        } => {
            let result = (|| -> ruhmanga_image::ImageResult<SavedImageInfo> {
                let stitched = stitch_from_manifest(&manifest, &limits)?;
                let out_fmt = OutputFormat::from_extension(&output)?;
                let save_opts = SaveOptions::new(out_fmt).with_overwrite(overwrite);
                save_image_file(&stitched, &output, None, &save_opts, &limits)
            })();
            match result {
                Ok(saved) => {
                    if json {
                        return print_json(&saved);
                    }
                    println!(
                        "Stitched {}x{} image ({:?}) => {} ({} bytes, verified={})",
                        saved.size.width(),
                        saved.size.height(),
                        saved.format,
                        saved.path.display(),
                        saved.bytes_written,
                        saved.verified
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: image stitch failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ImageCommands::SelfTest { json } => match run_image_self_test() {
            Ok(report) => {
                let exit = if report.all_passed {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
                if json {
                    let _ = print_json(&report);
                    return exit;
                }
                print!("{}", format_image_self_test(&report));
                exit
            }
            Err(err) => {
                eprintln!("error: image self-test failed: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run_image_self_test() -> ruhmanga_image::ImageResult<ImageSelfTestReport> {
    let limits = ImageLimits::default();
    let mut checks = Vec::new();

    // 1. Synthetic deterministic image creation + PNG & WebP lossless round-trip
    let size = ImageSize::new(321, 777)?;
    let img = generate_deterministic_pattern(size, PixelFormat::Rgb8)?;
    let png_bytes = encode_image_to_bytes(
        &img,
        OutputFormat::Png {
            compression: PngCompression::Fast,
        },
        [255, 255, 255],
    )?;
    let decoded_png = decode_image_bytes(&png_bytes, None, &limits)?;
    let png_diff = img.diff_pixel_count(&decoded_png.buffer)?;

    let webp_bytes = encode_image_to_bytes(&img, OutputFormat::WebpLossless, [255, 255, 255])?;
    let decoded_webp = decode_image_bytes(&webp_bytes, None, &limits)?;
    let webp_diff = img.diff_pixel_count(&decoded_webp.buffer)?;

    checks.push(ImageSelfTestCheck {
        name: "create_and_lossless_roundtrip",
        passed: png_diff == 0 && webp_diff == 0,
        detail: format!(
            "321x777 RGB8: PNG diff={png_diff} ({} B), WebP lossless diff={webp_diff} ({} B)",
            png_bytes.len(),
            webp_bytes.len()
        ),
    });

    // 2. Letterbox resize + forward/inverse transform accuracy
    let lb_src = generate_deterministic_pattern(ImageSize::new(1080, 1920)?, PixelFormat::Rgb8)?;
    let lb = letterbox_resize(
        &lb_src,
        ImageSize::new(640, 640)?,
        Interpolation::Bilinear,
        [114, 114, 114, 255],
    )?;
    let orig_box = FloatRect::from_edges(120.0, 240.0, 900.0, 1680.0)?;
    let mapped = lb.forward_transform.map_rect(orig_box)?;
    let restored = lb.inverse_transform.map_rect(mapped)?;
    let max_err = (restored.x0 - orig_box.x0)
        .abs()
        .max((restored.y0 - orig_box.y0).abs())
        .max((restored.x1 - orig_box.x1).abs())
        .max((restored.y1 - orig_box.y1).abs());
    let lb_ok = lb.resized_size == ImageSize::new(360, 640)?
        && lb.padding.left == 140
        && lb.padding.right == 140
        && max_err < 1e-9;
    checks.push(ImageSelfTestCheck {
        name: "letterbox_and_coordinate_transform",
        passed: lb_ok,
        detail: format!(
            "1080x1920 -> {}x{} in 640x640 (pad_l={}, pad_r={}), inverse round-trip max_err={max_err:.3e}",
            lb.resized_size.width(),
            lb.resized_size.height(),
            lb.padding.left,
            lb.padding.right
        ),
    });

    // 3. Crop (strict & clamped)
    let crop_rect = PixelRect::from_xywh(10, 20, 50, 60)?;
    let cropped = img.crop(crop_rect, CropBoundsPolicy::Strict)?;
    let strict_match =
        cropped.pixel(0, 0) == img.pixel(10, 20) && cropped.pixel(49, 59) == img.pixel(59, 79);
    let clamped_rect = PixelRect::from_xywh(300, 750, 100, 100)?;
    let clamped = img.crop(clamped_rect, CropBoundsPolicy::Clamped)?;
    let crop_ok = strict_match && clamped.size() == ImageSize::new(21, 27)?;
    checks.push(ImageSelfTestCheck {
        name: "crop_strict_and_clamped",
        passed: crop_ok,
        detail: format!(
            "strict 50x60 pixel-exact={strict_match}, clamped edge crop={}x{}",
            clamped.width(),
            clamped.height()
        ),
    });

    // 4. Mask operations + outside-pixel preservation
    let mask_rect = PixelRect::from_xywh(40, 50, 80, 90)?;
    let mask = MaskBuffer::from_rect(size, mask_rect, CropBoundsPolicy::Strict)?.dilate(2)?;
    let inverted_img = ImageBuffer::filled(size, PixelFormat::Rgb8, &[250, 10, 200])?;
    let composited = composite_with_mask(&img, &inverted_img, &mask)?;
    let mut outside_diffs = 0_u64;
    let mut inside_matches = 0_u64;
    for y in 0..size.height() {
        for x in 0..size.width() {
            if mask.get(x, y) == Some(0) {
                if composited.pixel(x, y) != img.pixel(x, y) {
                    outside_diffs += 1;
                }
            } else if composited.pixel(x, y) == Some(&[250, 10, 200][..]) {
                inside_matches += 1;
            }
        }
    }
    checks.push(ImageSelfTestCheck {
        name: "mask_dilation_and_compositing",
        passed: outside_diffs == 0 && inside_matches > 0,
        detail: format!(
            "binary mask dilated r=2 (coverage={:.3}%): outside_diffs={outside_diffs}, inside_replaced={inside_matches}",
            mask.coverage_ratio() * 100.0
        ),
    });

    // 5. Smart tiling + deterministic ownership stitching (RGB8 & RGBA8)
    let tile_cfg = TileConfig {
        mode: TilingMode::Grid2D,
        max_tile_width: 180,
        max_tile_height: 256,
        overlap_x: 32,
        overlap_y: 48,
    };
    let plan = TilePlan::build(size, 3, tile_cfg, &limits)?;
    let mut stitcher = TileStitcher::from_plan(&plan, PixelFormat::Rgb8)?;
    // Stitch in reverse order to verify order-independence.
    for spec in plan.tiles.iter().rev() {
        let tile_buf = plan.extract_tile(&img, spec.index)?;
        stitcher.place_tile(spec.index, &tile_buf)?;
    }
    let stitched = stitcher.finish()?;
    let stitch_diff = img.diff_pixel_count(&stitched)?;
    checks.push(ImageSelfTestCheck {
        name: "tiling_and_deterministic_stitching",
        passed: stitch_diff == 0 && plan.tiles.len() > 1,
        detail: format!(
            "{} tiles ({}x{} grid, reverse-order stitch): pixel_diff={stitch_diff}",
            plan.tiles.len(),
            plan.cols,
            plan.rows
        ),
    });

    // 6. Tensor conversion (NCHW RGB 0..1)
    let sample_2px = ImageBuffer::from_raw(
        ImageSize::new(2, 1)?,
        PixelFormat::Rgb8,
        vec![255, 128, 0, 0, 64, 255],
    )?;
    let tensor_cfg = TensorPreprocessConfig {
        layout: TensorLayout::Nchw,
        channel_order: ChannelOrder::Rgb,
        alpha_policy: AlphaPolicy::Reject,
        normalization: Normalization::Scale01,
        include_batch_dim: true,
    };
    let tensor = image_to_tensor_f32(&sample_2px, &tensor_cfg, None, &limits)?;
    let tensor_ok = tensor.shape == vec![1, 3, 1, 2]
        && (tensor.data[0] - 1.0).abs() < 1e-6
        && (tensor.data[2] - (128.0 / 255.0)).abs() < 1e-5
        && (tensor.data[4] - 0.0).abs() < 1e-6
        && (tensor.data[5] - 1.0).abs() < 1e-6;
    checks.push(ImageSelfTestCheck {
        name: "tensor_preprocessing_nchw",
        passed: tensor_ok,
        detail: format!("shape={:?}, values={:?}", tensor.shape, tensor.data),
    });

    let all_passed = checks.iter().all(|c| c.passed);
    Ok(ImageSelfTestReport {
        all_passed,
        runtime_independent: true,
        checks,
    })
}

fn print_json<T: Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(rendered) => {
            println!("{rendered}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: failed to serialize JSON output: {err}");
            ExitCode::FAILURE
        }
    }
}

fn format_image_info(path: &Path, meta: &ImageMetadata) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — Image Inspection");
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(out, "Input Path       : {}", path.display());
    let _ = writeln!(out, "Format           : {}", meta.format.as_str());
    let _ = writeln!(out, "Dimensions       : {} x {}", meta.width, meta.height);
    if meta.orientation_requires_transform {
        let _ = writeln!(
            out,
            "Raw Dimensions   : {} x {} (before EXIF {})",
            meta.raw_width, meta.raw_height, meta.orientation
        );
    }
    let _ = writeln!(out, "Pixel Count      : {}", meta.pixel_count);
    let _ = writeln!(
        out,
        "Pixel Format     : {:?} (source: {}, {} bpc)",
        meta.canonical_pixel_format, meta.source_color_type, meta.bits_per_channel
    );
    let _ = writeln!(
        out,
        "Alpha Support    : {}",
        if meta.has_alpha { "yes" } else { "no" }
    );
    let _ = writeln!(out, "EXIF Orientation : {}", meta.orientation);
    if let Some(file_sz) = meta.file_size_bytes {
        let _ = writeln!(
            out,
            "File Size        : {} ({file_sz} bytes)",
            format_bytes_mib(file_sz)
        );
    }
    let _ = writeln!(
        out,
        "Est. Decoded RAM : {} ({} bytes)",
        format_bytes_mib(meta.estimated_decoded_bytes),
        meta.estimated_decoded_bytes
    );
    let _ = writeln!(
        out,
        "Limits Check     : {}",
        if meta.limits_valid {
            "PASS".to_owned()
        } else {
            format!(
                "FAIL ({})",
                meta.limits_error.as_deref().unwrap_or("exceeded")
            )
        }
    );
    out
}

fn format_tile_plan(plan: &TilePlan) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — Smart Tile Plan");
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(
        out,
        "Source Size      : {} x {}",
        plan.source_size.width(),
        plan.source_size.height()
    );
    let _ = writeln!(
        out,
        "Mode / Config    : {:?} (max {}x{}, overlap {}/{})",
        plan.config.mode,
        plan.config.max_tile_width,
        plan.config.max_tile_height,
        plan.config.overlap_x,
        plan.config.overlap_y
    );
    let _ = writeln!(
        out,
        "Grid / Count     : {} col(s) x {} row(s) = {} tile(s)",
        plan.cols,
        plan.rows,
        plan.tiles.len()
    );
    let _ = writeln!(
        out,
        "Est. Working Mem : source {} | single tile {} | temp {} | total {}",
        format_bytes_mib(plan.memory_estimate.source_buffer_bytes),
        format_bytes_mib(plan.memory_estimate.estimated_single_tile_bytes),
        format_bytes_mib(plan.memory_estimate.estimated_temporary_bytes),
        format_bytes_mib(plan.memory_estimate.estimated_total_working_bytes)
    );
    let _ = writeln!(out);
    for tile in &plan.tiles {
        let _ = writeln!(
            out,
            "  {} src=[{}, {})x[{}, {}) own=[{}, {})x[{}, {})",
            tile.id,
            tile.source_rect.x0(),
            tile.source_rect.x1(),
            tile.source_rect.y0(),
            tile.source_rect.y1(),
            tile.ownership_rect.x0(),
            tile.ownership_rect.x1(),
            tile.ownership_rect.y0(),
            tile.ownership_rect.y1()
        );
    }
    out
}

fn format_image_self_test(report: &ImageSelfTestReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — Image Processing Self-Test");
    let _ = writeln!(out, "==============================================");
    let _ = writeln!(
        out,
        "Runtime Independent : {}",
        if report.runtime_independent {
            "YES (no ONNX Runtime / CUDA loaded)"
        } else {
            "NO"
        }
    );
    let _ = writeln!(
        out,
        "Overall Status      : {}",
        if report.all_passed { "PASS" } else { "FAIL" }
    );
    let _ = writeln!(out);
    for check in &report.checks {
        let tag = if check.passed { "PASS" } else { "FAIL" };
        let _ = writeln!(out, "  [{tag}] {:<36} {}", check.name, check.detail);
    }
    out
}

fn format_doctor_report(payload: &DoctorPayload) -> String {
    let mut out = String::new();
    let app = &payload.application;
    let hw = &payload.hardware;
    let rt = &payload.runtime;

    let _ = writeln!(out, "{APP_NAME} — Environment & Hardware Diagnostics");
    let _ = writeln!(out, "====================================================");
    let _ = writeln!(out, "Application      : {} v{}", app.name, app.version);
    let _ = writeln!(
        out,
        "Toolchain Policy : Rust edition {} (MSRV {})",
        app.rust_edition, app.msrv
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "[Host & CPU]");
    let _ = writeln!(
        out,
        "  OS             : {} ({}, {})",
        hw.os_name,
        hw.os_family,
        hw.os_version.as_deref().unwrap_or("version unknown")
    );
    let _ = writeln!(out, "  Architecture   : {}", hw.architecture);
    let _ = writeln!(
        out,
        "  CPU Model      : {}",
        hw.cpu.model.as_deref().unwrap_or("Unknown")
    );
    let _ = writeln!(
        out,
        "  CPU Cores      : {} physical / {} logical",
        hw.cpu
            .physical_cores
            .map(|c| c.to_string())
            .unwrap_or_else(|| "Unknown".to_owned()),
        hw.cpu
            .logical_processors
            .map(|c| c.to_string())
            .unwrap_or_else(|| "Unknown".to_owned()),
    );
    let _ = writeln!(
        out,
        "  CPU SIMD       : AVX={}, AVX2={}, AVX-512F={}",
        format_opt_bool(hw.cpu.avx),
        format_opt_bool(hw.cpu.avx2),
        format_opt_bool(hw.cpu.avx512f),
    );
    let _ = writeln!(
        out,
        "  System RAM     : {} total / {} available",
        hw.memory
            .total_bytes
            .map(format_bytes_gib)
            .unwrap_or_else(|| "Unknown".to_owned()),
        hw.memory
            .available_bytes
            .map(format_bytes_gib)
            .unwrap_or_else(|| "Unknown".to_owned()),
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "[GPU & CUDA Host]");
    match &hw.gpu_probe {
        GpuProbeStatus::Detected { device_count } => {
            let _ = writeln!(
                out,
                "  NVIDIA Probe   : DETECTED ({device_count} device(s))"
            );
        }
        GpuProbeStatus::NotAvailable { reason } => {
            let _ = writeln!(out, "  NVIDIA Probe   : NOT AVAILABLE ({reason})");
        }
        GpuProbeStatus::Timeout { timeout_ms } => {
            let _ = writeln!(out, "  NVIDIA Probe   : TIMEOUT ({timeout_ms} ms)");
        }
        GpuProbeStatus::Failed { reason } => {
            let _ = writeln!(out, "  NVIDIA Probe   : FAILED ({reason})");
        }
    }

    for gpu in &hw.gpus {
        let _ = writeln!(
            out,
            "  GPU #{}         : {} ({})",
            gpu.index, gpu.model, gpu.vendor
        );
        let _ = writeln!(
            out,
            "    Driver       : {}",
            gpu.driver_version.as_deref().unwrap_or("Unknown")
        );
        let _ = writeln!(
            out,
            "    VRAM         : {} total / {} used / {} available",
            gpu.vram_total_bytes
                .map(format_bytes_mib)
                .unwrap_or_else(|| "Unknown".to_owned()),
            gpu.vram_used_bytes
                .map(format_bytes_mib)
                .unwrap_or_else(|| "Unknown".to_owned()),
            gpu.vram_available_bytes
                .map(format_bytes_mib)
                .unwrap_or_else(|| "Unknown".to_owned()),
        );
    }

    let _ = writeln!(
        out,
        "  Driver CUDA    : {} (max driver-supported CUDA API; not Toolkit)",
        hw.cuda_host
            .driver_reported_cuda_version
            .as_deref()
            .unwrap_or("Not Available")
    );
    let _ = writeln!(
        out,
        "  CUDA_PATH      : {}",
        hw.cuda_host
            .cuda_path_env
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not Set".to_owned())
    );
    let _ = writeln!(
        out,
        "  nvcc           : {}",
        hw.cuda_host
            .nvcc_version
            .as_deref()
            .unwrap_or("Not Available")
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "[ONNX Runtime & Execution Providers]");
    let _ = writeln!(
        out,
        "  ort Crate      : {} (target API v{}, strategy: {}, cuda feature: {})",
        payload.inference_build.ort_crate_version,
        payload.inference_build.target_ort_api_version,
        payload.inference_build.loading_strategy,
        payload.inference_build.cuda_feature_compiled
    );
    let _ = writeln!(
        out,
        "  ORT Loaded     : {}",
        if rt.onnxruntime_loaded { "YES" } else { "NO" }
    );
    let _ = writeln!(
        out,
        "  ORT Version    : {}",
        rt.onnxruntime_version.as_deref().unwrap_or("Not Available")
    );
    let _ = writeln!(
        out,
        "  ORT Library    : {}",
        rt.onnxruntime_library_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not Loaded".to_owned())
    );
    let _ = writeln!(
        out,
        "  CPU Provider   : {} — {}",
        rt.cpu_provider.state, rt.cpu_provider.detail
    );
    let _ = writeln!(
        out,
        "  CUDA Provider  : {} — {}",
        rt.cuda_provider.state, rt.cuda_provider.detail
    );
    let _ = writeln!(
        out,
        "  Last Self-Test : {}",
        rt.last_inference_verification
            .as_ref()
            .map(|v| format!("{} (verified={})", v.detail, v.verified))
            .unwrap_or_else(|| {
                "Not run in doctor (run `ruhmanga inference self-test --device <cpu|auto|cuda>`)"
                    .to_owned()
            })
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "[Capabilities Status]");
    let _ = writeln!(
        out,
        "  CLI & Doctor   : {}",
        payload.capabilities_status.cli_bootstrap
    );
    let _ = writeln!(
        out,
        "  Inference Base : {}",
        payload.capabilities_status.inference_foundation
    );
    let _ = writeln!(
        out,
        "  Image Engine   : {}",
        payload.capabilities_status.image_processing
    );
    let _ = writeln!(
        out,
        "  Detection      : {}",
        payload.capabilities_status.detection
    );
    let _ = writeln!(
        out,
        "  Segmentation   : {}",
        payload.capabilities_status.segmentation
    );
    let _ = writeln!(
        out,
        "  OCR            : {}",
        payload.capabilities_status.ocr
    );
    let _ = writeln!(
        out,
        "  Inpainting     : {}",
        payload.capabilities_status.inpainting
    );
    let _ = writeln!(
        out,
        "  Translation    : {}",
        payload.capabilities_status.translation
    );
    let _ = writeln!(
        out,
        "  Typesetting    : {}",
        payload.capabilities_status.typesetting
    );
    let _ = writeln!(
        out,
        "  Pipeline       : {}",
        payload.capabilities_status.pipeline
    );
    let _ = writeln!(
        out,
        "  Worker / Res   : {}",
        payload.capabilities_status.resources_and_worker
    );
    let _ = writeln!(
        out,
        "  Editor         : {}",
        payload.capabilities_status.editor
    );
    let _ = writeln!(
        out,
        "  Storage/Memory : {}",
        payload.capabilities_status.storage_and_memory
    );
    let _ = writeln!(
        out,
        "  Batch Queue    : {}",
        payload.capabilities_status.batch_processing
    );
    let _ = writeln!(
        out,
        "  Publication    : {}",
        payload.capabilities_status.publication
    );
    let _ = writeln!(
        out,
        "  Quality Engine : {}",
        payload.capabilities_status.quality_assurance
    );
    let _ = writeln!(
        out,
        "  Desktop GUI    : {}",
        payload.capabilities_status.desktop_gui
    );

    out
}

fn format_inference_info(payload: &InferenceInfoPayload) -> String {
    let mut out = String::new();
    let rt = &payload.runtime;

    let _ = writeln!(out, "{APP_NAME} — Inference Runtime Info");
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(
        out,
        "ort Crate        : {} (API v{}, strategy: {}, cuda compiled: {})",
        payload.inference_build.ort_crate_version,
        payload.inference_build.target_ort_api_version,
        payload.inference_build.loading_strategy,
        payload.inference_build.cuda_feature_compiled
    );
    let _ = writeln!(
        out,
        "ONNX Runtime     : {} (version: {})",
        if rt.onnxruntime_loaded {
            "LOADED"
        } else {
            "UNAVAILABLE"
        },
        rt.onnxruntime_version.as_deref().unwrap_or("Not Available")
    );
    let _ = writeln!(
        out,
        "Library Path     : {}",
        rt.onnxruntime_library_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not Loaded".to_owned())
    );
    if let Some(ref build_info) = rt.onnxruntime_build_info {
        let _ = writeln!(out, "Build Info       : {build_info}");
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "[Execution Providers]");
    let _ = writeln!(
        out,
        "  CPU            : {} — {}",
        rt.cpu_provider.state, rt.cpu_provider.detail
    );
    let _ = writeln!(
        out,
        "  CUDA           : {} — {}",
        rt.cuda_provider.state, rt.cuda_provider.detail
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "[Native Library Probes]");
    for probe in &rt.native_libraries {
        let status = if probe.found { "FOUND  " } else { "MISSING" };
        let path_str = probe
            .resolved_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "-".to_owned());
        let _ = writeln!(
            out,
            "  [{status}] {:<32} ({}) {}",
            probe.library_name, probe.category, path_str
        );
    }

    out
}

fn format_self_test_report(report: &SelfTestReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — Inference Self-Test");
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(out, "Model            : {}", report.model_description);
    let _ = writeln!(out, "Requested Device : {}", report.requested_device);
    let _ = writeln!(out, "Effective EP     : {}", report.effective_provider);
    let _ = writeln!(out, "Provider State   : {}", report.provider_state);
    if let Some(ref fallback) = report.fallback_reason {
        let _ = writeln!(out, "Fallback Reason  : {fallback}");
    }
    let _ = writeln!(
        out,
        "GPU Exec Verified: {}",
        if report.gpu_execution_verified {
            "YES"
        } else {
            "NO"
        }
    );
    let _ = writeln!(out, "Verification     : {}", report.verification_method);
    let _ = writeln!(out, "Input            : {:?}", report.input);
    let _ = writeln!(out, "Expected Output  : {:?}", report.expected_output);
    let _ = writeln!(out, "Actual Output    : {:?}", report.actual_output);
    let _ = writeln!(
        out,
        "Numerical Match  : {}",
        if report.output_matched {
            "PASS"
        } else {
            "FAIL"
        }
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "[Timings]");
    let _ = writeln!(
        out,
        "  Runtime Init   : {:.2} ms ({:.1} us)",
        report.timing.runtime_init_us / 1000.0,
        report.timing.runtime_init_us
    );
    let _ = writeln!(
        out,
        "  Session Create : {:.2} ms ({:.1} us)",
        report.timing.session_create_us / 1000.0,
        report.timing.session_create_us
    );
    let _ = writeln!(
        out,
        "  First (Cold)   : {:.2} ms ({:.1} us)",
        report.timing.first_inference_us / 1000.0,
        report.timing.first_inference_us
    );
    let _ = writeln!(
        out,
        "  Warm ({} runs) : mean {:.1} us | median {:.1} us | min {:.1} us | max {:.1} us",
        report.timing.warm_iterations,
        report.timing.warm_mean_us,
        report.timing.warm_median_us,
        report.timing.warm_min_us,
        report.timing.warm_max_us
    );
    if let Some(mem) = report.process_memory_bytes_after {
        let _ = writeln!(
            out,
            "  Process Memory : {} ({mem} bytes)",
            format_bytes_mib(mem)
        );
    }
    if let (Some(before), Some(after)) = (
        report.gpu_vram_used_bytes_before,
        report.gpu_vram_used_bytes_after,
    ) {
        let _ = writeln!(
            out,
            "  GPU VRAM Used  : {} -> {} (device total host-wide snapshot)",
            format_bytes_mib(before),
            format_bytes_mib(after)
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "Note: {}", report.disclaimer);
    out
}

fn format_model_metadata(meta: &ModelMetadataInfo) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{APP_NAME} — ONNX Model Inspection");
    let _ = writeln!(out, "==========================================");
    if let Some(ref path) = meta.path {
        let _ = writeln!(out, "File Path        : {}", path.display());
    }
    if let Some(size) = meta.file_size_bytes {
        let _ = writeln!(out, "File Size        : {size} bytes");
    }
    let _ = writeln!(
        out,
        "Graph Name       : {}",
        meta.graph_name.as_deref().unwrap_or("Unknown")
    );
    let _ = writeln!(
        out,
        "Producer         : {}",
        meta.producer_name.as_deref().unwrap_or("Unknown")
    );
    if let Some(ref desc) = meta.description
        && !desc.is_empty()
    {
        let _ = writeln!(out, "Description      : {desc}");
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "[Inputs ({})]", meta.inputs.len());
    for input in &meta.inputs {
        let dtype_str = input
            .data_type
            .as_ref()
            .map(|d| format!("{d:?}"))
            .unwrap_or_else(|| "None".to_owned());
        let _ = writeln!(
            out,
            "  - {} : {} ({}) shape=[{}]",
            input.name,
            input.value_kind,
            dtype_str,
            format_dimensions(&input.dimensions)
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "[Outputs ({})]", meta.outputs.len());
    for output in &meta.outputs {
        let dtype_str = output
            .data_type
            .as_ref()
            .map(|d| format!("{d:?}"))
            .unwrap_or_else(|| "None".to_owned());
        let _ = writeln!(
            out,
            "  - {} : {} ({}) shape=[{}]",
            output.name,
            output.value_kind,
            dtype_str,
            format_dimensions(&output.dimensions)
        );
    }

    out
}

fn format_dimensions(dims: &[TensorDimension]) -> String {
    dims.iter()
        .map(|d| match d {
            TensorDimension::Fixed { size } => size.to_string(),
            TensorDimension::Dynamic { symbol: Some(sym) } => format!("dynamic({sym})"),
            TensorDimension::Dynamic { symbol: None } => "dynamic(?)".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_opt_bool(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn clap_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_doctor_inference_and_image_subcommands() {
        assert!(Cli::try_parse_from(["ruhmanga", "doctor"]).is_ok());
        assert!(Cli::try_parse_from(["ruhmanga", "doctor", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["ruhmanga", "inference", "info"]).is_ok());
        assert!(
            Cli::try_parse_from(["ruhmanga", "inference", "self-test", "--device", "cpu"]).is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "image", "self-test"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "image",
                "info",
                "--input",
                "sample.png",
                "--json"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "image",
                "resize",
                "--input",
                "a.png",
                "--output",
                "b.png",
                "--width",
                "640",
                "--height",
                "640",
                "--mode",
                "letterbox"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga", "image", "crop", "--input", "a.png", "--output", "b.png", "--x", "10",
                "--y", "20", "--width", "100", "--height", "200"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "image",
                "tile-plan",
                "--input",
                "a.png",
                "--tile-width",
                "1080",
                "--tile-height",
                "2048",
                "--overlap-y",
                "256"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "image",
                "stitch",
                "--manifest",
                "tiles/manifest.json",
                "--output",
                "restored.png"
            ])
            .is_ok()
        );
    }

    #[test]
    fn parses_ocr_subcommands_and_rejects_unimplemented_stages() {
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "ocr",
                "--input",
                "page.png",
                "--detections",
                "det.json",
                "--language",
                "japanese",
                "--output",
                "ocr.json",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "ocr",
                "recognize",
                "--input",
                "crop.png",
                "--language",
                "korean",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "ocr",
                "self-test",
                "--language",
                "english",
                "--device",
                "cpu",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["ruhmanga", "ocr", "inspect", "--result", "ocr.json"]).is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "translate",
                "--ocr",
                "ocr.json",
                "--output",
                "tr.json",
                "--profile",
                "murim",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "translate",
                "text",
                "--source-language",
                "korean",
                "--target-language",
                "turkish",
                "--text",
                "안녕",
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "translation", "runtime", "info"]).is_ok());
        assert!(
            Cli::try_parse_from(["ruhmanga", "translation", "self-test", "--device", "cpu"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from(["ruhmanga", "translation", "inspect", "--result", "tr.json"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "clean",
                "--input",
                "page.png",
                "--detections",
                "det.json",
                "--segmentation",
                "seg/result.json",
                "--ocr",
                "ocr.json",
                "--translation",
                "tr.json",
                "--output-dir",
                "cleaning",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "cleaner",
                "manual",
                "--input",
                "page.png",
                "--mask",
                "mask.png",
                "--output",
                "cleaned.png",
                "--method",
                "lama",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "cleaner",
                "verify",
                "--original",
                "page.png",
                "--cleaned",
                "cleaned.png",
                "--mask",
                "mask.png",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["ruhmanga", "cleaner", "self-test", "--device", "cpu"]).is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "fonts", "list"]).is_ok());
        assert!(
            Cli::try_parse_from(["ruhmanga", "fonts", "inspect", "--font", "Balsamiq Sans"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "fonts",
                "check",
                "--font",
                "Balsamiq Sans",
                "--language",
                "turkish",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["ruhmanga", "fonts", "import", "--input", "custom.ttf"]).is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "typeset",
                "--input",
                "page.png",
                "--detections",
                "det.json",
                "--translation",
                "tr.json",
                "--cleaning",
                "cleaning/result.json",
                "--output-dir",
                "final",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "typesetting",
                "render-text",
                "--text",
                "GÖKSEL İBLİS'İN GÜCÜ!",
                "--output",
                "out.png",
                "--style",
                "effect",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "typesetting",
                "update-layer",
                "--typesetting",
                "final/result.json",
                "--layer-id",
                "layer-det-0001",
                "--font-size",
                "22",
                "--output-dir",
                "final_v2",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "typesetting",
                "compose",
                "--input",
                "page.png",
                "--typesetting",
                "final/result.json",
                "--output",
                "recomposed.png",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "typesetting",
                "verify",
                "--original",
                "page.png",
                "--final-image",
                "final/final.png",
                "--typesetting",
                "final/result.json",
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "typesetting", "self-test"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "run",
                "--input",
                "page.png",
                "--language",
                "korean",
                "--preset",
                "balanced",
                "--output",
                "final.png",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "pipeline",
                "preflight",
                "--language",
                "japanese",
                "--json",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga", "pipeline", "plan", "--input", "page.png", "--json",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["ruhmanga", "pipeline", "verify", "--job-id", "job-123",]).is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "pipeline", "self-test"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "pipeline",
                "self-test",
                "--real-models",
                "--device",
                "cpu",
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "jobs", "list"]).is_ok());
        assert!(Cli::try_parse_from(["ruhmanga", "jobs", "inspect", "--id", "job-123"]).is_ok());
        assert!(Cli::try_parse_from(["ruhmanga", "jobs", "resume", "--id", "job-123"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "jobs",
                "retry",
                "--id",
                "job-123",
                "--stage",
                "translation",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "ruhmanga",
                "jobs",
                "invalidate",
                "--id",
                "job-123",
                "--stage",
                "typesetting",
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["ruhmanga", "inpaint"]).is_err());
        assert!(
            Cli::try_parse_from(["ruhmanga", "inference", "self-test", "--device", "tpu"]).is_err()
        );
    }
}
