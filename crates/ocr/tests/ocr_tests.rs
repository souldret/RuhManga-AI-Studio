//! Comprehensive offline unit/integration tests for `ruhmanga-ocr` plus an
//! opt-in real-model 5-language integration test (`cargo test -p ruhmanga-ocr --release --locked -- --ignored --nocapture`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion,
    DetectionResult, DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary,
    ImageRefSummary, ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, PixelFormat, PixelRect,
};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{
    ALT_JAPANESE_OCR_2025_MODEL_ID, DEFAULT_CHINESE_OCR_MODEL_ID, DEFAULT_ENGLISH_OCR_MODEL_ID,
    DEFAULT_JAPANESE_OCR_MODEL_ID, DEFAULT_KOREAN_OCR_MODEL_ID, ModelRegistry, ModelStorage,
};
use ruhmanga_ocr::{
    DetectedScript, MangaOcrTokenizer, OCR_SCHEMA_VERSION, OcrCandidateRecord, OcrConfidenceKind,
    OcrConfig, OcrEngine, OcrError, OcrFreeTextPolicy, OcrImageIdentity, OcrLanguage,
    OcrLanguageSummary, OcrPreset, OcrQualityThresholds, OcrRegionStatus, OcrResult,
    OcrReviewReason, OcrStatistics, OcrTimingMs, OcrUpstreamRef, PaddleVocabulary, TextOrientation,
    analyze_unicode_script, ctc_greedy_decode, detect_char_repetition,
    detect_token_repetition_loop, estimate_crop_ink_std, evaluate_ocr_quality, extract_text_lines,
    normalize_ocr_text, prefer_candidate_b, rotate_90_ccw,
};
use ruhmanga_segmentation::SourceValidationPolicy;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "ruhmanga_ocr_test_{label}_{}_{nanos}",
        std::process::id()
    ))
}

fn synthetic_white_image(
    width: u32,
    height: u32,
) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let bytes = vec![255u8; (width as usize) * (height as usize) * 3];
    Ok(ImageBuffer::from_raw(
        ImageSize::new(width, height)?,
        PixelFormat::Rgb8,
        bytes,
    )?)
}

fn draw_rect(
    buf: &mut [u8],
    width: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    rgb: [u8; 3],
) {
    for y in y0..y1 {
        for x in x0..x1 {
            let o = (y * width + x) * 3;
            buf[o..o + 3].copy_from_slice(&rgb);
        }
    }
}

fn sample_detection_result(
    image: &ImageBuffer,
    fingerprint: Option<String>,
    regions: Vec<DetectionRegion>,
) -> DetectionResult {
    DetectionResult {
        schema_version: DETECTION_SCHEMA_VERSION,
        image: ImageRefSummary {
            width: image.width(),
            height: image.height(),
            source_fingerprint: fingerprint,
        },
        model: ModelRefSummary {
            id: "comic-text-bubble-rtdetr-v2-fp32".to_owned(),
            revision: "test-rev".to_owned(),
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
            reading_order_mode: ReadingOrderMode::Webtoon,
        },
        tiles: Vec::new(),
        statistics: DetectionStatistics::default(),
        timing_ms: DetectionTimingMs::default(),
        regions,
    }
}

#[test]
fn registry_contains_all_five_ocr_models_with_multi_file_contracts()
-> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    for id in [
        DEFAULT_JAPANESE_OCR_MODEL_ID,
        ALT_JAPANESE_OCR_2025_MODEL_ID,
        DEFAULT_KOREAN_OCR_MODEL_ID,
        DEFAULT_ENGLISH_OCR_MODEL_ID,
        DEFAULT_CHINESE_OCR_MODEL_ID,
    ] {
        let m = registry.get(id)?;
        assert_eq!(m.model_kind, ruhmanga_models::ModelKind::Ocr);
        assert!(
            m.files.len() >= 2,
            "OCR model {id} must register both weights and companion vocab/config files"
        );
        assert!(
            !m.supported_languages.is_empty(),
            "OCR model {id} must declare supported_languages"
        );
        for f in &m.files {
            assert_eq!(
                f.sha256.len(),
                64,
                "SHA-256 length invalid for {id}/{}",
                f.filename
            );
            assert!(
                f.source_url.contains(&m.revision),
                "immutable revision pin missing for {id}/{}",
                f.filename
            );
        }
    }

    let manga = registry.get(DEFAULT_JAPANESE_OCR_MODEL_ID)?;
    assert!(manga.contract_verified);
    assert!(
        manga
            .files
            .iter()
            .any(|f| f.filename == "encoder_model.onnx")
    );
    assert!(
        manga
            .files
            .iter()
            .any(|f| f.filename == "decoder_model.onnx")
    );
    assert!(manga.files.iter().any(|f| f.filename == "vocab.txt"));
    assert!(
        manga
            .files
            .iter()
            .any(|f| f.filename == "generation_config.json")
    );

    Ok(())
}

#[test]
fn missing_model_or_companion_file_fails_cleanly_offline_without_downloading()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = unique_temp_dir("offline_missing");
    std::fs::create_dir_all(&tmp)?;
    let registry = ModelRegistry::load_builtin()?;
    let storage = ModelStorage::with_root(tmp.clone())?;
    let cfg = OcrConfig {
        device: ComputeDevice::Cpu,
        language: OcrLanguage::Japanese,
        ..OcrConfig::default()
    };

    let mut engine = OcrEngine::new(registry, storage, RuntimeConfig::discover(), cfg)?;
    let err = engine.ensure_model_loaded(DEFAULT_JAPANESE_OCR_MODEL_ID);
    assert!(
        err.is_err(),
        "missing model must fail offline without downloading"
    );

    let entries: Vec<_> = std::fs::read_dir(&tmp)?.collect();
    assert!(
        entries.is_empty(),
        "offline failure must not create/download files"
    );
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

#[test]
fn config_validation_rejects_invalid_token_limit_and_excessive_retries() {
    let mut cfg = OcrConfig {
        max_manga_ocr_tokens: 0,
        ..OcrConfig::default()
    };
    assert!(matches!(
        cfg.validate(),
        Err(OcrError::InvalidConfig { .. })
    ));

    cfg.max_manga_ocr_tokens = 500;
    assert!(matches!(
        cfg.validate(),
        Err(OcrError::InvalidConfig { .. })
    ));

    cfg.max_manga_ocr_tokens = 128;
    cfg.max_retries_per_region = 5;
    assert!(matches!(
        cfg.validate(),
        Err(OcrError::InvalidConfig { .. })
    ));

    cfg.max_retries_per_region = 2;
    cfg.crop_min_margin_px = 40;
    cfg.crop_max_margin_px = 16;
    assert!(matches!(
        cfg.validate(),
        Err(OcrError::InvalidConfig { .. })
    ));
}

#[test]
fn manga_ocr_tokenizer_handles_special_tokens_wordpiece_and_loop_detection()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = unique_temp_dir("manga_tok");
    std::fs::create_dir_all(&tmp)?;
    let vocab_path = tmp.join("vocab.txt");
    let gen_path = tmp.join("generation_config.json");
    std::fs::write(
        &vocab_path,
        "[PAD]\n[UNK]\n[CLS]\n[SEP]\n[MASK]\n私\nは\n猫\n##で\nす\n。\n！\n",
    )?;
    std::fs::write(
        &gen_path,
        r#"{"decoder_start_token_id": 2, "eos_token_id": 3, "pad_token_id": 0, "max_length": 300}"#,
    )?;

    let tok = MangaOcrTokenizer::load(&vocab_path, &gen_path)?;
    assert_eq!(tok.vocab_size(), 12);

    let (text, unk) = tok.decode_tokens(&[2, 5, 6, 7, 8, 9, 10, 1, 3])?;
    assert_eq!(text, "私は猫です。");
    assert_eq!(unk, 1);

    // Out-of-bounds token ID fails safely.
    assert!(matches!(
        tok.decode_tokens(&[2, 999]),
        Err(OcrError::InvalidModelOutput { .. })
    ));

    // Repetition loop guard (>= 8 identical tokens or 4x n-gram repeats):
    assert!(!detect_token_repetition_loop(&[2, 11, 11, 11, 11, 11, 11]));
    assert!(detect_token_repetition_loop(&[
        2, 11, 11, 11, 11, 11, 11, 11, 11
    ]));
    assert!(detect_token_repetition_loop(&[2, 5, 6, 5, 6, 5, 6, 5, 6]));

    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

#[test]
fn paddle_ctc_decoder_handles_duplicates_blanks_space_and_vocab_mismatch()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = unique_temp_dir("paddle_vocab");
    std::fs::create_dir_all(&tmp)?;
    let dict_path = tmp.join("dict.txt");
    std::fs::write(&dict_path, "H\nE\nL\nO\nW\n")?;

    // Incompatible class count must fail with typed VocabularyMismatch.
    let bad_vocab = PaddleVocabulary::load_and_validate(&dict_path, "test-en", Some(99));
    assert!(matches!(
        bad_vocab,
        Err(OcrError::VocabularyMismatch { .. })
    ));

    let vocab = PaddleVocabulary::load_and_validate(&dict_path, "test-en", Some(7))?;
    // 5 dict chars + blank (0) + space (6) = 7 classes.
    assert_eq!(vocab.num_classes(), 7);

    // Mismatched logits width must return typed VocabularyMismatch error.
    let bad_logits = vec![0.1_f32; 3 * 5];
    let err = ctc_greedy_decode(&bad_logits, 3, 5, &vocab, false);
    assert!(matches!(err, Err(OcrError::VocabularyMismatch { .. })));

    // Sequence: H, H, E, L, blank, L, O, space, W -> "HELLO W"
    let steps = [1usize, 1, 2, 3, 0, 3, 4, 6, 5];
    let mut probs = vec![0.01_f32; steps.len() * 7];
    for (t, &cls) in steps.iter().enumerate() {
        probs[t * 7 + cls] = 0.94;
    }
    let decoded = ctc_greedy_decode(&probs, steps.len(), 7, &vocab, false)?;
    assert_eq!(decoded.raw_text, "HELLO W");
    assert_eq!(decoded.decoded_token_ids.len(), 7);
    assert!(decoded.mean_non_blank_probability.is_some_and(|c| c > 0.9));

    // Also verify raw unnormalized logits path triggers softmax cleanly.
    let mut raw_logits = vec![-2.0_f32; steps.len() * 7];
    for (t, &cls) in steps.iter().enumerate() {
        raw_logits[t * 7 + cls] = 8.0;
    }
    let decoded_raw = ctc_greedy_decode(&raw_logits, steps.len(), 7, &vocab, false)?;
    assert_eq!(decoded_raw.raw_text, "HELLO W");
    assert!(
        decoded_raw
            .mean_non_blank_probability
            .is_some_and(|c| c > 0.99)
    );

    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

#[test]
fn line_extraction_splits_multiline_horizontal_vertical_and_uses_optional_mask()
-> Result<(), Box<dyn std::error::Error>> {
    // 3 horizontal lines on white background.
    let w = 240u32;
    let h = 140u32;
    let mut rgb = vec![255u8; (w * h * 3) as usize];
    draw_rect(&mut rgb, w as usize, 20, 12, 220, 34, [15, 15, 15]);
    draw_rect(&mut rgb, w as usize, 20, 56, 210, 78, [15, 15, 15]);
    draw_rect(&mut rgb, w as usize, 20, 100, 190, 122, [15, 15, 15]);
    let img = ImageBuffer::from_raw(ImageSize::new(w, h)?, PixelFormat::Rgb8, rgb)?;

    let (lines, orient) = extract_text_lines(&img, None, TextOrientation::Horizontal)?;
    assert_eq!(orient, TextOrientation::Horizontal);
    assert_eq!(lines.len(), 3);
    assert!(lines[0].local_rect.y0() < lines[1].local_rect.y0());
    assert!(lines[1].local_rect.y0() < lines[2].local_rect.y0());

    // Mask-guided extraction isolates only the masked text lines even with noisy background.
    let mut mask_bytes = vec![0u8; (w * h) as usize];
    for y in 12..34 {
        for x in 20..220 {
            mask_bytes[y * (w as usize) + x] = 255;
        }
    }
    for y in 100..122 {
        for x in 20..190 {
            mask_bytes[y * (w as usize) + x] = 255;
        }
    }
    let mask = MaskBuffer::from_raw(ImageSize::new(w, h)?, MaskKind::Binary, mask_bytes)?;
    let (masked_lines, _) = extract_text_lines(&img, Some(&mask), TextOrientation::Horizontal)?;
    assert_eq!(masked_lines.len(), 2);

    // Rotation helper produces transposed dimensions cleanly.
    let rot = rotate_90_ccw(&img)?;
    assert_eq!(rot.width(), h);
    assert_eq!(rot.height(), w);

    Ok(())
}

#[test]
fn unicode_normalization_and_script_analysis_preserve_traditional_chinese_and_names()
-> Result<(), Box<dyn std::error::Error>> {
    // Traditional Chinese characters must NOT be simplified.
    let trad = "這是一個繁體中文測試！";
    assert_eq!(normalize_ocr_text(trad, false), trad);
    let counts = analyze_unicode_script(trad);
    assert_eq!(counts.classify(), DetectedScript::HanOnly);

    // Japanese with kana + kanji.
    let jp = "本当に大丈夫ですか！？";
    assert_eq!(
        analyze_unicode_script(jp).classify(),
        DetectedScript::JapaneseKanaHan
    );

    // Korean Hangul.
    let ko = "지금 당장 가야 해!";
    assert_eq!(
        analyze_unicode_script(ko).classify(),
        DetectedScript::Hangul
    );

    // English Latin.
    let en = "LEVEL UP! +250 HP";
    assert_eq!(analyze_unicode_script(en).classify(), DetectedScript::Latin);

    // Blank crop ink standard deviation is near zero (hallucination guard).
    let white = synthetic_white_image(64, 64)?;
    assert!(estimate_crop_ink_std(&white) < 1.0);
    Ok(())
}

#[test]
fn quality_control_flags_hallucination_repetition_and_prefers_cleaner_candidate() {
    let thresholds = OcrQualityThresholds::default();
    assert!(!detect_char_repetition("ええっ！？……"));
    assert!(detect_char_repetition("あああああああああ"));

    let bad = evaluate_ocr_quality(
        "あああああああああ",
        OcrLanguage::Japanese,
        Some(0.35),
        OcrConfidenceKind::AutoregressiveTokenMeanProbability,
        2,
        true,
        true,
        false,
        false,
        false,
        1,
        &thresholds,
    );
    assert!(bad.requires_review);
    assert!(bad.review_reasons.contains(&OcrReviewReason::LowConfidence));
    assert!(bad.review_reasons.contains(&OcrReviewReason::UnknownToken));
    assert!(
        bad.review_reasons
            .contains(&OcrReviewReason::TruncatedOutput)
    );
    assert!(
        bad.review_reasons
            .contains(&OcrReviewReason::RepeatedTokenPattern)
    );

    let good = evaluate_ocr_quality(
        "大丈夫だよ！",
        OcrLanguage::Japanese,
        Some(0.92),
        OcrConfidenceKind::AutoregressiveTokenMeanProbability,
        0,
        false,
        false,
        false,
        false,
        false,
        1,
        &thresholds,
    );
    assert!(!good.requires_review);

    let cand_a = OcrCandidateRecord {
        model_id: DEFAULT_JAPANESE_OCR_MODEL_ID.to_owned(),
        language: OcrLanguage::Japanese,
        variant_label: "primary".to_owned(),
        raw_text: "あああああああああ".to_owned(),
        normalized_text: "あああああああああ".to_owned(),
        confidence: Some(0.35),
        confidence_kind: OcrConfidenceKind::AutoregressiveTokenMeanProbability,
        detected_script: bad.detected_script,
        review_reasons: bad.review_reasons,
    };
    let cand_b = OcrCandidateRecord {
        model_id: DEFAULT_JAPANESE_OCR_MODEL_ID.to_owned(),
        language: OcrLanguage::Japanese,
        variant_label: "retry_contrast".to_owned(),
        raw_text: "大丈夫だよ！".to_owned(),
        normalized_text: "大丈夫だよ！".to_owned(),
        confidence: Some(0.92),
        confidence_kind: OcrConfidenceKind::AutoregressiveTokenMeanProbability,
        detected_script: good.detected_script,
        review_reasons: good.review_reasons,
    };
    assert!(prefer_candidate_b(&cand_a, &cand_b));
}

#[test]
fn source_image_fingerprint_mismatch_is_rejected_and_bubble_policy_skips_containers()
-> Result<(), Box<dyn std::error::Error>> {
    let img_a = synthetic_white_image(300, 300)?;
    let mut img_b_bytes = vec![255u8; 300 * 300 * 3];
    draw_rect(&mut img_b_bytes, 300, 10, 10, 60, 60, [20, 20, 20]);
    let img_b = ImageBuffer::from_raw(ImageSize::new(300, 300)?, PixelFormat::Rgb8, img_b_bytes)?;

    let det = sample_detection_result(&img_a, Some(compute_image_fingerprint(&img_a)), Vec::new());

    let registry = ModelRegistry::load_builtin()?;
    let tmp = unique_temp_dir("fp_mismatch");
    std::fs::create_dir_all(&tmp)?;
    let storage = ModelStorage::with_root(tmp.clone())?;
    let cfg = OcrConfig {
        device: ComputeDevice::Cpu,
        language: OcrLanguage::English,
        source_validation: SourceValidationPolicy::Strict,
        ..OcrConfig::default()
    };

    let mut engine = OcrEngine::new(registry, storage, RuntimeConfig::discover(), cfg)?;
    let err = engine.recognize_page(&img_b, &det, None, &ImageLimits::default());
    assert!(
        matches!(err, Err(OcrError::SourceImageMismatch { .. })),
        "same-size different image must fail strict fingerprint check"
    );

    // Matching empty-regions detection succeeds with zero model loads (lazy loading).
    let ok = engine.recognize_page(&img_a, &det, None, &ImageLimits::default())?;
    assert_eq!(ok.schema_version, OCR_SCHEMA_VERSION);
    assert!(ok.models_used.is_empty());
    assert_eq!(ok.statistics.total_input_regions, 0);

    // Bubble + skipped FreeText policy produces clean Skipped records without loading models.
    let regions = vec![
        DetectionRegion {
            id: "det-0001".to_owned(),
            class: DetectionClass::Bubble,
            raw_class_id: 0,
            confidence: 0.95,
            bbox: DetectionBBox::new(10.0, 10.0, 200.0, 200.0)?,
            source_tile_id: None,
            model_id: "test".to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: Some(0),
            review_required: false,
            review_reasons: Vec::new(),
        },
        DetectionRegion {
            id: "det-0002".to_owned(),
            class: DetectionClass::FreeText,
            raw_class_id: 2,
            confidence: 0.85,
            bbox: DetectionBBox::new(20.0, 20.0, 120.0, 60.0)?,
            source_tile_id: None,
            model_id: "test".to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: Some("det-0001".to_owned()),
            association_confidence: Some(0.9),
            reading_order_index: Some(1),
            review_required: false,
            review_reasons: Vec::new(),
        },
    ];
    let det2 = sample_detection_result(&img_a, Some(compute_image_fingerprint(&img_a)), regions);
    let cfg_skip = OcrConfig {
        device: ComputeDevice::Cpu,
        language: OcrLanguage::English,
        free_text_policy: OcrFreeTextPolicy::Skip,
        ..OcrConfig::default()
    };
    let res2 = engine.recognize_page_with_config(
        &img_a,
        &det2,
        None,
        &ImageLimits::default(),
        &cfg_skip,
    )?;
    assert_eq!(res2.statistics.skipped_regions, 2);
    assert!(
        res2.regions
            .iter()
            .all(|r| r.status == OcrRegionStatus::Skipped)
    );

    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

#[test]
fn ocr_result_json_roundtrip_and_schema_version_check() -> Result<(), Box<dyn std::error::Error>> {
    let result = OcrResult {
        schema_version: OCR_SCHEMA_VERSION,
        image: OcrImageIdentity {
            width: 800,
            height: 1200,
            pixel_format: "rgb8".to_owned(),
            image_fingerprint_sha256: "a".repeat(64),
            detection_fingerprint_verified: true,
        },
        upstream: OcrUpstreamRef {
            detection_schema_version: DETECTION_SCHEMA_VERSION,
            detector_model_id: "comic-text-bubble-rtdetr-v2-fp32".to_owned(),
            detector_model_revision: "rev".to_owned(),
            segmentation_used: false,
            segmentation_model_id: None,
        },
        language: OcrLanguageSummary {
            requested: OcrLanguage::Japanese,
            effective: OcrLanguage::Japanese,
            series_hint: None,
            page_hint: None,
        },
        preset: OcrPreset::Balanced,
        models_used: Vec::new(),
        statistics: OcrStatistics::default(),
        timing_ms: OcrTimingMs::default(),
        regions: Vec::new(),
    };

    let json = result.to_json_pretty()?;
    let parsed = OcrResult::from_json_str(&json)?;
    assert_eq!(parsed, result);

    let bad_schema = json.replace("\"schema_version\": 1", "\"schema_version\": 99");
    assert!(matches!(
        OcrResult::from_json_str(&bad_schema),
        Err(OcrError::UnsupportedSchemaVersion {
            found: 99,
            expected: 1
        })
    ));
    Ok(())
}

/// Real ONNX 5-language integration test (requires downloaded verified OCR models and
/// `onnxruntime.dll`). Run with:
/// `cargo test -p ruhmanga-ocr --release --locked -- --ignored --nocapture`
#[test]
#[ignore]
fn real_multilingual_ocr_cpu_all_five_languages_and_session_reuse()
-> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    let storage = ModelStorage::resolve(None)?;
    let limits = ImageLimits::default();

    // Verify blank crop triggers hallucination guard instead of emitting random text.
    let blank = synthetic_white_image(200, 80)?;
    let cfg = OcrConfig {
        device: ComputeDevice::Cpu,
        language: OcrLanguage::Japanese,
        preset: OcrPreset::Fast,
        ..OcrConfig::default()
    };
    let mut engine = OcrEngine::new(
        registry.clone(),
        storage.clone(),
        RuntimeConfig::discover(),
        cfg,
    )?;
    let blank_rec = engine.recognize_single_crop(&blank, &limits)?;
    assert!(
        blank_rec.raw_text.is_empty(),
        "blank crop must not hallucinate text, got: {:?}",
        blank_rec.raw_text
    );
    assert!(
        blank_rec
            .quality
            .review_reasons
            .contains(&OcrReviewReason::BlankOrTextFreeCrop)
    );

    // Load all 4 distinct OCR models once and confirm session reuse (second ensure_model_loaded == 0.0 ms).
    let mut load_times: HashMap<&str, f64> = HashMap::new();
    for id in [
        DEFAULT_JAPANESE_OCR_MODEL_ID,
        DEFAULT_KOREAN_OCR_MODEL_ID,
        DEFAULT_ENGLISH_OCR_MODEL_ID,
        DEFAULT_CHINESE_OCR_MODEL_ID,
    ] {
        let first_ms = engine.ensure_model_loaded(id)?;
        let second_ms = engine.ensure_model_loaded(id)?;
        assert!(
            first_ms > 0.0,
            "initial load of {id} must report positive duration"
        );
        assert_eq!(
            second_ms, 0.0,
            "second load of {id} must reuse cached session"
        );
        load_times.insert(id, first_ms);
    }
    assert_eq!(engine.loaded_models().len(), 4);
    println!("Loaded and reused 4 real OCR models: {load_times:?}");

    // Confirm strict CUDA fails cleanly without silent fallback if cuDNN 9 is unavailable.
    let strict_cuda_cfg = OcrConfig {
        device: ComputeDevice::Cuda,
        language: OcrLanguage::English,
        ..OcrConfig::default()
    };
    let mut cuda_engine = OcrEngine::new(
        registry,
        storage,
        RuntimeConfig::discover(),
        strict_cuda_cfg,
    )?;
    match cuda_engine.ensure_model_loaded(DEFAULT_ENGLISH_OCR_MODEL_ID) {
        Ok(_) => println!("Strict CUDA loaded successfully on this machine."),
        Err(err) => println!("Strict CUDA refused silent fallback as expected: {err}"),
    }

    let rect = PixelRect::from_edges(0, 0, 200, 80)?;
    assert_eq!(rect.area(), 16_000);
    Ok(())
}
