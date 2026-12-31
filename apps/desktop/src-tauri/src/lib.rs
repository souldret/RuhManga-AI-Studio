//! RuhManga AI Studio — Native Windows Desktop Application (Tauri 2 Backend).
//!
//! Connects directly to the Rust workspace (`ruhmanga-pipeline`, `ruhmanga-models`,
//! `ruhmanga-typesetting`, `ruhmanga-resources`, `ruhmanga-image`) while keeping all
//! ONNX Runtime vision inference isolated inside `ruhmanga-vision-worker.exe`.

pub mod batch_bridge;
pub mod commands;
pub mod editor_bridge;
pub mod error;
pub mod memory_bridge;
pub mod preview;
pub mod publication_bridge;
pub mod quality_bridge;
pub mod settings;
pub mod state;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::http::{Response, StatusCode, header::CONTENT_TYPE};
use tauri::{Emitter, Manager, WindowEvent};
use tracing::{error, info, warn};

use crate::state::DesktopAppState;

/// Launches the Tauri 2 native desktop application.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let app_state = match DesktopAppState::initialize_default() {
        Ok(s) => Arc::new(s),
        Err(err) => {
            error!(code = %err.code, detail = ?err.technical_details, "failed to initialize desktop backend state");
            return;
        }
    };

    let telemetry_stop = Arc::new(AtomicBool::new(false));
    let preview_for_proto = Arc::clone(&app_state.preview);
    let state_for_close = Arc::clone(&app_state);
    let stop_for_close = Arc::clone(&telemetry_stop);
    let state_for_telemetry = Arc::clone(&app_state);
    let stop_for_telemetry = Arc::clone(&telemetry_stop);

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .manage(Arc::clone(&app_state))
        .register_uri_scheme_protocol("ruhmanga-preview", move |_ctx, req| {
            let raw_path = req.uri().path();
            let preview_id = raw_path.trim_start_matches('/');
            match preview_for_proto.read_preview_png_bytes(preview_id) {
                Ok(bytes) => Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "image/png")
                    .header("Cache-Control", "no-store")
                    .body(bytes)
                    .unwrap_or_else(|_| Response::new(Vec::new())),
                Err(err) => Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .header(CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(err.message.as_bytes().to_vec())
                    .unwrap_or_else(|_| Response::new(Vec::new())),
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();

            // Lightweight bounded background telemetry publisher (stops cleanly on shutdown).
            // Polls faster (~1.2s with fresh GPU query) while an AI job/batch is actively running,
            // and drops back to the configured quiet idle cadence when no work is in flight.
            std::thread::spawn(move || {
                let mut tick = 0u64;
                while !stop_for_telemetry.load(Ordering::Relaxed) {
                    let active_work = state_for_telemetry.has_any_active_work();
                    let poll_ms = if active_work {
                        1200
                    } else {
                        state_for_telemetry
                            .get_settings()
                            .map(|s| s.telemetry_poll_interval_ms)
                            .unwrap_or(2000)
                            .clamp(1000, 30_000)
                    };
                    if active_work {
                        let _ = state_for_telemetry.telemetry_sample(true);
                    }
                    let refresh_worker = active_work || tick.is_multiple_of(2);
                    if let Ok(snap) = state_for_telemetry.resource_status() {
                        let _ = handle.emit("telemetry://update", &snap);
                    }
                    if refresh_worker && let Ok(ws) = state_for_telemetry.worker_status() {
                        let _ = handle.emit("worker://status", &ws);
                    }
                    tick = tick.saturating_add(1);
                    let step = Duration::from_millis(200);
                    let mut slept = 0u64;
                    while slept < poll_ms && !stop_for_telemetry.load(Ordering::Relaxed) {
                        std::thread::sleep(step);
                        slept = slept.saturating_add(200);
                    }
                }
            });

            info!("RuhManga AI Studio desktop window initialized");
            Ok(())
        })
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if state_for_close.has_any_active_work() {
                    // Prevent abrupt termination while an AI translation job or batch is running;
                    // prompt the user via React ShutdownModal!
                    api.prevent_close();
                    let _ = window.emit(
                        "app://close-requested",
                        serde_json::json!({
                            "active_job_id": state_for_close.active_job_id(),
                            "active_batch_id": state_for_close.active_batch_id(),
                        }),
                    );
                } else {
                    stop_for_close.store(true, Ordering::SeqCst);
                    if let Err(err) = state_for_close.shutdown_application() {
                        warn!(detail = ?err.technical_details, "non-fatal shutdown warning");
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_info,
            commands::get_startup_args,
            commands::get_startup_status,
            commands::test_gpu_acceleration,
            commands::get_app_paths,
            commands::get_capabilities,
            commands::import_input_images,
            commands::get_image_metadata,
            commands::get_image_preview,
            commands::save_job_output,
            commands::reveal_job_output,
            commands::preflight_job,
            commands::create_and_start_job,
            commands::get_job,
            commands::list_jobs,
            commands::request_job_pause,
            commands::request_job_cancel,
            commands::resume_job,
            commands::retry_job,
            commands::get_job_result,
            commands::get_job_artifacts,
            commands::remove_job,
            commands::get_jobs_storage_summary,
            commands::plan_bulk_job_delete,
            commands::execute_bulk_job_delete,
            commands::list_models,
            commands::get_model_info,
            commands::download_model,
            commands::cancel_model_download,
            commands::plan_model_install,
            commands::start_model_install_queue,
            commands::cancel_all_model_downloads,
            commands::verify_model,
            commands::remove_model,
            commands::get_model_storage_usage,
            commands::get_storage_report,
            commands::clear_unreferenced_preview_cache,
            commands::clear_pipeline_stage_cache,
            commands::list_fonts,
            commands::inspect_font,
            commands::import_font,
            commands::check_font_coverage,
            commands::render_font_preview,
            commands::get_hardware_info,
            commands::get_resource_status,
            commands::get_worker_status,
            commands::get_runtime_status,
            commands::get_diagnostics,
            commands::export_diagnostics_report,
            commands::get_settings,
            commands::validate_settings,
            commands::update_settings,
            commands::reset_settings,
            commands::get_effective_pipeline_config,
            commands::has_active_job,
            commands::pause_and_shutdown_application,
            commands::shutdown_application,
            commands::open_editor_document,
            commands::open_editor_image,
            commands::get_editor_snapshot,
            commands::get_editor_history,
            commands::apply_editor_command,
            commands::undo_editor_command,
            commands::redo_editor_command,
            commands::save_editor_document,
            commands::compose_editor_preview,
            commands::compose_editor_tile,
            commands::render_editor_mask_overlay,
            commands::get_editor_asset_preview,
            commands::validate_editor_document,
            commands::export_editor_document,
            commands::request_region_ocr,
            commands::request_region_translation,
            commands::request_region_cleaning,
            memory_bridge::create_series,
            memory_bridge::update_series,
            memory_bridge::update_series_settings,
            memory_bridge::list_series,
            memory_bridge::get_series,
            memory_bridge::archive_series,
            memory_bridge::restore_series,
            memory_bridge::create_chapter,
            memory_bridge::update_chapter,
            memory_bridge::list_chapters,
            memory_bridge::assign_job_to_page,
            memory_bridge::get_chapter_pages,
            memory_bridge::list_characters,
            memory_bridge::create_character,
            memory_bridge::update_character,
            memory_bridge::add_character_alias,
            memory_bridge::add_character_relationship,
            memory_bridge::list_glossary_entries,
            memory_bridge::create_glossary_entry,
            memory_bridge::update_glossary_entry,
            memory_bridge::list_glossary_revisions,
            memory_bridge::preview_glossary_import,
            memory_bridge::import_glossary,
            memory_bridge::export_glossary,
            memory_bridge::search_translation_memory,
            memory_bridge::save_approved_translation,
            memory_bridge::update_translation_memory,
            memory_bridge::list_chapter_summaries,
            memory_bridge::save_chapter_summary,
            memory_bridge::list_story_facts,
            memory_bridge::create_story_fact,
            memory_bridge::list_memory_candidates,
            memory_bridge::propose_memory_candidate,
            memory_bridge::approve_memory_candidate,
            memory_bridge::reject_memory_candidate,
            memory_bridge::list_memory_conflicts,
            memory_bridge::resolve_memory_conflict,
            memory_bridge::retrieve_context_snapshot,
            memory_bridge::inspect_context_snapshot,
            memory_bridge::list_context_snapshots,
            memory_bridge::validate_series_consistency,
            memory_bridge::export_series_memory,
            memory_bridge::import_series_memory,
            memory_bridge::get_database_status,
            memory_bridge::verify_database_integrity,
            memory_bridge::create_database_backup,
            memory_bridge::list_database_backups,
            memory_bridge::verify_database_backup,
            memory_bridge::restore_database_backup,
            batch_bridge::scan_import_sources,
            batch_bridge::get_import_plan,
            batch_bridge::update_import_order,
            batch_bridge::validate_import_plan,
            batch_bridge::commit_import_plan,
            batch_bridge::cancel_import,
            batch_bridge::create_batch,
            batch_bridge::get_batch,
            batch_bridge::list_batches,
            batch_bridge::list_interrupted_batches,
            batch_bridge::update_batch_config,
            batch_bridge::start_batch,
            batch_bridge::pause_batch,
            batch_bridge::resume_batch,
            batch_bridge::cancel_batch,
            batch_bridge::list_batch_chapters,
            batch_bridge::list_chapter_pages,
            batch_bridge::reorder_queue_item,
            batch_bridge::update_queue_priority,
            batch_bridge::pause_chapter,
            batch_bridge::resume_chapter,
            batch_bridge::cancel_chapter,
            batch_bridge::retry_chapter,
            batch_bridge::retry_failed_batch_pages,
            batch_bridge::retry_page,
            batch_bridge::cancel_page,
            batch_bridge::get_page_processing_status,
            batch_bridge::get_batch_page_thumbnail,
            batch_bridge::open_page_editor,
            batch_bridge::release_page_editor_lock,
            batch_bridge::sync_batch_page_editor_save,
            batch_bridge::get_chapter_editor_navigation,
            batch_bridge::get_batch_progress,
            batch_bridge::get_batch_statistics,
            batch_bridge::get_batch_review_items,
            batch_bridge::acknowledge_batch_page_review,
            batch_bridge::validate_chapter_output,
            batch_bridge::plan_chapter_export,
            batch_bridge::export_chapter,
            batch_bridge::export_batch,
            batch_bridge::cancel_export,
            batch_bridge::get_export_result,
            batch_bridge::list_export_results,
            publication_bridge::list_publication_profiles,
            publication_bridge::create_publication_profile,
            publication_bridge::update_publication_profile,
            publication_bridge::duplicate_publication_profile,
            publication_bridge::list_publication_templates,
            publication_bridge::save_publication_template,
            publication_bridge::get_series_publication_settings,
            publication_bridge::save_series_publication_settings,
            publication_bridge::list_branding_assets,
            publication_bridge::import_branding_asset,
            publication_bridge::inspect_branding_asset,
            publication_bridge::remove_branding_asset,
            publication_bridge::create_publication_plan,
            publication_bridge::get_publication_plan,
            publication_bridge::update_publication_plan,
            publication_bridge::validate_publication_plan,
            publication_bridge::render_publication_preview,
            publication_bridge::prepare_publication,
            publication_bridge::prepare_batch_publication,
            publication_bridge::cancel_publication,
            publication_bridge::resume_publication,
            publication_bridge::get_publication_status,
            publication_bridge::export_publication_folder,
            publication_bridge::export_publication_zip,
            publication_bridge::verify_publication_package,
            publication_bridge::list_publication_history,
            publication_bridge::get_website_integration_status,
            publication_bridge::reveal_publication_output,
            quality_bridge::get_quality_profiles,
            quality_bridge::get_semantic_evaluator_status,
            quality_bridge::validate_quality_config,
            quality_bridge::start_quality_check,
            quality_bridge::cancel_quality_check,
            quality_bridge::pause_quality_check,
            quality_bridge::resume_quality_check,
            quality_bridge::get_quality_run,
            quality_bridge::get_quality_report,
            quality_bridge::list_quality_issues,
            quality_bridge::get_quality_issue,
            quality_bridge::get_quality_evidence,
            quality_bridge::create_correction_candidate,
            quality_bridge::accept_correction_candidate,
            quality_bridge::reject_correction_candidate,
            quality_bridge::apply_safe_corrections,
            quality_bridge::mark_issue_reviewed,
            quality_bridge::mark_issue_false_positive,
            quality_bridge::recheck_quality_issue,
            quality_bridge::get_page_quality_status,
            quality_bridge::get_chapter_quality_status,
            quality_bridge::get_publication_quality_gate,
            quality_bridge::export_quality_report,
        ]);

    if let Err(err) = builder.run(tauri::generate_context!()) {
        error!(error = %err, "Tauri desktop runtime exited with error");
    }
    telemetry_stop.store(true, Ordering::SeqCst);
    let _ = app_state.shutdown_application();
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StartupCliArgs {
    pub screen: Option<&'static str>,
    pub open_image: Option<String>,
    pub open_job: Option<String>,
    pub open_editor_job: Option<String>,
    pub open_series: Option<String>,
    pub open_batch: Option<String>,
    pub open_batch_wizard: bool,
    pub batch_tab: Option<&'static str>,
    pub series_tab: Option<&'static str>,
    pub editor_tab: Option<&'static str>,
    pub editor_tool: Option<&'static str>,
    pub show_mask: bool,
    pub compare_mode: Option<&'static str>,
    pub start_job: bool,
}

pub fn parse_startup_cli_args() -> StartupCliArgs {
    let mut cfg = StartupCliArgs {
        screen: None,
        open_image: None,
        open_job: None,
        open_editor_job: None,
        open_series: None,
        open_batch: None,
        open_batch_wizard: false,
        batch_tab: None,
        series_tab: None,
        editor_tab: None,
        editor_tool: None,
        show_mask: false,
        compare_mode: None,
        start_job: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--screen" => {
                if let Some(val) = args.next() {
                    cfg.screen = match val.as_str() {
                        "overview" => Some("overview"),
                        "studio" => Some("studio"),
                        "editor" => Some("editor"),
                        "batch" => Some("batch"),
                        "publication" => Some("publication"),
                        "quality" => Some("quality"),
                        "series" => Some("series"),
                        "history" => Some("history"),
                        "models" => Some("models"),
                        "fonts" => Some("fonts"),
                        "performance" => Some("performance"),
                        "settings" => Some("settings"),
                        "diagnostics" => Some("diagnostics"),
                        _ => None,
                    };
                }
            }
            "--open-series" => {
                cfg.open_series = args.next();
                if cfg.screen.is_none() {
                    cfg.screen = Some("series");
                }
            }
            "--open-batch" => {
                cfg.open_batch = args.next();
                if cfg.screen.is_none() {
                    cfg.screen = Some("batch");
                }
            }
            "--open-batch-wizard" => {
                cfg.open_batch_wizard = true;
                if cfg.screen.is_none() {
                    cfg.screen = Some("batch");
                }
            }
            "--batch-tab" => {
                if let Some(val) = args.next() {
                    cfg.batch_tab = match val.as_str() {
                        "queue" => Some("queue"),
                        "review" => Some("review"),
                        "export" => Some("export"),
                        "config" => Some("config"),
                        _ => None,
                    };
                }
            }
            "--series-tab" => {
                if let Some(val) = args.next() {
                    cfg.series_tab = match val.as_str() {
                        "overview" => Some("overview"),
                        "chapters" => Some("chapters"),
                        "characters" => Some("characters"),
                        "glossary" => Some("glossary"),
                        "tm" => Some("tm"),
                        "story" => Some("story"),
                        "suggestions" => Some("suggestions"),
                        "settings" => Some("settings"),
                        "backup" => Some("backup"),
                        "context" => Some("context"),
                        _ => None,
                    };
                }
            }
            "--open-image" => {
                cfg.open_image = args.next();
            }
            "--open-job" => {
                cfg.open_job = args.next();
            }
            "--open-editor-job" => {
                cfg.open_editor_job = args.next();
                if cfg.screen.is_none() {
                    cfg.screen = Some("editor");
                }
            }
            "--editor-tab" => {
                if let Some(val) = args.next() {
                    cfg.editor_tab = match val.as_str() {
                        "region" => Some("region"),
                        "translation" => Some("translation"),
                        "text" => Some("text"),
                        "mask" => Some("mask"),
                        "layers" => Some("layers"),
                        "review" => Some("review"),
                        _ => None,
                    };
                }
            }
            "--editor-tool" => {
                if let Some(val) = args.next() {
                    cfg.editor_tool = match val.as_str() {
                        "select" => Some("select"),
                        "pan" => Some("pan"),
                        "text" => Some("text"),
                        "brush" => Some("brush"),
                        "eraser" => Some("eraser"),
                        "protect" => Some("protect"),
                        "rect_select" => Some("rect_select"),
                        "polygon_select" => Some("polygon_select"),
                        "clone" => Some("clone"),
                        "add_region" => Some("add_region"),
                        _ => None,
                    };
                }
            }
            "--show-mask" => {
                cfg.show_mask = true;
            }
            "--compare-mode" => {
                if let Some(val) = args.next() {
                    cfg.compare_mode = match val.as_str() {
                        "original" => Some("original"),
                        "translated" => Some("translated"),
                        "side_by_side" => Some("side_by_side"),
                        "slider" => Some("slider"),
                        _ => None,
                    };
                }
            }
            "--start-job" => {
                cfg.start_job = true;
            }
            _ => {}
        }
    }
    cfg
}
