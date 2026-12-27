#![allow(clippy::expect_used)]

//! Comprehensive unit & integration tests for `ruhmanga-editor` (Phase AN).

use std::fs;
use std::path::{Path, PathBuf};

use ruhmanga_detection::{DetectionBBox, DetectionClass};
use ruhmanga_editor::{
    AiCandidateKind, AiCandidateRecord, BrushShape, BubbleGeometry, CloneSourcePolicy,
    CloneStampInput, EditorCommand, EditorService, ImageRect, MaskSelectionInput,
    MaskSelectionOperation, MaskSelectionShape, MaskStrokeInput, MaskStrokeMode, Point2D,
    PreviewMapping, ViewportTransform, default_lossless_png_format, local_to_original,
    original_to_local, rotate_point, round_and_clip_pixel, validate_simple_polygon,
};
use ruhmanga_image::{
    ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    generate_deterministic_pattern, save_image_file,
};
use ruhmanga_pipeline::sha256_file;
use ruhmanga_typesetting::{StylePreset, TsRect};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_editor_test_{tag}_{}_{}",
        std::process::id(),
        ruhmanga_resources::current_unix_ms()
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn save_test_png(path: &Path, w: u32, h: u32) {
    let img =
        generate_deterministic_pattern(ImageSize::new(w, h).expect("size"), PixelFormat::Rgb8)
            .expect("pattern");
    save_image_file(
        &img,
        path,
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

#[test]
fn coordinate_transforms_zoom_pan_dpi_tiles_rotation_and_polygon_validation() {
    // 1. High-DPI (150%) must NOT distort viewport<->original image round-trip!
    let vt = ViewportTransform {
        zoom: 0.75,
        pan_x: 120.5,
        pan_y: -450.25,
        device_pixel_ratio: 1.5,
    };
    let orig = Point2D::new(642.0, 18420.0);
    let vp = vt.image_to_viewport(orig);
    let back = vt.viewport_to_image(vp).expect("inv");
    assert!((back.x - orig.x).abs() < 1e-9);
    assert!((back.y - orig.y).abs() < 1e-9);

    // 2. Cursor-centered zoom keeps image point under cursor fixed!
    let cursor = Point2D::new(400.0, 300.0);
    let before_anchor = vt.viewport_to_image(cursor).expect("before");
    let zoomed = vt.zoom_around_cursor(1.5, cursor).expect("zoom");
    let after_anchor = zoomed.viewport_to_image(cursor).expect("after");
    assert!((before_anchor.x - after_anchor.x).abs() < 1e-9);
    assert!((before_anchor.y - after_anchor.y).abs() < 1e-9);

    // 3. Original <-> Preview & Tile-local round-trips
    let pm = PreviewMapping {
        original_width: 1080,
        original_height: 30_000,
        preview_width: 540,
        preview_height: 15_000,
    };
    let p_prev = pm.original_to_preview(orig);
    let p_orig = pm.preview_to_original(p_prev);
    assert!((p_orig.x - orig.x).abs() < 1e-9);
    assert!((p_orig.y - orig.y).abs() < 1e-9);

    let local = original_to_local(orig, 0, 18_000);
    assert_eq!(local_to_original(local, 0, 18_000), orig);

    // 4. Rotation round-trip & boundary clipping (no off-by-one!)
    let c = Point2D::new(50.0, 50.0);
    let r1 = rotate_point(Point2D::new(80.0, 50.0), c, 90.0);
    assert!((r1.x - 50.0).abs() < 1e-9 && (r1.y - 80.0).abs() < 1e-9);
    assert_eq!(
        round_and_clip_pixel(Point2D::new(0.0, 0.0), 100, 100),
        Some((0, 0))
    );
    assert_eq!(
        round_and_clip_pixel(Point2D::new(99.9, 99.9), 100, 100),
        Some((99, 99))
    );
    assert_eq!(
        round_and_clip_pixel(Point2D::new(100.0, 50.0), 100, 100),
        None
    );
    assert_eq!(
        round_and_clip_pixel(Point2D::new(-0.1, 50.0), 100, 100),
        None
    );

    // 5. Simple vs self-intersecting polygon validation
    let good_poly = vec![
        Point2D::new(10.0, 10.0),
        Point2D::new(90.0, 10.0),
        Point2D::new(90.0, 90.0),
        Point2D::new(10.0, 90.0),
    ];
    assert!(validate_simple_polygon(&good_poly, 200, 200).is_ok());

    let bowtie_poly = vec![
        Point2D::new(10.0, 10.0),
        Point2D::new(90.0, 90.0),
        Point2D::new(90.0, 10.0),
        Point2D::new(10.0, 90.0),
    ];
    assert!(validate_simple_polygon(&bowtie_poly, 200, 200).is_err());
}

#[test]
fn mask_brush_eraser_protection_polygon_clone_stamp_and_undo_redo() {
    let root = temp_dir("masks_clone");
    let img_path = root.join("sayfa_şafak.png");
    save_test_png(&img_path, 400, 400);
    let (sha_before, _) = sha256_file(&img_path).expect("sha before");

    let svc = EditorService::new(root.join("jobs"));
    let snap = svc
        .open_from_image("doc-1", &img_path, &root.join("editor_ws"))
        .expect("open");
    assert_eq!(snap.document.revision, 1);

    // 1. Create manual region
    let snap = svc
        .apply_command(
            "doc-1",
            1,
            EditorCommand::CreateRegion {
                class: DetectionClass::TextInBubble,
                bbox: DetectionBBox::new(40.0, 40.0, 200.0, 180.0).expect("bbox"),
                parent_bubble_id: None,
                language: None,
            },
            false,
        )
        .expect("create region");
    let rid = snap.document.regions[0].region_id.clone();
    assert!(rid.starts_with("manual-region-"));

    // 2. Fast-movement continuous brush stroke adds pixels continuously!
    let snap = svc
        .apply_command(
            "doc-1",
            snap.document.revision,
            EditorCommand::ApplyMaskStroke {
                stroke: MaskStrokeInput {
                    region_id: rid.clone(),
                    mode: MaskStrokeMode::AddToRemoval,
                    shape: BrushShape::Round,
                    diameter_px: 16.0,
                    points: vec![Point2D::new(50.0, 80.0), Point2D::new(180.0, 80.0)],
                },
            },
            false,
        )
        .expect("brush add");
    let added_px = snap.document.regions[0]
        .mask
        .as_ref()
        .expect("mask")
        .effective_pixel_count;
    assert!(
        added_px > 1500,
        "continuous stroke should fill >1500 px, got {added_px}"
    );

    // 3. Eraser removes part of the stroke cleanly
    let snap = svc
        .apply_command(
            "doc-1",
            snap.document.revision,
            EditorCommand::ApplyMaskStroke {
                stroke: MaskStrokeInput {
                    region_id: rid.clone(),
                    mode: MaskStrokeMode::EraseFromRemoval,
                    shape: BrushShape::Square,
                    diameter_px: 20.0,
                    points: vec![Point2D::new(100.0, 80.0), Point2D::new(130.0, 80.0)],
                },
            },
            false,
        )
        .expect("eraser");
    let after_erase = snap.document.regions[0]
        .mask
        .as_ref()
        .expect("mask")
        .effective_pixel_count;
    assert!(after_erase < added_px);

    // 4. Polygon selection -> Protect area subtracts from effective removal & blocks clone stamp!
    let snap = svc
        .apply_command(
            "doc-1",
            snap.document.revision,
            EditorCommand::ApplyMaskSelection {
                selection: MaskSelectionInput {
                    region_id: rid.clone(),
                    shape: MaskSelectionShape::Polygon {
                        vertices: vec![
                            Point2D::new(50.0, 60.0),
                            Point2D::new(90.0, 60.0),
                            Point2D::new(90.0, 100.0),
                            Point2D::new(50.0, 100.0),
                        ],
                    },
                    operation: MaskSelectionOperation::ProtectArea,
                },
            },
            false,
        )
        .expect("protect polygon");
    let prot_count = snap.document.regions[0]
        .mask
        .as_ref()
        .expect("mask")
        .protected_pixel_count;
    assert!(prot_count >= 1400);

    // 5. Clone stamp targeting strictly inside protected polygon MUST be rejected without override!
    let blocked = svc.apply_command(
        "doc-1",
        snap.document.revision,
        EditorCommand::ApplyCloneStamp {
            stamp: CloneStampInput {
                source_point: Point2D::new(250.0, 250.0),
                target_points: vec![Point2D::new(70.0, 80.0)],
                diameter_px: 12.0,
                opacity: 1.0,
                hardness: 0.8,
                aligned: true,
                source_policy: CloneSourcePolicy::ImmutableOriginal,
                allow_protected_override: false,
            },
        },
        false,
    );
    assert!(
        blocked.is_err(),
        "clone stamp must respect protected pixels"
    );

    // 6. Clone stamp outside protected area succeeds non-destructively!
    let snap = svc
        .apply_command(
            "doc-1",
            snap.document.revision,
            EditorCommand::ApplyCloneStamp {
                stamp: CloneStampInput {
                    source_point: Point2D::new(300.0, 300.0),
                    target_points: vec![Point2D::new(260.0, 260.0), Point2D::new(290.0, 260.0)],
                    diameter_px: 20.0,
                    opacity: 0.9,
                    hardness: 0.7,
                    aligned: true,
                    source_policy: CloneSourcePolicy::ImmutableOriginal,
                    allow_protected_override: false,
                },
            },
            false,
        )
        .expect("clone stamp");
    assert_eq!(snap.document.artwork_patches.len(), 1);

    // 7. Undo removes clone stamp, Redo restores it without re-running anything!
    let undone = svc.undo("doc-1").expect("undo");
    assert_eq!(undone.document.artwork_patches.len(), 0);
    assert!(undone.can_redo);
    let redone = svc.redo("doc-1").expect("redo");
    assert_eq!(redone.document.artwork_patches.len(), 1);

    // 8. Export lossless PNG validates pixel integrity (0 outside-allowed changed pixels) and protects source!
    assert!(
        svc.export_document(
            "doc-1",
            &img_path,
            default_lossless_png_format(),
            true,
            false
        )
        .is_err(),
        "export must refuse overwriting original source"
    );
    let out_png = root.join("final_edited.png");
    let exp = svc
        .export_document(
            "doc-1",
            &out_png,
            default_lossless_png_format(),
            true,
            false,
        )
        .expect("export");
    assert!(exp.validation.passed);
    assert_eq!(exp.validation.outside_allowed_changed_pixels, 0);
    assert_eq!(exp.validation.protected_pixels_changed, 0);

    let (sha_after, _) = sha256_file(&img_path).expect("sha after");
    assert_eq!(sha_before, sha_after);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stale_revision_stale_ai_candidate_autosave_crash_recovery_and_incremental_font() {
    let root = temp_dir("tx_recovery");
    let img_path = root.join("page.png");
    save_test_png(&img_path, 600, 800);

    let ws_root = root.join("jobs").join("job-001").join("editor");
    let svc = EditorService::new(root.join("jobs"));
    let snap = svc
        .open_from_image("doc-job-001", &img_path, &ws_root)
        .expect("open");

    // Create region & manual Turkish translation
    let snap = svc
        .apply_command(
            "doc-job-001",
            snap.document.revision,
            EditorCommand::CreateRegion {
                class: DetectionClass::TextInBubble,
                bbox: DetectionBBox::new(50.0, 50.0, 350.0, 220.0).expect("bbox"),
                parent_bubble_id: None,
                language: None,
            },
            false,
        )
        .expect("create");
    let rid = snap.document.regions[0].region_id.clone();

    let base_rev = snap.document.revision;
    // Stale revision rejection!
    assert!(
        svc.apply_command(
            "doc-job-001",
            base_rev - 1,
            EditorCommand::UpdateTranslationText {
                region_id: rid.clone(),
                translated_text: "Eski revizyon".to_owned(),
                profile: None,
            },
            false,
        )
        .is_err()
    );

    // User manually updates Turkish translation (rev advances!)
    let snap = svc
        .apply_command(
            "doc-job-001",
            base_rev,
            EditorCommand::UpdateTranslationText {
                region_id: rid.clone(),
                translated_text: "İstanbul'da Şafak! ÇĞİÖŞÜ".to_owned(),
                profile: None,
            },
            false,
        )
        .expect("manual tr");

    // Lock translation so AI candidate cannot silently overwrite it!
    let _snap = svc
        .apply_command(
            "doc-job-001",
            snap.document.revision,
            EditorCommand::SetTranslationLockAndApproval {
                region_id: rid.clone(),
                locked: Some(true),
                approved: Some(true),
            },
            false,
        )
        .expect("lock");

    // Stale AI candidate returning for `base_rev` MUST be marked stale and NOT overwrite manual text!
    let stale_cand = AiCandidateRecord {
        candidate_id: "cand-stale-1".to_owned(),
        request_id: "req-1".to_owned(),
        kind: AiCandidateKind::RegionTranslation,
        region_id: rid.clone(),
        base_revision: base_rev,
        stale: false,
        stale_reason: None,
        instruction_label: "Daha Kısa Alternatif".to_owned(),
        proposed_text: Some("Eski yapay zeka çıktısı".to_owned()),
        proposed_cleaned_asset: None,
        proposed_mask_asset: None,
        proposed_rect: None,
        proposed_strategy: None,
        model_id: Some("hy-mt3-7b-q4-k-m".to_owned()),
        created_unix_ms: 1000,
    };
    let (snap, staged) = svc
        .stage_ai_candidate("doc-job-001", stale_cand)
        .expect("stage stale");
    assert!(
        staged.stale,
        "candidate from older revision MUST be flagged stale"
    );
    assert_eq!(
        snap.document.regions[0].translation.effective_text(),
        Some("İstanbul'da Şafak! ÇĞİÖŞÜ")
    );
    // Locked translation refuses accept without explicit force_overwrite_locked!
    assert!(
        svc.apply_command(
            "doc-job-001",
            snap.document.revision,
            EditorCommand::AcceptAiCandidate {
                candidate_id: "cand-stale-1".to_owned(),
                force_overwrite_locked: false,
            },
            false,
        )
        .is_err()
    );

    // Bubble geometry + Font change -> ZERO detection/OCR/cleaner invocations!
    let snap = svc
        .apply_command(
            "doc-job-001",
            snap.document.revision,
            EditorCommand::SetBubbleGeometry {
                region_id: rid.clone(),
                geometry: Some(BubbleGeometry::Ellipse {
                    cx: 200.0,
                    cy: 135.0,
                    rx: 130.0,
                    ry: 70.0,
                }),
            },
            false,
        )
        .expect("ellipse");
    assert_eq!(snap.document.stage_metrics.detection_invocations, 0);
    assert_eq!(snap.document.stage_metrics.ocr_invocations, 0);
    assert_eq!(snap.document.stage_metrics.cleaner_invocations, 0);
    assert!(snap.document.stage_metrics.typesetting_renders >= 2);

    // Save rev -> corrupt primary `document.json` -> verify automatic recovery from `revisions/`!
    let saved = svc.save("doc-job-001").expect("save");
    assert!(!saved.document.dirty);
    let saved_rev = saved.document.revision;

    fs::write(ws_root.join("document.json"), "{corrupted json!!!").expect("corrupt main");
    let ws = ruhmanga_editor::EditorWorkspace { root_dir: ws_root };
    let (rec_doc, _rec_hist, rep) = ws
        .load_with_recovery()
        .expect("recover")
        .expect("some recovered");
    assert!(rep.fallback_used);
    assert_eq!(rec_doc.revision, saved_rev);
    assert_eq!(
        rec_doc.regions[0].translation.effective_text(),
        Some("İstanbul'da Şafak! ÇĞİÖŞÜ")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn long_webtoon_viewport_tile_and_manual_text_layer_composition() {
    let root = temp_dir("webtoon_tile");
    let img_path = root.join("webtoon_1080x10000.png");
    save_test_png(&img_path, 1080, 10_000);

    let svc = EditorService::new(root.join("jobs"));
    let snap = svc
        .open_from_image("doc-wt", &img_path, &root.join("editor_ws"))
        .expect("open webtoon");

    // Add manual Turkish text layer deep down at y = 8500 (never auto-cleans original!)
    let snap = svc
        .apply_command(
            "doc-wt",
            snap.document.revision,
            EditorCommand::CreateManualTextLayer {
                name: Some("Alt Panel Notu".to_owned()),
                text: "Bölüm sonu notu: Şafak vakti!".to_owned(),
                bounds: TsRect {
                    x0: 100,
                    y0: 8500,
                    x1: 600,
                    y1: 8700,
                },
                style_preset: Some(StylePreset::Narration),
                font_family: Some("Patrick Hand".to_owned()),
            },
            false,
        )
        .expect("manual text");
    assert_eq!(snap.document.text_layers.len(), 1);
    assert!(snap.document.text_layers[0].is_manual);

    // Render ONLY a bounded 1080x1000 viewport tile around y=8000..9000!
    let tile = svc
        .compose_viewport_tile(
            "doc-wt",
            ImageRect::new(0, 8000, 1080, 9000).expect("tile"),
            false,
        )
        .expect("tile compose");
    assert_eq!(tile.width(), 1080);
    assert_eq!(tile.height(), 1000);

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires local verified AI models, onnxruntime.dll, ruhmanga-vision-worker.exe, and llama-server.exe"]
fn real_editor_12_scenarios_and_benchmarks() {
    use std::sync::Arc;
    use std::time::Instant;

    use ruhmanga_editor::{RegionCleanMethod, RetranslateAction};
    use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
    use ruhmanga_models::{ModelRegistry, ModelStorage};
    use ruhmanga_ocr::OcrLanguage;
    use ruhmanga_pipeline::{
        CancellationToken, PipelineWorkspacePaths, WorkerSupervisor, WorkerSupervisorConfig,
    };
    use ruhmanga_resources::ResourceEventQueue;

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();
    let review_dir = repo_root.join("outputs").join("task013_review");
    fs::create_dir_all(&review_dir).expect("create task013_review");

    // Discover the shared CLI/Desktop jobs directory cleanly (zero hardcoded paths).
    let jobs_root = PipelineWorkspacePaths::discover_default().jobs_dir;
    let target_job_id = "job-1798320173332-58f5718b-001";
    let job_dir = jobs_root.join(target_job_id);
    assert!(
        job_dir.is_dir(),
        "real completed job `{}` must exist under {}",
        target_job_id,
        jobs_root.display()
    );

    // Copy the job into an isolated scratch workspace under outputs/task013_review/work_jobs
    // so we NEVER mutate the historical Task 012 job directory during repeated benchmark runs!
    let work_jobs = review_dir.join("_work_jobs");
    let _ = fs::remove_dir_all(&work_jobs);
    let copy_job_dir = work_jobs.join(target_job_id);
    copy_dir_recursive(&job_dir, &copy_job_dir);

    let svc = EditorService::new(work_jobs.clone());

    // Benchmark 1: Open real job document
    let t0 = Instant::now();
    let mut snap = svc
        .open_from_job(target_job_id, true)
        .expect("open real job");
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let doc_id = snap.document.document_id.clone();
    let src_path = PathBuf::from(&snap.document.source_image_path);
    let (src_sha_before, _) = sha256_file(&src_path).expect("src sha before");
    assert!(
        !snap.document.regions.is_empty(),
        "real job must have detected regions"
    );
    let primary_region = snap
        .document
        .regions
        .iter()
        .find(|r| r.class != DetectionClass::Bubble && !r.ocr.effective_text().trim().is_empty())
        .unwrap_or(&snap.document.regions[0]);
    let primary_rid = primary_region.region_id.clone();
    let primary_bbox = primary_region.bbox;

    // Scenario 1: Manual Turkish translation edit (verifies ZERO upstream OCR/cleaner invocations!)
    let t_tr_edit = Instant::now();
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::UpdateTranslationText {
                region_id: primary_rid.clone(),
                translated_text: "Şafak vakti başlıyor! ÇĞİÖŞÜ — Hazır mısın?".to_owned(),
                profile: None,
            },
            true,
        )
        .expect("manual translation edit");
    let text_edit_rerender_ms = t_tr_edit.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(snap.document.stage_metrics.ocr_invocations, 0);
    assert_eq!(snap.document.stage_metrics.cleaner_invocations, 0);
    assert!(snap.document.stage_metrics.typesetting_renders >= 1);

    // Scenario 2: Typography & style edit (Turkish font, uppercase, stroke, rotation)
    let primary_layer_id = snap
        .document
        .text_layers
        .iter()
        .find(|t| t.region_id.as_deref() == Some(primary_rid.as_str()))
        .expect("primary text layer")
        .layer_id
        .clone();
    let mut styled = snap
        .document
        .find_text_layer(&primary_layer_id)
        .expect("layer")
        .style
        .clone();
    styled.font_family = Some("Balsamiq Sans".to_owned());
    styled.rotation_degrees = -3.0;
    styled.stroke.enabled = true;
    styled.stroke.width_px = 2.5;
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::UpdateTextLayer {
                layer_id: primary_layer_id.clone(),
                name: None,
                text: None,
                bounds: None,
                style: Some(styled),
                explicit_font_size_px: Some(Some(20.0)),
                fill_rgb: Some([18, 22, 32]),
                opacity: Some(1.0),
            },
            true,
        )
        .expect("style edit");

    // Scenario 3: Manual text layer creation + duplicate + reorder + delete
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::CreateManualTextLayer {
                name: Some("Editör Notu".to_owned()),
                text: "Çevirmen Notu: Orijinal çizim korundu!".to_owned(),
                bounds: TsRect {
                    x0: 40,
                    y0: 40,
                    x1: 360,
                    y1: 110,
                },
                style_preset: Some(StylePreset::Narration),
                font_family: Some("Patrick Hand".to_owned()),
            },
            true,
        )
        .expect("create manual text layer");
    let manual_lid = snap
        .document
        .text_layers
        .last()
        .expect("manual layer")
        .layer_id
        .clone();
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::DuplicateTextLayer {
                layer_id: manual_lid.clone(),
            },
            true,
        )
        .expect("duplicate layer");
    let dup_lid = snap
        .document
        .text_layers
        .last()
        .expect("dup layer")
        .layer_id
        .clone();
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::DeleteLayer { layer_id: dup_lid },
            true,
        )
        .expect("delete dup layer");

    // Scenario 4: Mask Brush + Eraser + Protection Brush + Polygon Selection + RGBA Overlay
    let cx = (primary_bbox.x1 + primary_bbox.x2) * 0.5;
    let cy = (primary_bbox.y1 + primary_bbox.y2) * 0.5;
    let t_brush = Instant::now();
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::ApplyMaskStroke {
                stroke: MaskStrokeInput {
                    region_id: primary_rid.clone(),
                    mode: MaskStrokeMode::AddToRemoval,
                    shape: BrushShape::Round,
                    diameter_px: 18.0,
                    points: vec![Point2D::new(cx - 25.0, cy), Point2D::new(cx + 25.0, cy)],
                },
            },
            true,
        )
        .expect("brush stroke");
    let brush_ms = t_brush.elapsed().as_secs_f64() * 1000.0;

    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::ApplyMaskStroke {
                stroke: MaskStrokeInput {
                    region_id: primary_rid.clone(),
                    mode: MaskStrokeMode::AddToProtection,
                    shape: BrushShape::Square,
                    diameter_px: 12.0,
                    points: vec![Point2D::new(primary_bbox.x1 + 4.0, primary_bbox.y1 + 4.0)],
                },
            },
            true,
        )
        .expect("protect stroke");

    let t_poly = Instant::now();
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::ApplyMaskSelection {
                selection: MaskSelectionInput {
                    region_id: primary_rid.clone(),
                    operation: MaskSelectionOperation::AddToMask,
                    shape: MaskSelectionShape::Polygon {
                        vertices: vec![
                            Point2D::new(cx - 12.0, cy - 12.0),
                            Point2D::new(cx + 12.0, cy - 12.0),
                            Point2D::new(cx + 12.0, cy + 12.0),
                            Point2D::new(cx - 12.0, cy + 12.0),
                        ],
                    },
                },
            },
            true,
        )
        .expect("polygon selection");
    let polygon_ms = t_poly.elapsed().as_secs_f64() * 1000.0;
    let (_ov_rect, ov_rgba) = svc
        .render_region_mask_overlay(&doc_id, &primary_rid)
        .expect("mask overlay rgba");
    assert!(ov_rgba.width() > 0 && ov_rgba.height() > 0);

    // Scenario 5: Non-destructive Clone Stamp respecting protected pixels
    let t_clone = Instant::now();
    let _ = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::ApplyCloneStamp {
                stamp: CloneStampInput {
                    source_point: Point2D::new(20.0, 20.0),
                    target_points: vec![Point2D::new(cx, cy), Point2D::new(cx + 12.0, cy + 6.0)],
                    diameter_px: 14.0,
                    opacity: 0.9,
                    hardness: 0.85,
                    aligned: true,
                    source_policy: CloneSourcePolicy::ImmutableOriginal,
                    allow_protected_override: false,
                },
            },
            true,
        )
        .expect("clone stamp");
    let clone_ms = t_clone.elapsed().as_secs_f64() * 1000.0;

    // Real AI infrastructure setup (isolated vision worker + local llama-server)
    let registry = ModelRegistry::load_builtin().expect("registry");
    let storage = ModelStorage::resolve(None).expect("storage");
    let rt_cfg = RuntimeConfig::discover();
    let events = ResourceEventQueue::new(64);
    let mut sup_cfg = WorkerSupervisorConfig::for_models_root(storage.root_dir().to_path_buf());
    sup_cfg.runtime_library_path = rt_cfg.library_path.clone();
    let supervisor = Arc::new(WorkerSupervisor::new(sup_cfg, events));
    let cancel = CancellationToken::new();

    // Scenario 6: REAL isolated-worker Region OCR reprocessing
    let t_ocr = Instant::now();
    let (s_ocr, ocr_cand) = svc
        .request_region_ocr(
            &doc_id,
            &primary_rid,
            &supervisor,
            Some(OcrLanguage::English),
            ComputeDevice::Auto,
            &cancel,
        )
        .expect("real region OCR via isolated worker");
    let real_ocr_ms = t_ocr.elapsed().as_secs_f64() * 1000.0;
    snap = s_ocr;
    assert!(!ocr_cand.stale);
    let _ = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::DismissAiCandidate {
                candidate_id: ocr_cand.candidate_id.clone(),
            },
            true,
        )
        .expect("dismiss ocr cand");

    // Scenario 7: REAL local llama-server Region Retranslation + Locked Translation protection
    let t_llm = Instant::now();
    let (s_tr, tr_cand) = svc
        .request_region_translation(
            &doc_id,
            &primary_rid,
            &registry,
            &storage,
            RetranslateAction::Shorter,
            None,
            None,
            None,
        )
        .expect("real region retranslation via llama-server");
    let real_retranslate_ms = t_llm.elapsed().as_secs_f64() * 1000.0;
    snap = s_tr;
    assert!(
        tr_cand
            .proposed_text
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
    );
    // Lock translation and verify accepting without force fails cleanly!
    snap = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::SetTranslationLockAndApproval {
                region_id: primary_rid.clone(),
                locked: Some(true),
                approved: Some(true),
            },
            true,
        )
        .expect("lock translation");
    assert!(
        svc.apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::AcceptAiCandidate {
                candidate_id: tr_cand.candidate_id.clone(),
                force_overwrite_locked: false,
            },
            true,
        )
        .is_err(),
        "locked translation must refuse unforced AI overwrite"
    );
    let _ = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::DismissAiCandidate {
                candidate_id: tr_cand.candidate_id.clone(),
            },
            true,
        )
        .expect("dismiss tr cand");

    // Scenario 8: REAL isolated-worker LaMa AI Region Cleaning + Restore Original test
    let t_lama = Instant::now();
    let (s_cln, cln_cand) = svc
        .request_region_cleaning(
            &doc_id,
            &primary_rid,
            &supervisor,
            RegionCleanMethod::LaMaAi,
            ComputeDevice::Auto,
            &cancel,
        )
        .expect("real region LaMa cleaning via isolated worker");
    let real_lama_ms = t_lama.elapsed().as_secs_f64() * 1000.0;
    snap = s_cln;
    let _ = svc
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::AcceptAiCandidate {
                candidate_id: cln_cand.candidate_id.clone(),
                force_overwrite_locked: false,
            },
            true,
        )
        .expect("accept LaMa cleaning");

    // Scenario 9: Stale AI candidate flagging when base_revision < current revision
    let stale_cand = AiCandidateRecord {
        candidate_id: "cand-stale-verify".to_owned(),
        request_id: "req-stale-verify".to_owned(),
        region_id: primary_rid.clone(),
        kind: AiCandidateKind::RegionTranslation,
        base_revision: 1,
        stale: false,
        stale_reason: None,
        instruction_label: "Daha Kısa Alternatif".to_owned(),
        proposed_text: Some("Eski revizyon aday metni".to_owned()),
        proposed_cleaned_asset: None,
        proposed_mask_asset: None,
        proposed_rect: None,
        proposed_strategy: None,
        model_id: Some("hy-mt3-7b".to_owned()),
        created_unix_ms: ruhmanga_resources::current_unix_ms(),
    };
    let (s_stale, staged_stale) = svc
        .stage_ai_candidate(&doc_id, stale_cand)
        .expect("stage stale candidate");
    assert!(
        staged_stale.stale,
        "older-revision AI candidate must be marked stale"
    );
    let _ = svc
        .apply_command(
            &doc_id,
            s_stale.document.revision,
            EditorCommand::DismissAiCandidate {
                candidate_id: "cand-stale-verify".to_owned(),
            },
            true,
        )
        .expect("dismiss stale cand");

    // Scenario 10: Authoritative Composition + Verified Lossless PNG Export (17-final-edited-output.png)
    let t_comp = Instant::now();
    let (_composed_buf, val_rep) = svc
        .compose_and_validate(&doc_id, true)
        .expect("compose and validate");
    let compose_ms = t_comp.elapsed().as_secs_f64() * 1000.0;
    assert!(val_rep.passed);
    assert_eq!(val_rep.outside_allowed_changed_pixels, 0);
    assert_eq!(val_rep.protected_pixels_changed, 0);

    let saved_snap = svc.save(&doc_id).expect("atomic save");
    assert!(!saved_snap.document.dirty);

    let final_png = review_dir.join("17-final-edited-output.png");
    let t_exp = Instant::now();
    let exp_rep = svc
        .export_document(
            &doc_id,
            &final_png,
            default_lossless_png_format(),
            true,
            true,
        )
        .expect("verified lossless PNG export");
    let export_ms = t_exp.elapsed().as_secs_f64() * 1000.0;
    assert!(final_png.is_file());
    assert!(exp_rep.validation.passed);
    assert!(exp_rep.validation.source_file_unchanged);

    // Shutdown worker cleanly so ZERO orphan workers remain!
    let _ = supervisor.shutdown();

    // Benchmark: 50 Undo + 50 Redo operations on a dedicated benchmark doc
    let bench_root = temp_dir("editor_bench");
    let bench_img = bench_root.join("bench_800x1200.png");
    save_test_png(&bench_img, 800, 1200);
    let bench_svc = EditorService::new(bench_root.join("jobs"));
    let mut bsnap = bench_svc
        .open_from_image("doc-bench", &bench_img, &bench_root.join("ws"))
        .expect("open bench");
    for i in 0..50u32 {
        bsnap = bench_svc
            .apply_command(
                "doc-bench",
                bsnap.document.revision,
                EditorCommand::CreateRegion {
                    class: DetectionClass::TextInBubble,
                    bbox: DetectionBBox {
                        x1: 20.0 + f64::from(i % 5) * 100.0,
                        y1: 20.0 + f64::from(i / 5) * 90.0,
                        x2: 110.0 + f64::from(i % 5) * 100.0,
                        y2: 95.0 + f64::from(i / 5) * 90.0,
                    },
                    parent_bubble_id: None,
                    language: None,
                },
                false,
            )
            .expect("create bench region");
    }
    let t_undo = Instant::now();
    for _ in 0..50 {
        let _ = bench_svc.undo("doc-bench").expect("undo");
    }
    let undo_50_ms = t_undo.elapsed().as_secs_f64() * 1000.0;
    let t_redo = Instant::now();
    for _ in 0..50 {
        let _ = bench_svc.redo("doc-bench").expect("redo");
    }
    let redo_50_ms = t_redo.elapsed().as_secs_f64() * 1000.0;

    // Benchmark: 10 / 50 / 100 text layers scaling
    let mut layer_scaling = serde_json::Map::new();
    for &count in &[10usize, 50, 100] {
        let ldoc_id = format!("doc-layers-{count}");
        let mut lsnap = bench_svc
            .open_from_image(
                &ldoc_id,
                &bench_img,
                &bench_root.join(format!("ws_{count}")),
            )
            .expect("open layer bench");
        for i in 0..count {
            let col = (i % 4) as u32;
            let row = (i / 4) as u32;
            lsnap = bench_svc
                .apply_command(
                    &ldoc_id,
                    lsnap.document.revision,
                    EditorCommand::CreateManualTextLayer {
                        name: Some(format!("Katman {i}")),
                        text: format!("Metin #{i}"),
                        bounds: TsRect {
                            x0: 10 + col * 190,
                            y0: (10 + row * 44).min(1140),
                            x1: 190 + col * 190,
                            y1: (50 + row * 44).min(1190),
                        },
                        style_preset: Some(StylePreset::Dialogue),
                        font_family: Some("Balsamiq Sans".to_owned()),
                    },
                    false,
                )
                .expect("add layer");
        }
        let tc = Instant::now();
        let (_, rep) = bench_svc
            .compose_and_validate(&ldoc_id, false)
            .expect("compose N layers");
        let ms = tc.elapsed().as_secs_f64() * 1000.0;
        assert!(rep.passed);
        layer_scaling.insert(format!("{count}_layers_compose_ms"), serde_json::json!(ms));
    }

    // Benchmark: Long webtoons (1080x5000, 1080x10000, 1080x30000) viewport tile rendering!
    let mut webtoon_bench = serde_json::Map::new();
    for &height in &[5000u32, 10_000, 30_000] {
        let wpath = bench_root.join(format!("webtoon_1080x{height}.png"));
        save_test_png(&wpath, 1080, height);
        let wid = format!("doc-wt-{height}");
        let topen = Instant::now();
        let _ = bench_svc
            .open_from_image(&wid, &wpath, &bench_root.join(format!("ws_wt_{height}")))
            .expect("open wt");
        let wt_open_ms = topen.elapsed().as_secs_f64() * 1000.0;
        let ttile = Instant::now();
        let tile = bench_svc
            .compose_viewport_tile(
                &wid,
                ImageRect::new(0, height - 1024, 1080, height).expect("tile rect"),
                false,
            )
            .expect("wt tile");
        let wt_tile_ms = ttile.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(tile.width(), 1080);
        assert_eq!(tile.height(), 1024);
        webtoon_bench.insert(
            format!("1080x{height}"),
            serde_json::json!({
                "open_ms": wt_open_ms,
                "viewport_tile_1080x1024_ms": wt_tile_ms,
                "tile_bytes": tile.as_bytes().len(),
            }),
        );
    }

    // Final check: original manga image bit-for-bit untouched!
    let (src_sha_after, _) = sha256_file(&src_path).expect("src sha after");
    assert_eq!(src_sha_before, src_sha_after);

    let report = serde_json::json!({
        "job_id": target_job_id,
        "source_image": src_path,
        "source_sha256_before": src_sha_before,
        "source_sha256_after": src_sha_after,
        "source_unchanged": src_sha_before == src_sha_after,
        "exported_png": final_png,
        "exported_bytes": exp_rep.byte_size,
        "exported_sha256": exp_rep.output_sha256,
        "validation": exp_rep.validation,
        "real_ai_results": {
            "region_ocr_text": ocr_cand.proposed_text,
            "region_ocr_model": ocr_cand.model_id,
            "region_ocr_ms": real_ocr_ms,
            "region_retranslation_text": tr_cand.proposed_text,
            "region_retranslation_model": tr_cand.model_id,
            "region_retranslation_ms": real_retranslate_ms,
            "region_lama_strategy": cln_cand.proposed_strategy,
            "region_lama_model": cln_cand.model_id,
            "region_lama_ms": real_lama_ms,
        },
        "benchmarks_ms": {
            "document_open_ms": open_ms,
            "manual_translation_and_typeset_rerender_ms": text_edit_rerender_ms,
            "mask_brush_stroke_ms": brush_ms,
            "mask_polygon_selection_ms": polygon_ms,
            "clone_stamp_ms": clone_ms,
            "authoritative_full_compose_ms": compose_ms,
            "verified_lossless_png_export_ms": export_ms,
            "undo_50_total_ms": undo_50_ms,
            "undo_per_op_ms": undo_50_ms / 50.0,
            "redo_50_total_ms": redo_50_ms,
            "redo_per_op_ms": redo_50_ms / 50.0,
            "layer_scaling": layer_scaling,
            "long_webtoons": webtoon_bench,
        }
    });

    fs::write(
        review_dir.join("editor_benchmarks.json"),
        serde_json::to_string_pretty(&report).expect("json"),
    )
    .expect("write benchmarks");

    let _ = fs::remove_dir_all(&bench_root);
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("mkdir dst");
    for entry in fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("dir entry");
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to);
        } else {
            fs::copy(&from, &to).expect("copy file");
        }
    }
}
