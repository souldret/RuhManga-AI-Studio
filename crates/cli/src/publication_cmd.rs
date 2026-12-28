//! CLI handlers for `ruhmanga publication` (Task 016).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Subcommand, ValueEnum};
use ruhmanga_core::APP_VERSION;
use ruhmanga_pipeline::PipelineWorkspacePaths;
use ruhmanga_publication::{
    AssetType, ExportPackageFormat, PublicationExportTarget, PublicationRequest,
    PublicationService, PublicationWorkspacePaths,
};
use ruhmanga_storage::{StorageConfig, StorageDatabase};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliAssetType {
    Watermark,
    ChapterEnd,
    ChapterStart,
    Logo,
    CreditPage,
    SeasonalAsset,
    TranslatorCredits,
    EditorCredits,
    Announcement,
}

impl From<CliAssetType> for AssetType {
    fn from(v: CliAssetType) -> Self {
        match v {
            CliAssetType::Watermark => Self::Watermark,
            CliAssetType::ChapterEnd => Self::ChapterEnd,
            CliAssetType::ChapterStart => Self::ChapterStart,
            CliAssetType::Logo => Self::Logo,
            CliAssetType::CreditPage => Self::CreditPage,
            CliAssetType::SeasonalAsset => Self::SeasonalAsset,
            CliAssetType::TranslatorCredits => Self::TranslatorCredits,
            CliAssetType::EditorCredits => Self::EditorCredits,
            CliAssetType::Announcement => Self::Announcement,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliPubExportFormat {
    Folder,
    Zip,
    FolderAndZip,
}

impl From<CliPubExportFormat> for ExportPackageFormat {
    fn from(v: CliPubExportFormat) -> Self {
        match v {
            CliPubExportFormat::Folder => Self::Folder,
            CliPubExportFormat::Zip => Self::Zip,
            CliPubExportFormat::FolderAndZip => Self::FolderAndZip,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum PublicationCommands {
    /// List or inspect built-in and custom publication profiles.
    Profiles {
        #[command(subcommand)]
        command: PublicationProfileCommands,
    },
    /// Manage branding assets (watermarks, chapter-end, chapter-start, credits, seasonal).
    Assets {
        #[command(subcommand)]
        command: PublicationAssetCommands,
    },
    /// Create a dry-run publication plan for a completed batch chapter.
    Plan {
        /// Batch chapter ID (`bch-...`).
        #[arg(long)]
        chapter: String,
        /// Publication profile ID.
        #[arg(long, default_value = "ruhmanga-balanced")]
        profile: String,
        /// Optional seasonal template ID.
        #[arg(long)]
        template: Option<String>,
        /// Allow chapters with review-required pages.
        #[arg(long)]
        allow_review_required: bool,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Prepare a verified publication from translated masters (zero AI model execution).
    Prepare {
        /// Batch chapter ID (`bch-...`).
        #[arg(long)]
        chapter: String,
        /// Publication profile ID.
        #[arg(long, default_value = "ruhmanga-balanced")]
        profile: String,
        /// Optional seasonal template ID.
        #[arg(long)]
        template: Option<String>,
        /// Optional immediate local export destination directory.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Export format when `--output` is provided.
        #[arg(long, value_enum, default_value_t = CliPubExportFormat::Zip)]
        format: CliPubExportFormat,
        /// Allow overwriting existing export destination.
        #[arg(long)]
        overwrite: bool,
        /// Allow chapters with review-required pages.
        #[arg(long)]
        allow_review_required: bool,
        /// Reuse existing verified publication if fingerprint matches.
        #[arg(long)]
        reuse_existing: bool,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Export an already prepared publication as a clean Folder or verified ZIP.
    Export {
        /// Publication ID (`pub-...`).
        #[arg(long)]
        id: String,
        /// Target export format (`folder`, `zip`, `folder-and-zip`).
        #[arg(long, value_enum, default_value_t = CliPubExportFormat::Zip)]
        format: CliPubExportFormat,
        /// Destination folder or `.zip` path.
        #[arg(long)]
        output: PathBuf,
        /// Overwrite destination if it already exists.
        #[arg(long)]
        overwrite: bool,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Reopen and verify an exported publication package against its manifest.
    Verify {
        /// Publication ID (`pub-...`).
        #[arg(long)]
        id: String,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Resume an interrupted publication using persisted checkpoints.
    Resume {
        /// Publication ID (`pub-...`).
        #[arg(long)]
        id: String,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// List persistent publication history records.
    History {
        /// Optional series ID filter.
        #[arg(long)]
        series: Option<String>,
        /// Optional chapter or batch chapter ID filter.
        #[arg(long)]
        chapter: Option<String>,
        /// Maximum entries to return.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inspect honest website integration readiness for ruhmanga.net.
    Website {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run offline publication engine self-test (zero AI models loaded).
    SelfTest {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PublicationProfileCommands {
    /// List all built-in and custom publication profiles.
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PublicationAssetCommands {
    /// Import a local PNG/JPEG/WebP branding asset into the managed library.
    Import {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long = "type", value_enum)]
        asset_type: CliAssetType,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        asset_id: Option<String>,
        #[arg(long)]
        license: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List imported branding assets.
    List {
        #[arg(long = "type", value_enum)]
        asset_type: Option<CliAssetType>,
        #[arg(long)]
        json: bool,
    },
    /// Safely remove an unreferenced branding asset.
    Remove {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
}

fn open_publication_service() -> Result<PublicationService, String> {
    let storage_cfg = StorageConfig::discover_default(APP_VERSION);
    let db = Arc::new(
        StorageDatabase::open(storage_cfg).map_err(|e| format!("failed to open SQLite DB: {e}"))?,
    );
    let root = ruhmanga_storage::default_database_path()
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let jobs_dir = PipelineWorkspacePaths::discover_default().jobs_dir;
    let paths = PublicationWorkspacePaths::under_root(&root, Some(jobs_dir));
    PublicationService::new(db, paths)
        .map_err(|e| format!("failed to init PublicationService: {e}"))
}

fn emit_json<T: serde::Serialize>(val: &T) -> ExitCode {
    match serde_json::to_string_pretty(val) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error serializing output: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn handle_publication_command(command: PublicationCommands) -> ExitCode {
    let svc = match open_publication_service() {
        Ok(s) => s,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        PublicationCommands::Profiles { command } => match command {
            PublicationProfileCommands::List { json } => match svc.list_profiles() {
                Ok(list) => {
                    if json {
                        return emit_json(&list);
                    }
                    println!("Publication Profiles ({}):", list.len());
                    for p in &list {
                        println!(
                            "  - {:<24} | {:<28} | {} | rev {} | builtin={}",
                            p.profile_id,
                            p.name,
                            p.config.optimization.label(),
                            p.revision,
                            p.is_builtin
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("failed to list profiles: {e}");
                    ExitCode::FAILURE
                }
            },
        },
        PublicationCommands::Assets { command } => match command {
            PublicationAssetCommands::Import {
                input,
                asset_type,
                name,
                asset_id,
                license,
                json,
            } => match svc.import_branding_asset(
                &input,
                asset_type.into(),
                name.as_deref(),
                asset_id.as_deref(),
                license,
            ) {
                Ok(res) => {
                    if json {
                        return emit_json(&res);
                    }
                    println!(
                        "Asset {} (rev {}, duplicate={}): {}x{} {} alpha={} sha256={}",
                        res.asset.asset_id,
                        res.asset.revision,
                        res.duplicate,
                        res.asset.width,
                        res.asset.height,
                        res.asset.original_format,
                        res.asset.has_alpha,
                        &res.asset.sha256[..12]
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("failed to import branding asset: {e}");
                    ExitCode::FAILURE
                }
            },
            PublicationAssetCommands::List { asset_type, json } => {
                match svc.list_branding_assets(asset_type.map(Into::into)) {
                    Ok(list) => {
                        if json {
                            return emit_json(&list);
                        }
                        println!("Branding Assets ({}):", list.len());
                        for a in &list {
                            println!(
                                "  - {}@r{} | {:?} | {}x{} {} | alpha={} | {}",
                                a.asset_id,
                                a.revision,
                                a.asset_type,
                                a.width,
                                a.height,
                                a.original_format,
                                a.has_alpha,
                                a.display_name
                            );
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("failed to list branding assets: {e}");
                        ExitCode::FAILURE
                    }
                }
            }
            PublicationAssetCommands::Remove { id, json } => match svc.remove_branding_asset(&id) {
                Ok(usage) => {
                    if json {
                        return emit_json(&usage);
                    }
                    println!("Removed unreferenced branding asset `{id}`.");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("cannot remove branding asset `{id}`: {e}");
                    ExitCode::FAILURE
                }
            },
        },
        PublicationCommands::Plan {
            chapter,
            profile,
            template,
            allow_review_required,
            json,
        } => {
            let req = PublicationRequest {
                batch_chapter_id: chapter,
                profile_id: profile,
                template_id: template,
                allow_review_required,
                ..PublicationRequest::default()
            };
            match svc.create_publication_plan(req) {
                Ok(plan) => {
                    if json {
                        return emit_json(&plan);
                    }
                    println!(
                        "Plan {} (rev {}): chapter={} profile={} readiness={:?} source_pages={} outputs={} branding={}",
                        plan.plan_id,
                        plan.revision,
                        plan.chapter.chapter_label,
                        plan.resolved_profile.profile_id,
                        plan.readiness,
                        plan.source_page_count,
                        plan.output_image_count,
                        plan.branding_image_count
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("failed to create publication plan: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        PublicationCommands::Prepare {
            chapter,
            profile,
            template,
            output,
            format,
            overwrite,
            allow_review_required,
            reuse_existing,
            json,
        } => {
            let export = output.map(|dir| PublicationExportTarget {
                destination_dir: dir,
                format: format.into(),
                zip_filename: None,
                overwrite_existing: overwrite,
            });
            let req = PublicationRequest {
                batch_chapter_id: chapter,
                profile_id: profile,
                template_id: template,
                allow_review_required,
                reuse_existing,
                export,
                ..PublicationRequest::default()
            };
            let plan = match svc.create_publication_plan(req) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("failed to plan publication: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match svc.prepare_publication(&plan.plan_id, Some(plan.revision), None, None) {
                Ok(res) => {
                    if json {
                        return emit_json(&res);
                    }
                    println!(
                        "Publication {} [{:?}]: {} outputs ({} branding), master={}B -> final={}B in {}ms",
                        res.publication_id,
                        res.status,
                        res.output_image_count,
                        res.branding_image_count,
                        res.master_total_bytes,
                        res.final_total_bytes,
                        res.duration_ms
                    );
                    if let Some(z) = &res.output_zip {
                        println!("  ZIP: {z}");
                    }
                    if let Some(f) = &res.output_folder {
                        println!("  Folder: {f}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("publication failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        PublicationCommands::Export {
            id,
            format,
            output,
            overwrite,
            json,
        } => {
            let res = match ExportPackageFormat::from(format) {
                ExportPackageFormat::Folder => {
                    svc.export_publication_folder(&id, &output, overwrite)
                }
                ExportPackageFormat::Zip => svc.export_publication_zip(&id, &output, overwrite),
                ExportPackageFormat::FolderAndZip => {
                    let folder_dest = output.join(&id);
                    match svc.export_publication_folder(&id, &folder_dest, overwrite) {
                        Ok(_) => svc.export_publication_zip(&id, &output, overwrite),
                        Err(e) => Err(e),
                    }
                }
            };
            match res {
                Ok(r) => {
                    if json {
                        return emit_json(&r);
                    }
                    println!(
                        "Exported publication {} -> folder={:?} zip={:?}",
                        r.publication_id, r.output_folder, r.output_zip
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("export failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        PublicationCommands::Verify { id, json } => match svc.verify_publication_package(&id) {
            Ok(rep) => {
                if json {
                    return emit_json(&rep);
                }
                println!(
                    "Verify {} [{}]: verified={} entries={}/{} checksums={} formats={} dims={}",
                    rep.publication_id,
                    rep.package_kind,
                    rep.verified,
                    rep.actual_image_count,
                    rep.expected_image_count,
                    rep.checksums_match,
                    rep.formats_match,
                    rep.dimensions_match
                );
                if rep.verified {
                    ExitCode::SUCCESS
                } else {
                    for issue in &rep.issues {
                        eprintln!("  - {issue}");
                    }
                    ExitCode::FAILURE
                }
            }
            Err(e) => {
                eprintln!("verification failed: {e}");
                ExitCode::FAILURE
            }
        },
        PublicationCommands::Resume { id, json } => match svc.resume_publication(&id, None, None) {
            Ok(res) => {
                if json {
                    return emit_json(&res);
                }
                println!(
                    "Resumed publication {} [{:?}]: {} outputs, {} bytes",
                    res.publication_id, res.status, res.output_image_count, res.final_total_bytes
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("resume failed: {e}");
                ExitCode::FAILURE
            }
        },
        PublicationCommands::History {
            series,
            chapter,
            limit,
            json,
        } => match svc.list_publication_history(series.as_deref(), chapter.as_deref(), limit) {
            Ok(list) => {
                if json {
                    return emit_json(&list);
                }
                println!("Publication History ({}):", list.len());
                for h in &list {
                    println!(
                        "  - {} | {} | {} | {:?} | {} outputs | {}B -> {}B",
                        h.publication_id,
                        h.chapter_label,
                        h.profile_id,
                        h.status,
                        h.output_image_count,
                        h.master_size_bytes,
                        h.final_size_bytes
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("failed to list history: {e}");
                ExitCode::FAILURE
            }
        },
        PublicationCommands::Website { json } => match svc.website_integration_status() {
            Ok(status) => {
                if json {
                    return emit_json(&status);
                }
                println!(
                    "Website Integration ({}): {} [mode={:?}, configured={}]",
                    status.target_site, status.status_label, status.mode, status.configured
                );
                println!("  {}", status.message);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("website status error: {e}");
                ExitCode::FAILURE
            }
        },
        PublicationCommands::SelfTest { json } => match svc.run_self_test() {
            Ok(rep) => {
                if json {
                    return emit_json(&rep);
                }
                println!(
                    "Publication Self-Test: all_passed={} (ai_models_initialized={})",
                    rep.all_passed, rep.ai_models_initialized
                );
                for c in &rep.checks {
                    println!(
                        "  [{}] {} — {}",
                        if c.passed { "PASS" } else { "FAIL" },
                        c.name,
                        c.detail
                    );
                }
                if rep.all_passed {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(e) => {
                eprintln!("self-test failed: {e}");
                ExitCode::FAILURE
            }
        },
    }
}
