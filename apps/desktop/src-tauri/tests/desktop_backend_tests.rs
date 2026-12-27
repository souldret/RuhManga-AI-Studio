#![allow(clippy::expect_used)]

//! Comprehensive Rust integration tests for the `ruhmanga-desktop` Tauri backend.
//!
//! Verifies:
//! - Versioned settings validation, atomic persistence, and corruption recovery
//! - Strict security rejection of path traversal & arbitrary preview IDs
//! - Bounded preview generation for standard pages and ultra-tall webtoon images (1080x6200)
//! - Original source file immutability and export-overwrite prevention
//! - Real Turkish font preview rendering via `ruhmanga-typesetting` (Cosmic Text + Swash)
//! - Redacted diagnostics report export & zero ONNX loading inside the main desktop process
//! - Graceful shutdown coordination

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use ruhmanga_desktop_lib::error::redact_secrets;
use ruhmanga_desktop_lib::preview::{
    DEFAULT_PREVIEW_MAX_EDGE, validate_opaque_id, validate_safe_export_path,
};
use ruhmanga_desktop_lib::settings::{
    AppPathsInfo, DesktopSettings, load_settings_with_recovery, save_settings_atomically,
};
use ruhmanga_desktop_lib::state::DesktopAppState;
use ruhmanga_image::{
    ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    generate_deterministic_pattern, save_image_file,
};
use ruhmanga_pipeline::sha256_file;

fn make_temp_root(label: &str) -> PathBuf {
    let ts = ruhmanga_resources::current_unix_ms();
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_desktop_test_{label}_{}_{ts}",
        std::process::id()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn settings_validation_atomic_save_and_corruption_recovery() {
    let root = make_temp_root("settings");
    let path = root.join("settings").join("desktop-settings.json");

    // 1. Reject invalid settings cleanly.
    let bad = DesktopSettings {
        jpeg_quality: 10,
        vram_budget_ratio: 0.99,
        ..DesktopSettings::default()
    };
    let rep = bad.validate();
    assert!(!rep.valid);
    assert!(rep.errors.len() >= 2);
    assert!(save_settings_atomically(&path, &bad).is_err());

    // 2. Persist valid settings atomically and reload cleanly.
    let good = DesktopSettings {
        default_font_family: "Patrick Hand".to_owned(),
        vram_budget_ratio: 0.70,
        ..DesktopSettings::default()
    };
    save_settings_atomically(&path, &good).expect("valid settings save");
    let loaded = load_settings_with_recovery(&path);
    assert!(!loaded.recovered_from_corruption);
    assert_eq!(loaded.settings.default_font_family, "Patrick Hand");
    assert!((loaded.settings.vram_budget_ratio - 0.70).abs() < 1e-6);

    // 3. Corrupt the JSON file and verify graceful recovery + backup creation.
    fs::write(&path, "{not valid json!!!").expect("write corrupt json");
    let recovered = load_settings_with_recovery(&path);
    assert!(recovered.recovered_from_corruption);
    assert!(recovered.recovery_warning.is_some());
    assert_eq!(recovered.settings, DesktopSettings::default());
    assert!(path.with_extension("json.corrupted.bak").is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn security_rejects_path_traversal_and_source_overwrite() {
    assert!(validate_opaque_id("../secret").is_err());
    assert!(validate_opaque_id("C:\\Windows\\win.ini").is_err());
    assert!(validate_opaque_id("prv-abc/../../etc/passwd").is_err());
    assert!(validate_opaque_id("").is_err());
    assert!(validate_opaque_id("prv-src-a1b2c3d4").is_ok());

    let root = make_temp_root("overwrite");
    let src = root.join("original_page.png");
    fs::write(&src, b"dummy").expect("write dummy");
    assert!(validate_safe_export_path(&src, &src).is_err());
    assert!(validate_safe_export_path(&src, &root.join("translated_page.png")).is_ok());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn preview_service_bounds_long_webtoon_and_preserves_source_sha256() {
    let root = make_temp_root("webtoon_preview");
    let paths = AppPathsInfo::under_root(&root);
    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init state"));

    // Create a real tall webtoon PNG (1080x5400) with Unicode Turkish filename!
    let src_path = root.join("Bölüm_01_Şafak_İçerik.png");
    let img = generate_deterministic_pattern(
        ImageSize::new(1080, 5400).expect("valid size"),
        PixelFormat::Rgb8,
    )
    .expect("generate webtoon");
    let limits = ruhmanga_image::ImageLimits::default();
    save_image_file(
        &img,
        &src_path,
        None,
        &SaveOptions {
            format: OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            overwrite: true,
            jpeg_alpha_background: [255, 255, 255],
            verify_after_save: false,
        },
        &limits,
    )
    .expect("save webtoon");
    let (sha_before, _) = sha256_file(&src_path).expect("sha before");

    let imported = state
        .import_input_images(std::slice::from_ref(&src_path))
        .expect("import webtoon");
    assert_eq!(imported.len(), 1);
    let info = &imported[0];
    assert_eq!(info.width, 1080);
    assert_eq!(info.height, 5400);
    assert!(info.is_long_webtoon);
    assert!(info.preview.downscaled);
    assert!(info.preview.preview_height <= DEFAULT_PREVIEW_MAX_EDGE);
    assert!(info.preview.preview_width <= DEFAULT_PREVIEW_MAX_EDGE);

    // Verify preview PNG bytes are served strictly via opaque preview_id.
    let png_bytes = state
        .preview
        .read_preview_png_bytes(&info.preview.preview_id)
        .expect("read preview png");
    assert!(png_bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(state.preview.read_preview_png_bytes("../escape").is_err());

    // Source image MUST remain bit-for-bit unchanged.
    let (sha_after, _) = sha256_file(&src_path).expect("sha after");
    assert_eq!(sha_before, sha_after);

    let report = state.shutdown_application().expect("shutdown");
    assert!(report.worker_stopped);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn real_turkish_font_preview_and_redacted_diagnostics_and_zero_inproc_onnx() {
    let root = make_temp_root("fonts_diag");
    let paths = AppPathsInfo::under_root(&root);
    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init state"));

    // Main desktop process MUST NOT load onnxruntime.dll directly!
    let rt = state.runtime_status().expect("runtime status");
    assert!(!rt.onnx_loaded_in_main_process);

    // Real bundled Turkish fonts must be discovered and rendered into a real PNG!
    let fonts = state.list_fonts(Some(false)).expect("list bundled fonts");
    assert!(!fonts.is_empty());
    let rendered = state
        .render_font_preview(
            "Balsamiq Sans",
            Some("İstanbul'da ÇĞİÖŞÜ çğıöşü testi!"),
            None,
        )
        .expect("render real Turkish font preview");
    assert!(!rendered.fallback_used);
    assert!(rendered.missing_chars.is_empty());
    let preview_bytes = state
        .preview
        .read_preview_png_bytes(&rendered.preview.preview_id)
        .expect("font preview PNG bytes");
    assert!(preview_bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // Diagnostics export must succeed and redact secrets cleanly.
    let diag_out = root.join("diagnostics_report.json");
    state
        .export_diagnostics_report(&diag_out)
        .expect("export diagnostics");
    let raw = fs::read_to_string(&diag_out).expect("read diagnostics");
    assert!(raw.contains("RuhManga AI Studio"));
    assert_eq!(
        redact_secrets("token=hf_abcdef12345 key=sk-secret999 ok"),
        "token=[REDACTED] key=[REDACTED] ok"
    );

    let _ = state.shutdown_application();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn desktop_editor_bridge_commands_preview_undo_redo_and_export_preserve_source() {
    use ruhmanga_editor::{
        BrushShape, DetectionBBox, DetectionClass, EditorCommand, MaskStrokeInput, MaskStrokeMode,
        Point2D,
    };

    let root = make_temp_root("editor_bridge");
    let paths = AppPathsInfo::under_root(&root);
    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init state"));
    assert!(state.capabilities().manual_visual_editor);

    let src_path = root.join("Editör_Test_ÇĞİÖŞÜ.png");
    let img = generate_deterministic_pattern(
        ImageSize::new(640, 960).expect("valid size"),
        PixelFormat::Rgb8,
    )
    .expect("generate image");
    save_image_file(
        &img,
        &src_path,
        None,
        &SaveOptions {
            format: OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            overwrite: true,
            jpeg_alpha_background: [255, 255, 255],
            verify_after_save: false,
        },
        &ruhmanga_image::ImageLimits::default(),
    )
    .expect("save src");
    let (sha_before, _) = sha256_file(&src_path).expect("sha before");

    let imported = state
        .import_input_images(std::slice::from_ref(&src_path))
        .expect("import");
    let opened = state
        .open_editor_image(&imported[0].image_id)
        .expect("open in editor");
    let doc_id = opened.snapshot.document.document_id.clone();
    assert_eq!(opened.snapshot.document.revision, 1);

    // 1. Add manual region + Turkish text + brush mask stroke via DesktopAppState!
    let s2 = state
        .apply_editor_command(
            &doc_id,
            1,
            EditorCommand::CreateRegion {
                class: DetectionClass::TextInBubble,
                bbox: DetectionBBox {
                    x1: 60.0,
                    y1: 80.0,
                    x2: 300.0,
                    y2: 220.0,
                },
                parent_bubble_id: None,
                language: None,
            },
        )
        .expect("create manual region");
    let rid = s2.document.regions[0].region_id.clone();

    let s2b = state
        .apply_editor_command(
            &doc_id,
            s2.document.revision,
            EditorCommand::UpdateTranslationText {
                region_id: rid.clone(),
                translated_text: "Merhaba, Şafak Vakti!".to_owned(),
                profile: None,
            },
        )
        .expect("set translation");

    let s3 = state
        .apply_editor_command(
            &doc_id,
            s2b.document.revision,
            EditorCommand::ApplyMaskStroke {
                stroke: MaskStrokeInput {
                    region_id: rid.clone(),
                    mode: MaskStrokeMode::AddToRemoval,
                    shape: BrushShape::Round,
                    diameter_px: 14.0,
                    points: vec![Point2D::new(90.0, 110.0), Point2D::new(200.0, 150.0)],
                },
            },
        )
        .expect("mask stroke");
    assert_eq!(s3.document.revision, 4);

    // 2. Render mask overlay + authoritative composite preview via PreviewService (no Base64!)
    let overlay = state
        .render_editor_mask_overlay(&doc_id, &rid)
        .expect("mask overlay");
    let overlay_bytes = state
        .preview
        .read_preview_png_bytes(&overlay.preview.preview_id)
        .expect("overlay png");
    assert!(overlay_bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    let composed = state
        .compose_editor_preview(&doc_id, Some(1024))
        .expect("compose preview");
    assert!(composed.validation.passed);

    // 3. Undo & Redo (monotonic revisions!) + Save + Safe Export (must refuse overwriting source!)
    let undone = state.undo_editor_command(&doc_id).expect("undo");
    assert_eq!(undone.document.revision, 5);
    assert_eq!(
        undone.document.regions[0]
            .mask
            .as_ref()
            .map_or(0, |m| m.effective_pixel_count),
        0
    );
    let redone = state.redo_editor_command(&doc_id).expect("redo");
    assert_eq!(redone.document.revision, 6);
    assert!(
        redone.document.regions[0]
            .mask
            .as_ref()
            .is_some_and(|m| m.effective_pixel_count > 0)
    );
    let saved = state.save_editor_document(&doc_id).expect("save");
    assert!(!saved.document.dirty);

    assert!(
        state
            .export_editor_document(&doc_id, &src_path, None, None, true)
            .is_err(),
        "export must refuse overwriting original source"
    );
    let out_png = root.join("final_edited_turkish.png");
    let export_rep = state
        .export_editor_document(&doc_id, &out_png, None, None, true)
        .expect("export lossless png");
    assert!(out_png.is_file());
    assert!(export_rep.validation.passed);
    assert!(export_rep.validation.source_file_unchanged);

    let (sha_after, _) = sha256_file(&src_path).expect("sha after");
    assert_eq!(sha_before, sha_after);

    let _ = state.shutdown_application();
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires local verified AI models, onnxruntime.dll, ruhmanga-vision-worker.exe, and llama-server.exe"]
fn real_desktop_backend_end_to_end_turkish_translation() {
    use ruhmanga_desktop_lib::state::CreateJobInput;
    use ruhmanga_inference::ComputeDevice;
    use ruhmanga_ocr::OcrLanguage;
    use ruhmanga_pipeline::{JobStatus, PipelinePreset};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let state =
        Arc::new(DesktopAppState::initialize_default().expect("init default desktop state"));

    // Resolve repository root from CARGO_MANIFEST_DIR (apps/desktop/src-tauri -> workspace root).
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf();

    let source_image = repo_root
        .join("outputs")
        .join("task004_eval")
        .join("türkçe_örnek_ğüşöçİ_800x1200.png");
    assert!(
        source_image.is_file(),
        "real test manga image must exist at {}",
        source_image.display()
    );
    let (source_sha_before, _) = sha256_file(&source_image).expect("source sha before");

    let imported = state
        .import_input_images(std::slice::from_ref(&source_image))
        .expect("import real manga image");
    let img_info = &imported[0];

    let req = CreateJobInput {
        image_id: img_info.image_id.clone(),
        series_id: None,
        chapter_id: None,
        source_language: Some(OcrLanguage::English),
        preset: Some(PipelinePreset::Balanced),
        translation_profile: None,
        translation_model_id: None,
        compute_device: Some(ComputeDevice::Auto),
        font_family: Some("Balsamiq Sans".to_owned()),
        output_format: None,
    };

    let (tx, rx) = mpsc::channel();
    let event_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ec = Arc::clone(&event_count);

    let started = Instant::now();
    let job_id = state
        .start_job(
            &req,
            move |_evt| {
                ec.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            },
            move |fin| {
                let _ = tx.send(fin);
            },
        )
        .expect("start real desktop background job");

    // Verify duplicate start guard rejects a second concurrent job!
    let dup = state.start_job(&req, |_| {}, |_| {});
    assert!(dup.is_err(), "duplicate concurrent job must be rejected");

    let finished = rx
        .recv_timeout(Duration::from_secs(600))
        .expect("job must finish within timeout");
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    assert!(
        matches!(
            finished.status,
            JobStatus::Completed | JobStatus::CompletedWithReview
        ),
        "expected Completed/CompletedWithReview, got {:?}, err={:?}",
        finished.status,
        finished.error
    );
    let result = finished.result.expect("pipeline result present");
    let validation = result.validation.as_ref().expect("validation present");
    assert!(validation.passed, "final output validation must pass");
    assert!(validation.original_source_file_unchanged);
    assert_eq!(validation.outside_allowed_changed_pixels, 0);

    // Export into outputs/task012_review/ without touching original source!
    let review_dir = repo_root.join("outputs").join("task012_review");
    fs::create_dir_all(&review_dir).expect("create review dir");
    let exported_png = review_dir.join("desktop_e2e_translated.png");
    let export_rep = state
        .save_job_output(&job_id, &exported_png, None, None)
        .expect("export desktop output");
    assert!(export_rep.source_preserved);
    assert!(exported_png.is_file());

    let (source_sha_after, _) = sha256_file(&source_image).expect("source sha after");
    assert_eq!(source_sha_before, source_sha_after);

    let summary = serde_json::json!({
        "job_id": job_id,
        "status": finished.status,
        "source_image": source_image,
        "source_sha256_before": source_sha_before,
        "source_sha256_after": source_sha_after,
        "source_unchanged": source_sha_before == source_sha_after,
        "exported_png": exported_png,
        "exported_bytes": export_rep.byte_size,
        "events_received": event_count.load(std::sync::atomic::Ordering::Relaxed),
        "wall_ms": elapsed_ms,
        "statistics": result.statistics,
        "validation": result.validation,
    });
    fs::write(
        review_dir.join("desktop_e2e_report.json"),
        serde_json::to_string_pretty(&summary).expect("serialize summary"),
    )
    .expect("write e2e report");

    let shutdown = state.shutdown_application().expect("clean shutdown");
    assert!(shutdown.worker_stopped);
}

#[test]
fn desktop_memory_service_persistence_isolation_and_backup_restore_work() {
    let root = make_temp_root("memory_service");
    let paths = AppPathsInfo::under_root(&root);
    let state = DesktopAppState::initialize_with_paths(paths).expect("init desktop state");
    assert!(
        state.capabilities().series_glossary_database,
        "Task 014 must enable series_glossary_database capability"
    );

    let s1 = state
        .memory
        .create_series(ruhmanga_memory::CreateSeriesInput {
            turkish_title: "Göksel İblis Test".to_owned(),
            original_title: "천마귀환".to_owned(),
            alternative_titles: vec![],
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Murim".to_owned(),
            translation_profile: "murim".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("create series");

    let ch1 = state
        .memory
        .create_chapter(ruhmanga_memory::CreateChapterInput {
            series_id: s1.series.series_id.clone(),
            chapter_label: "10.5".to_owned(),
            chapter_title: "Ek".to_owned(),
            chronological_order: Some(105),
            source_language: Some("korean".to_owned()),
        })
        .expect("create ch 10.5");
    assert_eq!(ch1.chronological_order, 105);

    let term = state
        .memory
        .create_glossary_entry(ruhmanga_memory::CreateGlossaryInput {
            scope: ruhmanga_memory::GlossaryScope::Series,
            series_id: Some(s1.series.series_id.clone()),
            chapter_id: None,
            source_term: "천마신교".to_owned(),
            source_language: "korean".to_owned(),
            approved_turkish_term: "Göksel İblis Tarikatı".to_owned(),
            alternative_translations: vec![],
            category: ruhmanga_memory::GlossaryCategory::Sect,
            notes: String::new(),
            case_sensitive: false,
            locked: true,
            approval_status: None,
            priority: 10,
            effective_from_chapter_order: None,
            effective_to_chapter_order: None,
        })
        .expect("create locked glossary");
    assert!(term.locked);

    // Locked term must refuse silent overwrite
    let locked_err = state.memory.update_glossary_entry(
        &term.entry_id,
        ruhmanga_memory::UpdateGlossaryInput {
            approved_turkish_term: Some("Yanlış".to_owned()),
            allow_locked_override: false,
            ..Default::default()
        },
    );
    assert!(locked_err.is_err());

    // Online backup + restore round-trip through DesktopAppState.memory
    let bak = state.memory.create_backup("desktop_test").expect("backup");
    assert!(bak.integrity_ok);
    let restored = state
        .memory
        .restore_backup(&bak.backup_path, Some(&state.paths.jobs_dir))
        .expect("restore");
    assert!(restored.integrity.ok);
    let status = state.memory.database_status().expect("db status");
    assert_eq!(status.series_count, 1);
    assert_eq!(status.glossary_count, 1);
    assert!(status.foreign_keys_enabled);
    assert!(!status.encrypted_at_rest);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn desktop_batch_service_import_queue_editor_lock_and_safe_shutdown() {
    use ruhmanga_batch::{
        ArchiveLimits, BatchConfig, CommitImportRequest, DiscoveryLimits, ImportScanRequest,
        PageOrderPolicy,
    };

    let root = make_temp_root("desktop_batch");
    let paths = AppPathsInfo::under_root(&root);
    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init state"));

    assert!(state.capabilities().batch_chapter_zip_export);
    assert!(!state.has_any_active_work());

    let ch_dir = root.join("Manga_Batch_Input").join("Chapter 101");
    fs::create_dir_all(&ch_dir).expect("mkdir");
    for idx in [1, 2, 10] {
        let img = generate_deterministic_pattern(
            ImageSize::new(64, 64).expect("size"),
            PixelFormat::Rgb8,
        )
        .expect("img");
        save_image_file(
            &img,
            &ch_dir.join(format!("{idx}.png")),
            None,
            &SaveOptions {
                format: OutputFormat::Png {
                    compression: PngCompression::Fast,
                },
                overwrite: true,
                jpeg_alpha_background: [255, 255, 255],
                verify_after_save: false,
            },
            &ruhmanga_image::ImageLimits::default(),
        )
        .expect("save png");
    }

    let plan = state
        .batch
        .scan_import_sources(&ImportScanRequest {
            input_paths: vec![root.join("Manga_Batch_Input")],
            recursive: true,
            series_id: None,
            page_order: PageOrderPolicy::Natural,
            discovery_limits: DiscoveryLimits::default(),
            archive_limits: ArchiveLimits::default(),
            staging_root: None,
        })
        .expect("scan batch");
    assert_eq!(plan.chapters.len(), 1);
    assert_eq!(plan.ready_candidates, 3);
    let ordered: Vec<&str> = plan.chapters[0]
        .pages
        .iter()
        .map(|p| p.display_file_name.as_str())
        .collect();
    assert_eq!(ordered, vec!["1.png", "2.png", "10.png"]);

    let committed = state
        .batch
        .commit_import_plan(&CommitImportRequest {
            plan_id: plan.plan_id,
            expected_revision: plan.revision,
            batch_name: Some("Desktop Batch Test".to_owned()),
            config: BatchConfig::default(),
        })
        .expect("commit batch");
    assert_eq!(committed.created_page_count, 3);

    let detail = state
        .batch
        .get_batch_detail(committed.batch_id.as_str())
        .expect("detail");
    let pages = state
        .batch
        .list_chapter_pages(detail.chapters[0].batch_chapter_id.as_str())
        .expect("pages");
    let nav = state
        .batch
        .acquire_editor_page_lock(pages[0].task_id.as_str())
        .expect("acquire editor lock");
    assert_eq!(nav.total_pages, 3);
    assert!(nav.next_task_id.is_some());
    state
        .batch
        .release_editor_page_lock(pages[0].task_id.as_str());

    let shutdown = state
        .pause_and_shutdown_application()
        .expect("pause shutdown");
    assert!(shutdown.worker_stopped);
    let _ = fs::remove_dir_all(&root);
}
