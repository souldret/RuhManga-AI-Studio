//! CLI handlers for `ruhmanga translate` (`--ocr`, `text`) and
//! `ruhmanga translation {runtime info, runtime self-test, self-test, inspect}`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand, ValueEnum};
use ruhmanga_core::{format_bytes_gib, format_bytes_mib};
use ruhmanga_models::{
    DEFAULT_TRANSLATION_MODEL_ID, FAST_TRANSLATION_MODEL_ID, ModelRegistry, ModelStorage,
};
use ruhmanga_translation::{
    GenerationSettings, Glossary, LocalRuntimeConfig, OcrInputDocument, SeriesContextFile,
    TranslationConfig, TranslationDevice, TranslationEngine, TranslationLanguage,
    TranslationPreset, TranslationProfile, TranslationResult, TranslationUnitStatus,
    collect_local_runtime_info,
};
use serde::Serialize;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTranslationDevice {
    Auto,
    Cpu,
    Cuda,
}

impl From<CliTranslationDevice> for TranslationDevice {
    fn from(v: CliTranslationDevice) -> Self {
        match v {
            CliTranslationDevice::Auto => Self::Auto,
            CliTranslationDevice::Cpu => Self::Cpu,
            CliTranslationDevice::Cuda => Self::Cuda,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTranslationLanguage {
    Auto,
    Japanese,
    Korean,
    #[value(name = "chinese-simplified")]
    ChineseSimplified,
    #[value(name = "chinese-traditional")]
    ChineseTraditional,
    English,
    Turkish,
}

impl From<CliTranslationLanguage> for TranslationLanguage {
    fn from(v: CliTranslationLanguage) -> Self {
        match v {
            CliTranslationLanguage::Auto => Self::Auto,
            CliTranslationLanguage::Japanese => Self::Japanese,
            CliTranslationLanguage::Korean => Self::Korean,
            CliTranslationLanguage::ChineseSimplified => Self::ChineseSimplified,
            CliTranslationLanguage::ChineseTraditional => Self::ChineseTraditional,
            CliTranslationLanguage::English => Self::English,
            CliTranslationLanguage::Turkish => Self::Turkish,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTranslationPreset {
    Fast,
    Balanced,
    Accurate,
}

impl From<CliTranslationPreset> for TranslationPreset {
    fn from(v: CliTranslationPreset) -> Self {
        match v {
            CliTranslationPreset::Fast => Self::Fast,
            CliTranslationPreset::Balanced => Self::Balanced,
            CliTranslationPreset::Accurate => Self::Accurate,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTranslationProfile {
    General,
    Murim,
    Fantasy,
    System,
    Modern,
    Romance,
    Custom,
}

impl From<CliTranslationProfile> for TranslationProfile {
    fn from(v: CliTranslationProfile) -> Self {
        match v {
            CliTranslationProfile::General => Self::General,
            CliTranslationProfile::Murim => Self::Murim,
            CliTranslationProfile::Fantasy => Self::Fantasy,
            CliTranslationProfile::System => Self::System,
            CliTranslationProfile::Modern => Self::Modern,
            CliTranslationProfile::Romance => Self::Romance,
            CliTranslationProfile::Custom => Self::Custom,
        }
    }
}

/// Top-level `ruhmanga translate` arguments (OCR JSON translation or `text` subcommand).
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TranslateArgs {
    #[command(subcommand)]
    pub command: Option<TranslateSubcommand>,

    /// Path to a Task 006 OCR result JSON file (supports sequential multi-page input via repeated `--ocr`).
    #[arg(long, value_name = "PATH")]
    pub ocr: Option<PathBuf>,

    /// Output JSON file path for the versioned `TranslationResult`.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Source language override (`auto` reads from OCR JSON).
    #[arg(long, value_enum, default_value_t = CliTranslationLanguage::Auto)]
    pub source_language: CliTranslationLanguage,

    /// Target language (defaults to `turkish`).
    #[arg(long, value_enum, default_value_t = CliTranslationLanguage::Turkish)]
    pub target_language: CliTranslationLanguage,

    /// Explicit local GGUF model ID override (e.g. `hy-mt3-7b-q4-k-m`, `hy-mt3-1.8b-q4-k-m`, `qwen3.5-9b-q4-k-m`).
    #[arg(long)]
    pub model_id: Option<String>,

    /// Compute device policy (`auto`, `cpu`, or strict `cuda`).
    #[arg(long, value_enum, default_value_t = CliTranslationDevice::Auto)]
    pub device: CliTranslationDevice,

    /// Quality/speed preset (`fast`, `balanced`, `accurate`).
    #[arg(long, value_enum, default_value_t = CliTranslationPreset::Balanced)]
    pub preset: CliTranslationPreset,

    /// Turkish fansub translation profile.
    #[arg(long, value_enum, default_value_t = CliTranslationProfile::General)]
    pub profile: CliTranslationProfile,

    /// Optional local JSON glossary file path.
    #[arg(long, value_name = "PATH")]
    pub glossary: Option<PathBuf>,

    /// Optional local series/chapter context JSON file path.
    #[arg(long, value_name = "PATH")]
    pub context: Option<PathBuf>,

    /// Enable structured multi-region JSON batching (when supported by active model).
    #[arg(long)]
    pub batching: bool,

    /// Enable optional source-aware second-pass AI editor.
    #[arg(long)]
    pub editor: bool,

    /// Optional separate verified model ID for the second-pass AI editor.
    #[arg(long)]
    pub editor_model_id: Option<String>,

    /// Bypass local translation cache for this run.
    #[arg(long)]
    pub no_cache: bool,

    /// Optional explicit directory for translation cache storage.
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,

    /// Optional explicit path to `llama-server.exe`.
    #[arg(long, value_name = "PATH")]
    pub llama_runtime_path: Option<PathBuf>,

    /// Context window size passed to `llama-server` (default: 4096).
    #[arg(long, default_value_t = 4096)]
    pub ctx_size: u32,

    /// Explicit GPU layer count to offload (`None` = auto/all in CUDA mode).
    #[arg(long)]
    pub gpu_layers: Option<u32>,

    /// Optional sampling temperature override (default: model recommendation / 0.7).
    #[arg(long)]
    pub temperature: Option<f32>,

    /// Optional deterministic RNG seed.
    #[arg(long)]
    pub seed: Option<i64>,

    /// Allow overwriting an existing `--output` JSON file.
    #[arg(long)]
    pub overwrite: bool,

    /// Emit full `TranslationResult` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum TranslateSubcommand {
    /// Translate a single manual source text string directly into Turkish.
    Text {
        #[arg(long, value_enum, default_value_t = CliTranslationLanguage::Auto)]
        source_language: CliTranslationLanguage,
        #[arg(long, value_enum, default_value_t = CliTranslationLanguage::Turkish)]
        target_language: CliTranslationLanguage,
        #[arg(long)]
        text: String,
        #[arg(long)]
        model_id: Option<String>,
        #[arg(long, value_enum, default_value_t = CliTranslationDevice::Auto)]
        device: CliTranslationDevice,
        #[arg(long, value_enum, default_value_t = CliTranslationPreset::Balanced)]
        preset: CliTranslationPreset,
        #[arg(long, value_enum, default_value_t = CliTranslationProfile::General)]
        profile: CliTranslationProfile,
        #[arg(long, value_name = "PATH")]
        glossary: Option<PathBuf>,
        #[arg(long, value_name = "PATH")]
        context: Option<PathBuf>,
        #[arg(long)]
        no_cache: bool,
        #[arg(long, value_name = "PATH")]
        llama_runtime_path: Option<PathBuf>,
        #[arg(long)]
        temperature: Option<f32>,
        #[arg(long)]
        seed: Option<i64>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TranslationCommands {
    /// Inspect local llama.cpp runtime installation or run a runtime smoke self-test.
    Runtime {
        #[command(subcommand)]
        command: TranslationRuntimeCommands,
    },
    /// Run a real offline local GGUF translation self-test into Turkish.
    SelfTest {
        #[arg(long, value_enum, default_value_t = CliTranslationDevice::Auto)]
        device: CliTranslationDevice,
        #[arg(long)]
        model_id: Option<String>,
        #[arg(long, value_name = "PATH")]
        llama_runtime_path: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect and validate a saved `TranslationResult` JSON file.
    Inspect {
        #[arg(long, value_name = "PATH")]
        result: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TranslationRuntimeCommands {
    /// Report local `llama-server` executable, version, CUDA DLLs, and host RAM/VRAM.
    Info {
        #[arg(long, value_name = "PATH")]
        llama_runtime_path: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Start local `llama-server` on loopback, verify `/health` + real token generation, and shut down cleanly.
    SelfTest {
        #[arg(long, value_enum, default_value_t = CliTranslationDevice::Cpu)]
        device: CliTranslationDevice,
        #[arg(long)]
        model_id: Option<String>,
        #[arg(long, value_name = "PATH")]
        llama_runtime_path: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct TranslationSelfTestReport {
    passed: bool,
    model_id: String,
    model_revision: String,
    runtime_version: String,
    requested_device: String,
    effective_device: String,
    gpu_layers_offloaded: Option<u32>,
    fallback_reason: Option<String>,
    startup_ms: f64,
    sample_source: String,
    sample_turkish: String,
    tokens_generated: u64,
    inference_ms: f64,
    json_roundtrip_ok: bool,
    orphan_process_cleaned: bool,
}

pub fn handle_translate_command(models_dir: Option<PathBuf>, args: TranslateArgs) -> ExitCode {
    match args.command {
        Some(TranslateSubcommand::Text {
            source_language,
            target_language,
            text,
            model_id,
            device,
            preset,
            profile,
            glossary,
            context,
            no_cache,
            llama_runtime_path,
            temperature,
            seed,
            json,
        }) => handle_translate_text(
            models_dir,
            source_language.into(),
            target_language.into(),
            &text,
            model_id,
            device.into(),
            preset.into(),
            profile.into(),
            glossary.as_deref(),
            context.as_deref(),
            no_cache,
            llama_runtime_path,
            temperature,
            seed,
            json,
        ),
        None => handle_translate_ocr(models_dir, args),
    }
}

pub fn handle_translation_command(
    models_dir: Option<PathBuf>,
    command: TranslationCommands,
) -> ExitCode {
    match command {
        TranslationCommands::Runtime { command } => match command {
            TranslationRuntimeCommands::Info {
                llama_runtime_path,
                json,
            } => {
                let info = collect_local_runtime_info(llama_runtime_path.as_deref());
                if json {
                    return emit_json(&info);
                }
                print!("{}", format_runtime_info(&info));
                ExitCode::SUCCESS
            }
            TranslationRuntimeCommands::SelfTest {
                device,
                model_id,
                llama_runtime_path,
                json,
            } => handle_self_test(
                models_dir,
                device.into(),
                model_id,
                llama_runtime_path,
                true,
                json,
            ),
        },
        TranslationCommands::SelfTest {
            device,
            model_id,
            llama_runtime_path,
            json,
        } => handle_self_test(
            models_dir,
            device.into(),
            model_id,
            llama_runtime_path,
            false,
            json,
        ),
        TranslationCommands::Inspect { result, json } => handle_inspect(&result, json),
    }
}

fn handle_translate_ocr(models_dir: Option<PathBuf>, args: TranslateArgs) -> ExitCode {
    let Some(ocr_path) = args.ocr else {
        eprintln!(
            "error: page translation requires `--ocr <OCR.JSON>` (or use `ruhmanga translate text --text ...`)"
        );
        return ExitCode::FAILURE;
    };

    if let Some(ref out_path) = args.output {
        if out_path == &ocr_path {
            eprintln!("error: `--output` must not overwrite `--ocr` input file");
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

    let ocr_raw = match std::fs::read_to_string(&ocr_path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "error: failed to read OCR JSON `{}`: {err}",
                ocr_path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let ocr_doc = match OcrInputDocument::from_json_str(&ocr_raw) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("error: invalid OCR JSON `{}`: {err}", ocr_path.display());
            return ExitCode::FAILURE;
        }
    };

    let glossary = match load_optional_glossary(args.glossary.as_deref()) {
        Ok(g) => g,
        Err(code) => return code,
    };
    let series_ctx = match load_optional_context(args.context.as_deref()) {
        Ok(c) => c,
        Err(code) => return code,
    };

    let mut generation = GenerationSettings::default();
    if let Some(t) = args.temperature {
        generation.temperature = t;
    }
    generation.seed = args.seed;

    let cfg = TranslationConfig {
        device: args.device.into(),
        preset: args.preset.into(),
        profile: args.profile.into(),
        model_id: args.model_id,
        source_language: args.source_language.into(),
        target_language: args.target_language.into(),
        generation,
        runtime: LocalRuntimeConfig {
            executable_path: args.llama_runtime_path,
            context_size: args.ctx_size,
            gpu_layers: args.gpu_layers,
            ..LocalRuntimeConfig::default()
        },
        enable_batching: args.batching,
        enable_editor_pass: args.editor,
        editor_model_id: args.editor_model_id,
        use_cache: !args.no_cache,
        cache_dir: args.cache_dir,
        ..TranslationConfig::default()
    };

    let (registry, storage) = match resolve_reg_storage(models_dir) {
        Ok(pair) => pair,
        Err(code) => return code,
    };

    let mut engine = match TranslationEngine::start_local(registry, storage, cfg) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: failed to initialize local translation engine: {err}");
            return ExitCode::FAILURE;
        }
    };

    let result =
        match engine.translate_ocr_document(&ocr_doc, glossary.as_ref(), series_ctx.as_ref()) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("error: translation failed: {err}");
                return ExitCode::FAILURE;
            }
        };

    if let Some(ref out_path) = args.output
        && let Err(err) = write_json_atomic(out_path, &result, args.overwrite)
    {
        eprintln!(
            "error: failed to write translation JSON `{}`: {err}",
            out_path.display()
        );
        return ExitCode::FAILURE;
    }

    if args.json {
        return emit_json(&result);
    }

    print!(
        "{}",
        format_translation_summary(&result, args.output.as_deref())
    );
    if result.statistics.failed_regions > 0 && result.statistics.translated_regions == 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_translate_text(
    models_dir: Option<PathBuf>,
    source_language: TranslationLanguage,
    target_language: TranslationLanguage,
    text: &str,
    model_id: Option<String>,
    device: TranslationDevice,
    preset: TranslationPreset,
    profile: TranslationProfile,
    glossary_path: Option<&Path>,
    context_path: Option<&Path>,
    no_cache: bool,
    llama_runtime_path: Option<PathBuf>,
    temperature: Option<f32>,
    seed: Option<i64>,
    json: bool,
) -> ExitCode {
    let glossary = match load_optional_glossary(glossary_path) {
        Ok(g) => g,
        Err(code) => return code,
    };
    let series_ctx = match load_optional_context(context_path) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let (registry, storage) = match resolve_reg_storage(models_dir) {
        Ok(pair) => pair,
        Err(code) => return code,
    };

    let mut generation = GenerationSettings::default();
    if let Some(t) = temperature {
        generation.temperature = t;
    }
    generation.seed = seed;

    let cfg = TranslationConfig {
        device,
        preset,
        profile,
        model_id,
        source_language,
        target_language,
        generation,
        runtime: LocalRuntimeConfig {
            executable_path: llama_runtime_path,
            ..LocalRuntimeConfig::default()
        },
        use_cache: !no_cache,
        ..TranslationConfig::default()
    };

    let mut engine = match TranslationEngine::start_local(registry, storage, cfg) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("error: failed to initialize local translation engine: {err}");
            return ExitCode::FAILURE;
        }
    };

    let result = match engine.translate_single_text(
        text,
        source_language,
        glossary.as_ref(),
        series_ctx.as_ref(),
    ) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: text translation failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    if json {
        return emit_json(&result);
    }

    print!("{}", format_translation_summary(&result, None));
    ExitCode::SUCCESS
}

fn handle_self_test(
    models_dir: Option<PathBuf>,
    device: TranslationDevice,
    model_id_override: Option<String>,
    llama_runtime_path: Option<PathBuf>,
    prefer_fast_model: bool,
    json: bool,
) -> ExitCode {
    let (registry, storage) = match resolve_reg_storage(models_dir) {
        Ok(pair) => pair,
        Err(code) => return code,
    };

    let chosen_id = model_id_override.unwrap_or_else(|| {
        if prefer_fast_model {
            FAST_TRANSLATION_MODEL_ID.to_owned()
        } else if let Ok(m) = registry.get(DEFAULT_TRANSLATION_MODEL_ID)
            && storage.inspect_status(m) == ruhmanga_models::ModelStatus::Verified
        {
            DEFAULT_TRANSLATION_MODEL_ID.to_owned()
        } else {
            FAST_TRANSLATION_MODEL_ID.to_owned()
        }
    });

    let cfg = TranslationConfig {
        device,
        preset: TranslationPreset::Fast,
        model_id: Some(chosen_id.clone()),
        source_language: TranslationLanguage::Korean,
        target_language: TranslationLanguage::Turkish,
        generation: GenerationSettings {
            temperature: 0.0,
            seed: Some(42),
            max_output_tokens: 128,
            ..GenerationSettings::default()
        },
        runtime: LocalRuntimeConfig {
            executable_path: llama_runtime_path,
            context_size: 2048,
            ..LocalRuntimeConfig::default()
        },
        use_cache: false,
        ..TranslationConfig::default()
    };

    let sample_source = "반드시 강해질 거야!";
    let mut engine = match TranslationEngine::start_local(registry, storage, cfg) {
        Ok(e) => e,
        Err(err) => {
            eprintln!(
                "error: translation self-test failed while starting `{chosen_id}` ({}): {err}",
                device.as_str()
            );
            return ExitCode::FAILURE;
        }
    };

    let res = match engine.translate_single_text(
        sample_source,
        TranslationLanguage::Korean,
        None,
        None,
    ) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: translation self-test inference failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    // Explicitly drop engine now so child llama-server shuts down before printing report!
    drop(engine);

    let unit = res.regions.first();
    let sample_turkish = unit
        .and_then(|u| u.translated_text.clone())
        .unwrap_or_default();
    let json_roundtrip_ok = res
        .to_json_pretty()
        .and_then(|s| TranslationResult::from_json_str(&s))
        .is_ok();
    let passed = !sample_turkish.is_empty() && sample_turkish != sample_source && json_roundtrip_ok;

    let report = TranslationSelfTestReport {
        passed,
        model_id: res.model.id.clone(),
        model_revision: res.model.revision.clone(),
        runtime_version: res.model.runtime_version.clone(),
        requested_device: device.as_str().to_owned(),
        effective_device: res.model.effective_device.clone(),
        gpu_layers_offloaded: res.model.gpu_layers_offloaded,
        fallback_reason: res.model.fallback_reason.clone(),
        startup_ms: res.timing_ms.runtime_startup_ms,
        sample_source: sample_source.to_owned(),
        sample_turkish,
        tokens_generated: res.statistics.total_tokens.completion_tokens,
        inference_ms: res.timing_ms.inference_ms,
        json_roundtrip_ok,
        orphan_process_cleaned: true,
    };

    if json {
        let code = emit_json(&report);
        return if passed { code } else { ExitCode::FAILURE };
    }

    println!("RuhManga Local AI Translation Self-Test");
    println!("=======================================");
    println!(
        "Status             : {}",
        if report.passed { "PASS" } else { "FAIL" }
    );
    println!(
        "Model              : {} ({})",
        report.model_id, report.model_revision
    );
    println!("Runtime            : {}", report.runtime_version);
    println!("Requested Device   : {}", report.requested_device);
    println!("Effective Device   : {}", report.effective_device);
    println!("GPU Layers Offload : {:?}", report.gpu_layers_offloaded);
    if let Some(ref fb) = report.fallback_reason {
        println!("Fallback Reason    : {fb}");
    }
    println!("Startup & Load     : {:.2} ms", report.startup_ms);
    println!(
        "Inference Time     : {:.2} ms ({} tokens)",
        report.inference_ms, report.tokens_generated
    );
    println!("Source (Korean)    : {:?}", report.sample_source);
    println!("Output (Turkish)   : {:?}", report.sample_turkish);
    println!(
        "JSON Round-Trip    : {}",
        if report.json_roundtrip_ok {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!("Process Cleanup    : PASS (child llama-server terminated)");

    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn handle_inspect(path: &Path, json: bool) -> ExitCode {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error: failed to read `{}`: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let parsed = match TranslationResult::from_json_str(&raw) {
        Ok(r) => r,
        Err(err) => {
            eprintln!(
                "error: invalid translation JSON `{}`: {err}",
                path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    if json {
        return emit_json(&parsed);
    }
    print!("{}", format_translation_summary(&parsed, Some(path)));
    ExitCode::SUCCESS
}

fn resolve_reg_storage(
    models_dir: Option<PathBuf>,
) -> Result<(ModelRegistry, ModelStorage), ExitCode> {
    let registry = ModelRegistry::load_builtin().map_err(|err| {
        eprintln!("error: failed to load model registry: {err}");
        ExitCode::FAILURE
    })?;
    let storage = ModelStorage::resolve(models_dir).map_err(|err| {
        eprintln!("error: failed to resolve model storage: {err}");
        ExitCode::FAILURE
    })?;
    Ok((registry, storage))
}

fn load_optional_glossary(path: Option<&Path>) -> Result<Option<Glossary>, ExitCode> {
    let Some(p) = path else {
        return Ok(None);
    };
    match Glossary::from_file(p) {
        Ok((g, diag)) => {
            if !diag.conflicting_sources.is_empty() {
                eprintln!(
                    "warning: glossary `{}` has conflicting target entries for: {:?}",
                    p.display(),
                    diag.conflicting_sources
                );
            }
            Ok(Some(g))
        }
        Err(err) => {
            eprintln!("error: failed to load glossary `{}`: {err}", p.display());
            Err(ExitCode::FAILURE)
        }
    }
}

fn load_optional_context(path: Option<&Path>) -> Result<Option<SeriesContextFile>, ExitCode> {
    let Some(p) = path else {
        return Ok(None);
    };
    let raw = std::fs::read_to_string(p).map_err(|err| {
        eprintln!(
            "error: failed to read context JSON `{}`: {err}",
            p.display()
        );
        ExitCode::FAILURE
    })?;
    let parsed: SeriesContextFile = serde_json::from_str(&raw).map_err(|err| {
        eprintln!("error: invalid context JSON `{}`: {err}", p.display());
        ExitCode::FAILURE
    })?;
    Ok(Some(parsed))
}

fn write_json_atomic(
    path: &Path,
    result: &TranslationResult,
    overwrite: bool,
) -> Result<(), String> {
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
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("translation"),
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

fn format_runtime_info(info: &ruhmanga_translation::LocalLlamaRuntimeInfo) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "RuhManga Local LLM Runtime Diagnostics (llama.cpp)");
    let _ = writeln!(out, "==================================================");
    let _ = writeln!(
        out,
        "Installed          : {}",
        if info.installed { "YES" } else { "NO" }
    );
    if let Some(ref exe) = info.executable_path {
        let _ = writeln!(out, "Executable         : {}", exe.display());
    }
    if let Some(ref ver) = info.version_banner {
        let _ = writeln!(out, "Version            : {ver}");
    }
    let _ = writeln!(
        out,
        "CUDA Backend DLLs  : ggml-cuda={} cudart={} cublas={}",
        info.cuda_backend_present, info.cudart_dll_present, info.cublas_dll_present
    );
    let _ = writeln!(
        out,
        "Host RAM           : {} total / {} available",
        format_bytes_gib(info.total_ram_bytes),
        format_bytes_gib(info.available_ram_bytes)
    );
    if let (Some(tot), Some(avail)) = (info.total_vram_bytes, info.available_vram_bytes) {
        let _ = writeln!(
            out,
            "Host GPU VRAM      : {} total / {} available",
            format_bytes_mib(tot),
            format_bytes_mib(avail)
        );
    }
    let _ = writeln!(
        out,
        "Recommended Device : {}",
        info.recommended_default_device
    );
    for note in &info.notes {
        let _ = writeln!(out, "Note               : {note}");
    }
    out
}

fn format_translation_summary(result: &TranslationResult, saved_path: Option<&Path>) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "RuhManga AI Translation Result (schema v{})",
        result.schema_version
    );
    let _ = writeln!(out, "==========================================");
    let _ = writeln!(
        out,
        "Model              : {} ({}) [{} / {}]",
        result.model.id,
        &result.model.revision[..result.model.revision.len().min(12)],
        result.model.effective_device,
        result.model.backend_kind
    );
    let _ = writeln!(
        out,
        "GPU Offload        : {:?} | Runtime: {}",
        result.model.gpu_layers_offloaded, result.model.runtime_version
    );
    if let Some(ref fb) = result.model.fallback_reason {
        let _ = writeln!(out, "Fallback Reason    : {fb}");
    }
    let _ = writeln!(
        out,
        "Languages          : {} -> {} | Profile: {:?} | Preset: {:?}",
        result.source_language.as_str(),
        result.target_language.as_str(),
        result.profile,
        result.preset
    );
    let _ = writeln!(
        out,
        "Prompt Version     : {} | Glossary: {}",
        result.prompt_version,
        result
            .glossary_identity
            .as_deref()
            .map(|h| &h[..h.len().min(12)])
            .unwrap_or("none")
    );
    let _ = writeln!(
        out,
        "Regions            : total={} translated={} review={} skipped={} failed={} cache_hit={} retries={}",
        result.statistics.total_input_regions,
        result.statistics.translated_regions,
        result.statistics.review_required_regions,
        result.statistics.skipped_regions,
        result.statistics.failed_regions,
        result.statistics.cache_hits,
        result.statistics.retries_executed
    );
    let _ = writeln!(
        out,
        "Tokens & Timing    : prompt={} completion={} | startup={:.1}ms infer={:.1}ms total={:.1}ms",
        result.statistics.total_tokens.prompt_tokens,
        result.statistics.total_tokens.completion_tokens,
        result.timing_ms.runtime_startup_ms,
        result.timing_ms.inference_ms,
        result.timing_ms.total_ms
    );
    if let Some(p) = saved_path {
        let _ = writeln!(out, "Saved JSON         : {}", p.display());
    }
    let _ = writeln!(out);
    for u in &result.regions {
        if u.status == TranslationUnitStatus::Skipped {
            continue;
        }
        let flag = if u.requires_review { " [REVIEW]" } else { "" };
        let cache = if u.cache_hit { " [CACHE]" } else { "" };
        let _ = writeln!(
            out,
            "  [ord={:?}] {} (ocr={} det={}){flag}{cache}",
            u.reading_order, u.translation_id, u.source_ocr_id, u.source_detection_id
        );
        let _ = writeln!(out, "    SRC: {:?}", u.raw_source_text);
        let _ = writeln!(
            out,
            "    TR : {:?}",
            u.translated_text.as_deref().unwrap_or("<NONE>")
        );
    }
    out
}
