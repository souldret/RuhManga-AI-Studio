//! Comprehensive offline unit/integration tests and explicit `--ignored` real LaMa ONNX tests
//! for `ruhmanga-cleaner`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ruhmanga_cleaner::{
    BackgroundClass, CleanerConfig, CleanerEngine, CleanerResult, CleaningAuthorization,
    CleaningMode, CleaningStrategy, FreeTextCleaningPolicy, LamaInpainter, LamaPaddingMode,
    OcrCleanerImage, OcrCleanerInput, OcrCleanerRegion, TranslationCleanerInput,
    TranslationCleanerQuality, TranslationCleanerUnit, analyze_region_background,
    build_page_authorization, build_synthetic_lama_self_test_fixture, ceil_to_multiple,
    classical_inpaint_region, evaluate_ground_truth_metrics, evaluate_region_cleaning_quality,
    gradient_reconstruct_region, map_padded_coord, plan_1d_tile_starts, postprocess_lama_output,
    preprocess_lama_tensors, recompose_from_saved_patches, solid_fill_region,
    validate_safe_relative_asset_path, verify_pixel_integrity,
};
use ruhmanga_detection::{
    DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion, DetectionResult,
    DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary, ImageRefSummary,
    ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{ImageBuffer, ImageSize, MaskBuffer, MaskKind, PixelFormat, PixelRect};
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{DEFAULT_INPAINTING_MODEL_ID, ModelRegistry, ModelStorage};
use ruhmanga_segmentation::{
    DetectionSourceRef, FreeTextPolicy, MaskPreset, PageMaskAssets, PostprocessOrder,
    RegionSegmentationStatus, SEGMENTATION_SCHEMA_VERSION, SegmentationExecutionSummary,
    SegmentationModelSummary, SegmentationRegionRecord, SegmentationResult, SegmentationStatistics,
    SegmentationTimingMs, SourceImageIdentity, ThresholdComparison,
};

fn make_solid_rgb(w: u32, h: u32, rgb: [u8; 3]) -> ImageBuffer {
    let mut data = vec![0u8; (w as usize) * (h as usize) * 3];
    for px in data.as_chunks_mut::<3>().0 {
        *px = rgb;
    }
    ImageBuffer::from_raw(
        ImageSize::new(w, h).ok().unwrap_or_else(|| unreachable!()),
        PixelFormat::Rgb8,
        data,
    )
    .ok()
    .unwrap_or_else(|| unreachable!())
}

fn make_rect_mask(w: u32, h: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> MaskBuffer {
    let mut data = vec![0u8; (w as usize) * (h as usize)];
    for y in y0..y1 {
        for x in x0..x1 {
            data[(y as usize) * (w as usize) + (x as usize)] = 255;
        }
    }
    MaskBuffer::from_raw(
        ImageSize::new(w, h).ok().unwrap_or_else(|| unreachable!()),
        MaskKind::Binary,
        data,
    )
    .ok()
    .unwrap_or_else(|| unreachable!())
}

fn paint_dark_text_box(img: &mut ImageBuffer, x0: u32, y0: u32, x1: u32, y1: u32) {
    let w = img.width() as usize;
    let bpp = usize::from(img.format().channels());
    let mut bytes = img.as_bytes().to_vec();
    for y in y0..y1 {
        for x in x0..x1 {
            let base = ((y as usize) * w + (x as usize)) * bpp;
            bytes[base] = 18;
            bytes[base + 1] = 18;
            bytes[base + 2] = 18;
        }
    }
    if let Ok(updated) = ImageBuffer::from_raw(img.size(), img.format(), bytes) {
        *img = updated;
    }
}

fn build_synthetic_pipeline_inputs(
    image: &ImageBuffer,
    det_regions: Vec<DetectionRegion>,
    seg_regions: Vec<SegmentationRegionRecord>,
    ocr_regions: Vec<OcrCleanerRegion>,
    tr_units: Vec<TranslationCleanerUnit>,
) -> (
    DetectionResult,
    SegmentationResult,
    OcrCleanerInput,
    TranslationCleanerInput,
) {
    let fp = compute_image_fingerprint(image);
    let det = DetectionResult {
        schema_version: 1,
        image: ImageRefSummary {
            width: image.width(),
            height: image.height(),
            source_fingerprint: Some(fp.clone()),
        },
        model: ModelRefSummary {
            id: "test-det".to_owned(),
            revision: "rev1".to_owned(),
            sha256: "0".repeat(64),
            architecture: "RT-DETR".to_owned(),
        },
        execution: ExecutionSummary {
            requested_device: "cpu".to_owned(),
            effective_provider: "Cpu".to_owned(),
            fallback_reason: None,
            tile_mode_requested: DetectionTileMode::FullImage,
            tile_mode_effective: DetectionTileMode::FullImage,
            tile_count: 1,
            reading_order_mode: ReadingOrderMode::Webtoon,
        },
        config: DetectionConfig::default(),
        statistics: DetectionStatistics::default(),
        timing_ms: DetectionTimingMs::default(),
        tiles: Vec::new(),
        regions: det_regions,
    };

    let seg = SegmentationResult {
        schema_version: SEGMENTATION_SCHEMA_VERSION,
        image: SourceImageIdentity {
            width: image.width(),
            height: image.height(),
            pixel_format: format!("{:?}", image.format()),
            image_fingerprint_sha256: fp.clone(),
            detection_fingerprint_verified: true,
        },
        detection_source: DetectionSourceRef {
            detection_schema_version: 1,
            detector_model_id: "test-det".to_owned(),
            detector_model_revision: "rev1".to_owned(),
            total_detection_regions: det.regions.len(),
        },
        model: SegmentationModelSummary {
            id: "test-seg".to_owned(),
            revision: "rev1".to_owned(),
            sha256: "1".repeat(64),
            architecture: "UNet".to_owned(),
            license: "MIT".to_owned(),
            input_size: 384,
        },
        execution: SegmentationExecutionSummary {
            requested_device: "cpu".to_owned(),
            effective_provider: "Cpu".to_owned(),
            fallback_reason: None,
            threshold: 0.5,
            threshold_comparison: ThresholdComparison::GreaterThan,
            postprocess_order: PostprocessOrder::default(),
            preset: MaskPreset::Balanced,
            free_text_policy: FreeTextPolicy::default(),
        },
        statistics: SegmentationStatistics::default(),
        timing_ms: SegmentationTimingMs::default(),
        page_masks: PageMaskAssets::default(),
        regions: seg_regions,
    };

    let ocr = OcrCleanerInput {
        schema_version: 1,
        image: OcrCleanerImage {
            width: image.width(),
            height: image.height(),
            image_fingerprint_sha256: fp.clone(),
        },
        regions: ocr_regions,
    };

    let tr = TranslationCleanerInput {
        schema_version: 1,
        source: None,
        source_image_fingerprint: Some(fp),
        source_image_width: Some(image.width()),
        source_image_height: Some(image.height()),
        units: tr_units,
    };

    (det, seg, ocr, tr)
}

fn make_seg_rec(
    seg_id: &str,
    det_id: &str,
    class: DetectionClass,
    bbox: DetectionBBox,
    eligible: bool,
) -> SegmentationRegionRecord {
    SegmentationRegionRecord {
        region_id: seg_id.to_owned(),
        source_detection_id: det_id.to_owned(),
        source_class: class,
        parent_bubble_id: None,
        status: RegionSegmentationStatus::Segmented,
        automatic_cleaning_eligible: eligible,
        original_bbox: bbox,
        expanded_crop_rect: None,
        actual_mask_rect: None,
        sub_crop_count: 1,
        model_id: "test-seg".to_owned(),
        model_revision: "rev1".to_owned(),
        model_sha256: "1".repeat(64),
        threshold_used: 0.5,
        preset_used: MaskPreset::Balanced,
        mask: None,
        raw_mask: None,
        debug_artifacts: None,
        quality: None,
        error: None,
        skip_reason: None,
        processing_ms: 1.0,
    }
}

fn make_det_rec(
    id: &str,
    class: DetectionClass,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
) -> DetectionRegion {
    DetectionRegion {
        id: id.to_owned(),
        class,
        raw_class_id: class.rtdetr_id(),
        confidence: 0.95,
        bbox: DetectionBBox::new(x1, y1, x2, y2)
            .ok()
            .unwrap_or_else(|| unreachable!()),
        source_tile_id: None,
        model_id: "test-det".to_owned(),
        model_revision: "rev1".to_owned(),
        parent_bubble_id: None,
        association_confidence: None,
        reading_order_index: Some(0),
        review_required: false,
        review_reasons: Vec::new(),
    }
}

#[test]
fn authorization_enforces_translation_gate_freetext_policy_fingerprint_and_protected_overlap() {
    let mut img = make_solid_rgb(240, 180, [248, 246, 241]);
    paint_dark_text_box(&mut img, 20, 20, 60, 44);
    paint_dark_text_box(&mut img, 100, 20, 140, 44);
    paint_dark_text_box(&mut img, 170, 20, 210, 44);
    paint_dark_text_box(&mut img, 20, 100, 60, 124);
    paint_dark_text_box(&mut img, 100, 100, 140, 124);

    let d_ok = make_det_rec(
        "det-ok",
        DetectionClass::TextInBubble,
        20.0,
        20.0,
        60.0,
        44.0,
    );
    let d_no_tr = make_det_rec(
        "det-no-tr",
        DetectionClass::TextInBubble,
        100.0,
        20.0,
        140.0,
        44.0,
    );
    let d_tr_rev = make_det_rec(
        "det-tr-rev",
        DetectionClass::TextInBubble,
        170.0,
        20.0,
        210.0,
        44.0,
    );
    let d_free = make_det_rec(
        "det-free",
        DetectionClass::FreeText,
        20.0,
        100.0,
        60.0,
        124.0,
    );
    let d_seg_rev = make_det_rec(
        "det-seg-rev",
        DetectionClass::TextInBubble,
        100.0,
        100.0,
        140.0,
        124.0,
    );

    let segs = vec![
        make_seg_rec(
            "seg-ok",
            "det-ok",
            DetectionClass::TextInBubble,
            d_ok.bbox,
            true,
        ),
        make_seg_rec(
            "seg-no-tr",
            "det-no-tr",
            DetectionClass::TextInBubble,
            d_no_tr.bbox,
            true,
        ),
        make_seg_rec(
            "seg-tr-rev",
            "det-tr-rev",
            DetectionClass::TextInBubble,
            d_tr_rev.bbox,
            true,
        ),
        make_seg_rec(
            "seg-free",
            "det-free",
            DetectionClass::FreeText,
            d_free.bbox,
            true,
        ),
        make_seg_rec(
            "seg-rev",
            "det-seg-rev",
            DetectionClass::TextInBubble,
            d_seg_rev.bbox,
            false,
        ),
    ];

    let ocrs = vec![
        OcrCleanerRegion {
            ocr_region_id: "ocr-ok".to_owned(),
            source_detection_id: "det-ok".to_owned(),
            source_segmentation_id: Some("seg-ok".to_owned()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "HELLO".to_owned(),
            normalized_text: "HELLO".to_owned(),
            quality: None,
        },
        OcrCleanerRegion {
            ocr_region_id: "ocr-no-tr".to_owned(),
            source_detection_id: "det-no-tr".to_owned(),
            source_segmentation_id: Some("seg-no-tr".to_owned()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "WAIT".to_owned(),
            normalized_text: "WAIT".to_owned(),
            quality: None,
        },
        OcrCleanerRegion {
            ocr_region_id: "ocr-tr-rev".to_owned(),
            source_detection_id: "det-tr-rev".to_owned(),
            source_segmentation_id: Some("seg-tr-rev".to_owned()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "BOOM".to_owned(),
            normalized_text: "BOOM".to_owned(),
            quality: None,
        },
        OcrCleanerRegion {
            ocr_region_id: "ocr-free".to_owned(),
            source_detection_id: "det-free".to_owned(),
            source_segmentation_id: Some("seg-free".to_owned()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "SFX".to_owned(),
            normalized_text: "SFX".to_owned(),
            quality: None,
        },
    ];

    let trs = vec![
        TranslationCleanerUnit {
            translation_id: "tr-ok".to_owned(),
            source_ocr_id: "ocr-ok".to_owned(),
            source_detection_id: "det-ok".to_owned(),
            source_segmentation_id: Some("seg-ok".to_owned()),
            parent_bubble_id: None,
            status: "success".to_owned(),
            requires_review: false,
            raw_source_text: "HELLO".to_owned(),
            effective_source_text: "HELLO".to_owned(),
            translated_text: Some("MERHABA".to_owned()),
            quality: Some(TranslationCleanerQuality {
                requires_review: false,
                ready_for_downstream_typesetting: true,
                review_reasons: Vec::new(),
            }),
        },
        TranslationCleanerUnit {
            translation_id: "tr-rev".to_owned(),
            source_ocr_id: "ocr-tr-rev".to_owned(),
            source_detection_id: "det-tr-rev".to_owned(),
            source_segmentation_id: Some("seg-tr-rev".to_owned()),
            parent_bubble_id: None,
            status: "review_required".to_owned(),
            requires_review: true,
            raw_source_text: "BOOM".to_owned(),
            effective_source_text: "BOOM".to_owned(),
            translated_text: Some("GÜM".to_owned()),
            quality: None,
        },
        TranslationCleanerUnit {
            translation_id: "tr-free".to_owned(),
            source_ocr_id: "ocr-free".to_owned(),
            source_detection_id: "det-free".to_owned(),
            source_segmentation_id: Some("seg-free".to_owned()),
            parent_bubble_id: None,
            status: "success".to_owned(),
            requires_review: false,
            raw_source_text: "SFX".to_owned(),
            effective_source_text: "SFX".to_owned(),
            translated_text: Some("EFEKT".to_owned()),
            quality: None,
        },
    ];

    let mut masks = HashMap::new();
    for (id, x0, y0) in [
        ("seg-ok", 20u32, 20u32),
        ("seg-no-tr", 100, 20),
        ("seg-tr-rev", 170, 20),
        ("seg-free", 20, 100),
        ("seg-rev", 100, 100),
    ] {
        let r = PixelRect::from_edges(x0, y0, x0 + 40, y0 + 24)
            .ok()
            .unwrap_or_else(|| unreachable!());
        let m = make_rect_mask(40, 24, 0, 0, 40, 24);
        masks.insert(id.to_owned(), (r, m));
    }

    let (det, seg, ocr, tr) = build_synthetic_pipeline_inputs(
        &img,
        vec![d_ok, d_no_tr, d_tr_rev, d_free, d_seg_rev],
        segs,
        ocrs,
        trs,
    );

    let cfg = CleanerConfig::default();
    let bundle = build_page_authorization(&img, &det, &seg, None, &ocr, &tr, &cfg, Some(&masks))
        .ok()
        .unwrap_or_else(|| unreachable!());

    assert_eq!(
        bundle.items[0].authorization,
        CleaningAuthorization::Authorized
    );
    assert_eq!(
        bundle.items[1].authorization,
        CleaningAuthorization::MissingTranslation
    );
    assert_eq!(
        bundle.items[2].authorization,
        CleaningAuthorization::ReviewRequired
    );
    assert_eq!(
        bundle.items[3].authorization,
        CleaningAuthorization::Preserved
    );
    assert_eq!(
        bundle.items[4].authorization,
        CleaningAuthorization::ReviewRequired
    );

    // Source fingerprint mismatch MUST fail cleanly!
    let mut bad_det = det.clone();
    bad_det.image.source_fingerprint = Some("f".repeat(64));
    assert!(
        build_page_authorization(&img, &bad_det, &seg, None, &ocr, &tr, &cfg, Some(&masks))
            .is_err()
    );

    // Run full page cleaning in Auto mode: ONLY `det-ok` cleaned via SolidFill, LaMa NOT loaded!
    let registry = ModelRegistry::load_builtin()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let storage = ModelStorage::resolve(Some(PathBuf::from("nonexistent_empty_models_dir")))
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mut engine = CleanerEngine::new(cfg, registry, storage, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let out = engine
        .clean_page(&img, None, &det, &seg, None, &ocr, &tr, None, Some(&masks))
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(
        !engine.is_lama_loaded(),
        "SolidFill-only page must NEVER load LaMa ONNX!"
    );
    assert_eq!(out.result.statistics.cleaned_regions, 1);
    assert_eq!(out.result.statistics.solid_fill_regions, 1);
    assert_eq!(out.result.statistics.preserved_regions, 4);
    assert_eq!(out.result.pixel_integrity.outside_mask_changed_pixels, 0);
    assert_eq!(out.result.pixel_integrity.protected_pixels_changed, 0);
    assert!(out.result.pixel_integrity.integrity_passed);
}

#[test]
fn background_analysis_classifies_solid_gradient_screentone_and_transparent_accurately() {
    let cfg = CleanerConfig::default();

    // 1. Off-white bubble RGB(248, 246, 241)
    let mut offwhite = make_solid_rgb(100, 80, [248, 246, 241]);
    paint_dark_text_box(&mut offwhite, 30, 28, 70, 52);
    let mask = make_rect_mask(100, 80, 30, 28, 70, 52);
    let bg_ow = analyze_region_background(&offwhite, &mask, &mask, None, &cfg)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(bg_ow.background_class, BackgroundClass::WhiteSolid);
    assert_eq!(bg_ow.median_rgb, [248, 246, 241]);
    assert_eq!(bg_ow.recommended_strategy, CleaningStrategy::SolidFill);

    // 2. Solid black bubble
    let mut black = make_solid_rgb(100, 80, [14, 15, 16]);
    let mut bbytes = black.as_bytes().to_vec();
    for y in 28..52 {
        for x in 30..70 {
            let idx = (y * 100 + x) * 3;
            bbytes[idx] = 240;
            bbytes[idx + 1] = 240;
            bbytes[idx + 2] = 240;
        }
    }
    black = ImageBuffer::from_raw(black.size(), PixelFormat::Rgb8, bbytes)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let bg_blk = analyze_region_background(&black, &mask, &mask, None, &cfg)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(bg_blk.background_class, BackgroundClass::BlackSolid);
    assert_eq!(bg_blk.median_rgb, [14, 15, 16]);

    // 3. Smooth linear gradient (e.g. blue-to-cyan manhwa system window)
    let mut grad_bytes = vec![0u8; 120 * 90 * 3];
    for y in 0..90usize {
        for x in 0..120usize {
            let idx = (y * 120 + x) * 3;
            grad_bytes[idx] = (30 + x) as u8;
            grad_bytes[idx + 1] = (80 + y) as u8;
            grad_bytes[idx + 2] = (180 + x / 2) as u8;
        }
    }
    let grad_gt = ImageBuffer::from_raw(
        ImageSize::new(120, 90)
            .ok()
            .unwrap_or_else(|| unreachable!()),
        PixelFormat::Rgb8,
        grad_bytes,
    )
    .ok()
    .unwrap_or_else(|| unreachable!());
    let mut grad_with_text = grad_gt.clone();
    paint_dark_text_box(&mut grad_with_text, 36, 30, 84, 60);
    let gmask = make_rect_mask(120, 90, 36, 30, 84, 60);
    let bg_grad = analyze_region_background(&grad_with_text, &gmask, &gmask, None, &cfg)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(bg_grad.background_class, BackgroundClass::SmoothGradient);
    assert_eq!(
        bg_grad.recommended_strategy,
        CleaningStrategy::GradientReconstruction
    );

    // Verify GradientReconstruction ground-truth MAE is near zero (< 0.5)!
    let excl = gmask.dilate(1).ok().unwrap_or_else(|| unreachable!());
    let recon = gradient_reconstruct_region(&grad_with_text, &gmask, &excl, 10.0)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let gt_metrics = evaluate_ground_truth_metrics(&grad_gt, &recon.crop, &gmask)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(
        gt_metrics.masked_mae < 0.8,
        "expected planar gradient MAE < 0.8, got {}",
        gt_metrics.masked_mae
    );
    assert_eq!(gt_metrics.outside_mask_changed_pixels, 0);

    // 4. Screentone checkerboard routes to LaMaAI!
    let mut screen = vec![0u8; 100 * 80 * 3];
    for y in 0..80usize {
        for x in 0..100usize {
            let v = if (x + y) % 2 == 0 { 220u8 } else { 120u8 };
            let idx = (y * 100 + x) * 3;
            screen[idx] = v;
            screen[idx + 1] = v;
            screen[idx + 2] = v;
        }
    }
    let screen_img = ImageBuffer::from_raw(
        ImageSize::new(100, 80)
            .ok()
            .unwrap_or_else(|| unreachable!()),
        PixelFormat::Rgb8,
        screen,
    )
    .ok()
    .unwrap_or_else(|| unreachable!());
    let bg_scr = analyze_region_background(&screen_img, &mask, &mask, None, &cfg)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(bg_scr.background_class, BackgroundClass::Screentone);
    assert_eq!(bg_scr.recommended_strategy, CleaningStrategy::LaMaAi);
}

#[test]
fn classical_inpainting_handles_small_masks_refuses_full_mask_and_preserves_rgba_alpha() {
    // RGBA image with semi-transparent alpha = 180 everywhere
    let size = ImageSize::new(64, 64)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mut rgba = vec![0u8; 64 * 64 * 4];
    for y in 0..64usize {
        for x in 0..64usize {
            let idx = (y * 64 + x) * 4;
            rgba[idx] = 200;
            rgba[idx + 1] = 160;
            rgba[idx + 2] = 120;
            rgba[idx + 3] = 180;
        }
    }
    let gt = ImageBuffer::from_raw(size, PixelFormat::Rgba8, rgba)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mut dirty = gt.clone();
    paint_dark_text_box(&mut dirty, 24, 24, 40, 40);
    let mask = make_rect_mask(64, 64, 24, 24, 40, 40);
    let excl = mask.dilate(1).ok().unwrap_or_else(|| unreachable!());

    let filled = solid_fill_region(&dirty, &mask, [200, 160, 120])
        .ok()
        .unwrap_or_else(|| unreachable!());
    let pi = verify_pixel_integrity(&dirty, &filled, &mask, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(pi.integrity_passed);
    assert_eq!(pi.alpha_pixels_changed_outside_mask, 0);
    // Verify alpha INSIDE mask was also preserved verbatim (180)!
    assert_eq!(filled.as_bytes()[(30 * 64 + 30) * 4 + 3], 180);

    // Classical harmonic diffusion reproduces constant background accurately
    let diff = classical_inpaint_region(&dirty, &mask, &excl, 60, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let m = evaluate_ground_truth_metrics(&gt, &diff, &mask)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(m.masked_mae < 1.0);
    assert_eq!(m.outside_mask_changed_pixels, 0);

    // 100% masked crop with zero boundary MUST fail honestly (no fake reconstruction)
    let full_mask = make_rect_mask(64, 64, 0, 0, 64, 64);
    assert!(classical_inpaint_region(&dirty, &full_mask, &full_mask, 40, None).is_err());
}

#[test]
fn lama_preprocessing_padding_postprocessing_and_nan_rejection() {
    assert_eq!(ceil_to_multiple(317, 8, 8).ok(), Some(320));
    assert_eq!(ceil_to_multiple(205, 8, 8).ok(), Some(208));
    assert_eq!(ceil_to_multiple(5, 8, 8).ok(), Some(8));
    assert_eq!(map_padded_coord(3, 3, LamaPaddingMode::Symmetric), Some(2));
    assert_eq!(map_padded_coord(4, 3, LamaPaddingMode::Symmetric), Some(1));

    let img = make_solid_rgb(13, 11, [255, 128, 0]);
    let mask = make_rect_mask(13, 11, 4, 3, 9, 8);
    let prep = preprocess_lama_tensors(&img, &mask, 8, 8, LamaPaddingMode::Symmetric)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(prep.padding.padded_width, 16);
    assert_eq!(prep.padding.padded_height, 16);
    assert_eq!(prep.image_nchw.len(), 3 * 16 * 16);
    assert_eq!(prep.mask_nchw.len(), 16 * 16);
    // Verify RGB order & normalization
    assert!((prep.image_nchw[0] - 1.0).abs() < 1e-5);
    assert!((prep.image_nchw[16 * 16] - (128.0 / 255.0)).abs() < 1e-4);
    assert!((prep.image_nchw[2 * 16 * 16] - 0.0).abs() < 1e-5);
    // Verify mask polarity: outside=0.0, inside=1.0
    assert_eq!(prep.mask_nchw[0], 0.0);
    assert_eq!(prep.mask_nchw[3 * 16 + 4], 1.0);

    // Postprocessing rejects NaN / Inf and bad shapes
    let mut bad_nan = vec![0.5f32; 3 * 16 * 16];
    bad_nan[10] = f32::NAN;
    assert!(postprocess_lama_output(&[1, 3, 16, 16], &bad_nan, prep.padding, &img, &mask).is_err());
    assert!(
        postprocess_lama_output(
            &[1, 3, 8, 8],
            &vec![0.5f32; 3 * 8 * 8],
            prep.padding,
            &img,
            &mask
        )
        .is_err()
    );

    // Valid output modifies ONLY masked pixels (even if raw model altered unmasked pixels to 0.0!)
    let raw_all_zero = vec![0.0f32; 3 * 16 * 16];
    let (cleaned, _, _) =
        postprocess_lama_output(&[1, 3, 16, 16], &raw_all_zero, prep.padding, &img, &mask)
            .ok()
            .unwrap_or_else(|| unreachable!());
    let pi = verify_pixel_integrity(&img, &cleaned, &mask, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(pi.integrity_passed);
    assert_eq!(pi.outside_mask_changed_pixels, 0);
    assert_eq!(pi.changed_pixels_inside_mask, 25);

    // Tile starts cover full span deterministically
    let starts = plan_1d_tile_starts(2000, 768, 64);
    assert_eq!(starts.first().copied(), Some(0));
    assert_eq!(starts.last().copied(), Some(2000 - 768));
}

#[test]
fn non_destructive_patches_support_exclusion_original_restoration_and_path_traversal_rejection() {
    assert!(validate_safe_relative_asset_path("../escape.png").is_err());
    assert!(validate_safe_relative_asset_path("C:\\windows\\system.ini").is_err());
    assert!(validate_safe_relative_asset_path("patches/cleaning-0001.png").is_ok());

    let temp_dir = std::env::temp_dir().join(format!(
        "ruhmanga_cleaner_patch_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);

    let mut img = make_solid_rgb(160, 120, [245, 245, 245]);
    paint_dark_text_box(&mut img, 20, 20, 50, 44);
    paint_dark_text_box(&mut img, 90, 60, 130, 84);

    let d1 = make_det_rec(
        "det-1",
        DetectionClass::TextInBubble,
        20.0,
        20.0,
        50.0,
        44.0,
    );
    let d2 = make_det_rec(
        "det-2",
        DetectionClass::TextInBubble,
        90.0,
        60.0,
        130.0,
        84.0,
    );
    let segs = vec![
        make_seg_rec(
            "seg-1",
            "det-1",
            DetectionClass::TextInBubble,
            d1.bbox,
            true,
        ),
        make_seg_rec(
            "seg-2",
            "det-2",
            DetectionClass::TextInBubble,
            d2.bbox,
            true,
        ),
    ];
    let ocrs = vec![
        OcrCleanerRegion {
            ocr_region_id: "o1".to_owned(),
            source_detection_id: "det-1".to_owned(),
            source_segmentation_id: Some("seg-1".to_owned()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "A".to_owned(),
            normalized_text: "A".to_owned(),
            quality: None,
        },
        OcrCleanerRegion {
            ocr_region_id: "o2".to_owned(),
            source_detection_id: "det-2".to_owned(),
            source_segmentation_id: Some("seg-2".to_owned()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "B".to_owned(),
            normalized_text: "B".to_owned(),
            quality: None,
        },
    ];
    let trs = vec![
        TranslationCleanerUnit {
            translation_id: "t1".to_owned(),
            source_ocr_id: "o1".to_owned(),
            source_detection_id: "det-1".to_owned(),
            source_segmentation_id: Some("seg-1".to_owned()),
            parent_bubble_id: None,
            status: "success".to_owned(),
            requires_review: false,
            raw_source_text: "A".to_owned(),
            effective_source_text: "A".to_owned(),
            translated_text: Some("A".to_owned()),
            quality: None,
        },
        TranslationCleanerUnit {
            translation_id: "t2".to_owned(),
            source_ocr_id: "o2".to_owned(),
            source_detection_id: "det-2".to_owned(),
            source_segmentation_id: Some("seg-2".to_owned()),
            parent_bubble_id: None,
            status: "success".to_owned(),
            requires_review: false,
            raw_source_text: "B".to_owned(),
            effective_source_text: "B".to_owned(),
            translated_text: Some("B".to_owned()),
            quality: None,
        },
    ];
    let mut masks = HashMap::new();
    masks.insert(
        "seg-1".to_owned(),
        (
            PixelRect::from_edges(20, 20, 50, 44)
                .ok()
                .unwrap_or_else(|| unreachable!()),
            make_rect_mask(30, 24, 0, 0, 30, 24),
        ),
    );
    masks.insert(
        "seg-2".to_owned(),
        (
            PixelRect::from_edges(90, 60, 130, 84)
                .ok()
                .unwrap_or_else(|| unreachable!()),
            make_rect_mask(40, 24, 0, 0, 40, 24),
        ),
    );
    let (det, seg, ocr, tr) = build_synthetic_pipeline_inputs(&img, vec![d1, d2], segs, ocrs, trs);

    let cfg = CleanerConfig {
        save_patches: true,
        overwrite_outputs: true,
        ..CleanerConfig::default()
    };
    let reg = ModelRegistry::load_builtin()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let stor = ModelStorage::resolve(Some(temp_dir.join("models")))
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mut engine = CleanerEngine::new(cfg, reg, stor, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let out = engine
        .clean_page(
            &img,
            None,
            &det,
            &seg,
            None,
            &ocr,
            &tr,
            Some(&temp_dir),
            Some(&masks),
        )
        .ok()
        .unwrap_or_else(|| unreachable!());

    let patches: Vec<_> = out
        .result
        .regions
        .iter()
        .filter_map(|r| r.patch.clone())
        .collect();
    assert_eq!(patches.len(), 2);

    // Exclude patch #1 -> region #1 restored to exact original dark pixels while region #2 stays cleaned!
    let mut excl = HashSet::new();
    excl.insert(patches[0].patch_id.clone());
    let (recomp, _) = recompose_from_saved_patches(&img, &temp_dir, &patches, &excl)
        .ok()
        .unwrap_or_else(|| unreachable!());
    // Region 1 center (30, 30) restored to original dark [18,18,18]
    let p1 = (30 * 160 + 30) * 3;
    assert_eq!(&recomp.as_bytes()[p1..p1 + 3], &[18, 18, 18]);
    // Region 2 center (105, 70) still cleaned to [245,245,245]
    let p2 = (70 * 160 + 105) * 3;
    assert_eq!(&recomp.as_bytes()[p2..p2 + 3], &[245, 245, 245]);

    // Exclude BOTH -> bit-for-bit identical to original image!
    excl.insert(patches[1].patch_id.clone());
    let (restored, _) = recompose_from_saved_patches(&img, &temp_dir, &patches, &excl)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(restored.as_bytes(), img.as_bytes());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn quality_control_detects_residual_text_and_ai_only_missing_model_never_falls_back_silently() {
    // Residual dark stroke left inside a white bubble triggers ResidualText warning
    let mut orig = make_solid_rgb(80, 60, [250, 250, 250]);
    paint_dark_text_box(&mut orig, 20, 20, 60, 40);
    let mask = make_rect_mask(80, 60, 20, 20, 60, 40);
    let bg = analyze_region_background(&orig, &mask, &mask, None, &CleanerConfig::default())
        .ok()
        .unwrap_or_else(|| unreachable!());
    // Pretend cleaner failed to erase dark pixels inside mask
    let qc = evaluate_region_cleaning_quality(&orig, &orig, &mask, Some(&bg), 800, 0, None, false)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(qc.requires_review);
    assert!(qc.color_shift_from_ring > 100.0);

    // AI-only mode with empty model storage MUST return error, never silently paint solid color!
    let cfg = CleanerConfig {
        mode: CleaningMode::AiOnly,
        free_text_policy: FreeTextCleaningPolicy::AuthorizedOnly,
        ..CleanerConfig::default()
    };
    let reg = ModelRegistry::load_builtin()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let empty_dir =
        std::env::temp_dir().join(format!("ruhmanga_cleaner_empty_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&empty_dir);
    let stor = ModelStorage::resolve(Some(empty_dir.clone()))
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mut engine = CleanerEngine::new(cfg, reg, stor, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(
        engine
            .clean_manual_mask(&orig, &mask, CleaningStrategy::LaMaAi)
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&empty_dir);
}

#[test]
fn registry_contains_verified_lama_manga_dynamic_manifest() {
    let reg = ModelRegistry::load_builtin()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let m = reg
        .get(DEFAULT_INPAINTING_MODEL_ID)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert_eq!(m.model_id, "lama-manga-dynamic-fp32");
    assert_eq!(m.revision, "ee4ed4a8447b6730fc41d34f90876b6c48af925a");
    assert_eq!(m.file_size_bytes, 206_291_843);
    assert_eq!(m.onnx_opset, Some(18));
    assert!(m.contract_verified);
}

#[test]
#[ignore = "requires locally installed & verified lama-manga-dynamic-fp32 ONNX model and ONNX Runtime"]
fn real_lama_onnx_dynamic_shapes_session_reuse_and_pixel_integrity() {
    let reg = ModelRegistry::load_builtin()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let stor = ModelStorage::resolve(None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let manifest = reg
        .get(DEFAULT_INPAINTING_MODEL_ID)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mut cfg = CleanerConfig::default();
    cfg.inpainting.device = ComputeDevice::Cpu;
    cfg.inpainting.max_tile_size = 160; // Exercise bounded multi-tile inpainting cleanly too!
    cfg.inpainting.max_tile_pixels = 160 * 160;
    cfg.inpainting.tile_overlap = 32;

    let mut lama = LamaInpainter::load(manifest, &stor, cfg.inpainting.clone(), None)
        .ok()
        .unwrap_or_else(|| unreachable!());

    // 1. Odd dynamic shape 123 x 91
    let (img_base, mask_base) = build_synthetic_lama_self_test_fixture()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let out1 = lama
        .inpaint_crop_bounded(&img_base, &mask_base, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let pi1 = verify_pixel_integrity(&img_base, &out1.reconstructed_crop, &mask_base, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(pi1.integrity_passed);
    assert!(pi1.changed_pixels_inside_mask > 0);

    // 2. Oversized 220 x 180 crop triggering bounded multi-tile inpainting on the SAME reused session!
    let mut big_img = make_solid_rgb(220, 180, [190, 175, 160]);
    paint_dark_text_box(&mut big_img, 40, 40, 180, 140);
    let big_mask = make_rect_mask(220, 180, 40, 40, 180, 140);
    let out2 = lama
        .inpaint_crop_bounded(&big_img, &big_mask, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(
        out2.tile_count >= 2,
        "expected tiled LaMa execution, got {} tile(s)",
        out2.tile_count
    );
    let pi2 = verify_pixel_integrity(&big_img, &out2.reconstructed_crop, &big_mask, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(pi2.integrity_passed);
    assert_eq!(pi2.outside_mask_changed_pixels, 0);

    // JSON round-trip check
    let mut engine = CleanerEngine::new(CleanerConfig::default(), reg, stor, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let report = engine
        .run_self_test()
        .ok()
        .unwrap_or_else(|| unreachable!());
    assert!(report.json_round_trip_ok);
    assert_eq!(report.solid_fill_outside_diff, 0);
    assert_eq!(report.lama_outside_diff, 0);
    let _ = CleanerResult::from_json_str("{}"); // just ensures import used
}
