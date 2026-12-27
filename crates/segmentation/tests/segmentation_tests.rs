//! Comprehensive offline unit/integration tests for `ruhmanga-segmentation` plus an
//! opt-in real-model integration test (`cargo test -p ruhmanga-segmentation -- --ignored`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion,
    DetectionResult, DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary,
    ImageRefSummary, ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, LetterboxAlignment, MaskBuffer, MaskKind, PixelFormat,
    PixelRect,
};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{
    DEFAULT_SEGMENTATION_MODEL_ID, DISTILL_SEGMENTATION_MODEL_ID, ModelRegistry, ModelStorage,
};
use ruhmanga_segmentation::{
    CropExpansionConfig, FreeTextPolicy, MaskPreset, MaskReviewReason, PageMaskComposer,
    PostprocessOrder, ProbabilityMap, QualityThresholds, RefinementConfig,
    SEGMENTATION_SCHEMA_VERSION, SegmentationConfig, SegmentationError, SegmentationModelContract,
    SegmentationResult, SourceValidationPolicy, SubCropConfig, TextMaskSegmenter,
    ThresholdComparison, apply_artwork_protection, decode_probability_output,
    evaluate_mask_quality, plan_region_crop, prepare_segmentation_input, refine_binary_mask,
    render_mask_overlay, render_probability_heatmap, save_binary_mask_png,
    validate_relative_asset_path, validate_source_image_match,
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "ruhmanga_seg_test_{label}_{}_{nanos}",
        std::process::id()
    ))
}

fn make_detection_region(
    id: &str,
    class: DetectionClass,
    bbox: [f64; 4],
    confidence: f32,
    parent_bubble_id: Option<&str>,
) -> Result<DetectionRegion, Box<dyn std::error::Error>> {
    Ok(DetectionRegion {
        id: id.to_owned(),
        class,
        raw_class_id: class.rtdetr_id(),
        confidence,
        bbox: DetectionBBox::new(bbox[0], bbox[1], bbox[2], bbox[3])?,
        source_tile_id: None,
        model_id: "comic-text-bubble-rtdetr-v2-fp32".to_owned(),
        model_revision: "rev".to_owned(),
        parent_bubble_id: parent_bubble_id.map(ToOwned::to_owned),
        association_confidence: parent_bubble_id.map(|_| 0.95),
        reading_order_index: Some(0),
        review_required: false,
        review_reasons: Vec::new(),
    })
}

fn make_detection_result(
    image: &ImageBuffer,
    include_fingerprint: bool,
    regions: Vec<DetectionRegion>,
) -> DetectionResult {
    DetectionResult {
        schema_version: DETECTION_SCHEMA_VERSION,
        image: ImageRefSummary {
            width: image.width(),
            height: image.height(),
            source_fingerprint: if include_fingerprint {
                Some(compute_image_fingerprint(image))
            } else {
                None
            },
        },
        model: ModelRefSummary {
            id: "comic-text-bubble-rtdetr-v2-fp32".to_owned(),
            revision: "rev".to_owned(),
            sha256: "0".repeat(64),
            architecture: "RT-DETR-v2".to_owned(),
        },
        config: DetectionConfig::default(),
        execution: ExecutionSummary {
            requested_device: "cpu".to_owned(),
            effective_provider: "CPUExecutionProvider".to_owned(),
            fallback_reason: None,
            tile_mode_requested: DetectionTileMode::Auto,
            tile_mode_effective: DetectionTileMode::FullImage,
            tile_count: 1,
            reading_order_mode: ReadingOrderMode::MangaRtl,
        },
        tiles: Vec::new(),
        statistics: DetectionStatistics::default(),
        timing_ms: DetectionTimingMs::default(),
        regions,
    }
}

#[test]
fn manifest_contracts_parse_primary_and_distill_with_distinct_settings()
-> Result<(), Box<dyn std::error::Error>> {
    let reg = ModelRegistry::load_builtin()?;
    let primary = reg.get(DEFAULT_SEGMENTATION_MODEL_ID)?;
    let c1 = SegmentationModelContract::from_manifest(primary)?;
    assert_eq!(c1.input_name, "image");
    assert_eq!(c1.output_name, "prob");
    assert_eq!(c1.input_size, 384);
    assert_eq!(c1.letterbox_alignment, LetterboxAlignment::TopLeft);
    assert_eq!(c1.threshold_comparison, ThresholdComparison::GreaterThan);
    assert!(c1.normalization_embedded);
    assert!(c1.sigmoid_embedded);

    let distill = reg.get(DISTILL_SEGMENTATION_MODEL_ID)?;
    let c2 = SegmentationModelContract::from_manifest(distill)?;
    assert_eq!(c2.input_name, "image");
    assert_eq!(c2.output_name, "mask");
    assert_eq!(c2.input_size, 256);
    assert_eq!(c2.letterbox_alignment, LetterboxAlignment::Center);
    assert_eq!(c2.threshold_comparison, ThresholdComparison::GreaterOrEqual);
    assert!(c2.predicts_glyph_strokes);
    assert!(!distill.license.eq_ignore_ascii_case("MIT"));
    Ok(())
}

#[test]
fn preprocessing_handles_rgb_rgba_grayscale_odd_non_square_and_extreme_subcrops()
-> Result<(), Box<dyn std::error::Error>> {
    let reg = ModelRegistry::load_builtin()?;
    let c1 = SegmentationModelContract::from_manifest(reg.get(DEFAULT_SEGMENTATION_MODEL_ID)?)?;
    let limits = ImageLimits::default();

    for fmt in [
        PixelFormat::Rgb8,
        PixelFormat::Rgba8,
        PixelFormat::Grayscale8,
    ] {
        let fill: &[u8] = match fmt {
            PixelFormat::Rgb8 => &[100, 150, 200],
            PixelFormat::Rgba8 => &[100, 150, 200, 128],
            PixelFormat::Grayscale8 => &[90],
        };
        let crop = ImageBuffer::filled(ImageSize::new(137, 53)?, fmt, fill)?;
        let prep =
            prepare_segmentation_input(&crop, 12, 34, ImageSize::new(800, 1200)?, &c1, &limits)?;
        assert_eq!(prep.tensor.shape, vec![1, 3, 384, 384]);
        assert_eq!(prep.resize.padding.left, 0);
        assert_eq!(prep.resize.padding.top, 0);
        assert!(prep.resize.padding.bottom > 0);
    }

    // Extreme aspect ratio tall vertical text region triggers overlapping sub-crops
    let tall_det = make_detection_region(
        "region-tall",
        DetectionClass::TextInBubble,
        [40.0, 20.0, 110.0, 1400.0],
        0.92,
        None,
    )?;
    let plan = plan_region_crop(
        &tall_det,
        None,
        ImageSize::new(400, 2000)?,
        &CropExpansionConfig::default(),
        &SubCropConfig::default(),
        &limits,
        8.0,
    )?;
    assert!(plan.extreme_aspect_ratio);
    assert!(plan.sub_crops.len() >= 2);
    Ok(())
}

#[test]
fn postprocessing_compares_upstream_vs_prob_first_and_merges_subcrops()
-> Result<(), Box<dyn std::error::Error>> {
    let reg = ModelRegistry::load_builtin()?;
    let c1 = SegmentationModelContract::from_manifest(reg.get(DEFAULT_SEGMENTATION_MODEL_ID)?)?;
    let crop = ImageBuffer::filled(
        ImageSize::new(200, 100)?,
        PixelFormat::Rgb8,
        &[255, 255, 255],
    )?;
    let prep = prepare_segmentation_input(
        &crop,
        0,
        0,
        ImageSize::new(200, 100)?,
        &c1,
        &ImageLimits::default(),
    )?;

    let mut prob_canvas = vec![0.05_f32; 384 * 384];
    for y in 40..120 {
        for x in 60..220 {
            prob_canvas[y * 384 + x] = 0.92;
        }
    }
    let dec_a = decode_probability_output(
        &[1, 1, 384, 384],
        &prob_canvas,
        &prep.resize,
        0.5,
        ThresholdComparison::GreaterThan,
        PostprocessOrder::UpstreamMaskFirst,
    )?;
    let dec_b = decode_probability_output(
        &[1, 1, 384, 384],
        &prob_canvas,
        &prep.resize,
        0.5,
        ThresholdComparison::GreaterThan,
        PostprocessOrder::ProbResizeFirst,
    )?;
    assert_eq!(dec_a.raw_binary_mask.size(), ImageSize::new(200, 100)?);
    assert_eq!(dec_b.raw_binary_mask.size(), ImageSize::new(200, 100)?);
    assert!(dec_a.raw_binary_mask.as_bytes().contains(&255));
    assert!(dec_b.raw_binary_mask.as_bytes().contains(&255));

    // Sub-crop probability max-merge check
    let mut merged = ProbabilityMap::zeros(ImageSize::new(100, 100)?)?;
    let sub1 = ProbabilityMap {
        width: 60,
        height: 100,
        values: vec![0.4; 60 * 100],
    };
    let sub2 = ProbabilityMap {
        width: 60,
        height: 100,
        values: vec![0.8; 60 * 100],
    };
    merged.merge_max_at(&sub1, PixelRect::from_xywh(0, 0, 60, 100)?)?;
    merged.merge_max_at(&sub2, PixelRect::from_xywh(40, 0, 60, 100)?)?;
    assert!((merged.values[10] - 0.4).abs() < 1e-6);
    assert!((merged.values[50] - 0.8).abs() < 1e-6);
    Ok(())
}

#[test]
fn quality_analysis_flags_empty_full_edge_uncertain_and_free_text_review()
-> Result<(), Box<dyn std::error::Error>> {
    let size = ImageSize::new(60, 40)?;
    let crop = ImageBuffer::filled(size, PixelFormat::Rgb8, &[255, 255, 255])?;
    let det_free = make_detection_region(
        "r-free",
        DetectionClass::FreeText,
        [10.0, 10.0, 70.0, 50.0],
        0.35, // low confidence
        None,
    )?;

    // 1. Empty mask case
    let empty_mask = MaskBuffer::zeros(size, MaskKind::Binary)?;
    let prob_uncertain = ProbabilityMap {
        width: 60,
        height: 40,
        values: vec![0.45; 60 * 40], // uncertain band!
    };
    let ref_out = refine_binary_mask(
        &empty_mask,
        det_free.class,
        MaskPreset::Balanced,
        size.full_rect(),
        &RefinementConfig::default(),
    )?;
    let prot_out = apply_artwork_protection(
        &crop,
        &empty_mask,
        &ref_out.refined_mask,
        det_free.class,
        None,
        true,
    )?;
    let (q, eligible) = evaluate_mask_quality(
        &det_free,
        &prob_uncertain,
        &prot_out.protected_mask,
        &ref_out,
        &prot_out,
        false,
        FreeTextPolicy::SegmentForReview,
        &RefinementConfig::default(),
        &QualityThresholds::default(),
    );
    assert!(!eligible);
    assert!(q.requires_review);
    assert!(q.review_reasons.contains(&MaskReviewReason::EmptyMask));
    assert!(
        q.review_reasons
            .contains(&MaskReviewReason::LowDetectionConfidence)
    );
    assert!(
        q.review_reasons
            .contains(&MaskReviewReason::UncertainSegmentation)
    );
    assert!(
        q.review_reasons
            .contains(&MaskReviewReason::FreeTextReviewRequired)
    );

    // 2. Full-region mask case
    let full_mask = MaskBuffer::from_raw(size, MaskKind::Binary, vec![255; 60 * 40])?;
    let prob_full = ProbabilityMap {
        width: 60,
        height: 40,
        values: vec![0.99; 60 * 40],
    };
    let ref_full = refine_binary_mask(
        &full_mask,
        det_free.class,
        MaskPreset::Raw,
        size.full_rect(),
        &RefinementConfig::default(),
    )?;
    let prot_full = apply_artwork_protection(
        &crop,
        &full_mask,
        &ref_full.refined_mask,
        det_free.class,
        None,
        true,
    )?;
    let (q2, eligible2) = evaluate_mask_quality(
        &det_free,
        &prob_full,
        &prot_full.protected_mask,
        &ref_full,
        &prot_full,
        false,
        FreeTextPolicy::Conservative,
        &RefinementConfig::default(),
        &QualityThresholds::default(),
    );
    assert!(!eligible2);
    assert!(
        q2.review_reasons
            .contains(&MaskReviewReason::NearFullRegionMask)
    );
    assert!(
        q2.review_reasons
            .contains(&MaskReviewReason::ExcessiveCoverage)
    );
    assert!(
        q2.review_reasons
            .contains(&MaskReviewReason::BoundaryContact)
    );
    Ok(())
}

#[test]
fn security_source_validation_path_traversal_and_overwrite_protection()
-> Result<(), Box<dyn std::error::Error>> {
    let img_a = ImageBuffer::filled(
        ImageSize::new(200, 200)?,
        PixelFormat::Rgb8,
        &[255, 255, 255],
    )?;
    let img_b = ImageBuffer::filled(ImageSize::new(200, 200)?, PixelFormat::Rgb8, &[10, 20, 30])?;

    let det_a = make_detection_result(&img_a, true, Vec::new());
    let fp_a = compute_image_fingerprint(&img_a);
    let fp_b = compute_image_fingerprint(&img_b);

    // Same image matches strictly
    assert!(validate_source_image_match(
        img_a.size(),
        &fp_a,
        &det_a,
        SourceValidationPolicy::Strict
    )?);

    // Same dimensions, DIFFERENT pixels -> must fail!
    assert!(matches!(
        validate_source_image_match(img_b.size(), &fp_b, &det_a, SourceValidationPolicy::Strict),
        Err(SegmentationError::SourceImageMismatch { .. })
    ));

    // Legacy detection JSON (no fingerprint): Strict rejects, AllowUnverifiedLegacy accepts with false
    let det_legacy = make_detection_result(&img_a, false, Vec::new());
    assert!(matches!(
        validate_source_image_match(
            img_a.size(),
            &fp_a,
            &det_legacy,
            SourceValidationPolicy::Strict
        ),
        Err(SegmentationError::UnverifiedSourceImage { .. })
    ));
    assert!(!validate_source_image_match(
        img_a.size(),
        &fp_a,
        &det_legacy,
        SourceValidationPolicy::AllowUnverifiedLegacy
    )?);

    // Path traversal & absolute paths rejected
    assert!(validate_relative_asset_path("../evil.png").is_err());
    assert!(validate_relative_asset_path("C:/Windows/evil.png").is_err());
    assert!(validate_relative_asset_path("masks\\bad.png").is_err());
    assert!(validate_relative_asset_path("masks/region-0001.png").is_ok());

    // Overwrite protection & lossless PNG persistence
    let tmp = unique_temp_dir("overwrite");
    let limits = ImageLimits::default();
    let mask = MaskBuffer::from_raw(ImageSize::new(16, 16)?, MaskKind::Binary, vec![255; 256])?;
    let saved = save_binary_mask_png(&mask, &tmp, "masks/r1.png", 0, 0, "test", false, &limits)?;
    assert!(saved.sha256.is_some());
    // Second write with overwrite=false must fail!
    assert!(
        save_binary_mask_png(&mask, &tmp, "masks/r1.png", 0, 0, "test", false, &limits).is_err()
    );
    // With overwrite=true succeeds
    save_binary_mask_png(&mask, &tmp, "masks/r1.png", 0, 0, "test", true, &limits)?;

    // Overlay & heatmap do not mutate source
    let img_clone = img_a.clone();
    let mut comp = PageMaskComposer::new(img_a.size(), false)?;
    comp.compose_region(
        PixelRect::from_xywh(10, 10, 16, 16)?,
        &mask,
        true,
        false,
        None,
    )?;
    let (_, auto_m, rev_m, _) = comp.finish()?;
    let ov = render_mask_overlay(&img_a, &auto_m, &rev_m, None, 0.5, None)?;
    assert_eq!(img_a, img_clone);
    assert!(img_a.diff_pixel_count(&ov)? > 0);

    let hm = render_probability_heatmap(&ProbabilityMap {
        width: 16,
        height: 16,
        values: vec![0.75; 256],
    })?;
    assert_eq!(hm.size(), ImageSize::new(16, 16)?);

    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

/// Opt-in real-model CPU integration test (`cargo test -p ruhmanga-segmentation --release -- --ignored`).
#[test]
#[ignore = "requires locally installed & verified comic-text-mask-fp32 model (run with --ignored)"]
fn real_comic_text_mask_cpu_segmentation_and_session_reuse()
-> Result<(), Box<dyn std::error::Error>> {
    let reg = ModelRegistry::load_builtin()?;
    let manifest = reg.get(DEFAULT_SEGMENTATION_MODEL_ID)?;
    let storage = ModelStorage::resolve(None)?;
    let limits = ImageLimits::default();

    // Build deterministic synthetic comic image with clear dark text bars inside white bubble
    let size = ImageSize::new(400, 300)?;
    let mut bytes = vec![245u8; 400 * 300 * 3];
    // Draw bold high-contrast text-like block letters inside [80..320, 80..220]
    for y in 110..190 {
        for x in 110..290 {
            let letter_stroke = ((x - 110) % 30) < 8 || ((y - 110) % 40) < 8;
            if letter_stroke {
                let off = (y * 400 + x) * 3;
                bytes[off] = 10;
                bytes[off + 1] = 10;
                bytes[off + 2] = 10;
            }
        }
    }
    let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
    let img_orig = img.clone();

    let bubble = make_detection_region(
        "region-0001",
        DetectionClass::Bubble,
        [40.0, 40.0, 360.0, 260.0],
        0.97,
        None,
    )?;
    let text = make_detection_region(
        "region-0002",
        DetectionClass::TextInBubble,
        [95.0, 95.0, 305.0, 205.0],
        0.95,
        Some("region-0001"),
    )?;
    let det = make_detection_result(&img, true, vec![bubble, text]);

    let cfg = SegmentationConfig {
        device: ComputeDevice::Cpu,
        generate_debug_artifacts: true,
        generate_heatmaps: true,
        overwrite: true,
        ..SegmentationConfig::default()
    };
    let mut seg = TextMaskSegmenter::load(manifest, &storage, &RuntimeConfig::discover(), cfg)?;
    let out_dir = unique_temp_dir("real_model");
    let res = seg.segment(&img, &det, Some(&out_dir), &limits)?;

    assert_eq!(res.schema_version, SEGMENTATION_SCHEMA_VERSION);
    assert_eq!(res.statistics.skipped_regions, 1); // bubble skipped
    assert_eq!(res.statistics.segmented_regions, 1);
    assert_eq!(res.statistics.failed_regions, 0);
    assert_eq!(img, img_orig); // source never mutated

    // Verify JSON round-trip and persisted lossless PNGs
    let json_raw = std::fs::read_to_string(out_dir.join("result.json"))?;
    let reparsed = SegmentationResult::from_json_str(&json_raw)?;
    assert_eq!(reparsed.regions.len(), 2);
    assert!(out_dir.join("page_candidate_mask.png").is_file());
    assert!(out_dir.join("page_automatic_cleaning_mask.png").is_file());
    assert!(out_dir.join("page_review_mask.png").is_file());
    assert!(out_dir.join("page_mask_overlay.png").is_file());

    // Verify second run reuses the exact same session cleanly
    let res2 = seg.segment(&img, &det, None, &limits)?;
    assert_eq!(
        res2.statistics.segmented_regions,
        res.statistics.segmented_regions
    );
    let _ = std::fs::remove_dir_all(&out_dir);
    Ok(())
}
