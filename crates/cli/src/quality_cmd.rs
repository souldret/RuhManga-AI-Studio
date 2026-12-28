//! CLI handlers for `ruhmanga quality` (Phase AP).
//!
//! Supported commands:
//! - `ruhmanga quality profiles [--json]`
//! - `ruhmanga quality check (--job <ID> | --chapter <ID> | --publication <ID>) [--profile fast|balanced|deep] [--json]`
//! - `ruhmanga quality issues [--chapter <ID>] [--job <ID>] [--severity critical|major|minor|information] [--json]`
//! - `ruhmanga quality recheck --issue <ISSUE_ID> [--json]`
//! - `ruhmanga quality report (--chapter <ID> | --report <ID>) --output <PATH> [--format json|csv|html] [--overwrite] [--json]`
//! - `ruhmanga quality verify-gate --chapter <ID> [--json]` (exit codes: 0=Ready, 2=ReviewRequired, 3=Incomplete, 4=Blocked)
//! - `ruhmanga quality self-test [--json]`

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Subcommand, ValueEnum};
use ruhmanga_core::APP_VERSION;
use ruhmanga_editor::EditorService;
use ruhmanga_memory::MemoryService;
use ruhmanga_pipeline::PipelineWorkspacePaths;
use ruhmanga_publication::{PublicationService, PublicationWorkspacePaths};
use ruhmanga_quality::{
    IssueQueryFilter, QualityCheckRequest, QualityConfig, QualityProfileId, QualityScopeKind,
    QualityService, QualitySeverity, QualityWorkspacePaths, ReportExportFormat,
    ReportExportOptions,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliQualityProfile {
    Fast,
    Balanced,
    Deep,
}

impl From<CliQualityProfile> for QualityProfileId {
    fn from(v: CliQualityProfile) -> Self {
        match v {
            CliQualityProfile::Fast => Self::Fast,
            CliQualityProfile::Balanced => Self::Balanced,
            CliQualityProfile::Deep => Self::Deep,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliQualitySeverity {
    Critical,
    Major,
    Minor,
    Information,
}

impl From<CliQualitySeverity> for QualitySeverity {
    fn from(v: CliQualitySeverity) -> Self {
        match v {
            CliQualitySeverity::Critical => Self::Critical,
            CliQualitySeverity::Major => Self::Major,
            CliQualitySeverity::Minor => Self::Minor,
            CliQualitySeverity::Information => Self::Information,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliQualityReportFormat {
    Json,
    Csv,
    Html,
}

impl From<CliQualityReportFormat> for ReportExportFormat {
    fn from(v: CliQualityReportFormat) -> Self {
        match v {
            CliQualityReportFormat::Json => Self::Json,
            CliQualityReportFormat::Csv => Self::Csv,
            CliQualityReportFormat::Html => Self::Html,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum QualityCommands {
    /// List available quality assurance profiles (Hızlı, Dengeli, Derin).
    Profiles {
        /// Emit machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Run a real quality check on a job, batch chapter, or publication record.
    Check {
        /// Standalone pipeline job ID (`job-...`).
        #[arg(long)]
        job: Option<String>,
        /// Batch chapter ID (`bch-...`).
        #[arg(long)]
        chapter: Option<String>,
        /// Publication record ID (`pub-...`).
        #[arg(long)]
        publication: Option<String>,
        /// Optional series ID for Task 014 glossary/character consistency verification.
        #[arg(long)]
        series: Option<String>,
        /// Quality profile (`fast`, `balanced`, `deep`).
        #[arg(long, value_enum, default_value_t = CliQualityProfile::Balanced)]
        profile: CliQualityProfile,
        /// Emit machine-readable JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Query persisted quality issues with severity and scope filters.
    Issues {
        #[arg(long)]
        chapter: Option<String>,
        #[arg(long)]
        job: Option<String>,
        #[arg(long)]
        publication: Option<String>,
        #[arg(long, value_enum)]
        severity: Option<CliQualitySeverity>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Incrementally recheck a single quality issue and mark resolved if fixed.
    Recheck {
        #[arg(long)]
        issue: String,
        #[arg(long)]
        json: bool,
    },
    /// Export a quality report to JSON, formula-safe CSV, or escaped local HTML.
    Report {
        #[arg(long)]
        chapter: Option<String>,
        #[arg(long)]
        report: Option<String>,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long, value_enum)]
        format: Option<CliQualityReportFormat>,
        #[arg(long)]
        overwrite: bool,
        #[arg(long)]
        json: bool,
    },
    /// Evaluate the mandatory Publication Quality Gate for a chapter (exit: 0=Ready, 2=Review, 3=Incomplete, 4=Blocked).
    VerifyGate {
        #[arg(long)]
        chapter: String,
        #[arg(long)]
        json: bool,
    },
    /// Run offline deterministic + visual self-tests for the quality assurance engine.
    SelfTest {
        #[arg(long)]
        json: bool,
    },
}

fn open_quality_service(models_dir: Option<PathBuf>) -> Result<QualityService, String> {
    let mem = MemoryService::open_default(APP_VERSION)
        .map_err(|e| format!("failed to open memory storage: {e}"))?;
    let mem_arc = Arc::new(mem);
    let db = Arc::clone(mem_arc.database());
    let pipeline_paths = PipelineWorkspacePaths::discover_default();
    let root = pipeline_paths
        .jobs_dir
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let editor = Arc::new(EditorService::new(pipeline_paths.jobs_dir.clone()));
    let pub_paths =
        PublicationWorkspacePaths::under_root(&root, Some(pipeline_paths.jobs_dir.clone()));
    let publication = PublicationService::new(Arc::clone(&db), pub_paths)
        .ok()
        .map(Arc::new);
    let q_paths = QualityWorkspacePaths::under_root(&root, pipeline_paths.jobs_dir);
    QualityService::new(db, mem_arc, editor, publication, q_paths, models_dir)
        .map_err(|e| format!("failed to initialize quality service: {e}"))
}

pub fn handle_quality_command(command: QualityCommands, models_dir: Option<PathBuf>) -> ExitCode {
    let svc = match open_quality_service(models_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        QualityCommands::Profiles { json } => {
            let profiles = svc.list_profiles();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&profiles).unwrap_or_else(|_| "[]".to_owned())
                );
            } else {
                for p in profiles {
                    println!(
                        "{:<10} | {} — {}",
                        p.profile_id.as_str(),
                        p.display_name_tr,
                        p.description_tr
                    );
                }
            }
            ExitCode::SUCCESS
        }
        QualityCommands::Check {
            job,
            chapter,
            publication,
            series,
            profile,
            json,
        } => {
            let scope_kind = if publication.is_some() {
                QualityScopeKind::Publication
            } else if chapter.is_some() {
                QualityScopeKind::Chapter
            } else if job.is_some() {
                QualityScopeKind::Page
            } else {
                eprintln!("error: specify one of --job, --chapter, or --publication");
                return ExitCode::FAILURE;
            };
            let req = QualityCheckRequest {
                scope_kind,
                series_id: series,
                chapter_id: chapter.clone(),
                batch_chapter_id: chapter,
                page_id: None,
                job_id: job,
                document_id: None,
                publication_id: publication,
                region_id: None,
                config: QualityConfig::for_profile(profile.into()),
                changed_scopes: Vec::new(),
            };
            match svc.run_quality_check(req, None, None) {
                Ok(rep) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&rep).unwrap_or_else(|_| "{}".to_owned())
                        );
                    } else {
                        println!(
                            "Quality Report: {} | profile={} | gate={} | pages={} | regions={}",
                            rep.report_id,
                            rep.profile.as_str(),
                            rep.gate.status.as_str(),
                            rep.page_count,
                            rep.region_count
                        );
                        println!(
                            "Issues: critical={} major={} minor={} info={} | checks_unavailable={}",
                            rep.critical_issues,
                            rep.major_issues,
                            rep.minor_issues,
                            rep.info_issues,
                            rep.checks_unavailable
                        );
                    }
                    ExitCode::from(rep.gate.status.cli_exit_code())
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        QualityCommands::Issues {
            chapter,
            job,
            publication,
            severity,
            limit,
            json,
        } => {
            let filter = IssueQueryFilter {
                batch_chapter_id: chapter,
                job_id: job,
                publication_id: publication,
                severity: severity.map(Into::into),
                limit: Some(limit),
                ..Default::default()
            };
            match svc.list_issues(&filter) {
                Ok(page) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&page).unwrap_or_else(|_| "{}".to_owned())
                        );
                    } else {
                        println!("Total matching issues: {}", page.total_count);
                        for iss in page.items {
                            println!(
                                "{} [{}|{}|{}] {} — {}",
                                iss.issue_id.as_str(),
                                iss.severity.as_str(),
                                iss.evidence_kind.as_str(),
                                iss.status.as_str(),
                                iss.rule_id,
                                iss.explanation
                            );
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        QualityCommands::Recheck { issue, json } => match svc.recheck_issue(&issue) {
            Ok(updated) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&updated).unwrap_or_else(|_| "{}".to_owned())
                    );
                } else {
                    println!(
                        "Rechecked {} => status={}",
                        updated.issue_id.as_str(),
                        updated.status.as_str()
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        QualityCommands::Report {
            chapter,
            report,
            output,
            format,
            overwrite,
            json,
        } => {
            let resolved_id = if let Some(rid) = report {
                rid
            } else if let Some(ch) = chapter {
                match svc.get_latest_chapter_report(&ch) {
                    Ok(Some(rep)) => rep.report_id,
                    Ok(None) => {
                        eprintln!("error: no quality report found for chapter `{ch}`");
                        return ExitCode::FAILURE;
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                eprintln!("error: specify --chapter or --report");
                return ExitCode::FAILURE;
            };

            let inferred_fmt = format.map(Into::into).unwrap_or_else(|| {
                match output
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("json")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "csv" => ReportExportFormat::Csv,
                    "html" | "htm" => ReportExportFormat::Html,
                    _ => ReportExportFormat::Json,
                }
            });
            let opts = ReportExportOptions {
                format: inferred_fmt,
                include_dialogue_snippets: false,
                overwrite,
            };
            match svc.export_report(&resolved_id, &output, &opts) {
                Ok(bytes) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "report_id": resolved_id,
                                "output": output,
                                "bytes_written": bytes
                            })
                        );
                    } else {
                        println!(
                            "Exported quality report `{resolved_id}` to `{}` ({bytes} bytes).",
                            output.display()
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
        QualityCommands::VerifyGate { chapter, json } => {
            match svc.get_publication_quality_gate(&chapter) {
                Ok(gate) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&gate).unwrap_or_else(|_| "{}".to_owned())
                        );
                    } else {
                        println!(
                            "Gate [{}]: {} (local_export_allowed={}, auto_live_upload={})",
                            gate.status.as_str(),
                            gate.summary_tr,
                            gate.local_export_allowed,
                            gate.auto_live_upload_authorized
                        );
                    }
                    ExitCode::from(gate.status.cli_exit_code())
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        QualityCommands::SelfTest { json } => match svc.run_self_test() {
            Ok(rep) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&rep).unwrap_or_else(|_| "{}".to_owned())
                    );
                } else {
                    for c in &rep.checks {
                        println!(
                            "[{}] {} — {}",
                            if c.passed { "PASS" } else { "FAIL" },
                            c.name,
                            c.detail
                        );
                    }
                    println!(
                        "Quality self-test: {}",
                        if rep.all_passed { "PASS" } else { "FAIL" }
                    );
                }
                if rep.all_passed {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
    }
}
