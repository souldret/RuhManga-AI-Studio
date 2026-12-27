//! CLI handlers for `ruhmanga fonts`, `ruhmanga typeset`, and `ruhmanga typesetting`.
//!
//! Pure-Rust typesetting subcommands with ZERO AI runtime (ONNX / CUDA / llama.cpp) startup.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand, ValueEnum};
use ruhmanga_image::{
    ImageLimits, OutputFormat, PngCompression, SaveOptions, decode_image_file, save_image_file,
};
use ruhmanga_typesetting::{
    CleanerTsInput, DetectionTsInput, FontDescriptor, FontManager, LayerUpdatePatch, LayoutMode,
    StylePreset, TextStyle, TranslationTsInput, TypesettingConfig, TypesettingEngine,
    TypesettingResult, bytes_to_lower_hex, verify_typesetting_pixel_integrity,
};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliStylePreset {
    Dialogue,
    Shout,
    Thought,
    Whisper,
    Narration,
    System,
    Effect,
    Custom,
}

impl From<CliStylePreset> for StylePreset {
    fn from(value: CliStylePreset) -> Self {
        match value {
            CliStylePreset::Dialogue => Self::Dialogue,
            CliStylePreset::Shout => Self::Shout,
            CliStylePreset::Thought => Self::Thought,
            CliStylePreset::Whisper => Self::Whisper,
            CliStylePreset::Narration => Self::Narration,
            CliStylePreset::System => Self::System,
            CliStylePreset::Effect => Self::Effect,
            CliStylePreset::Custom => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliLayoutMode {
    Greedy,
    Balanced,
    ShapeAware,
    PreserveExplicitBreaks,
}

impl From<CliLayoutMode> for LayoutMode {
    fn from(value: CliLayoutMode) -> Self {
        match value {
            CliLayoutMode::Greedy => Self::Greedy,
            CliLayoutMode::Balanced => Self::Balanced,
            CliLayoutMode::ShapeAware => Self::ShapeAware,
            CliLayoutMode::PreserveExplicitBreaks => Self::PreserveExplicitBreaks,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum FontsCommands {
    /// List discovered bundled, user-imported, custom, and optional system fonts.
    List {
        /// Optional custom font directory to scan in addition to bundled and user fonts.
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        /// Include OS system fonts (Windows C:\Windows\Fonts) in addition to bundled & user fonts.
        #[arg(long)]
        include_system: bool,
        /// Show only fonts with complete Turkish core glyph coverage.
        #[arg(long)]
        turkish_only: bool,
        #[arg(long)]
        json: bool,
    },
    /// Inspect detailed font metadata, faces, weights, license, SHA-256, and Turkish glyph coverage.
    Inspect {
        #[arg(long, value_name = "FAMILY")]
        font: String,
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        #[arg(long)]
        include_system: bool,
        #[arg(long)]
        json: bool,
    },
    /// Check glyph coverage of a font family for Turkish (and optional custom sample text).
    Check {
        #[arg(long, value_name = "FAMILY")]
        font: String,
        #[arg(long, default_value = "turkish")]
        language: String,
        /// Optional extra text to verify glyph-by-glyph against the font's `cmap` table.
        #[arg(long)]
        text: Option<String>,
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        #[arg(long)]
        include_system: bool,
        #[arg(long)]
        json: bool,
    },
    /// Import a local TTF/OTF font file into the local RuhManga user fonts directory.
    Import {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        /// Optional custom target directory override (defaults to user app-data fonts dir).
        #[arg(long, value_name = "DIR")]
        target_dir: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct TypesetArgs {
    /// Path to the immutable original source manga/webtoon image.
    #[arg(long, value_name = "PATH")]
    pub input: PathBuf,
    /// Path to DetectionResult JSON (Task 004).
    #[arg(long, value_name = "PATH")]
    pub detections: PathBuf,
    /// Path to TranslationResult JSON (Task 007).
    #[arg(long, value_name = "PATH")]
    pub translation: PathBuf,
    /// Path to CleanerResult JSON (Task 008).
    #[arg(long, value_name = "PATH")]
    pub cleaning: PathBuf,
    /// Output directory where `final.png`, `layers/*.png`, `result.json`, and optional debug maps are written.
    #[arg(long, value_name = "DIR")]
    pub output_dir: PathBuf,
    /// Optional explicit font family override for all eligible regions.
    #[arg(long, value_name = "FAMILY")]
    pub font: Option<String>,
    /// Default style preset (`dialogue`, `shout`, `thought`, `whisper`, `narration`, `system`, `effect`, `custom`).
    #[arg(long, value_enum, default_value_t = CliStylePreset::Dialogue)]
    pub style: CliStylePreset,
    /// Disable heuristic auto-style classification (use `--style` uniformly).
    #[arg(long)]
    pub no_auto_style: bool,
    /// Text layout algorithm (`shape-aware`, `balanced`, `greedy`, `preserve-explicit-breaks`).
    #[arg(long, value_enum, default_value_t = CliLayoutMode::ShapeAware)]
    pub layout: CliLayoutMode,
    /// Minimum readable font size in pixels (default: 11.0).
    #[arg(long, default_value_t = 11.0)]
    pub min_font_size: f32,
    /// Maximum font size in pixels (default: 64.0).
    #[arg(long, default_value_t = 64.0)]
    pub max_font_size: f32,
    /// Optional custom font directory to scan in addition to bundled & user-imported fonts.
    #[arg(long, value_name = "DIR")]
    pub fonts_dir: Option<PathBuf>,
    /// Include OS system fonts alongside bundled and user-imported fonts.
    #[arg(long)]
    pub include_system_fonts: bool,
    /// Emit debug overlay PNGs (safe areas, line boxes, rollback/review, amplified diff map).
    #[arg(long)]
    pub debug: bool,
    /// Allow overwriting existing files inside `--output-dir` (never modifies `--input`).
    #[arg(long)]
    pub overwrite: bool,
    /// Emit the full TypesettingResult JSON to stdout in addition to saving `result.json`.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum TypesettingCommands {
    /// Dry-run typesetting plan: validate IDs, authorization, bubble geometry, and real font fitting without writing final images.
    Plan {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        detections: PathBuf,
        #[arg(long, value_name = "PATH")]
        translation: PathBuf,
        #[arg(long, value_name = "PATH")]
        cleaning: PathBuf,
        #[arg(long, value_name = "FAMILY")]
        font: Option<String>,
        #[arg(long, value_enum, default_value_t = CliStylePreset::Dialogue)]
        style: CliStylePreset,
        #[arg(long, value_enum, default_value_t = CliLayoutMode::ShapeAware)]
        layout: CliLayoutMode,
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Render standalone Turkish text directly to a transparent RGBA PNG for visual inspection and style testing.
    RenderText {
        #[arg(long)]
        text: String,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long, value_name = "FAMILY")]
        font: Option<String>,
        #[arg(long, value_enum, default_value_t = CliStylePreset::Dialogue)]
        style: CliStylePreset,
        #[arg(long, value_enum, default_value_t = CliLayoutMode::Balanced)]
        layout: CliLayoutMode,
        #[arg(long)]
        font_size: Option<f32>,
        #[arg(long, default_value_t = 520)]
        width: u32,
        #[arg(long, default_value_t = 220)]
        height: u32,
        #[arg(long)]
        rotation: Option<f32>,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        stroke_color: Option<String>,
        #[arg(long)]
        stroke_width: Option<f32>,
        #[arg(long)]
        shadow: bool,
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Incrementally update ONE text layer without re-running AI stages or re-rendering unmodified sibling layers.
    UpdateLayer {
        /// Path to the immutable original image (if provided, `final.png` is recomposed and verified).
        #[arg(long, value_name = "PATH")]
        input: Option<PathBuf>,
        /// Path to an existing typesetting `result.json`.
        #[arg(long, value_name = "PATH")]
        typesetting: PathBuf,
        /// Target layer ID to update (e.g. `layer-det-0001`).
        #[arg(long)]
        layer_id: String,
        #[arg(long)]
        text: Option<String>,
        #[arg(long, value_name = "FAMILY")]
        font: Option<String>,
        #[arg(long)]
        font_size: Option<f32>,
        #[arg(long, value_enum)]
        style: Option<CliStylePreset>,
        #[arg(long)]
        visible: Option<bool>,
        /// Output directory for updated `result.json`, updated layer PNG, and recomposed `final.png`.
        #[arg(long, value_name = "DIR")]
        output_dir: PathBuf,
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Deterministically recompose a final image from original + committed cleaning patches + saved text layers.
    Compose {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        typesetting: PathBuf,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Inspect a saved `TypesettingResult` JSON file (statistics, rollback groups, quality flags, fonts).
    Inspect {
        #[arg(long, value_name = "PATH")]
        result: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Verify bit-exact pixel integrity (`outside_allowed_changed_pixels == 0`) between original and final image.
    Verify {
        #[arg(long, value_name = "PATH")]
        original: PathBuf,
        #[arg(long = "final", alias = "final-image", value_name = "PATH")]
        final_image: PathBuf,
        #[arg(long, value_name = "PATH")]
        typesetting: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run a complete pure-Rust self-test (Turkish casing, bundled OFL fonts, stroke/shadow/rotation, transactional rollback, pixel integrity).
    SelfTest {
        #[arg(long, value_name = "DIR")]
        fonts_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

pub fn handle_fonts_command(command: FontsCommands) -> ExitCode {
    match command {
        FontsCommands::List {
            fonts_dir,
            include_system,
            turkish_only,
            json,
        } => {
            let mgr = match FontManager::initialize(fonts_dir.as_deref(), include_system) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let mut fonts: Vec<&FontDescriptor> = mgr.list_fonts();
            if turkish_only {
                fonts.retain(|f| f.coverage.turkish_core_complete);
            }
            if json {
                return print_json(&fonts);
            }
            println!(
                "Discovered {} font face(s) (include_system={}):",
                fonts.len(),
                include_system
            );
            for f in &fonts {
                let tr = if f.coverage.turkish_core_complete {
                    "TR:OK"
                } else {
                    "TR:MISS"
                };
                println!(
                    "  - {:<24} weight={:<3} slant={:?} source={:?} {} license={}",
                    f.family,
                    f.weight,
                    f.slant,
                    f.source,
                    tr,
                    f.license.as_deref().unwrap_or("Unknown")
                );
            }
            ExitCode::SUCCESS
        }
        FontsCommands::Inspect {
            font,
            fonts_dir,
            include_system,
            json,
        } => {
            let mgr = match FontManager::initialize(fonts_dir.as_deref(), include_system) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let matches = mgr.inspect_family(&font);
            if matches.is_empty() {
                eprintln!("Error: font family `{font}` not found in registry.");
                return ExitCode::FAILURE;
            }
            if json {
                return print_json(&matches);
            }
            println!("Font Family Inspection: {font} ({} face(s))", matches.len());
            for f in &matches {
                println!(
                    "  Face {}: weight={} slant={:?} source={:?}",
                    f.face_index, f.weight, f.slant, f.source
                );
                if let Some(ref p) = f.local_path {
                    println!("    Path:     {p}");
                }
                if let Some(ref sha) = f.file_sha256 {
                    println!("    SHA-256:  {sha}");
                }
                println!(
                    "    License:  {}",
                    f.license.as_deref().unwrap_or("Unknown / Unverified")
                );
                println!(
                    "    Turkish:  core_complete={} punctuation_complete={} missing_tr={:?}",
                    f.coverage.turkish_core_complete,
                    f.coverage.turkish_punctuation_complete,
                    f.coverage.missing_turkish_chars
                );
            }
            ExitCode::SUCCESS
        }
        FontsCommands::Check {
            font,
            language,
            text,
            fonts_dir,
            include_system,
            json,
        } => {
            #[derive(Serialize)]
            struct FontCheckPayload {
                font: String,
                language: String,
                found: bool,
                turkish_core_complete: bool,
                turkish_punctuation_complete: bool,
                missing_turkish_chars: Vec<char>,
                missing_symbol_chars: Vec<char>,
                missing_text_chars: Vec<char>,
                passed: bool,
            }

            let mgr = match FontManager::initialize(fonts_dir.as_deref(), include_system) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let matches = mgr.inspect_family(&font);
            let Some(first) = matches.first() else {
                let payload = FontCheckPayload {
                    font: font.clone(),
                    language,
                    found: false,
                    turkish_core_complete: false,
                    turkish_punctuation_complete: false,
                    missing_turkish_chars: Vec::new(),
                    missing_symbol_chars: Vec::new(),
                    missing_text_chars: Vec::new(),
                    passed: false,
                };
                if json {
                    let _ = print_json(&payload);
                } else {
                    eprintln!("Font `{font}` not found.");
                }
                return ExitCode::FAILURE;
            };
            let missing_text = text
                .as_deref()
                .map_or_else(Vec::new, |t| mgr.missing_chars_for_family(&first.family, t));
            let passed = first.coverage.turkish_core_complete && missing_text.is_empty();
            let payload = FontCheckPayload {
                font: first.family.clone(),
                language,
                found: true,
                turkish_core_complete: first.coverage.turkish_core_complete,
                turkish_punctuation_complete: first.coverage.turkish_punctuation_complete,
                missing_turkish_chars: first.coverage.missing_turkish_chars.clone(),
                missing_symbol_chars: first.coverage.missing_symbol_chars.clone(),
                missing_text_chars: missing_text,
                passed,
            };
            if json {
                let code = print_json(&payload);
                return if passed { code } else { ExitCode::FAILURE };
            }
            println!(
                "Font Coverage Check: {} ({}) => {}",
                payload.font,
                payload.language,
                if payload.passed { "PASS" } else { "FAIL" }
            );
            println!(
                "  Turkish core complete:        {}",
                payload.turkish_core_complete
            );
            println!(
                "  Turkish punctuation complete: {}",
                payload.turkish_punctuation_complete
            );
            if !payload.missing_turkish_chars.is_empty() {
                println!(
                    "  Missing Turkish chars:        {:?}",
                    payload.missing_turkish_chars
                );
            }
            if !payload.missing_text_chars.is_empty() {
                println!(
                    "  Missing sample text chars:    {:?}",
                    payload.missing_text_chars
                );
            }
            if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        FontsCommands::Import {
            input,
            target_dir,
            overwrite: _overwrite,
            json,
        } => match FontManager::import_font_file(&input, target_dir.as_deref()) {
            Ok(desc) => {
                if json {
                    return print_json(&desc);
                }
                println!("Imported font `{}` successfully.", desc.family);
                if let Some(ref p) = desc.local_path {
                    println!("  Stored at:   {p}");
                }
                if let Some(ref sha) = desc.file_sha256 {
                    println!("  SHA-256:     {sha}");
                }
                println!("  Turkish OK:  {}", desc.coverage.turkish_core_complete);
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("Error: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

pub fn handle_typeset_command(args: TypesetArgs) -> ExitCode {
    let mut cfg = TypesettingConfig {
        layout_mode: args.layout.into(),
        default_style: TextStyle::for_preset(args.style.into()),
        auto_style_heuristics: !args.no_auto_style,
        custom_fonts_dir: args.fonts_dir.clone(),
        include_system_fonts: args.include_system_fonts,
        debug_outputs: args.debug,
        overwrite_outputs: args.overwrite,
        ..TypesettingConfig::default()
    };
    cfg.font_size_policy.min_font_size_px = args.min_font_size;
    cfg.font_size_policy.max_font_size_px = args.max_font_size;
    if let Some(ref fam) = args.font {
        cfg.default_style.font_family = Some(fam.clone());
    }

    let original = match decode_image_file(&args.input, &ImageLimits::default()) {
        Ok(decoded) => decoded.buffer,
        Err(err) => {
            eprintln!(
                "Error: failed to decode original image `{}`: {err}",
                args.input.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let source_sha = sha256_file_hex(&args.input).ok();

    let detections: DetectionTsInput = match load_json_file(&args.detections) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("Error: failed to load detections JSON: {err}");
            return ExitCode::FAILURE;
        }
    };
    let translation: TranslationTsInput = match load_json_file(&args.translation) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("Error: failed to load translation JSON: {err}");
            return ExitCode::FAILURE;
        }
    };
    let cleaning: CleanerTsInput = match load_json_file(&args.cleaning) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("Error: failed to load cleaning JSON: {err}");
            return ExitCode::FAILURE;
        }
    };
    let cleaning_dir = args.cleaning.parent();

    let mut engine = match TypesettingEngine::new(cfg) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("Error: failed to initialize typesetting engine: {err}");
            return ExitCode::FAILURE;
        }
    };

    let out = match engine.typeset_page(
        &original,
        source_sha,
        &detections,
        &translation,
        &cleaning,
        cleaning_dir,
        None,
        Some(&args.output_dir),
    ) {
        Ok(o) => o,
        Err(err) => {
            eprintln!("Error: typesetting failed: {err}");
            return ExitCode::FAILURE;
        }
    };

    if args.json {
        return print_json(&out.result);
    }

    let s = &out.result.statistics;
    println!("RuhManga Turkish Typesetting Complete");
    println!("  Output directory:    {}", args.output_dir.display());
    println!(
        "  Image dimensions:    {}x{}",
        out.result.image.width, out.result.image.height
    );
    println!(
        "  Regions:             total={} eligible={} rendered={} review={} rolled_back={} preserved={}",
        s.total_regions,
        s.eligible_regions,
        s.rendered_layers,
        s.review_required_layers,
        s.rolled_back_regions,
        s.preserved_regions
    );
    println!(
        "  Cleaning patches:    committed={} rolled_back={}",
        out.result.committed_patches.len(),
        out.result.rolled_back_patch_ids.len()
    );
    println!(
        "  Pixel integrity:     outside_allowed_changed={} ({})",
        out.result.pixel_integrity.outside_allowed_changed_pixels,
        if out.result.pixel_integrity.integrity_passed {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!(
        "  Timings (ms):        total={:.2} layout={:.2} render={:.2} compose={:.2} io={:.2}",
        out.result.timing_ms.total_ms,
        out.result.timing_ms.layout_ms,
        out.result.timing_ms.rendering_ms,
        out.result.timing_ms.rollback_and_composition_ms,
        out.result.timing_ms.encoding_and_io_ms
    );
    ExitCode::SUCCESS
}

pub fn handle_typesetting_command(command: TypesettingCommands) -> ExitCode {
    match command {
        TypesettingCommands::Plan {
            input,
            detections,
            translation,
            cleaning,
            font,
            style,
            layout,
            fonts_dir,
            json,
        } => {
            let mut cfg = TypesettingConfig {
                layout_mode: layout.into(),
                default_style: TextStyle::for_preset(style.into()),
                custom_fonts_dir: fonts_dir,
                include_system_fonts: false,
                ..TypesettingConfig::default()
            };
            if let Some(fam) = font {
                cfg.default_style.font_family = Some(fam);
            }
            let original = match decode_image_file(&input, &ImageLimits::default()) {
                Ok(d) => d.buffer,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let det: DetectionTsInput = match load_json_file(&detections) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let tr: TranslationTsInput = match load_json_file(&translation) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let cln: CleanerTsInput = match load_json_file(&cleaning) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let mut engine = match TypesettingEngine::new(cfg) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let plan = match engine.plan_page(&original, &det, &tr, &cln, cleaning.parent()) {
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
                "Typesetting Plan ({}x{}): eligible={} preserved={}",
                plan.source_image_width,
                plan.source_image_height,
                plan.eligible_count,
                plan.preserved_count
            );
            for l in &plan.layers {
                println!(
                    "  - {} [{:?}] status={:?} font={} size={:.1}px lines={} text=\"{}\"",
                    l.layer_id,
                    l.style.preset,
                    l.status,
                    l.font.as_ref().map_or("none", |f| f.family.as_str()),
                    l.quality.font_size_px,
                    l.quality.line_count,
                    l.display_text
                );
            }
            ExitCode::SUCCESS
        }
        TypesettingCommands::RenderText {
            text,
            output,
            font,
            style,
            layout,
            font_size,
            width,
            height,
            rotation,
            color,
            stroke_color,
            stroke_width,
            shadow,
            fonts_dir,
            overwrite,
            json,
        } => {
            let mut text_style = TextStyle::for_preset(style.into());
            if let Some(fam) = font {
                text_style.font_family = Some(fam);
            }
            if let Some(rot) = rotation {
                text_style.rotation_degrees = rot;
            }
            if let Some(hex) = color {
                match parse_hex_rgb(&hex) {
                    Ok(rgb) => text_style.fill_color = Some(rgb),
                    Err(err) => {
                        eprintln!("Error: invalid --color `{hex}`: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            if let Some(hex) = stroke_color {
                match parse_hex_rgb(&hex) {
                    Ok(rgb) => {
                        text_style.stroke.enabled = true;
                        text_style.stroke.color = rgb;
                    }
                    Err(err) => {
                        eprintln!("Error: invalid --stroke-color `{hex}`: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            if let Some(sw) = stroke_width {
                text_style.stroke.enabled = sw > 0.0;
                text_style.stroke.width_px = sw;
            }
            if shadow {
                text_style.shadow.enabled = true;
            }

            let cfg = TypesettingConfig {
                custom_fonts_dir: fonts_dir,
                include_system_fonts: false,
                ..TypesettingConfig::default()
            };
            let mut engine = match TypesettingEngine::new(cfg) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let (canvas, layer) = match engine.render_standalone_text(
                &text,
                width,
                height,
                &text_style,
                layout.into(),
                font_size,
            ) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if let Some(p) = output.parent()
                && !p.as_os_str().is_empty()
                && let Err(err) = std::fs::create_dir_all(p)
            {
                eprintln!("Error: failed to create output dir: {err}");
                return ExitCode::FAILURE;
            }
            let opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Default,
            })
            .with_overwrite(overwrite);
            if let Err(err) =
                save_image_file(&canvas, &output, None, &opts, &ImageLimits::default())
            {
                eprintln!("Error: failed to save rendered PNG: {err}");
                return ExitCode::FAILURE;
            }
            if json {
                return print_json(&layer);
            }
            println!("Rendered standalone Turkish text to {}", output.display());
            println!(
                "  Font: {} ({:.1}px) | Lines: {} | Display: \"{}\"",
                layer.font.as_ref().map_or("unknown", |f| f.family.as_str()),
                layer.quality.font_size_px,
                layer.quality.line_count,
                layer.display_text
            );
            ExitCode::SUCCESS
        }
        TypesettingCommands::UpdateLayer {
            input,
            typesetting,
            layer_id,
            text,
            font,
            font_size,
            style,
            visible,
            output_dir,
            fonts_dir,
            json,
        } => {
            let prev_str = match std::fs::read_to_string(&typesetting) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: failed to read `{}`: {err}", typesetting.display());
                    return ExitCode::FAILURE;
                }
            };
            let prev = match TypesettingResult::from_json_str(&prev_str) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: invalid typesetting result JSON: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let orig = match input {
                Some(ref p) => match decode_image_file(p, &ImageLimits::default()) {
                    Ok(d) => Some(d.buffer),
                    Err(err) => {
                        eprintln!("Error: failed to decode original image: {err}");
                        return ExitCode::FAILURE;
                    }
                },
                None => None,
            };
            let cfg = TypesettingConfig {
                custom_fonts_dir: fonts_dir,
                include_system_fonts: false,
                ..prev.config.clone()
            };
            let mut engine = match TypesettingEngine::new(cfg) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let patch = LayerUpdatePatch {
                font_family: font,
                font_size_px: font_size,
                style_preset: style.map(Into::into),
                visible,
                display_text_override: text,
            };
            let prev_dir = typesetting.parent().unwrap_or_else(|| Path::new("."));
            let updated = match engine.update_single_layer(
                &prev,
                prev_dir,
                &layer_id,
                &patch,
                orig.as_ref(),
                &output_dir,
            ) {
                Ok(u) => u,
                Err(err) => {
                    eprintln!("Error: incremental layer update failed: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return print_json(&updated);
            }
            println!(
                "Updated layer `{layer_id}` incrementally in {:.2} ms -> {}",
                updated.timing_ms.total_ms,
                output_dir.display()
            );
            ExitCode::SUCCESS
        }
        TypesettingCommands::Compose {
            input,
            typesetting,
            output,
            overwrite,
            json,
        } => {
            #[derive(Serialize)]
            struct ComposePayload {
                output_path: PathBuf,
                width: u32,
                height: u32,
                outside_allowed_changed_pixels: u64,
                integrity_passed: bool,
            }

            let orig = match decode_image_file(&input, &ImageLimits::default()) {
                Ok(d) => d.buffer,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let res_str = match std::fs::read_to_string(&typesetting) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let res = match TypesettingResult::from_json_str(&res_str) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let base_dir = typesetting.parent().unwrap_or_else(|| Path::new("."));
            let (composed, allowed) =
                match TypesettingEngine::compose_from_saved_result(&orig, &res, base_dir) {
                    Ok(v) => v,
                    Err(err) => {
                        eprintln!("Error: recomposition failed: {err}");
                        return ExitCode::FAILURE;
                    }
                };
            let pi = match verify_typesetting_pixel_integrity(&orig, &composed, &allowed, None) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: pixel verification failed: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Default,
            })
            .with_overwrite(overwrite);
            if let Err(err) = save_image_file(
                &composed,
                &output,
                Some(&input),
                &opts,
                &ImageLimits::default(),
            ) {
                eprintln!("Error: failed to save composed PNG: {err}");
                return ExitCode::FAILURE;
            }
            let payload = ComposePayload {
                output_path: output.clone(),
                width: composed.width(),
                height: composed.height(),
                outside_allowed_changed_pixels: pi.outside_allowed_changed_pixels,
                integrity_passed: pi.integrity_passed,
            };
            if json {
                return print_json(&payload);
            }
            println!(
                "Composed deterministic final image {} ({}x{}) | outside_allowed_changed={} ({})",
                output.display(),
                payload.width,
                payload.height,
                payload.outside_allowed_changed_pixels,
                if payload.integrity_passed {
                    "PASS"
                } else {
                    "FAIL"
                }
            );
            ExitCode::SUCCESS
        }
        TypesettingCommands::Inspect { result, json } => {
            let res_str = match std::fs::read_to_string(&result) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let res = match TypesettingResult::from_json_str(&res_str) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return print_json(&res);
            }
            println!(
                "TypesettingResult v{} ({}x{}, fp={}...)",
                res.schema_version,
                res.image.width,
                res.image.height,
                &res.image.source_image_fingerprint
                    [..16.min(res.image.source_image_fingerprint.len())]
            );
            println!(
                "  Stats: total={} eligible={} rendered={} review={} rolled_back={} preserved={} failed={} retries={}",
                res.statistics.total_regions,
                res.statistics.eligible_regions,
                res.statistics.rendered_layers,
                res.statistics.review_required_layers,
                res.statistics.rolled_back_regions,
                res.statistics.preserved_regions,
                res.statistics.failed_regions,
                res.statistics.total_retries
            );
            println!(
                "  Patches: committed={} rolled_back={} | Pixel Integrity: outside_changed={} ({})",
                res.committed_patches.len(),
                res.rolled_back_patch_ids.len(),
                res.pixel_integrity.outside_allowed_changed_pixels,
                if res.pixel_integrity.integrity_passed {
                    "PASS"
                } else {
                    "FAIL"
                }
            );
            for l in &res.layers {
                println!(
                    "  - {} ({:?} / {:?}) font={} {:.1}px lines={} review={} text=\"{}\"",
                    l.layer_id,
                    l.status,
                    l.style.preset,
                    l.font.as_ref().map_or("none", |f| f.family.as_str()),
                    l.quality.font_size_px,
                    l.quality.line_count,
                    l.requires_review,
                    l.display_text
                );
            }
            ExitCode::SUCCESS
        }
        TypesettingCommands::Verify {
            original,
            final_image,
            typesetting,
            json,
        } => {
            let orig = match decode_image_file(&original, &ImageLimits::default()) {
                Ok(d) => d.buffer,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let fin = match decode_image_file(&final_image, &ImageLimits::default()) {
                Ok(d) => d.buffer,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let res_str = match std::fs::read_to_string(&typesetting) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let res = match TypesettingResult::from_json_str(&res_str) {
                Ok(r) => r,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let base_dir = typesetting.parent().unwrap_or_else(|| Path::new("."));
            let (_recomposed, allowed) =
                match TypesettingEngine::compose_from_saved_result(&orig, &res, base_dir) {
                    Ok(v) => v,
                    Err(err) => {
                        eprintln!("Error: failed to reconstruct allowed mask: {err}");
                        return ExitCode::FAILURE;
                    }
                };
            let pi = match verify_typesetting_pixel_integrity(&orig, &fin, &allowed, None) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                let code = print_json(&pi);
                return if pi.integrity_passed {
                    code
                } else {
                    ExitCode::FAILURE
                };
            }
            println!(
                "Typesetting Pixel Integrity Verification: {}",
                if pi.integrity_passed { "PASS" } else { "FAIL" }
            );
            println!("  Total pixels:                   {}", pi.total_pixels);
            println!(
                "  Allowed area pixels:            {}",
                pi.allowed_area_pixels
            );
            println!(
                "  Changed inside allowed:         {}",
                pi.changed_pixels_inside_allowed
            );
            println!(
                "  Changed OUTSIDE allowed:        {}",
                pi.outside_allowed_changed_pixels
            );
            println!(
                "  Protected pixels changed:       {}",
                pi.protected_pixels_changed
            );
            if pi.integrity_passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        TypesettingCommands::SelfTest { fonts_dir, json } => {
            #[derive(Serialize)]
            struct SelfTestPayload {
                passed: bool,
                runtime_independent: bool,
                bundled_turkish_fonts: usize,
                turkish_casing_ok: bool,
                dialogue_layer_pixels: u64,
                dialogue_font_used: String,
                dialogue_font_size_px: f32,
                effect_rotated_pixels: u64,
                rollback_restored_original_ok: bool,
                sibling_committed_ok: bool,
                outside_allowed_changed_pixels: u64,
                json_round_trip_ok: bool,
                total_ms: f64,
            }

            let cfg = TypesettingConfig {
                custom_fonts_dir: fonts_dir,
                include_system_fonts: false,
                ..TypesettingConfig::default()
            };
            let mut engine = match TypesettingEngine::new(cfg) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("Error: typesetting engine init failed: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match engine.run_self_test() {
                Ok(rep) => {
                    let payload = SelfTestPayload {
                        passed: true,
                        runtime_independent: true,
                        bundled_turkish_fonts: rep.bundled_turkish_fonts,
                        turkish_casing_ok: rep.turkish_casing_ok,
                        dialogue_layer_pixels: rep.dialogue_layer_pixels,
                        dialogue_font_used: rep.dialogue_font_used.clone(),
                        dialogue_font_size_px: rep.dialogue_font_size_px,
                        effect_rotated_pixels: rep.effect_rotated_pixels,
                        rollback_restored_original_ok: rep.rollback_restored_original_ok,
                        sibling_committed_ok: rep.sibling_committed_ok,
                        outside_allowed_changed_pixels: rep.outside_allowed_changed_pixels,
                        json_round_trip_ok: rep.json_round_trip_ok,
                        total_ms: rep.total_ms,
                    };
                    if json {
                        return print_json(&payload);
                    }
                    println!("RuhManga Typesetting Self-Test: PASS (pure Rust, zero AI runtime)");
                    println!(
                        "  Bundled Turkish-complete fonts: {}",
                        rep.bundled_turkish_fonts
                    );
                    println!("  Turkish casing (i->İ, ı->I):    PASS");
                    println!(
                        "  Dialogue rendered:              {} ({:.1}px, {} px area)",
                        rep.dialogue_font_used,
                        rep.dialogue_font_size_px,
                        rep.dialogue_layer_pixels
                    );
                    println!(
                        "  Effect rotated/stroked/shadow:  {} px area",
                        rep.effect_rotated_pixels
                    );
                    println!(
                        "  Transactional rollback check:   PASS (overflow restored original, sibling committed)"
                    );
                    println!(
                        "  Pixel integrity outside mask:   {} changed pixels (PASS)",
                        rep.outside_allowed_changed_pixels
                    );
                    println!("  JSON schema round-trip:         PASS");
                    println!("  Total time:                     {:.2} ms", rep.total_ms);
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("RuhManga Typesetting Self-Test: FAIL — {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn load_json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|err| format!("failed to read `{}`: {err}", path.display()))?;
    serde_json::from_str(&raw).map_err(|err| format!("failed to parse `{}`: {err}", path.display()))
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    use std::io::BufReader;
    let mut f = BufReader::new(
        File::open(path).map_err(|err| format!("open `{}` failed: {err}", path.display()))?,
    );
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)
        .map_err(|err| format!("read `{}` failed: {err}", path.display()))?;
    Ok(bytes_to_lower_hex(&sha256_bytes(&buf)))
}

/// Minimal pure-Rust FIPS 180-4 SHA-256 for CLI file fingerprinting without adding `sha2` to CLI `Cargo.toml`.
fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn parse_hex_rgb(raw: &str) -> Result<[u8; 3], String> {
    let s = raw.trim().trim_start_matches('#');
    if s.len() != 6 {
        return Err("expected 6-digit hex RGB like #121216 or FF3322".to_owned());
    }
    let r = u8::from_str_radix(&s[0..2], 16).map_err(|e| e.to_string())?;
    let g = u8::from_str_radix(&s[2..4], 16).map_err(|e| e.to_string())?;
    let b = u8::from_str_radix(&s[4..6], 16).map_err(|e| e.to_string())?;
    Ok([r, g, b])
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
