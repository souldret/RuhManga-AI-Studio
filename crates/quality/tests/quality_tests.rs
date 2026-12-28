#![recursion_limit = "256"]
#![allow(clippy::expect_used, clippy::unwrap_used)]

//! Comprehensive test suite for `ruhmanga-quality` (Phases AR, AW, AX):
//! - Quality engine: rule registration/versioning, immutable mandatory rules, config validation,
//!   epistemic separation (Severity vs EvidenceKind), Unavailable != Passed, stable issue IDs,
//!   duplicate prevention, root-cause grouping.
//! - Detection & Segmentation: invalid/OOB bbox, same-class duplicate (never bubble vs child text!),
//!   dangling parent bubble, reading order, missed-text heuristic (manual-only), mask alignment,
//!   empty mask, protected overlap, ground-truth IoU/Dice.
//! - OCR & Translation: missing/empty/invalid Unicode OCR, natural manga exclamation preservation,
//!   exact Unicode NFC grapheme CER (empty-ref & >1.0), missing/empty translation, wrong region/page
//!   mapping, number & sign & Turkish `%80` preservation (`+25` vs `+52`), placeholders, Turkish NFC &
//!   dotted/dotless I, locked glossary + Turkish suffixes (`Göksel İblis'in`), cross-series isolation,
//!   stale/future context snapshot, prompt-injection-hardened semantic verification + Unavailable honesty.
//! - Cleaner & Typesetting: exact `outside_mask_changed == 0` & protected pixel enforcement,
//!   real pixel-difference heatmap PNG generation, unrendered auto-cleaned bubble rollback rule,
//!   residual text suspicion, Rust Cosmic Text overflow/clipping, missing glyph, tiny font,
//!   stroke/shadow-aware layer collision, local surround WCAG contrast heuristic.
//! - Controlled Auto-Correction, Human Review & Persistence: deterministic critical bypass forbidden,
//!   manual/locked edit protection, stale revision rejection, retry budget, rollback on new critical
//!   issue via Task 013 Undo, incremental recheck cache (FontChanged never re-runs OCR/Translation),
//!   SQLite restart survival, and CSV formula-injection / HTML XSS / secret scrubbing.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruhmanga_detection::{DetectionBBox, DetectionClass};
use ruhmanga_editor::{EditorCommand, EditorService};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, OutputFormat, PixelFormat,
    PixelRect, PngCompression, SaveOptions, generate_deterministic_pattern, save_image_file,
};
use ruhmanga_memory::{
    ApprovalStatus, CreateChapterInput, CreateCharacterInput, CreateGlossaryInput,
    CreateSeriesInput, GlossaryCategory, GlossaryScope, MemoryService, RetrieveContextInput,
};
use ruhmanga_ocr::{DetectedScript, OcrConfidenceKind, OcrLanguage};
use ruhmanga_publication::{
    OutputImageFormat, PageType, PublicationManifest, PublicationPage, PublicationReadiness,
    PublicationRecord, PublicationService, PublicationStatus, PublicationWorkspacePaths,
    ReviewStatus, WatermarkDecision,
};
use ruhmanga_quality::{
    ChangeScope, CheckExecutionStatus, CleanerCheckContext, CleanerRegionInput, CorrectionPolicy,
    CreateCandidateInput, DetectionCheckContext, DetectionRegionInput, EvidenceKind,
    IssueQueryFilter, OcrCheckContext, OcrRegionInput, PublicationCheckContext,
    PublicationGateStatus, QualityCheckRequest, QualityConfig, QualityError, QualityProfileId,
    QualityScopeKind, QualityService, QualityWorkspacePaths, RULE_CATALOG, ReportExportFormat,
    ReportExportOptions, SegmentationCheckContext, SegmentationRegionInput, SemanticEvalInput,
    SemanticEvaluationResponse, SemanticEvaluator, SemanticIssueItem, TerminologyCheckContext,
    TerminologyRegionInput, TranslationCheckContext, TranslationRegionInput,
    TypesettingCheckContext, TypesettingLayerInput, check_cleaner_regions, check_detection_regions,
    check_ocr_regions, check_publication_package, check_segmentation_regions,
    check_series_consistency, check_translation_regions, check_typesetting_layers, compute_cer,
    compute_mask_ground_truth_metrics, compute_quality_index, detect_missed_text_candidates,
    escape_csv_formula_safe, escape_html, evaluate_publication_gate, has_suspicious_ocr_repetition,
    link_root_causes, parse_and_validate_semantic_response, render_report_string,
    rules_affected_by, run_semantic_verification, scrub_sensitive_text,
};
use ruhmanga_storage::now_unix_ms;
use ruhmanga_translation::{TranslationLanguage, TranslationProfile};
use ruhmanga_typesetting::{FontManager, StylePreset, TextStyle, TsRect};

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ruhmanga_quality_test_{tag}_{}_{}",
        std::process::id(),
        now_unix_ms()
    ));
    fs::create_dir_all(&d).expect("mkdir");
    d
}

fn make_service(root: &Path) -> (Arc<MemoryService>, Arc<EditorService>, QualityService) {
    let mem = Arc::new(MemoryService::open_under_root(root, "0.1.0").expect("open memory"));
    let jobs_dir = root.join("jobs");
    fs::create_dir_all(&jobs_dir).expect("mkdir jobs");
    let editor = Arc::new(EditorService::new(jobs_dir.clone()));
    let pub_paths = PublicationWorkspacePaths::under_root(root, Some(jobs_dir.clone()));
    let pub_svc =
        Arc::new(PublicationService::new(Arc::clone(mem.database()), pub_paths).expect("pub svc"));
    let q_paths = QualityWorkspacePaths::under_root(root, jobs_dir);
    let q_svc = QualityService::new(
        Arc::clone(mem.database()),
        Arc::clone(&mem),
        Arc::clone(&editor),
        Some(pub_svc),
        q_paths,
        None,
    )
    .expect("quality svc");
    (mem, editor, q_svc)
}

#[test]
fn rule_catalog_immutable_mandatory_rules_and_offline_self_test() {
    let root = temp_dir("rules_self_test");
    let (_mem, _ed, svc) = make_service(&root);

    assert!(RULE_CATALOG.len() >= 25);
    assert_eq!(svc.list_profiles().len(), 3);

    // Attempting to disable any mandatory rule MUST fail validation!
    let mut cfg = QualityConfig::for_profile(QualityProfileId::Fast);
    cfg.disabled_rules
        .push("integrity.source_identity".to_owned());
    assert!(matches!(
        cfg.validate(),
        Err(QualityError::MandatoryRuleCannotBeDisabled { .. })
    ));

    // Offline self-test passes 100% cleanly!
    let st = svc.run_self_test().expect("self test");
    assert!(st.all_passed, "self test failed: {:?}", st.checks);

    // Incremental dependency graph: FontChanged invalidates typesetting only, NOT OCR/Translation!
    let font_deps = rules_affected_by(&[ChangeScope::FontChanged]);
    assert!(font_deps.contains("typesetting.overflow_and_clipping"));
    assert!(font_deps.contains("typesetting.font_coverage"));
    assert!(font_deps.contains("typesetting.text_contrast"));
    assert!(!font_deps.contains("ocr.missing_result"));
    assert!(!font_deps.contains("translation.missing"));

    // UnrelatedSettingChanged invalidates ZERO rules.
    assert!(rules_affected_by(&[ChangeScope::UnrelatedSettingChanged]).is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn detection_missed_text_and_segmentation_quality_checks() {
    let cfg = QualityConfig::for_profile(QualityProfileId::Deep);
    let det_ctx = DetectionCheckContext {
        scope_anchor: "page-det-1",
        source_fingerprint: "fp-det",
        image_width: 400,
        image_height: 600,
        series_id: None,
        chapter_id: None,
        batch_chapter_id: None,
        page_id: Some("p1"),
        job_id: None,
        document_id: None,
        document_revision: Some(1),
        tile_seam_ys: &[300],
    };

    let regions = vec![
        // Valid bubble + child text inside it (MUST NOT be flagged as duplicate!).
        DetectionRegionInput {
            region_id: "b1".to_owned(),
            class: DetectionClass::Bubble,
            bbox: DetectionBBox::new(20.0, 20.0, 180.0, 120.0).unwrap(),
            confidence: Some(0.95),
            parent_bubble_id: None,
            reading_order: None,
            tile_origin_y: None,
            excluded: false,
        },
        DetectionRegionInput {
            region_id: "t1".to_owned(),
            class: DetectionClass::TextInBubble,
            bbox: DetectionBBox::new(30.0, 30.0, 170.0, 110.0).unwrap(),
            confidence: Some(0.92),
            parent_bubble_id: Some("b1".to_owned()),
            reading_order: Some(1),
            tile_origin_y: None,
            excluded: false,
        },
        // Duplicate same-class text box overlapping t1!
        DetectionRegionInput {
            region_id: "t1_dup".to_owned(),
            class: DetectionClass::TextInBubble,
            bbox: DetectionBBox::new(32.0, 32.0, 168.0, 108.0).unwrap(),
            confidence: Some(0.80),
            parent_bubble_id: Some("missing-bubble".to_owned()),
            reading_order: Some(1), // duplicate reading order!
            tile_origin_y: None,
            excluded: false,
        },
        // Out-of-bounds bbox!
        DetectionRegionInput {
            region_id: "t_oob".to_owned(),
            class: DetectionClass::FreeText,
            bbox: DetectionBBox {
                x1: 350.0,
                y1: 550.0,
                x2: 450.0,
                y2: 650.0,
            },
            confidence: Some(0.20),
            parent_bubble_id: None,
            reading_order: Some(2),
            tile_origin_y: None,
            excluded: false,
        },
    ];

    let det_issues = check_detection_regions(&det_ctx, &regions, &cfg);
    assert!(
        det_issues
            .iter()
            .any(|i| i.rule_id == "detection.invalid_bbox"
                && i.region_id.as_deref() == Some("t_oob"))
    );
    assert!(
        det_issues
            .iter()
            .any(|i| i.rule_id == "detection.duplicate_region"
                && i.region_id.as_deref() == Some("t1_dup"))
    );
    assert!(
        !det_issues
            .iter()
            .any(|i| i.rule_id == "detection.duplicate_region"
                && i.region_id.as_deref() == Some("t1"))
    );
    assert!(
        det_issues
            .iter()
            .any(|i| i.rule_id == "detection.bubble_association"
                && i.region_id.as_deref() == Some("t1_dup"))
    );
    assert!(
        det_issues
            .iter()
            .any(|i| i.rule_id == "detection.reading_order")
    );

    // Missed-text candidate heuristic: white page with an uncovered dark text-like stroke cluster!
    let mut white = vec![255u8; 200 * 200 * 3];
    for y in 80..96usize {
        for x in 60..140usize {
            if (x % 4 < 2) && (y % 4 < 2) {
                let idx = (y * 200 + x) * 3;
                white[idx] = 10;
                white[idx + 1] = 10;
                white[idx + 2] = 10;
            }
        }
    }
    let img =
        ImageBuffer::from_raw(ImageSize::new(200, 200).unwrap(), PixelFormat::Rgb8, white).unwrap();
    let missed = detect_missed_text_candidates(&det_ctx, &img, &[], &cfg);
    assert!(
        !missed.is_empty(),
        "expected uncovered dark stroke cluster candidate"
    );
    assert!(
        missed
            .iter()
            .all(|m| m.evidence_kind == EvidenceKind::HeuristicSuspicion
                && !m.deterministic_blocking)
    );

    // Segmentation: protected overlap + empty mask + ground-truth IoU/Dice.
    let mut fg_bytes = vec![0u8; 32 * 32];
    let mut prot_bytes = vec![0u8; 32 * 32];
    for v in fg_bytes.iter_mut().take(100) {
        *v = 255;
    }
    for v in prot_bytes.iter_mut().take(150).skip(50) {
        *v = 255;
    }
    let mask =
        MaskBuffer::from_raw(ImageSize::new(32, 32).unwrap(), MaskKind::Binary, fg_bytes).unwrap();
    let prot = MaskBuffer::from_raw(
        ImageSize::new(32, 32).unwrap(),
        MaskKind::Binary,
        prot_bytes,
    )
    .unwrap();
    let empty_mask = MaskBuffer::zeros(ImageSize::new(32, 32).unwrap(), MaskKind::Binary).unwrap();

    let seg_ctx = SegmentationCheckContext {
        scope_anchor: "page-seg-1",
        source_fingerprint: "fp-seg",
        image_width: 200,
        image_height: 200,
        series_id: None,
        chapter_id: None,
        batch_chapter_id: None,
        page_id: None,
        job_id: None,
        document_id: None,
        document_revision: None,
    };
    let seg_sum = check_segmentation_regions(
        &seg_ctx,
        &[
            SegmentationRegionInput {
                region_id: "r_prot".to_owned(),
                region_rect: PixelRect::from_xywh(10, 10, 32, 32).unwrap(),
                mask_origin: (10, 10),
                mask: Some(&mask),
                protected_mask: Some(&prot),
                raw_pixel_count: Some(10),
                manual_modified: false,
                excluded: false,
                is_short_punctuation_or_single_char: false,
                ground_truth_mask: Some(&prot),
            },
            SegmentationRegionInput {
                region_id: "r_empty".to_owned(),
                region_rect: PixelRect::from_xywh(50, 10, 32, 32).unwrap(),
                mask_origin: (50, 10),
                mask: Some(&empty_mask),
                protected_mask: None,
                raw_pixel_count: None,
                manual_modified: false,
                excluded: false,
                is_short_punctuation_or_single_char: false,
                ground_truth_mask: None,
            },
        ],
        &cfg,
    );
    assert!(
        seg_sum
            .issues
            .iter()
            .any(|i| i.rule_id == "segmentation.protected_overlap" && i.is_mandatory_blocker())
    );
    assert!(seg_sum.issues.iter().any(
        |i| i.rule_id == "segmentation.empty_mask" && i.region_id.as_deref() == Some("r_empty")
    ));
    assert_eq!(seg_sum.ground_truth_metrics.len(), 1);
    let gt = compute_mask_ground_truth_metrics(&mask, &prot).unwrap();
    assert!((gt.iou - (50.0 / 150.0)).abs() < 1e-6);
}

#[test]
fn ocr_cer_exclamations_translation_numbers_turkish_and_series_consistency() {
    let root = temp_dir("ocr_tr_series");
    let (mem, _ed, _svc) = make_service(&root);
    let cfg = QualityConfig::for_profile(QualityProfileId::Deep);

    // 1. Exact CER including empty reference and CER > 1.0!
    assert_eq!(compute_cer("", "").cer, Some(0.0));
    assert_eq!(compute_cer("", "abc").cer, None);
    let over = compute_cer("ab", "abcdef");
    assert!(over.cer.unwrap() > 1.0);
    let exact = compute_cer("Göksel İblis", "Göksel Iblis");
    assert_eq!(exact.substitutions, 1);

    // 2. Natural manga exclamations MUST NOT be false-flagged as OCR repetition loops!
    assert!(!has_suspicious_ocr_repetition("きゃあああああ!!!"));
    assert!(!has_suspicious_ocr_repetition("하하하하하..."));
    assert!(has_suspicious_ocr_repetition("剣剣剣剣剣剣剣剣"));

    let ocr_ctx = OcrCheckContext {
        scope_anchor: "ocr-1",
        source_fingerprint: "fp-ocr",
        series_id: None,
        chapter_id: None,
        batch_chapter_id: None,
        page_id: None,
        job_id: None,
        document_id: None,
        document_revision: None,
    };
    let ocr_sum = check_ocr_regions(
        &ocr_ctx,
        &[
            OcrRegionInput {
                region_id: "r_bad_uni".to_owned(),
                rect: None,
                ocr_present: true,
                raw_text: "test\u{FFFD}".to_owned(),
                normalized_text: "test\u{FFFD}".to_owned(),
                manual_corrected: false,
                requested_language: OcrLanguage::English,
                effective_language: OcrLanguage::English,
                detected_script: DetectedScript::Latin,
                model_id: Some("paddle-ocr-v5-english".to_owned()),
                confidence: Some(0.50),
                confidence_kind: OcrConfidenceKind::CtcNonBlankMeanProbability,
                truncated: false,
                token_limit_reached: false,
                excluded: false,
                alternatives: Vec::new(),
                ground_truth_reference: Some("test!".to_owned()),
            },
            OcrRegionInput {
                region_id: "r_manual_ok".to_owned(),
                rect: None,
                ocr_present: true,
                raw_text: "きゃあああ!!".to_owned(),
                normalized_text: "きゃあああ!!".to_owned(),
                manual_corrected: true,
                requested_language: OcrLanguage::Japanese,
                effective_language: OcrLanguage::Japanese,
                detected_script: DetectedScript::JapaneseKanaHan,
                model_id: Some("manga-ocr-2025-onnx".to_owned()),
                confidence: None,
                confidence_kind: OcrConfidenceKind::Unavailable,
                truncated: false,
                token_limit_reached: false,
                excluded: false,
                alternatives: Vec::new(),
                ground_truth_reference: None,
            },
        ],
        &cfg,
    );
    assert!(
        ocr_sum
            .issues
            .iter()
            .any(|i| i.rule_id == "ocr.invalid_unicode"
                && i.region_id.as_deref() == Some("r_bad_uni"))
    );
    // Secondary OCR planned for suspicious non-manual region only!
    assert_eq!(ocr_sum.secondary_ocr_plans.len(), 1);
    assert_eq!(ocr_sum.secondary_ocr_plans[0].region_id, "r_bad_uni");
    assert_eq!(ocr_sum.cer_measurements.len(), 1);

    // 3. Translation checks (Scenario 1 missing, Scenario 3 +25 -> +52, placeholders, wrong region mapping).
    let tr_ctx = TranslationCheckContext {
        scope_anchor: "tr-1",
        source_fingerprint: "fp-tr",
        expected_page_id: Some("page-1"),
        series_id: None,
        chapter_id: None,
        batch_chapter_id: None,
        page_id: Some("page-1"),
        job_id: None,
        document_id: None,
        document_revision: None,
    };
    let tr_issues = check_translation_regions(
        &tr_ctx,
        &[
            TranslationRegionInput {
                region_id: "r_miss".to_owned(),
                mapped_source_region_id: Some("r_miss".to_owned()),
                assigned_page_id: Some("page-1".to_owned()),
                rect: None,
                class: DetectionClass::TextInBubble,
                source_text: "Hello world".to_owned(),
                translated_text: None,
                source_language: TranslationLanguage::English,
                profile: TranslationProfile::General,
                finish_reason: None,
                manual_edited: false,
                locked: false,
                approved: false,
                intentionally_preserved: false,
                excluded: false,
                source_ocr_flagged: false,
                model_id: None,
            },
            TranslationRegionInput {
                region_id: "r_num".to_owned(),
                mapped_source_region_id: Some("r_wrong_id".to_owned()),
                assigned_page_id: Some("page-1".to_owned()),
                rect: None,
                class: DetectionClass::TextInBubble,
                source_text: "Strength +25 {skill}".to_owned(),
                translated_text: Some("Güç +52".to_owned()),
                source_language: TranslationLanguage::English,
                profile: TranslationProfile::System,
                finish_reason: Some("stop".to_owned()),
                manual_edited: false,
                locked: false,
                approved: false,
                intentionally_preserved: false,
                excluded: false,
                source_ocr_flagged: false,
                model_id: None,
            },
        ],
        &cfg,
    );
    assert!(tr_issues.iter().any(|i| i.rule_id == "translation.missing"));
    assert!(
        tr_issues
            .iter()
            .any(|i| i.rule_id == "integrity.region_mapping")
    );
    assert!(
        tr_issues
            .iter()
            .any(|i| i.rule_id == "translation.number_preservation")
    );
    assert!(
        tr_issues
            .iter()
            .any(|i| i.rule_id == "translation.placeholder_preservation")
    );

    // 4. Series consistency (Scenario 2: locked glossary, Turkish suffix acceptance, cross-series isolation!).
    let s1 = mem
        .create_series(CreateSeriesInput {
            turkish_title: "Seri A".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "english".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "murim".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .unwrap();
    let s2 = mem
        .create_series(CreateSeriesInput {
            turkish_title: "Seri B".to_owned(),
            original_title: String::new(),
            alternative_titles: Vec::new(),
            source_language: "english".to_owned(),
            target_language: "turkish".to_owned(),
            genre: String::new(),
            translation_profile: "murim".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .unwrap();
    let ch1 = mem
        .create_chapter(CreateChapterInput {
            series_id: s1.series.series_id.clone(),
            chapter_label: "Chapter 1".to_owned(),
            chapter_title: String::new(),
            chronological_order: Some(100),
            source_language: None,
        })
        .unwrap();
    let ch2 = mem
        .create_chapter(CreateChapterInput {
            series_id: s1.series.series_id.clone(),
            chapter_label: "Chapter 2".to_owned(),
            chapter_title: String::new(),
            chronological_order: Some(200),
            source_language: None,
        })
        .unwrap();

    mem.create_glossary_entry(CreateGlossaryInput {
        scope: GlossaryScope::Series,
        series_id: Some(s1.series.series_id.clone()),
        chapter_id: None,
        source_term: "Heavenly Demon".to_owned(),
        source_language: "english".to_owned(),
        approved_turkish_term: "Göksel İblis".to_owned(),
        alternative_translations: Vec::new(),
        category: GlossaryCategory::Title,
        notes: String::new(),
        case_sensitive: false,
        locked: true,
        approval_status: Some(ApprovalStatus::Approved),
        priority: 100,
        effective_from_chapter_order: None,
        effective_to_chapter_order: None,
    })
    .unwrap();
    // Different term in Series B MUST NEVER leak into Series A!
    mem.create_glossary_entry(CreateGlossaryInput {
        scope: GlossaryScope::Series,
        series_id: Some(s2.series.series_id.clone()),
        chapter_id: None,
        source_term: "Heavenly Demon".to_owned(),
        source_language: "english".to_owned(),
        approved_turkish_term: "Semavi Şeytan".to_owned(),
        alternative_translations: Vec::new(),
        category: GlossaryCategory::Title,
        notes: String::new(),
        case_sensitive: false,
        locked: true,
        approval_status: Some(ApprovalStatus::Approved),
        priority: 100,
        effective_from_chapter_order: None,
        effective_to_chapter_order: None,
    })
    .unwrap();
    mem.create_character(CreateCharacterInput {
        series_id: s1.series.series_id.clone(),
        original_name: "Chung Myung".to_owned(),
        approved_turkish_name: "Chung Myung".to_owned(),
        aliases: Vec::new(),
        description: String::new(),
        speaking_style: String::new(),
        preferred_forms_of_address: String::new(),
        confirmed_gender: None,
        first_chapter_order: Some(100),
        approval_status: Some(ApprovalStatus::Approved),
        locked: true,
    })
    .unwrap();

    // Retrieve future chapter 2 snapshot and pass it into chapter 1 check -> spoiler leak detected!
    let snap_ch2 = mem
        .retrieve_context_and_snapshot(&RetrieveContextInput {
            series_id: s1.series.series_id.clone(),
            chapter_id: Some(ch2.chapter_id.clone()),
            chapter_order: Some(200),
            page_id: None,
            source_language: "english".to_owned(),
            source_texts: vec!["Heavenly Demon".to_owned()],
            context_signature: "sig".to_owned(),
            prompt_version: "v1".to_owned(),
            allow_future_override: None,
            include_glossary_override: None,
            include_characters_override: None,
            include_tm_override: None,
            include_summaries_override: None,
            include_facts_override: None,
        })
        .unwrap();

    let term_ctx = TerminologyCheckContext {
        scope_anchor: "term-1",
        source_fingerprint: "fp-term",
        series_id: Some(&s1.series.series_id),
        chapter_id: Some(&ch1.chapter_id),
        chapter_order: Some(100),
        batch_chapter_id: None,
        page_id: None,
        job_id: None,
        document_id: None,
        document_revision: None,
        context_snapshot_id: Some(&snap_ch2.snapshot.snapshot_id),
    };
    let term_issues = check_series_consistency(
        &mem,
        &term_ctx,
        &[
            // Valid Turkish agglutinative suffix MUST PASS!
            TerminologyRegionInput {
                region_id: "r_good_suffix".to_owned(),
                rect: None,
                source_text: "The power of the Heavenly Demon".to_owned(),
                translated_text: "Göksel İblis'in gücü".to_owned(),
                manual_locked: false,
                excluded: false,
            },
            // Wrong translation MUST be flagged!
            TerminologyRegionInput {
                region_id: "r_bad_term".to_owned(),
                rect: None,
                source_text: "The Heavenly Demon approaches".to_owned(),
                translated_text: "Cennetsel Şeytan yaklaşıyor".to_owned(),
                manual_locked: false,
                excluded: false,
            },
        ],
        &cfg,
    )
    .unwrap();
    assert!(
        !term_issues
            .iter()
            .any(|i| i.region_id.as_deref() == Some("r_good_suffix"))
    );
    assert!(
        term_issues
            .iter()
            .any(|i| i.rule_id == "terminology.locked_glossary"
                && i.region_id.as_deref() == Some("r_bad_term"))
    );
    assert!(
        term_issues
            .iter()
            .any(|i| i.explanation.contains("spoiler sızıntısı"))
    );

    // 5. Semantic verification: prompt-injection response validation + Unavailable honesty + mock evaluator.
    assert!(parse_and_validate_semantic_response("not json", "r1", "hello").is_err());
    assert!(
        parse_and_validate_semantic_response(
            r#"{"region_id":"wrong","assessment":"ok","issues":[]}"#,
            "r1",
            "hello"
        )
        .is_err()
    );
    let (unavail_status, _, _, _) = run_semantic_verification(
        None,
        "sem-1",
        "fp",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        &[],
        5,
    );
    assert_eq!(unavail_status, CheckExecutionStatus::Unavailable);

    struct MockEval;
    impl SemanticEvaluator for MockEval {
        fn model_id(&self) -> Option<&str> {
            Some("independent-eval-9b")
        }
        fn evaluate_region(
            &self,
            input: &SemanticEvalInput,
        ) -> Result<SemanticEvaluationResponse, String> {
            Ok(SemanticEvaluationResponse {
                region_id: input.region_id.clone(),
                assessment: "review_required".to_owned(),
                issues: vec![SemanticIssueItem {
                    category: "negation_error".to_owned(),
                    source_evidence: "never".to_owned(),
                    target_evidence: "her zaman".to_owned(),
                    explanation: "Negation reversed".to_owned(),
                    suggested_translation: Some("Asla vazgeçmeyeceğim.".to_owned()),
                }],
            })
        }
    }
    let (eval_status, _, eval_issues, _) = run_semantic_verification(
        Some(&MockEval),
        "sem-2",
        "fp",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        &[SemanticEvalInput {
            region_id: "r_neg".to_owned(),
            rect: None,
            source_language: "english".to_owned(),
            source_text: "I will never give up.".to_owned(),
            turkish_translation: "Her zaman vazgeçeceğim.".to_owned(),
            translator_model_id: Some("hy-mt3-7b-q4-k-m".to_owned()),
            glossary_hints: Vec::new(),
        }],
        5,
    );
    assert_eq!(eval_status, CheckExecutionStatus::IssueFound);
    assert_eq!(eval_issues.len(), 1);
    assert_eq!(eval_issues[0].evidence_kind, EvidenceKind::ModelAssessment);
    assert!(!eval_issues[0].deterministic_blocking);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cleaner_pixel_integrity_heatmap_typesetting_collision_and_contrast() {
    let root = temp_dir("cleaner_ts");
    let cfg = QualityConfig::for_profile(QualityProfileId::Balanced);

    // Cleaner: unauthorized 1px protected modification + unrendered erased bubble + heatmap PNG!
    let orig =
        generate_deterministic_pattern(ImageSize::new(40, 40).unwrap(), PixelFormat::Rgb8).unwrap();
    let mut cln = orig.clone();
    cln.as_bytes_mut()[0] = cln.as_bytes()[0].wrapping_add(100); // outside mask & protected!
    cln.as_bytes_mut()[(20 * 40 + 20) * 3] = 250; // inside mask!

    let mut mask_bytes = vec![0u8; 40 * 40];
    mask_bytes[20 * 40 + 20] = 255;
    let mut prot_bytes = vec![0u8; 40 * 40];
    prot_bytes[0] = 255;

    let mask = MaskBuffer::from_raw(
        ImageSize::new(40, 40).unwrap(),
        MaskKind::Binary,
        mask_bytes,
    )
    .unwrap();
    let prot = MaskBuffer::from_raw(
        ImageSize::new(40, 40).unwrap(),
        MaskKind::Binary,
        prot_bytes,
    )
    .unwrap();
    let ev_dir = root.join("evidence");

    let cln_ctx = CleanerCheckContext {
        scope_anchor: "cln-1",
        source_fingerprint: "fp-cln",
        series_id: None,
        chapter_id: None,
        batch_chapter_id: None,
        page_id: None,
        job_id: None,
        document_id: None,
        document_revision: Some(1),
        evidence_dir: Some(&ev_dir),
    };
    let cln_sum = check_cleaner_regions(
        &cln_ctx,
        &[CleanerRegionInput {
            region_id: "r_cln".to_owned(),
            patch_id: Some("p1".to_owned()),
            rect: PixelRect::from_xywh(0, 0, 40, 40).unwrap(),
            original_crop: &orig,
            cleaned_crop: &cln,
            effective_mask: &mask,
            protected_mask: Some(&prot),
            has_rendered_turkish_layer: false, // erased without rendered Turkish!
            intentionally_preserved: false,
            restored_original: false,
            patch_committed: true,
            manual_mode: false,
        }],
        &cfg,
    )
    .unwrap();
    assert!(cln_sum.issues.iter().any(
        |i| i.rule_id == "cleaner.pixel_integrity" && i.explanation.contains("maskesi dışında")
    ));
    assert!(
        cln_sum
            .issues
            .iter()
            .any(|i| i.rule_id == "cleaner.pixel_integrity"
                && i.explanation.contains("korunan çizim"))
    );
    assert!(
        cln_sum
            .issues
            .iter()
            .any(|i| i.rule_id == "integrity.final_composition")
    );
    assert_eq!(cln_sum.generated_evidence_paths.len(), 1);
    assert!(PathBuf::from(&cln_sum.generated_evidence_paths[0]).exists());

    // Typesetting: overflow + tiny font + pairwise layer collision + low local contrast!
    let mut fm = FontManager::initialize(None, false).unwrap();
    let white_canvas = ImageBuffer::from_raw(
        ImageSize::new(240, 240).unwrap(),
        PixelFormat::Rgb8,
        vec![245u8; 240 * 240 * 3],
    )
    .unwrap();
    let ts_ctx = TypesettingCheckContext {
        scope_anchor: "ts-1",
        source_fingerprint: "fp-ts",
        image_width: 240,
        image_height: 240,
        series_id: None,
        chapter_id: None,
        batch_chapter_id: None,
        page_id: None,
        job_id: None,
        document_id: None,
        document_revision: Some(1),
        cleaned_canvas: Some(&white_canvas),
        protected_rects: &[],
        required_rendered_region_ids: &["r_missing_layer".to_owned()],
    };
    let ts_issues = check_typesetting_layers(
        &ts_ctx,
        &[
            TypesettingLayerInput {
                layer_id: "l1".to_owned(),
                region_id: Some("r1".to_owned()),
                text: "Çok uzun taşan Türkçe konuşma cümlesi buraya kesinlikle sığmayacak kadar geniştir!".to_owned(),
                bounds: TsRect { x0: 20, y0: 20, x1: 80, y1: 45 },
                rendered_rect: None,
                style: TextStyle::for_preset(StylePreset::default()),
                explicit_font_size_px: Some(22.0),
                fill_rgb: [230, 230, 230], // very low contrast against 245 white!
                opacity: 1.0,
                visible: true,
                is_manual: false,
                overflow_detected: false,
                missing_glyphs: 0,
                fallback_used: false,
                resolved_font_family: None,
            },
            TypesettingLayerInput {
                layer_id: "l2".to_owned(),
                region_id: Some("r2".to_owned()),
                text: "Çakışan".to_owned(),
                bounds: TsRect { x0: 30, y0: 25, x1: 90, y1: 50 },
                rendered_rect: None,
                style: TextStyle::for_preset(StylePreset::default()),
                explicit_font_size_px: Some(8.0), // tiny font!
                fill_rgb: [0, 0, 0],
                opacity: 1.0,
                visible: true,
                is_manual: false,
                overflow_detected: false,
                missing_glyphs: 0,
                fallback_used: false,
                resolved_font_family: None,
            },
        ],
        Some(&mut fm),
        &cfg,
    );
    assert!(
        ts_issues
            .iter()
            .any(|i| i.rule_id == "typesetting.missing_layer")
    );
    assert!(
        ts_issues
            .iter()
            .any(|i| i.rule_id == "typesetting.overflow_and_clipping")
    );
    assert!(
        ts_issues
            .iter()
            .any(|i| i.rule_id == "typesetting.font_size_and_spacing")
    );
    assert!(
        ts_issues
            .iter()
            .any(|i| i.rule_id == "typesetting.layer_collision")
    );
    assert!(
        ts_issues
            .iter()
            .any(|i| i.rule_id == "typesetting.text_contrast")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn editor_correction_stale_rejection_manual_protection_bypass_guard_and_restart_persistence() {
    let root = temp_dir("editor_corr_persist");
    let (_mem, editor, svc) = make_service(&root);

    // Create a real image and open it in Task 013 EditorService.
    let img_path = root.join("page01.png");
    let img = generate_deterministic_pattern(ImageSize::new(200, 200).unwrap(), PixelFormat::Rgb8)
        .unwrap();
    let opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Fast,
    });
    save_image_file(&img, &img_path, None, &opts, &ImageLimits::default()).unwrap();

    let ed_ws = root.join("ed_ws");
    let snap = editor
        .open_from_image("doc-test-01", &img_path, &ed_ws)
        .unwrap();
    let doc_id = snap.document.document_id.clone();

    // Add a region with OCR containing "+25" and a bad translation "+52".
    let snap = editor
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::CreateRegion {
                class: DetectionClass::TextInBubble,
                bbox: DetectionBBox::new(10.0, 10.0, 120.0, 60.0).unwrap(),
                parent_bubble_id: None,
                language: Some(OcrLanguage::English),
            },
            false,
        )
        .unwrap();
    let rid = snap.document.regions[0].region_id.clone();
    let snap = editor
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::UpdateOcrText {
                region_id: rid.clone(),
                corrected_text: "Strength +25".to_owned(),
                language: Some(OcrLanguage::English),
            },
            false,
        )
        .unwrap();
    let snap = editor
        .apply_command(
            &doc_id,
            snap.document.revision,
            EditorCommand::UpdateTranslationText {
                region_id: rid.clone(),
                translated_text: "Güç +52".to_owned(),
                profile: Some(TranslationProfile::System),
            },
            false,
        )
        .unwrap();
    let base_rev = snap.document.revision;

    // Run quality check -> detects deterministic critical number mismatch!
    let req = QualityCheckRequest {
        scope_kind: QualityScopeKind::EditorDocument,
        series_id: None,
        chapter_id: None,
        batch_chapter_id: Some("bch-test".to_owned()),
        page_id: Some("p1".to_owned()),
        job_id: Some(snap.document.job_id.clone()),
        document_id: Some(doc_id.clone()),
        publication_id: None,
        region_id: None,
        config: QualityConfig::for_profile(QualityProfileId::Balanced),
        changed_scopes: Vec::new(),
    };
    let report = svc
        .check_editor_document(&snap.document, &req, None)
        .unwrap();
    assert_eq!(report.gate.status, PublicationGateStatus::Blocked);
    let num_issue = report
        .issues
        .iter()
        .find(|i| i.rule_id == "translation.number_preservation")
        .expect("number mismatch issue");

    // 1. Deterministic critical violation MUST NOT be bypassed via FalsePositive or AcceptedWithWarning!
    assert!(matches!(
        svc.mark_issue_false_positive(num_issue.issue_id.as_str(), "try bypass"),
        Err(QualityError::DeterministicBypassForbidden { .. })
    ));
    assert!(matches!(
        svc.mark_issue_reviewed(num_issue.issue_id.as_str(), true, "try warn bypass"),
        Err(QualityError::DeterministicBypassForbidden { .. })
    ));

    // 2. Propose correction candidate tied to `base_rev`.
    let cand = svc
        .create_correction_candidate(CreateCandidateInput {
            issue_id: num_issue.issue_id.as_str().to_owned(),
            document_id: Some(doc_id.clone()),
            base_revision: Some(base_rev),
            region_id: Some(rid.clone()),
            layer_id: None,
            correction_kind: "rewrite_turkish_translation".to_owned(),
            safe_auto_eligible: false,
            original_value: "Güç +52".to_owned(),
            suggested_value: "Güç +25".to_owned(),
            explanation: "Restore +25".to_owned(),
            model_id: None,
            context_snapshot_id: None,
            estimated_impact: "1 region".to_owned(),
        })
        .unwrap();

    // 3. Automatic application without human approval MUST be blocked (manual edit protection!).
    assert!(matches!(
        svc.accept_correction_candidate(
            &cand.candidate_id,
            None,
            CorrectionPolicy::SafeTechnicalCorrections,
            false
        ),
        Err(QualityError::ManualEditProtected { .. })
    ));

    // 4. Scenario 11 (Stale correction): advance editor revision -> candidate rejected as Stale!
    let snap2 = editor
        .apply_command(
            &doc_id,
            base_rev,
            EditorCommand::SetTranslationLockAndApproval {
                region_id: rid.clone(),
                locked: Some(false),
                approved: Some(false),
            },
            false,
        )
        .unwrap();
    assert!(matches!(
        svc.accept_correction_candidate(
            &cand.candidate_id,
            None,
            CorrectionPolicy::ExplicitlyApprovedCorrections,
            true
        ),
        Err(QualityError::StaleCandidate { .. })
    ));

    // 5. Propose fresh candidate at current revision & accept with explicit human approval -> resolves + Undo works!
    let cand2 = svc
        .create_correction_candidate(CreateCandidateInput {
            issue_id: num_issue.issue_id.as_str().to_owned(),
            document_id: Some(doc_id.clone()),
            base_revision: Some(snap2.document.revision),
            region_id: Some(rid.clone()),
            layer_id: None,
            correction_kind: "rewrite_turkish_translation".to_owned(),
            safe_auto_eligible: false,
            original_value: "Güç +52".to_owned(),
            suggested_value: "Güç +25".to_owned(),
            explanation: "Restore +25".to_owned(),
            model_id: None,
            context_snapshot_id: None,
            estimated_impact: "1 region".to_owned(),
        })
        .unwrap();
    let applied = svc
        .accept_correction_candidate(
            &cand2.candidate_id,
            None,
            CorrectionPolicy::ExplicitlyApprovedCorrections,
            true,
        )
        .unwrap();
    assert!(applied.applied && !applied.rolled_back && applied.issue_resolved);
    // Verify Task 013 Undo restores previous text cleanly!
    let undone = editor.undo(&doc_id).unwrap();
    assert_eq!(
        undone
            .document
            .find_region(&rid)
            .unwrap()
            .translation
            .effective_text(),
        Some("Güç +52")
    );

    // 6. Security: CSV formula injection, HTML XSS escaping, and secret/path scrubbing!
    assert_eq!(
        escape_csv_formula_safe("=CMD|' /C calc'!A0"),
        "'=CMD|' /C calc'!A0"
    );
    assert_eq!(
        escape_html("<script>alert(1)</script>"),
        "&lt;script&gt;alert(1)&lt;/script&gt;"
    );
    let scrubbed = scrub_sensitive_text("Bearer sk-secret123 C:\\Users\\alice\\manga\\p1.png");
    assert!(!scrubbed.contains("sk-secret123"));
    assert!(!scrubbed.contains("alice"));
    let csv_out = render_report_string(
        &report,
        &ReportExportOptions {
            format: ReportExportFormat::Csv,
            include_dialogue_snippets: false,
            overwrite: true,
        },
    )
    .unwrap();
    assert!(csv_out.contains("translation.number_preservation"));
    let html_out = render_report_string(
        &report,
        &ReportExportOptions {
            format: ReportExportFormat::Html,
            include_dialogue_snippets: false,
            overwrite: true,
        },
    )
    .unwrap();
    assert!(html_out.contains("<!DOCTYPE html>"));

    // 7. Persistence across restart: re-open fresh QualityService on same SQLite DB!
    let rep_id = report.report_id.clone();
    drop(svc);
    let (_mem2, _ed2, svc_restarted) = make_service(&root);
    let loaded = svc_restarted.get_report(&rep_id).unwrap();
    assert_eq!(loaded.report_id, rep_id);
    assert!(!loaded.issues.is_empty());
    let listed = svc_restarted
        .list_issues(&IssueQueryFilter {
            report_id: Some(rep_id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(listed.total_count, loaded.issues.len());

    // 8. Quality index NEVER assigns 100 to unchecked categories, and root-cause linking works!
    let q_idx = compute_quality_index(&[], &loaded.issues, 1);
    assert!(q_idx.overall_index_0_to_100.is_none());
    assert!(q_idx.categories.iter().all(|c| c.index_0_to_100.is_none()));
    let mut cascade = loaded.issues.clone();
    link_root_causes(&mut cascade);
    let gate = evaluate_publication_gate(&loaded.checks, &loaded.issues, false);
    assert!(!gate.auto_live_upload_authorized);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn publication_quality_checks_catch_missing_page_watermark_collision_and_corrupted_zip() {
    let root = temp_dir("pub_quality");
    let bad_zip = root.join("corrupted.zip");
    fs::write(&bad_zip, b"NOT_A_VALID_ZIP_ARCHIVE").unwrap();

    let cfg = QualityConfig::for_profile(QualityProfileId::Balanced);
    let pctx = PublicationCheckContext {
        scope_anchor: "pub-test-1",
        series_id: None,
        chapter_id: None,
        batch_chapter_id: Some("bch-1"),
        publication_id: Some("pub-test-1"),
        expected_translated_page_count: Some(2), // expect 2, manifest only has 1!
        live_master_hashes: &[("t1".to_owned(), "new_sha_on_disk".to_owned())],
    };

    let manifest_json = serde_json::json!({
        "schema_version": 1,
        "publication_id": "pub-test-1",
        "engine_version": "0.16.0",
        "target": "ruhmanga.net",
        "series_id": null,
        "series_title": null,
        "chapter_id": null,
        "chapter_label": "Ch 1",
        "batch_id": null,
        "batch_chapter_id": "bch-1",
        "status": "exported_locally",
        "readiness": "ready",
        "review_status": "not_required",
        "publication_ready": true,
        "profile_id": "ruhmanga-balanced",
        "profile_revision": 1,
        "profile_name": "Balanced",
        "template_id": null,
        "plan_id": "pplan-1",
        "plan_revision": 1,
        "plan_fingerprint": "fp",
        "input_export_manifest_hash": null,
        "source_export_id": null,
        "source_page_count": 1,
        "output_image_count": 1,
        "branding_image_count": 0,
        "format": "webp",
        "filename_policy": serde_json::to_value(ruhmanga_publication::FilenamePolicy::default()).unwrap(),
        "archive_compression": "stored",
        "encoder": {
            "name": "webp", "version": "0.3.1", "webp_lossless_supported": true,
            "webp_lossy_supported": true, "jpeg_supported": true, "png_lossless_supported": true,
            "jpeg_chroma_subsampling_configurable": false, "dominant_chroma_subsampling": "4:2:0"
        },
        "optimization": serde_json::to_value(ruhmanga_publication::ImageOptimizationConfig::default()).unwrap(),
        "resize": serde_json::to_value(ruhmanga_publication::ResizeConfig::default()).unwrap(),
        "slicing": serde_json::to_value(ruhmanga_publication::SliceConfig::default()).unwrap(),
        "chapter_assets": serde_json::to_value(ruhmanga_publication::ChapterAssetsConfig::default()).unwrap(),
        "watermark_summary": {
            "enabled": true, "source_kind": "text", "source_summary": "ruhmanga.net", "asset_ref": null,
            "distribution": serde_json::to_value(ruhmanga_publication::WatermarkDistribution::default()).unwrap(), "distribution_description": "all",
            "distribution_basis": "page", "random_seed": null, "repeated_vertical_interval_px": null,
            "applied_count": 1, "skipped_count": 0, "heuristic_only": true
        },
        "masters": [{
            "task_id": "t1", "page_id": null, "page_order": 1, "master_path": "m1.png",
            "master_sha256": "old_sha", "source_staged_path": "s1.png", "source_sha256": "s_sha",
            "width": 100, "height": 100, "editor_document_id": null, "editor_revision": null
        }],
        "pages": [{
            "output_order": 1, "filename": "001.webp", "page_type": "translated",
            "source_page_id": null, "source_task_id": "t1", "source_page_orders": [1],
            "slice_index": 0, "slice_count": 1, "source_rect_master": null, "source_rect_processed": null,
            "width": 100, "height": 100, "format": "webp", "file_size_bytes": 100, "output_sha256": "abc",
            "encoding": {
                "format": "webp", "mode": "lossy", "policy": "quality_first",
                "quality": 50, "lossless": false, "attempts": [], "chosen_attempt_index": 0,
                "encode_ms": 1.0, "decode_verify_ms": 1.0, "encoder_name": "webp", "encoder_version": "0.3",
                "target_file_size_bytes": null, "max_file_size_bytes": null, "size_target_met": null, "warnings": []
            },
            "quality": {
                "expected_format": "webp", "verified_format": "webp", "format_matches": true,
                "dimensions_preserved": true, "alpha_preserved": true, "lossless_exact": null,
                "fully_transparent_rgb_preserved": null, "full_psnr_db": 22.0, "full_ssim": 0.80,
                "text_region_psnr_db": 20.0, "text_region_ssim": 0.75, "high_edge_psnr_db": 21.0,
                "high_edge_ssim": 0.76, "max_abs_channel_diff": 45, "text_region_count": 1,
                "warnings": [], "requires_review": true, "metric_notes": []
            },
            "watermark": {
                "applied": true, "reason": "manual", "source_kind": "text", "source_summary": "ruhmanga.net",
                "asset_ref": null, "rect_processed": null, "rect_master": null,
                "width_px": 50, "height_px": 20, "opacity": 0.8, "rotation_degrees": 0.0,
                "position_used": "center", "manual": true, "collision_count": 2, "overlap_ratio": 0.35,
                "heuristic_score": null, "heuristic_only": false, "warnings": []
            },
            "branding_assets": [],
            "coordinate_transform": { "scale_x": 1.0, "scale_y": 1.0, "offset_x": 0.0, "offset_y": 0.0 },
            "warnings": []
        }],
        "branding_assets": [],
        "archive": null, "folder": null, "review_warnings": [], "warnings": [],
        "export_destination": null, "output_folder": null, "output_zip": null, "manifest_path": null,
        "upload_receipt": null, "created_unix_ms": 1, "completed_unix_ms": 2, "duration_ms": 1,
        "master_total_bytes": 100, "final_total_bytes": 100,
        "integrity": {
            "masters_verified_unchanged": true, "originals_verified_unchanged": true,
            "verified_master_count": 1, "verified_original_count": 1, "watermark_applied_count": 1,
            "watermark_collision_count": 2, "watermark_overlap_warning_count": 1, "slice_count": 1,
            "protected_region_violations": 0, "lossless_outputs_verified": 0, "lossy_outputs_verified": 1,
            "fully_transparent_rgb_changed_acknowledged": false, "ai_pipeline_stages_executed": 0
        }
    });
    let manifest: PublicationManifest = serde_json::from_value(manifest_json).unwrap();
    let _unused: Option<&PublicationRecord> = None;
    let _unused_page: Option<&PublicationPage> = None;
    let _unused_types = (
        OutputImageFormat::Webp,
        PageType::Translated,
        PublicationReadiness::Ready,
        PublicationStatus::Draft,
        ReviewStatus::NotRequired,
        Option::<WatermarkDecision>::None,
    );

    let pub_issues = check_publication_package(&pctx, &manifest, None, None, Some(&bad_zip), &cfg);
    assert!(
        pub_issues
            .iter()
            .any(|i| i.rule_id == "publication.chapter_completeness"
                && i.explanation.contains("uyuşmuyor"))
    );
    assert!(
        pub_issues
            .iter()
            .any(|i| i.rule_id == "publication.chapter_completeness"
                && i.explanation.contains("eski çevrilmiş master"))
    );
    assert!(
        pub_issues
            .iter()
            .any(|i| i.rule_id == "publication.watermark_collision")
    );
    assert!(
        pub_issues
            .iter()
            .any(|i| i.rule_id == "publication.compression_quality")
    );
    assert!(
        pub_issues
            .iter()
            .any(|i| i.rule_id == "publication.archive_and_manifest"
                && i.explanation.contains("ZIP"))
    );

    let _ = fs::remove_dir_all(&root);
}
