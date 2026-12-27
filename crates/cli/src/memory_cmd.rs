//! CLI handlers for `ruhmanga series`, `ruhmanga glossary`, `ruhmanga memory`, and `ruhmanga database` (Task 014).

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use ruhmanga_core::APP_VERSION;
use ruhmanga_memory::{
    ApprovalStatus, CreateGlossaryInput, CreateSeriesInput, GlossaryCategory, GlossaryImportPolicy,
    GlossaryScope, MemoryService,
};

#[derive(Debug, Subcommand)]
pub enum SeriesCommands {
    /// List persisted manga/manhwa series from the local SQLite database.
    List {
        #[arg(long)]
        include_archived: bool,
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Create a new series record in local SQLite storage.
    Create {
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        original_title: String,
        #[arg(long, default_value = "auto")]
        language: String,
        #[arg(long, default_value = "general")]
        profile: String,
        #[arg(long, default_value = "")]
        genre: String,
        #[arg(long)]
        json: bool,
    },
    /// Inspect a series, its settings, chapters, and live statistics.
    Inspect {
        #[arg(long)]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Archive a series (soft-delete; never deletes original manga images).
    Archive {
        #[arg(long)]
        id: String,
    },
    /// Restore an archived series back to active status.
    Restore {
        #[arg(long)]
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum GlossaryCommands {
    /// List series or global glossary entries.
    List {
        #[arg(long)]
        series: Option<String>,
        #[arg(long)]
        include_global: bool,
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        locked_only: bool,
        #[arg(long)]
        json: bool,
    },
    /// Add a new approved or locked glossary entry.
    Add {
        #[arg(long)]
        series: Option<String>,
        #[arg(long)]
        source: String,
        #[arg(long)]
        target: String,
        #[arg(long, default_value = "auto")]
        language: String,
        #[arg(long, default_value = "custom")]
        category: String,
        #[arg(long)]
        locked: bool,
        #[arg(long)]
        json: bool,
    },
    /// Import glossary entries from JSON or UTF-8 CSV (transactional, locked-entry safe).
    Import {
        #[arg(long)]
        series: Option<String>,
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long, default_value = "skip_existing")]
        policy: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    /// Export glossary entries to JSON (Task 007 compatible) or UTF-8 CSV.
    Export {
        #[arg(long)]
        series: Option<String>,
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        #[arg(long)]
        csv: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum MemoryCommands {
    /// Search approved Translation Memory entries strictly within a series.
    Search {
        #[arg(long)]
        series: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        language: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Inspect an immutable ContextSnapshot recorded for a memory-assisted translation.
    InspectContext {
        #[arg(long)]
        snapshot: String,
        #[arg(long)]
        json: bool,
    },
    /// List recent immutable ContextSnapshots for a series.
    ListSnapshots {
        #[arg(long)]
        series: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DatabaseCommands {
    /// Display SQLite database path, schema version, journal mode, FTS5 status, and row counts.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Run PRAGMA integrity_check, PRAGMA foreign_key_check, and FTS5 consistency verification.
    Verify {
        #[arg(long)]
        json: bool,
    },
    /// Create a consistent SQLite Online Backup (safe under active WAL).
    Backup {
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,
        #[arg(long, default_value = "cli")]
        label: String,
        #[arg(long)]
        json: bool,
    },
    /// Verify and restore the database from a backup file (takes pre-restore safety backup first).
    Restore {
        #[arg(long, value_name = "PATH")]
        input: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

pub fn handle_series_command(cmd: SeriesCommands) -> ExitCode {
    let svc = match MemoryService::open_default(APP_VERSION) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to open series database: {e}");
            return ExitCode::FAILURE;
        }
    };
    match cmd {
        SeriesCommands::List {
            include_archived,
            query,
            json,
        } => match svc.list_series(include_archived, query.as_deref()) {
            Ok(list) => {
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&list) {
                        println!("{s}");
                    }
                } else if list.is_empty() {
                    println!("No series found.");
                } else {
                    for item in list {
                        println!(
                            "{} | {} ({}) | chapters={} chars={} terms={}",
                            item.series.series_id,
                            item.series.turkish_title,
                            item.series.source_language,
                            item.stats.chapter_count,
                            item.stats.character_count,
                            item.stats.approved_glossary_count
                        );
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        SeriesCommands::Create {
            title,
            original_title,
            language,
            profile,
            genre,
            json,
        } => match svc.create_series(CreateSeriesInput {
            turkish_title: title,
            original_title,
            alternative_titles: Vec::new(),
            source_language: language,
            target_language: "turkish".to_owned(),
            genre,
            translation_profile: profile,
            description: String::new(),
            cover_image_path: None,
        }) {
            Ok(detail) => {
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&detail) {
                        println!("{s}");
                    }
                } else {
                    println!(
                        "Created series: {} ({})",
                        detail.series.series_id, detail.series.turkish_title
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        SeriesCommands::Inspect { id, json } => match svc.get_series(&id) {
            Ok(detail) => {
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&detail) {
                        println!("{s}");
                    }
                } else {
                    println!(
                        "Series {} — {} [lang={}, profile={}, rev={}]",
                        detail.series.series_id,
                        detail.series.turkish_title,
                        detail.series.source_language,
                        detail.series.translation_profile,
                        detail.series.memory_revision
                    );
                    println!(
                        "Stats: chapters={}, pages={}, chars={}, glossary={}, tm={}, conflicts={}",
                        detail.stats.chapter_count,
                        detail.stats.page_count,
                        detail.stats.character_count,
                        detail.stats.approved_glossary_count,
                        detail.stats.translation_memory_count,
                        detail.stats.open_conflict_count
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        SeriesCommands::Archive { id } => match svc.archive_series(&id) {
            Ok(_) => {
                println!("Archived series {id}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        SeriesCommands::Restore { id } => match svc.restore_series(&id) {
            Ok(_) => {
                println!("Restored series {id}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

pub fn handle_glossary_command(cmd: GlossaryCommands) -> ExitCode {
    let svc = match MemoryService::open_default(APP_VERSION) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to open series database: {e}");
            return ExitCode::FAILURE;
        }
    };
    match cmd {
        GlossaryCommands::List {
            series,
            include_global,
            query,
            locked_only,
            json,
        } => match svc.list_glossary_entries(
            series.as_deref(),
            include_global,
            query.as_deref(),
            None,
            locked_only,
        ) {
            Ok(entries) => {
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&entries) {
                        println!("{s}");
                    }
                } else if entries.is_empty() {
                    println!("No glossary entries found.");
                } else {
                    for e in entries {
                        println!(
                            "{} | {} => {} [scope={}, cat={}, locked={}]",
                            e.entry_id,
                            e.source_term,
                            e.approved_turkish_term,
                            e.scope.as_str(),
                            e.category.as_str(),
                            e.locked
                        );
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        GlossaryCommands::Add {
            series,
            source,
            target,
            language,
            category,
            locked,
            json,
        } => {
            let scope = if series.is_some() {
                GlossaryScope::Series
            } else {
                GlossaryScope::Global
            };
            match svc.create_glossary_entry(CreateGlossaryInput {
                scope,
                series_id: series,
                chapter_id: None,
                source_term: source,
                source_language: language,
                approved_turkish_term: target,
                alternative_translations: Vec::new(),
                category: GlossaryCategory::parse(&category),
                notes: String::new(),
                case_sensitive: false,
                locked,
                approval_status: Some(if locked {
                    ApprovalStatus::Locked
                } else {
                    ApprovalStatus::Approved
                }),
                priority: 0,
                effective_from_chapter_order: None,
                effective_to_chapter_order: None,
            }) {
                Ok(entry) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&entry) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Added glossary entry {}: {} => {}",
                            entry.entry_id, entry.source_term, entry.approved_turkish_term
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
        GlossaryCommands::Import {
            series,
            input,
            policy,
            dry_run,
            json,
        } => {
            let raw = match fs::read_to_string(&input) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: failed to read `{}`: {e}", input.display());
                    return ExitCode::FAILURE;
                }
            };
            let is_csv = input
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
            if dry_run {
                match svc.preview_glossary_import(series.as_deref(), &raw, is_csv) {
                    Ok(prev) => {
                        if json {
                            if let Ok(s) = serde_json::to_string_pretty(&prev) {
                                println!("{s}");
                            }
                        } else {
                            println!(
                                "Preview: total={}, new={}, duplicates={}, conflicts={}, locked_conflicts={}, invalid={}",
                                prev.total_rows,
                                prev.new_entries,
                                prev.duplicate_entries,
                                prev.conflicting_entries,
                                prev.locked_conflicts,
                                prev.invalid_rows.len()
                            );
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                let pol = match policy.as_str() {
                    "merge_non_conflicting" => GlossaryImportPolicy::MergeNonConflicting,
                    "review_conflicts" => GlossaryImportPolicy::ReviewConflicts,
                    "explicit_replace" => GlossaryImportPolicy::ExplicitReplace,
                    _ => GlossaryImportPolicy::SkipExisting,
                };
                match svc.import_glossary(series.as_deref(), &raw, is_csv, pol) {
                    Ok(rep) => {
                        if json {
                            if let Ok(s) = serde_json::to_string_pretty(&rep) {
                                println!("{s}");
                            }
                        } else {
                            println!(
                                "Imported glossary: inserted={}, updated={}, skipped={}, conflicts={}, locked_protected={}",
                                rep.inserted,
                                rep.updated,
                                rep.skipped,
                                rep.conflicts_created,
                                rep.locked_protected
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
        }
        GlossaryCommands::Export {
            series,
            output,
            csv,
        } => {
            let as_csv = csv
                || output
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
            match svc.export_glossary_to_file(series.as_deref(), &output, as_csv) {
                Ok(bytes) => {
                    println!("Exported glossary ({bytes} bytes) to {}", output.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

pub fn handle_memory_command(cmd: MemoryCommands) -> ExitCode {
    let svc = match MemoryService::open_default(APP_VERSION) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to open series database: {e}");
            return ExitCode::FAILURE;
        }
    };
    match cmd {
        MemoryCommands::Search {
            series,
            text,
            language,
            limit,
            json,
        } => {
            match svc.search_translation_memory(&series, Some(&text), language.as_deref(), limit) {
                Ok(rows) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&rows) {
                            println!("{s}");
                        }
                    } else if rows.is_empty() {
                        println!("No translation memory matches found.");
                    } else {
                        for r in rows {
                            println!(
                                "{} | {} => {} [status={}]",
                                r.tm_id,
                                r.source_text,
                                r.approved_translation,
                                r.approval_status.as_str()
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
        MemoryCommands::InspectContext { snapshot, json } => {
            match svc.get_context_snapshot(&snapshot) {
                Ok(snap) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&snap) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Snapshot {} | series={} | tokens={}/{} | stale={} | entries={}",
                            snap.snapshot_id,
                            snap.series_id,
                            snap.estimated_tokens_used,
                            snap.token_budget,
                            snap.stale,
                            snap.retrieved_entries.len()
                        );
                        for e in &snap.retrieved_entries {
                            println!(
                                "  - [{}] {} => {} ({})",
                                e.entity_kind, e.label, e.value, e.reason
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
        MemoryCommands::ListSnapshots {
            series,
            limit,
            json,
        } => match svc.list_context_snapshots(&series, limit) {
            Ok(snaps) => {
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&snaps) {
                        println!("{s}");
                    }
                } else {
                    for s in snaps {
                        println!(
                            "{} | entries={} | tokens={}/{} | stale={}",
                            s.snapshot_id,
                            s.retrieved_entries.len(),
                            s.estimated_tokens_used,
                            s.token_budget,
                            s.stale
                        );
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

pub fn handle_database_command(cmd: DatabaseCommands) -> ExitCode {
    let svc = match MemoryService::open_default(APP_VERSION) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to open series database: {e}");
            return ExitCode::FAILURE;
        }
    };
    match cmd {
        DatabaseCommands::Status { json } => match svc.database_status() {
            Ok(st) => {
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&st) {
                        println!("{s}");
                    }
                } else {
                    println!("Database     : {}", st.db_path.display());
                    println!("SQLite       : {}", st.sqlite_version);
                    println!(
                        "Schema       : v{} (latest v{})",
                        st.schema_version, st.latest_supported_schema_version
                    );
                    println!(
                        "Journal/FK   : {} | foreign_keys={} | fts5={}",
                        st.journal_mode, st.foreign_keys_enabled, st.fts5_available
                    );
                    println!(
                        "Records      : series={}, chapters={}, characters={}, glossary={}, tm={}, snapshots={}",
                        st.series_count,
                        st.chapter_count,
                        st.character_count,
                        st.glossary_count,
                        st.translation_memory_count,
                        st.snapshot_count
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        DatabaseCommands::Verify { json } => {
            let jobs_dir = ruhmanga_pipeline::PipelineWorkspacePaths::discover_default().jobs_dir;
            match svc.verify_database(Some(&jobs_dir)) {
                Ok(rep) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&rep) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Database Integrity: ok={} | fts_consistent={} | fk_violations={}",
                            rep.ok,
                            rep.fts_consistent,
                            rep.foreign_key_violations.len()
                        );
                    }
                    if rep.ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        DatabaseCommands::Backup {
            output,
            label,
            json,
        } => {
            let res = match output {
                Some(path) => svc.create_backup_at(&path),
                None => svc.create_backup(&label),
            };
            match res {
                Ok(meta) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&meta) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Created verified online backup ({} bytes, sha256={}) at {}",
                            meta.byte_size,
                            &meta.sha256[..16.min(meta.sha256.len())],
                            meta.backup_path.display()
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
        DatabaseCommands::Restore { input, json } => {
            let jobs_dir = ruhmanga_pipeline::PipelineWorkspacePaths::discover_default().jobs_dir;
            match svc.restore_backup(&input, Some(&jobs_dir)) {
                Ok(rep) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&rep) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Restored database from {} (schema v{}, integrity_ok={})",
                            rep.restored_from.display(),
                            rep.restored_schema_version,
                            rep.integrity.ok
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
    }
}
