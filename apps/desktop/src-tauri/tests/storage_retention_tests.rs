#![allow(clippy::expect_used)]

//! Regression tests for bounded preview cache retention and read-only storage reporting
//! (Task 018).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use ruhmanga_desktop_lib::preview::{
    MAX_REGISTERED_IMAGES, PREVIEW_CACHE_MAX_FILES, PreviewService,
};
use ruhmanga_desktop_lib::settings::AppPathsInfo;
use ruhmanga_desktop_lib::state::DesktopAppState;
use ruhmanga_image::{
    ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    generate_deterministic_pattern, save_image_file,
};

fn make_temp_root(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_desktop_storage_test_{label}_{}_{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn preview_service_prunes_orphans_and_bounds_registered_images() {
    let root = make_temp_root("preview_bounds");
    let previews = root.join("previews");
    fs::create_dir_all(&previews).expect("mkdir previews");

    // 300 orphan preview PNGs from a previous session + one unrelated user file.
    for i in 0..(PREVIEW_CACHE_MAX_FILES + 44) {
        fs::write(previews.join(format!("prv-old-{i:04}.png")), vec![0u8; 64])
            .expect("write orphan preview");
    }
    fs::write(previews.join("not-a-preview.txt"), b"keep me").expect("write unrelated");

    let svc = PreviewService::new(previews.clone(), ImageLimits::default());
    let stats = svc.disk_stats();
    assert!(
        stats.file_count <= PREVIEW_CACHE_MAX_FILES,
        "startup sweep must bound preview files, got {}",
        stats.file_count
    );
    assert!(previews.join("not-a-preview.txt").is_file());

    // Register two real previews; they must survive unreferenced-orphan cleanup.
    let tiny =
        generate_deterministic_pattern(ImageSize::new(16, 16).expect("size"), PixelFormat::Rgb8)
            .expect("pattern");
    let a = svc
        .register_buffer_preview_bounded("test", "seed-a", &tiny, 128)
        .expect("preview a");
    let b = svc
        .register_buffer_preview_bounded("test", "seed-b", &tiny, 128)
        .expect("preview b");
    fs::write(previews.join("prv-orphan-deadbeef.png"), vec![0u8; 128]).expect("orphan");
    let before_prune = svc.disk_stats();
    assert!(before_prune.unreferenced_file_count > 0);
    let prune = svc.remove_unreferenced_previews();
    assert_eq!(prune.removed_files, before_prune.unreferenced_file_count);
    assert_eq!(prune.freed_bytes, before_prune.unreferenced_bytes);
    assert_eq!(svc.disk_stats().unreferenced_file_count, 0);
    assert!(svc.read_preview_png_bytes(&a.preview_id).is_ok());
    assert!(svc.read_preview_png_bytes(&b.preview_id).is_ok());

    // Input image registrations are bounded (oldest evicted first).
    let src = root.join("tiny.png");
    save_image_file(
        &tiny,
        &src,
        None,
        &SaveOptions::new(OutputFormat::Png {
            compression: PngCompression::Fast,
        }),
        &ImageLimits::default(),
    )
    .expect("save tiny");
    let mut ids = Vec::new();
    for i in 0..(MAX_REGISTERED_IMAGES + 3) {
        let path = root.join(format!("img_{i:04}.png"));
        fs::copy(&src, &path).expect("copy");
        let info = svc.register_input_image(&path).expect("register");
        ids.push(info.image_id);
    }
    assert!(
        svc.get_image(&ids[0]).is_err(),
        "oldest image registration must be evicted"
    );
    assert!(
        svc.get_image(ids.last().expect("last id")).is_ok(),
        "newest image registration must be kept"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn desktop_storage_report_and_safe_cache_clear_commands() {
    let root = make_temp_root("storage_report");
    let paths = AppPathsInfo::under_root(&root);
    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init state"));

    // Seed: one orphan preview, one unreferenced unrelated file, one fake stage cache entry.
    let previews_dir = root.join("previews");
    fs::create_dir_all(&previews_dir).expect("mkdir previews");
    fs::write(previews_dir.join("prv-orphan-0001.png"), vec![1u8; 512]).expect("orphan preview");
    let cache_entry = root
        .join("cache")
        .join("pipeline")
        .join("detect")
        .join("fake-key");
    fs::create_dir_all(&cache_entry).expect("mk cache entry");
    fs::write(cache_entry.join("result.json"), vec![2u8; 2048]).expect("cache payload");
    fs::write(cache_entry.join("entry.json"), b"{}").expect("cache entry json");
    let unrelated_cache_dir = root.join("cache").join("pipeline").join("keep-me");
    fs::create_dir_all(&unrelated_cache_dir).expect("mk unrelated");
    fs::write(unrelated_cache_dir.join("data.bin"), vec![3u8; 128]).expect("unrelated");

    let report = state.storage_report();
    assert!(report.previews_file_count >= 1);
    assert!(report.unreferenced_preview_files >= 1);
    assert!(report.pipeline_cache_bytes >= 2048);
    assert!(report.free_disk_bytes.is_some());
    assert_eq!(report.preview_cache_max_files, PREVIEW_CACHE_MAX_FILES);

    // Clear unreferenced previews only.
    let cleared_previews = state.clear_unreferenced_preview_cache();
    assert_eq!(cleared_previews.removed_files, 1);
    assert_eq!(cleared_previews.freed_bytes, 512);
    assert!(!previews_dir.join("prv-orphan-0001.png").exists());

    // Clear stage cache entries (only recognized stage directories are touched).
    let cleared_cache = state.clear_pipeline_stage_cache().expect("clear cache");
    assert_eq!(cleared_cache.removed_entries, 1);
    assert!(cleared_cache.freed_bytes >= 2048);
    assert!(!cache_entry.exists());
    assert!(
        unrelated_cache_dir.join("data.bin").is_file(),
        "non-stage directory under cache root must be preserved"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn portable_mode_marker_isolates_data_and_reuses_configured_models() {
    let root = make_temp_root("portable_mode");
    let shared_models = root.join("existing_shared_models");
    let portable_dir = root.join("RuhManga-Portable-çğışöü");
    fs::create_dir_all(&shared_models).expect("mk shared models");
    fs::create_dir_all(portable_dir.join("assets").join("fonts")).expect("mk fonts");

    // Without portable.toml -> None
    assert!(AppPathsInfo::discover_portable_from_dir(&portable_dir).is_none());

    // With portable.toml pointing to an existing shared model folder -> portable_mode = true,
    // shared_with_cli = false (isolated SQLite DB), and models_dir reuses existing models without copying.
    fs::write(
        portable_dir.join("portable.toml"),
        format!(
            "# RuhManga AI Studio Portable Mode\nmodels_dir = \"{}\"\n",
            shared_models.display()
        ),
    )
    .expect("write portable.toml");

    let paths = AppPathsInfo::discover_portable_from_dir(&portable_dir)
        .expect("portable marker must activate portable mode");
    assert!(paths.portable_mode);
    assert!(!paths.shared_with_cli);
    assert_eq!(paths.app_data_dir, portable_dir.join("data"));
    assert_eq!(paths.models_dir, shared_models);
    assert_eq!(
        paths.bundled_fonts_dir,
        Some(portable_dir.join("assets").join("fonts"))
    );

    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init portable"));
    let info = state.app_info();
    assert!(info.portable_mode);
    assert_eq!(info.database_schema_version, 7);
    assert_eq!(info.worker_protocol_version, 1);
    assert!(portable_dir.join("data").join("database").is_dir());

    let _ = fs::remove_dir_all(&root);
}
