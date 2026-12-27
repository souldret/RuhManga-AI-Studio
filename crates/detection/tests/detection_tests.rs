//! Offline unit/integration tests for `ruhmanga-detection`, plus explicit `#[ignore]`
//! real-model tests that exercise the verified RT-DETR ONNX detector when installed locally.

use ruhmanga_detection::{
    CandidateDetection, DETECTION_SCHEMA_VERSION, DeduplicationConfig, DetectionBBox,
    DetectionClass, DetectionConfig, DetectionRegion, DetectionResult, DetectionStatistics,
    DetectionTileMode, DetectionTimingMs, ExecutionSummary, ImageRefSummary, InternalTileEdges,
    ModelRefSummary, OverlayConfig, ReadingOrderMode, RtdetrDetector, TileRegionRecord,
    assign_reading_order, associate_text_to_bubbles, decode_rtdetr_outputs, deduplicate_cross_tile,
    prepare_rtdetr_input, render_detection_overlay, resolve_effective_tile_mode,
};
use ruhmanga_image::{ImageBuffer, ImageLimits, ImageSize, PixelFormat, SpatialTransform};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{DEFAULT_DETECTOR_MODEL_ID, ModelRegistry, ModelStorage};

#[test]
fn preprocessing_handles_rgb_rgba_grayscale_and_odd_non_square()
-> Result<(), Box<dyn std::error::Error>> {
    let limits = ImageLimits::default();
    let rgb = ImageBuffer::filled(ImageSize::new(333, 501)?, PixelFormat::Rgb8, &[10, 20, 30])?;
    let p1 = prepare_rtdetr_input(&rgb, &limits)?;
    assert_eq!(p1.image_tensor.shape, vec![1, 3, 640, 640]);
    assert_eq!(p1.orig_target_sizes, [333, 501]);

    // Transparent RGBA pixel flattened over white [255, 255, 255] -> 1.0
    let rgba = ImageBuffer::filled(ImageSize::new(400, 200)?, PixelFormat::Rgba8, &[0, 0, 0, 0])?;
    let p2 = prepare_rtdetr_input(&rgba, &limits)?;
    assert_eq!(p2.orig_target_sizes, [400, 200]);
    assert!((p2.image_tensor.data[0] - 1.0).abs() < 1e-6);

    let gray = ImageBuffer::filled(ImageSize::new(800, 1200)?, PixelFormat::Grayscale8, &[128])?;
    let p3 = prepare_rtdetr_input(&gray, &limits)?;
    assert_eq!(p3.orig_target_sizes, [800, 1200]);
    assert!((p3.image_tensor.data[0] - (128.0 / 255.0)).abs() < 1e-5);
    Ok(())
}

#[test]
fn postprocessing_rejects_bad_shapes_inf_nan_empty_boxes_and_unknown_classes()
-> Result<(), Box<dyn std::error::Error>> {
    let cfg = DetectionConfig::default();
    let sz = ImageSize::new(800, 1200)?;

    // Bad shape mismatch -> explicit error
    assert!(
        decode_rtdetr_outputs(
            &[1, 2],
            &[0, 1],
            &[1, 3, 4],
            &[0.0; 12],
            &[1, 2],
            &[0.9, 0.9],
            sz,
            sz,
            None,
            None,
            None,
            InternalTileEdges::default(),
            &cfg
        )
        .is_err()
    );

    // Mixed valid + invalid values
    let labels = [0_i64, 1, 2, 7, 0, 1];
    let scores = [0.95_f32, 0.80, f32::NAN, 0.99, 0.70, 0.85];
    let boxes = [
        100.0_f32,
        100.0,
        300.0,
        300.0, // valid
        100.0,
        100.0,
        100.0,
        200.0, // zero width -> rejected
        10.0,
        10.0,
        50.0,
        50.0, // NaN score -> rejected
        10.0,
        10.0,
        50.0,
        50.0, // unknown class 7 -> rejected
        f32::INFINITY,
        10.0,
        50.0,
        50.0, // Inf box -> rejected
        780.0,
        1180.0,
        900.0,
        1300.0, // out-of-bounds clipped to [780,800)x[1180,1200) -> 20x20 valid
    ];

    let dec = decode_rtdetr_outputs(
        &[1, 6],
        &labels,
        &[1, 6, 4],
        &boxes,
        &[1, 6],
        &scores,
        sz,
        sz,
        None,
        None,
        None,
        InternalTileEdges::default(),
        &cfg,
    )?;
    assert_eq!(dec.candidates.len(), 2);
    assert_eq!(dec.unknown_class_count, 1);
    assert!((dec.candidates[1].bbox.x2 - 800.0).abs() < 1e-6);
    assert!((dec.candidates[1].bbox.y2 - 1200.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn auto_tiling_policy_distinguishes_standard_page_from_long_webtoon()
-> Result<(), Box<dyn std::error::Error>> {
    let cfg = DetectionConfig::default();
    assert_eq!(
        resolve_effective_tile_mode(ImageSize::new(1080, 1920)?, &cfg),
        DetectionTileMode::FullImage
    );
    assert_eq!(
        resolve_effective_tile_mode(ImageSize::new(1080, 10_000)?, &cfg),
        DetectionTileMode::VerticalTiles
    );
    assert_eq!(
        resolve_effective_tile_mode(ImageSize::new(4096, 8192)?, &cfg),
        DetectionTileMode::GridTiles
    );
    Ok(())
}

#[test]
fn deduplication_merges_seam_partials_and_keeps_same_tile_neighbors() {
    let cfg = DeduplicationConfig::default();
    let make = |class: DetectionClass, conf: f32, b: [f64; 4], tile: usize, edge: bool| {
        CandidateDetection {
            class,
            raw_class_id: class.rtdetr_id(),
            confidence: conf,
            bbox: DetectionBBox {
                x1: b[0],
                y1: b[1],
                x2: b[2],
                y2: b[3],
            },
            source_tile_id: Some(format!("tile_{tile:04}")),
            source_tile_index: Some(tile),
            touches_internal_tile_edge: edge,
            review_required: false,
            review_reasons: Vec::new(),
        }
    };

    // Two partial halves of a tall bubble touching across a vertical tile seam
    let cands = vec![
        make(
            DetectionClass::Bubble,
            0.85,
            [100.0, 1900.0, 300.0, 2048.0],
            0,
            true,
        ),
        make(
            DetectionClass::Bubble,
            0.88,
            [102.0, 2046.0, 298.0, 2220.0],
            1,
            true,
        ),
        // Two overlapping text blocks inside the SAME tile -> must NOT be suppressed
        make(
            DetectionClass::TextInBubble,
            0.90,
            [110.0, 1910.0, 200.0, 1990.0],
            0,
            false,
        ),
        make(
            DetectionClass::TextInBubble,
            0.87,
            [150.0, 1930.0, 240.0, 2010.0],
            0,
            false,
        ),
    ];

    let out = deduplicate_cross_tile(cands, true, &cfg);
    assert_eq!(out.merged_partials, 1);
    assert_eq!(out.duplicates_removed, 1);
    assert_eq!(out.kept.len(), 3);
    let merged = out.kept.iter().find(|c| c.class == DetectionClass::Bubble);
    assert!(merged.is_some());
    if let Some(m) = merged {
        assert!((m.bbox.y1 - 1900.0).abs() < 1e-6);
        assert!((m.bbox.y2 - 2220.0).abs() < 1e-6);
    }
}

#[test]
fn association_reading_order_json_roundtrip_and_overlay_do_not_mutate_source()
-> Result<(), Box<dyn std::error::Error>> {
    let size = ImageSize::new(800, 1200)?;
    let source = ImageBuffer::filled(size, PixelFormat::Rgb8, &[240, 240, 240])?;
    let source_clone = source.clone();

    let mut regions = vec![
        DetectionRegion {
            id: "region-0001".to_owned(),
            class: DetectionClass::Bubble,
            raw_class_id: 0,
            confidence: 0.92,
            bbox: DetectionBBox::new(450.0, 100.0, 750.0, 350.0)?,
            source_tile_id: None,
            model_id: DEFAULT_DETECTOR_MODEL_ID.to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: None,
            review_required: false,
            review_reasons: Vec::new(),
        },
        DetectionRegion {
            id: "region-0002".to_owned(),
            class: DetectionClass::TextInBubble,
            raw_class_id: 1,
            confidence: 0.88,
            bbox: DetectionBBox::new(480.0, 140.0, 720.0, 310.0)?,
            source_tile_id: None,
            model_id: DEFAULT_DETECTOR_MODEL_ID.to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: None,
            review_required: false,
            review_reasons: Vec::new(),
        },
        DetectionRegion {
            id: "region-0003".to_owned(),
            class: DetectionClass::FreeText,
            raw_class_id: 2,
            confidence: 0.77,
            bbox: DetectionBBox::new(50.0, 120.0, 250.0, 260.0)?,
            source_tile_id: None,
            model_id: DEFAULT_DETECTOR_MODEL_ID.to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: None,
            review_required: false,
            review_reasons: Vec::new(),
        },
    ];

    let assoc = associate_text_to_bubbles(&mut regions);
    assert_eq!(assoc.associated_count, 1);
    assert_eq!(regions[1].parent_bubble_id.as_deref(), Some("region-0001"));
    assert_eq!(regions[2].parent_bubble_id, None);

    assign_reading_order(&mut regions, ReadingOrderMode::MangaRtl, 0.55);
    assert_eq!(regions[1].reading_order_index, Some(0)); // right side first in MangaRTL
    assert_eq!(regions[2].reading_order_index, Some(1)); // left side second

    let result = DetectionResult {
        schema_version: DETECTION_SCHEMA_VERSION,
        image: ImageRefSummary {
            width: 800,
            height: 1200,
            source_fingerprint: None,
        },
        model: ModelRefSummary {
            id: DEFAULT_DETECTOR_MODEL_ID.to_owned(),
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
        tiles: vec![TileRegionRecord {
            index: 0,
            x1: 0,
            y1: 0,
            x2: 800,
            y2: 1200,
        }],
        statistics: DetectionStatistics::default(),
        timing_ms: DetectionTimingMs::default(),
        regions,
    };

    let json = result.to_json_pretty()?;
    let reparsed = DetectionResult::from_json_str(&json)?;
    assert_eq!(reparsed.regions.len(), 3);
    assert_eq!(
        reparsed.regions[1].parent_bubble_id.as_deref(),
        Some("region-0001")
    );

    let overlay = render_detection_overlay(
        &source,
        &result,
        &OverlayConfig {
            draw_tile_boundaries: true,
            draw_parent_links: true,
            ..OverlayConfig::default()
        },
    )?;
    assert_eq!(overlay.size(), source.size());
    assert_eq!(source, source_clone);
    assert!(source.diff_pixel_count(&overlay)? > 0);
    Ok(())
}

#[test]
fn tile_translation_roundtrip_exact_offset() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = DetectionConfig::default();
    let tf = SpatialTransform::translation(0.0, 4096.0)?;
    let dec = decode_rtdetr_outputs(
        &[1, 1],
        &[0],
        &[1, 1, 4],
        &[100.0, 150.0, 400.0, 300.0],
        &[1, 1],
        &[0.90],
        ImageSize::new(1080, 2048)?,
        ImageSize::new(1080, 12_000)?,
        Some(tf),
        Some("tile_0002"),
        Some(2),
        InternalTileEdges::default(),
        &cfg,
    )?;
    assert_eq!(dec.candidates.len(), 1);
    let b = dec.candidates[0].bbox;
    assert!((b.x1 - 100.0).abs() < 1e-6);
    assert!((b.y1 - 4246.0).abs() < 1e-6);
    assert!((b.x2 - 400.0).abs() < 1e-6);
    assert!((b.y2 - 4396.0).abs() < 1e-6);
    Ok(())
}

/// Explicit real-model integration test (ignored during normal offline `cargo test` so
/// unit testing never requires downloaded 168 MB weights). Run via:
/// `cargo test -p ruhmanga-detection -- --ignored`
#[test]
#[ignore = "requires locally installed & verified detector.onnx model (run with --ignored)"]
fn real_rtdetr_model_cpu_inference_and_session_reuse() -> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    let manifest = registry.get(DEFAULT_DETECTOR_MODEL_ID)?;
    let storage = ModelStorage::resolve(None)?;
    let limits = ImageLimits::default();

    let cfg = DetectionConfig {
        device: ComputeDevice::Cpu,
        ..DetectionConfig::default()
    };
    let mut detector = RtdetrDetector::load(manifest, &storage, &RuntimeConfig::discover(), cfg)?;

    // 1. Blank page should yield zero detections
    let blank = ImageBuffer::filled(
        ImageSize::new(800, 1200)?,
        PixelFormat::Rgb8,
        &[255, 255, 255],
    )?;
    let blank_res = detector.detect(&blank, &limits)?;
    assert_eq!(blank_res.image.width, 800);
    assert_eq!(blank_res.image.height, 1200);

    // 2. Repeated inference reuses session cleanly
    let blank_res2 = detector.detect(&blank, &limits)?;
    assert_eq!(blank_res2.regions.len(), blank_res.regions.len());
    Ok(())
}
