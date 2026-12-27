#![allow(clippy::expect_used)]

//! Comprehensive offline unit, integration, failure-injection, recovery, cache,
//! incremental-processing, cancellation, locking, and output-safety tests for
//! `ruhmanga-pipeline` (Task 010 — Phases AF, AG, AI).
//!
//! Normal `cargo test` runs 100% offline with zero large AI model downloads using a
//! deterministic test-only `ControlledStageExecutor` that invokes the REAL `ruhmanga-cleaner`
//! (classical SolidFill + reversible patches) and REAL `ruhmanga-typesetting` (bundled SIL OFL-1.1
//! Turkish fonts + transactional rollback) while supporting deterministic fault injection at any stage!

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ruhmanga_cleaner::{CleanerEngine, CleanerResult, OcrCleanerInput, TranslationCleanerInput};
use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion,
    DetectionResult, DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary,
    ImageRefSummary, ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    save_image_file,
};
use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{
    DetectedScript, OCR_SCHEMA_VERSION, OcrConfidenceKind, OcrImageIdentity, OcrLanguage,
    OcrLanguageSummary, OcrPreset, OcrQualityReport, OcrRegionRecord, OcrRegionStatus, OcrResult,
    OcrStatistics, OcrTimingMs, OcrUpstreamRef, TextOrientation,
};
use ruhmanga_pipeline::{
    CancellationToken, DependencyGraph, ErrorSeverity, EtaEstimator, EventBus, FailurePolicy,
    JobId, JobLockGuard, JobLockInfo, JobStatus, PipelineConfig, PipelineEngine, PipelineError,
    PipelineErrorCode, PipelineOverrides, PipelinePreset, PipelineRequest, PipelineResultError,
    PipelineStage, PipelineWorkspacePaths, StageExecutionMeta, StageExecutor, load_job_state,
    stage_generation_dir, validate_safe_relative_path, write_bytes_atomically,
};
use ruhmanga_segmentation::{
    DetectionSourceRef, FreeTextPolicy, MaskAssetRef, MaskPreset, PageMaskAssets, PostprocessOrder,
    RegionSegmentationStatus, SEGMENTATION_SCHEMA_VERSION, SegmentationExecutionSummary,
    SegmentationModelSummary, SegmentationRegionRecord, SegmentationResult, SegmentationStatistics,
    SegmentationTimingMs, SerializedRect, SourceImageIdentity, ThresholdComparison,
};
use ruhmanga_translation::{
    GenerationSettings, TRANSLATION_SCHEMA_VERSION, TokenUsage, TranslationDevice,
    TranslationLanguage, TranslationModelCapabilities, TranslationModelSummary, TranslationPreset,
    TranslationProfile, TranslationQualityReport, TranslationResult, TranslationSourceRef,
    TranslationStatistics, TranslationTimingMs, TranslationUnit, TranslationUnitStatus,
};
use ruhmanga_typesetting::{
    CleanerTsInput, DetectionTsInput, TranslationTsInput, TypesettingEngine, TypesettingResult,
};

fn make_temp_root(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("ruhmanga_pipe_test_{tag}_{nanos}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mk temp");
    dir
}

fn create_synthetic_manga_image(path: &Path, w: u32, h: u32) -> ImageBuffer {
    let mut bytes = vec![200u8; (w as usize) * (h as usize) * 3];
    let bubbles = [
        (30u32, 30u32, 220u32, 160u32),
        (320u32, 230u32, 520u32, 380u32),
    ];
    for &(x0, y0, x1, y1) in &bubbles {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
                bytes[i] = 250;
                bytes[i + 1] = 250;
                bytes[i + 2] = 250;
            }
        }
        for y in (y0 + 50)..(y1 - 50) {
            for x in (x0 + 50)..(x1 - 50) {
                let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
                bytes[i] = 22;
                bytes[i + 1] = 22;
                bytes[i + 2] = 22;
            }
        }
    }
    let img = ImageBuffer::from_raw(ImageSize::new(w, h).expect("sz"), PixelFormat::Rgb8, bytes)
        .expect("img");
    let opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Fast,
    })
    .with_overwrite(true);
    save_image_file(&img, path, None, &opts, &ImageLimits::default()).expect("save sample");
    img
}

/// Deterministic test-only stage executor invoking REAL `ruhmanga-cleaner` (SolidFill + patches)
/// and REAL `ruhmanga-typesetting` (bundled OFL fonts + transactional rollback), with exact
/// per-stage invocation counters and controllable fault injection!
#[derive(Debug)]
struct ControlledStageExecutor {
    storage_root: PathBuf,
    counts: Mutex<HashMap<PipelineStage, usize>>,
    fail_once_stage: Mutex<Option<(PipelineStage, PipelineErrorCode)>>,
    force_overflow_region_2: AtomicBool,
    pause_after_stage: Mutex<Option<(PipelineStage, CancellationToken)>>,
}

impl ControlledStageExecutor {
    fn new(storage_root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            storage_root,
            counts: Mutex::new(HashMap::new()),
            fail_once_stage: Mutex::new(None),
            force_overflow_region_2: AtomicBool::new(false),
            pause_after_stage: Mutex::new(None),
        })
    }

    fn count(&self, stage: PipelineStage) -> usize {
        self.counts
            .lock()
            .expect("lock")
            .get(&stage)
            .copied()
            .unwrap_or(0)
    }

    fn set_fail_once(&self, stage: PipelineStage, code: PipelineErrorCode) {
        *self.fail_once_stage.lock().expect("lock") = Some((stage, code));
    }

    fn set_pause_after(&self, stage: PipelineStage, token: CancellationToken) {
        *self.pause_after_stage.lock().expect("lock") = Some((stage, token));
    }

    fn bump_and_maybe_fail(&self, stage: PipelineStage) -> PipelineResultError<()> {
        *self.counts.lock().expect("lock").entry(stage).or_insert(0) += 1;
        let maybe_fail = {
            let mut guard = self.fail_once_stage.lock().expect("lock");
            if guard.as_ref().is_some_and(|(s, _)| *s == stage) {
                guard.take()
            } else {
                None
            }
        };
        if let Some((_, code)) = maybe_fail {
            return Err(PipelineError::new(
                code,
                ErrorSeverity::Recoverable,
                false,
                format!("injected fault at stage `{stage}` ({code:?})"),
                "Resume job from last valid checkpoint.",
            )
            .with_stage(stage));
        }
        Ok(())
    }

    fn maybe_trigger_pause_after(&self, stage: PipelineStage) {
        let mut guard = self.pause_after_stage.lock().expect("lock");
        if guard.as_ref().is_some_and(|(s, _)| *s == stage)
            && let Some((_, tok)) = guard.take()
        {
            tok.request_pause();
        }
    }
}

impl StageExecutor for ControlledStageExecutor {
    fn run_detect(
        &self,
        image: &ImageBuffer,
        config: &PipelineConfig,
        gen_dir: &Path,
        _cancel: &CancellationToken,
    ) -> PipelineResultError<(DetectionResult, StageExecutionMeta)> {
        self.bump_and_maybe_fail(PipelineStage::Detect)?;
        let fp = compute_image_fingerprint(image);
        let r2_bbox = DetectionBBox::new(320.0, 230.0, 520.0, 380.0).expect("bbox");

        let det = DetectionResult {
            schema_version: DETECTION_SCHEMA_VERSION,
            image: ImageRefSummary {
                width: image.width(),
                height: image.height(),
                source_fingerprint: Some(fp),
            },
            model: ModelRefSummary {
                id: config.detection_model_id.clone(),
                revision: "test-rev-det".to_owned(),
                sha256: "0".repeat(64),
                architecture: "RT-DETR-v2".to_owned(),
            },
            execution: ExecutionSummary {
                requested_device: format!("{:?}", config.compute_device),
                effective_provider: "TestFixtureCPU".to_owned(),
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
            regions: vec![
                DetectionRegion {
                    id: "bub-0001".to_owned(),
                    class: DetectionClass::Bubble,
                    raw_class_id: 0,
                    confidence: 0.99,
                    bbox: DetectionBBox::new(30.0, 30.0, 220.0, 160.0).expect("b1"),
                    source_tile_id: None,
                    model_id: config.detection_model_id.clone(),
                    model_revision: "test-rev-det".to_owned(),
                    parent_bubble_id: None,
                    association_confidence: None,
                    reading_order_index: Some(0),
                    review_required: false,
                    review_reasons: Vec::new(),
                },
                DetectionRegion {
                    id: "det-0001".to_owned(),
                    class: DetectionClass::TextInBubble,
                    raw_class_id: 1,
                    confidence: 0.98,
                    bbox: DetectionBBox::new(50.0, 50.0, 200.0, 140.0).expect("t1"),
                    source_tile_id: None,
                    model_id: config.detection_model_id.clone(),
                    model_revision: "test-rev-det".to_owned(),
                    parent_bubble_id: Some("bub-0001".to_owned()),
                    association_confidence: Some(0.99),
                    reading_order_index: Some(1),
                    review_required: false,
                    review_reasons: Vec::new(),
                },
                DetectionRegion {
                    id: "bub-0002".to_owned(),
                    class: DetectionClass::Bubble,
                    raw_class_id: 0,
                    confidence: 0.99,
                    bbox: r2_bbox,
                    source_tile_id: None,
                    model_id: config.detection_model_id.clone(),
                    model_revision: "test-rev-det".to_owned(),
                    parent_bubble_id: None,
                    association_confidence: None,
                    reading_order_index: Some(2),
                    review_required: false,
                    review_reasons: Vec::new(),
                },
                DetectionRegion {
                    id: "det-0002".to_owned(),
                    class: DetectionClass::TextInBubble,
                    raw_class_id: 1,
                    confidence: 0.97,
                    bbox: DetectionBBox::new(340.0, 250.0, 500.0, 360.0).expect("t2"),
                    source_tile_id: None,
                    model_id: config.detection_model_id.clone(),
                    model_revision: "test-rev-det".to_owned(),
                    parent_bubble_id: Some("bub-0002".to_owned()),
                    association_confidence: Some(0.99),
                    reading_order_index: Some(3),
                    review_required: false,
                    review_reasons: Vec::new(),
                },
            ],
        };
        let bytes = serde_json::to_vec_pretty(&det).expect("ser det");
        write_bytes_atomically(&gen_dir.join("result.json"), &bytes)?;
        self.maybe_trigger_pause_after(PipelineStage::Detect);
        Ok((
            det,
            StageExecutionMeta {
                model_identity: Some(config.detection_model_id.clone()),
                model_revision: Some("test-rev-det".to_owned()),
                runtime_identity: Some("test_controlled".to_owned()),
                effective_provider: Some("TestFixtureCPU".to_owned()),
                fallback_reason: None,
                font_identity: None,
                model_load_ms: 1.0,
                review_required_regions: 0,
                warnings: Vec::new(),
            },
        ))
    }

    fn run_segment(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        _cancel: &CancellationToken,
    ) -> PipelineResultError<(SegmentationResult, StageExecutionMeta)> {
        self.bump_and_maybe_fail(PipelineStage::Segment)?;
        let fp = compute_image_fingerprint(image);
        fs::create_dir_all(gen_dir.join("regions")).expect("mk regions");
        let save_opts = SaveOptions::new(OutputFormat::Png {
            compression: PngCompression::Fast,
        })
        .with_overwrite(true);
        let limits = ImageLimits::default();

        let mut regions = Vec::new();
        for (idx, d) in detections
            .regions
            .iter()
            .filter(|r| r.class != DetectionClass::Bubble)
            .enumerate()
        {
            let x = d.bbox.x1.max(0.0) as u32;
            let y = d.bbox.y1.max(0.0) as u32;
            let w = ((d.bbox.x2 - d.bbox.x1).max(8.0) as u32).min(image.width() - x);
            let h = ((d.bbox.y2 - d.bbox.y1).max(8.0) as u32).min(image.height() - y);
            let mask_img = ImageBuffer::from_raw(
                ImageSize::new(w, h).expect("sz"),
                PixelFormat::Grayscale8,
                vec![255u8; (w as usize) * (h as usize)],
            )
            .expect("mask");
            let rel = format!("regions/seg-{:04}.png", idx + 1);
            save_image_file(&mask_img, &gen_dir.join(&rel), None, &save_opts, &limits)
                .expect("save m");

            let rect = SerializedRect {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            };
            regions.push(SegmentationRegionRecord {
                region_id: format!("seg-{:04}", idx + 1),
                source_detection_id: d.id.clone(),
                source_class: d.class,
                parent_bubble_id: d.parent_bubble_id.clone(),
                status: RegionSegmentationStatus::Segmented,
                automatic_cleaning_eligible: true,
                original_bbox: d.bbox,
                expanded_crop_rect: Some(rect),
                actual_mask_rect: Some(rect),
                sub_crop_count: 1,
                model_id: config.segmentation_model_id.clone(),
                model_revision: "test-rev-seg".to_owned(),
                model_sha256: "1".repeat(64),
                threshold_used: 0.5,
                preset_used: MaskPreset::Balanced,
                mask: Some(MaskAssetRef {
                    origin_x: x,
                    origin_y: y,
                    width: w,
                    height: h,
                    mask_type: "binary".to_owned(),
                    convention: "0=preserve, 255=text".to_owned(),
                    path: rel,
                    sha256: None,
                }),
                raw_mask: None,
                debug_artifacts: None,
                quality: None,
                error: None,
                skip_reason: None,
                processing_ms: 1.0,
            });
        }

        let seg = SegmentationResult {
            schema_version: SEGMENTATION_SCHEMA_VERSION,
            image: SourceImageIdentity {
                width: image.width(),
                height: image.height(),
                pixel_format: format!("{:?}", image.format()),
                image_fingerprint_sha256: fp,
                detection_fingerprint_verified: true,
            },
            detection_source: DetectionSourceRef {
                detection_schema_version: 1,
                detector_model_id: detections.model.id.clone(),
                detector_model_revision: detections.model.revision.clone(),
                total_detection_regions: detections.regions.len(),
            },
            model: SegmentationModelSummary {
                id: config.segmentation_model_id.clone(),
                revision: "test-rev-seg".to_owned(),
                sha256: "1".repeat(64),
                architecture: "UNet-ResNet18".to_owned(),
                license: "MIT".to_owned(),
                input_size: 384,
            },
            execution: SegmentationExecutionSummary {
                requested_device: format!("{:?}", config.compute_device),
                effective_provider: "TestFixtureCPU".to_owned(),
                fallback_reason: None,
                threshold: 0.5,
                threshold_comparison: ThresholdComparison::GreaterThan,
                postprocess_order: PostprocessOrder::default(),
                preset: MaskPreset::Balanced,
                free_text_policy: FreeTextPolicy::default(),
            },
            statistics: SegmentationStatistics {
                total_detection_regions: regions.len(),
                segmented_regions: regions.len(),
                ..SegmentationStatistics::default()
            },
            timing_ms: SegmentationTimingMs::default(),
            page_masks: PageMaskAssets::default(),
            regions,
        };
        let bytes = serde_json::to_vec_pretty(&seg).expect("ser seg");
        write_bytes_atomically(&gen_dir.join("result.json"), &bytes)?;
        self.maybe_trigger_pause_after(PipelineStage::Segment);
        Ok((
            seg,
            StageExecutionMeta {
                model_identity: Some(config.segmentation_model_id.clone()),
                model_revision: Some("test-rev-seg".to_owned()),
                runtime_identity: Some("test_controlled".to_owned()),
                effective_provider: Some("TestFixtureCPU".to_owned()),
                fallback_reason: None,
                font_identity: None,
                model_load_ms: 1.0,
                review_required_regions: 0,
                warnings: Vec::new(),
            },
        ))
    }

    fn run_ocr(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        _segmentation: Option<(&SegmentationResult, &Path)>,
        config: &PipelineConfig,
        gen_dir: &Path,
        _cancel: &CancellationToken,
    ) -> PipelineResultError<(OcrResult, StageExecutionMeta)> {
        self.bump_and_maybe_fail(PipelineStage::Recognize)?;
        let fp = compute_image_fingerprint(image);
        let texts = ["WATCH OUT!", "STAY THERE!"];
        let mut regions = Vec::new();
        for (idx, d) in detections
            .regions
            .iter()
            .filter(|r| r.class != DetectionClass::Bubble)
            .enumerate()
        {
            let txt = texts[idx % texts.len()].to_owned();
            regions.push(OcrRegionRecord {
                ocr_region_id: format!("ocr-{:04}", idx + 1),
                source_detection_id: d.id.clone(),
                source_segmentation_id: Some(format!("seg-{:04}", idx + 1)),
                parent_bubble_id: d.parent_bubble_id.clone(),
                source_class: d.class,
                original_bbox: d.bbox,
                crop_rect: None,
                reading_order_index: d.reading_order_index,
                status: OcrRegionStatus::Recognized,
                requested_language: config.source_language,
                effective_language: OcrLanguage::English,
                detected_script: DetectedScript::Latin,
                orientation: TextOrientation::Horizontal,
                model_id: "paddle-ocr-v5-english".to_owned(),
                model_revision: "test-rev-ocr".to_owned(),
                model_sha256: "2".repeat(64),
                vocabulary_sha256: Some("3".repeat(64)),
                raw_text: txt.clone(),
                normalized_text: txt,
                has_line_boxes: false,
                lines: Vec::new(),
                confidence: Some(0.99),
                confidence_kind: OcrConfidenceKind::CtcNonBlankMeanProbability,
                candidates: Vec::new(),
                quality: OcrQualityReport {
                    detected_script: DetectedScript::Latin,
                    char_count: 10,
                    unknown_token_count: 0,
                    replacement_char_count: 0,
                    repetition_detected: false,
                    truncated: false,
                    potential_hallucination: false,
                    retry_attempts: 0,
                    requires_review: false,
                    review_reasons: Vec::new(),
                },
                processing_ms: 1.0,
                error: None,
                skip_reason: None,
            });
        }
        let ocr = OcrResult {
            schema_version: OCR_SCHEMA_VERSION,
            image: OcrImageIdentity {
                width: image.width(),
                height: image.height(),
                pixel_format: format!("{:?}", image.format()),
                image_fingerprint_sha256: fp,
                detection_fingerprint_verified: true,
            },
            upstream: OcrUpstreamRef {
                detection_schema_version: 1,
                detector_model_id: detections.model.id.clone(),
                detector_model_revision: detections.model.revision.clone(),
                segmentation_used: config.ocr_uses_segmentation_masks,
                segmentation_model_id: Some(config.segmentation_model_id.clone()),
            },
            language: OcrLanguageSummary {
                requested: config.source_language,
                effective: OcrLanguage::English,
                series_hint: None,
                page_hint: None,
            },
            preset: OcrPreset::Balanced,
            models_used: Vec::new(),
            timing_ms: OcrTimingMs::default(),
            statistics: OcrStatistics {
                total_input_regions: regions.len(),
                recognized_regions: regions.len(),
                ..OcrStatistics::default()
            },
            regions,
        };
        let bytes = serde_json::to_vec_pretty(&ocr).expect("ser ocr");
        write_bytes_atomically(&gen_dir.join("result.json"), &bytes)?;
        self.maybe_trigger_pause_after(PipelineStage::Recognize);
        Ok((
            ocr,
            StageExecutionMeta {
                model_identity: Some("paddle-ocr-v5-english".to_owned()),
                model_revision: Some("test-rev-ocr".to_owned()),
                runtime_identity: Some("test_controlled".to_owned()),
                effective_provider: Some("TestFixtureCPU".to_owned()),
                fallback_reason: None,
                font_identity: None,
                model_load_ms: 1.0,
                review_required_regions: 0,
                warnings: Vec::new(),
            },
        ))
    }

    fn run_translate(
        &self,
        ocr: &OcrResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        _cancel: &CancellationToken,
    ) -> PipelineResultError<(TranslationResult, StageExecutionMeta)> {
        self.bump_and_maybe_fail(PipelineStage::Translate)?;
        let overflow = self.force_overflow_region_2.load(Ordering::SeqCst);
        let mut units = Vec::new();
        for (idx, r) in ocr.regions.iter().enumerate() {
            let tr_text = if idx == 1 && overflow {
                "BU BİLİNÇLİ OLARAK AŞIRI UZATILMIŞ BİR TÜRKÇE PARAGRAFTIR VE KÜÇÜK KONUŞMA BALONUNA ASLA SIĞMAYACAK VE GERİ ALINACAKTIR!"
                    .to_owned()
            } else if idx == 0 {
                "DİKKAT ET!".to_owned()
            } else {
                "ORADA KAL!".to_owned()
            };
            units.push(TranslationUnit {
                translation_id: format!("translation-{:04}", idx + 1),
                source_ocr_id: r.ocr_region_id.clone(),
                source_detection_id: r.source_detection_id.clone(),
                source_segmentation_id: r.source_segmentation_id.clone(),
                parent_bubble_id: r.parent_bubble_id.clone(),
                reading_order: r.reading_order_index,
                source_language: TranslationLanguage::English,
                target_language: TranslationLanguage::Turkish,
                raw_source_text: r.raw_text.clone(),
                effective_source_text: r.normalized_text.clone(),
                raw_translation: Some(tr_text.clone()),
                edited_translation: None,
                translated_text: Some(tr_text),
                compact_candidate: None,
                model_id: config.translation.effective_model_id().to_owned(),
                model_revision: "test-rev-tr".to_owned(),
                prompt_version: "v1-test".to_owned(),
                profile: TranslationProfile::General,
                context_region_ids: Vec::new(),
                matched_glossary_terms: Vec::new(),
                status: TranslationUnitStatus::Success,
                requires_review: false,
                quality: TranslationQualityReport {
                    numbers_preserved: true,
                    placeholders_preserved: true,
                    locked_terms_matched: 0,
                    locked_terms_missing: Vec::new(),
                    truncated: false,
                    repetition_detected: false,
                    requires_review: false,
                    review_reasons: Vec::new(),
                    ready_for_downstream_typesetting: true,
                },
                cache_hit: false,
                retry_history: Vec::new(),
                token_usage: TokenUsage::default(),
                processing_ms: 1.0,
                skip_reason: None,
                error: None,
            });
        }
        let tr = TranslationResult {
            schema_version: TRANSLATION_SCHEMA_VERSION,
            source: Some(TranslationSourceRef {
                image_width: ocr.image.width,
                image_height: ocr.image.height,
                image_fingerprint_sha256: ocr.image.image_fingerprint_sha256.clone(),
                ocr_schema_version: ocr.schema_version,
            }),
            source_language: TranslationLanguage::English,
            target_language: TranslationLanguage::Turkish,
            preset: TranslationPreset::Balanced,
            profile: TranslationProfile::General,
            prompt_version: "v1-test".to_owned(),
            glossary_identity: None,
            generation_settings: GenerationSettings::default(),
            model: TranslationModelSummary {
                id: config.translation.effective_model_id().to_owned(),
                revision: "test-rev-tr".to_owned(),
                sha256: "4".repeat(64),
                architecture: "test".to_owned(),
                quantization: Some("Q4_K_M".to_owned()),
                license: "Apache-2.0".to_owned(),
                backend_kind: "test_controlled".to_owned(),
                runtime_version: "test".to_owned(),
                requested_device: TranslationDevice::Cpu,
                effective_device: "TestFixtureCPU".to_owned(),
                gpu_layers_offloaded: Some(0),
                fallback_reason: None,
                capabilities: TranslationModelCapabilities::hy_mt3(),
            },
            editor_model: None,
            timing_ms: TranslationTimingMs::default(),
            statistics: TranslationStatistics {
                total_input_regions: units.len(),
                translated_regions: units.len(),
                ..TranslationStatistics::default()
            },
            regions: units,
        };
        let bytes = serde_json::to_vec_pretty(&tr).expect("ser tr");
        write_bytes_atomically(&gen_dir.join("result.json"), &bytes)?;
        self.maybe_trigger_pause_after(PipelineStage::Translate);
        Ok((
            tr,
            StageExecutionMeta {
                model_identity: Some(config.translation.effective_model_id().to_owned()),
                model_revision: Some("test-rev-tr".to_owned()),
                runtime_identity: Some("test_controlled".to_owned()),
                effective_provider: Some("TestFixtureCPU".to_owned()),
                fallback_reason: None,
                font_identity: None,
                model_load_ms: 1.0,
                review_required_regions: 0,
                warnings: Vec::new(),
            },
        ))
    }

    fn run_clean(
        &self,
        image: &ImageBuffer,
        source_file_sha256: &str,
        detections: &DetectionResult,
        segmentation: &SegmentationResult,
        segmentation_gen_dir: &Path,
        ocr: &OcrResult,
        translation: &TranslationResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        _cancel: &CancellationToken,
    ) -> PipelineResultError<(CleanerResult, StageExecutionMeta)> {
        self.bump_and_maybe_fail(PipelineStage::Clean)?;
        // Run REAL `CleanerEngine` (pure-Rust SolidFill + reversible patches + pixel integrity)!
        let ocr_in: OcrCleanerInput =
            serde_json::from_str(&serde_json::to_string(ocr).expect("s")).expect("o");
        let tr_in: TranslationCleanerInput =
            serde_json::from_str(&serde_json::to_string(translation).expect("s")).expect("t");
        let reg = ModelRegistry::load_builtin().expect("reg");
        let storage = ModelStorage::with_root(self.storage_root.join("empty_models")).expect("st");
        let mut cleaner_cfg = config.cleaner.clone();
        cleaner_cfg.overwrite_outputs = true;
        let mut engine = CleanerEngine::new(cleaner_cfg, reg, storage, None).expect("cln");
        let out = engine
            .clean_page(
                image,
                Some(source_file_sha256.to_owned()),
                detections,
                segmentation,
                Some(segmentation_gen_dir),
                &ocr_in,
                &tr_in,
                Some(gen_dir),
                None,
            )
            .expect("real clean");
        self.maybe_trigger_pause_after(PipelineStage::Clean);
        Ok((
            out.result,
            StageExecutionMeta {
                model_identity: None,
                model_revision: None,
                runtime_identity: Some("pure_rust_classical".to_owned()),
                effective_provider: Some("classical_cpu_no_model".to_owned()),
                fallback_reason: None,
                font_identity: None,
                model_load_ms: 0.0,
                review_required_regions: 0,
                warnings: Vec::new(),
            },
        ))
    }

    fn run_typeset(
        &self,
        image: &ImageBuffer,
        source_file_sha256: &str,
        detections: &DetectionResult,
        translation: &TranslationResult,
        cleaning: &CleanerResult,
        cleaning_gen_dir: &Path,
        config: &PipelineConfig,
        gen_dir: &Path,
        _cancel: &CancellationToken,
    ) -> PipelineResultError<(TypesettingResult, StageExecutionMeta)> {
        self.bump_and_maybe_fail(PipelineStage::Typeset)?;
        let det_ts: DetectionTsInput =
            serde_json::from_str(&serde_json::to_string(detections).expect("s")).expect("d");
        let tr_ts: TranslationTsInput =
            serde_json::from_str(&serde_json::to_string(translation).expect("s")).expect("t");
        let cln_ts: CleanerTsInput =
            serde_json::from_str(&serde_json::to_string(cleaning).expect("s")).expect("c");

        let mut ts_cfg = config.typesetting.clone();
        ts_cfg.overwrite_outputs = true;
        ts_cfg.include_system_fonts = false;
        let mut engine = TypesettingEngine::new(ts_cfg).expect("init real typesetter");
        let out = engine
            .typeset_page(
                image,
                Some(source_file_sha256.to_owned()),
                &det_ts,
                &tr_ts,
                &cln_ts,
                Some(cleaning_gen_dir),
                None,
                Some(gen_dir),
            )
            .expect("real typeset");

        self.maybe_trigger_pause_after(PipelineStage::Typeset);
        Ok((
            out.result,
            StageExecutionMeta {
                model_identity: None,
                model_revision: None,
                runtime_identity: Some("pure_rust_cosmic_text_tiny_skia".to_owned()),
                effective_provider: Some("cpu_pure_rust".to_owned()),
                fallback_reason: None,
                font_identity: Some("Balsamiq Sans".to_owned()),
                model_load_ms: 1.0,
                review_required_regions: 0,
                warnings: Vec::new(),
            },
        ))
    }
}

fn build_test_engine(root: &Path, exec: Arc<dyn StageExecutor>) -> PipelineEngine {
    let reg = ModelRegistry::load_builtin().expect("builtin registry");
    let storage = ModelStorage::with_root(root.join("empty_models")).expect("storage");
    PipelineEngine::with_executor(
        PipelineWorkspacePaths::under_root(root),
        reg,
        storage,
        RuntimeConfig::discover(),
        exec,
    )
}

#[test]
fn job_state_machine_lock_stale_recovery_and_path_traversal_guards() {
    assert!(JobStatus::Created.can_transition_to(JobStatus::Running));
    assert!(JobStatus::Running.can_transition_to(JobStatus::PauseRequested));
    assert!(JobStatus::PauseRequested.can_transition_to(JobStatus::Paused));
    assert!(JobStatus::Paused.can_transition_to(JobStatus::Running));
    assert!(!JobStatus::Created.can_transition_to(JobStatus::Completed));
    assert!(!JobStatus::Paused.can_transition_to(JobStatus::Completed));

    assert!(JobId::parse("../escape").is_err());
    assert!(JobId::parse("CON").is_err());
    assert!(JobId::parse("job-ok_123").is_ok());
    assert!(validate_safe_relative_path("../evil.json").is_err());
    assert!(validate_safe_relative_path("artifacts/detect/gen-0001/result.json").is_ok());

    let root = make_temp_root("locks");
    let job_dir = root.join("job-1");
    let guard = JobLockGuard::acquire(&job_dir, "job-1", 60_000).expect("first lock");
    let conflict = JobLockGuard::acquire(&job_dir, "job-1", 60_000).expect_err("must conflict");
    assert_eq!(conflict.code, PipelineErrorCode::JobConflict);
    drop(guard);

    let stale_info = JobLockInfo {
        job_id: "job-1".to_owned(),
        pid: 999_999,
        acquired_unix_ms: 1,
        stale_after_ms: 100,
    };
    fs::write(
        job_dir.join("job.lock"),
        serde_json::to_vec(&stale_info).expect("ser"),
    )
    .expect("write stale");
    let recovered = JobLockGuard::acquire(&job_dir, "job-1", 60_000).expect("recover stale lock");
    assert_eq!(recovered.info().pid, std::process::id());
    drop(recovered);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn config_presets_override_precedence_secret_scrubbing_and_validation() {
    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Fast);
    assert_eq!(cfg.translation.effective_model_id(), "hy-mt3-1.8b-q4-k-m");
    assert_eq!(cfg.ocr.max_retries_per_region, 0);

    cfg.apply_overrides(&PipelineOverrides {
        preset: Some(PipelinePreset::Balanced),
        font_family: Some("Patrick Hand".to_owned()),
        source_language: Some(OcrLanguage::Korean),
        ..PipelineOverrides::default()
    });
    assert_eq!(cfg.preset, PipelinePreset::Balanced);
    assert_eq!(cfg.translation.effective_model_id(), "hy-mt3-7b-q4-k-m");
    assert_eq!(
        cfg.typesetting.default_style.font_family.as_deref(),
        Some("Patrick Hand")
    );
    assert_eq!(cfg.source_language, OcrLanguage::Korean);
    cfg.validate().expect("valid balanced config");

    cfg.translation.external_api.api_key_env_var = "SUPER_SECRET_ENV_KEY".to_owned();
    let scrubbed = cfg.scrubbed_for_persistence();
    assert!(scrubbed.translation.external_api.api_key_env_var.is_empty());

    let mut bad = cfg.clone();
    bad.target_language = "klingon".to_owned();
    assert!(bad.validate().is_err());
    let mut bad_lim = cfg;
    bad_lim.resource_budget.maximum_image_pixels = 0;
    assert!(bad_lim.validate().is_err());
}

#[test]
fn dependency_graph_topological_order_cycle_rejection_optional_seg_and_invalidation() {
    let g_with_seg = DependencyGraph::build_default(true);
    let order = g_with_seg.topological_order().expect("valid DAG");
    assert_eq!(order.len(), 9);
    assert!(
        g_with_seg
            .downstream_invalidation_set(PipelineStage::Segment)
            .contains(&PipelineStage::Recognize)
    );

    let g_no_seg = DependencyGraph::build_default(false);
    let inv_seg = g_no_seg.downstream_invalidation_set(PipelineStage::Segment);
    assert!(!inv_seg.contains(&PipelineStage::Recognize));
    assert!(inv_seg.contains(&PipelineStage::Clean));

    let inv_ts = g_with_seg.downstream_invalidation_set(PipelineStage::Typeset);
    assert_eq!(
        inv_ts,
        vec![
            PipelineStage::Typeset,
            PipelineStage::ValidateOutput,
            PipelineStage::Finalize
        ]
    );

    let mut cyclic = BTreeMap::new();
    cyclic.insert(PipelineStage::Detect, vec![PipelineStage::Segment]);
    cyclic.insert(PipelineStage::Segment, vec![PipelineStage::Detect]);
    assert!(DependencyGraph::from_edges(cyclic, true).is_err());
}

#[test]
fn failure_injection_interrupted_stages_corruption_source_change_and_resume() {
    let root = make_temp_root("recovery");
    let input = root.join("page.png");
    let output = root.join("final.png");
    create_synthetic_manga_image(&input, 560, 420);

    let exec = ControlledStageExecutor::new(root.clone());
    let engine = build_test_engine(&root, Arc::clone(&exec) as Arc<dyn StageExecutor>);
    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Balanced);
    cfg.cache_enabled = false;
    cfg.source_language = OcrLanguage::English;
    cfg.sync_downstream_engine_configs();

    exec.set_fail_once(PipelineStage::Translate, PipelineErrorCode::Interrupted);
    let req = PipelineRequest {
        input_path: input.clone(),
        output_path: output,
        config: cfg,
    };
    let (job_id, _, _) = engine.create_job(&req, None).expect("create");
    let cancel = CancellationToken::new();
    let err = engine
        .resume_job(&job_id, &cancel, None)
        .expect_err("must interrupt at Translate");
    assert_eq!(err.code, PipelineErrorCode::Interrupted);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Segment), 1);
    assert_eq!(exec.count(PipelineStage::Recognize), 1);
    assert_eq!(exec.count(PipelineStage::Translate), 1);
    assert_eq!(exec.count(PipelineStage::Clean), 0);

    let res = engine
        .resume_job(&job_id, &cancel, None)
        .expect("resume succeeds");
    assert_eq!(res.status, JobStatus::Completed);
    assert!(res.validation.as_ref().expect("val").passed);
    assert_eq!(
        res.validation
            .as_ref()
            .expect("val")
            .outside_allowed_changed_pixels,
        0
    );
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Segment), 1);
    assert_eq!(exec.count(PipelineStage::Recognize), 1);
    assert_eq!(exec.count(PipelineStage::Translate), 2);
    assert_eq!(exec.count(PipelineStage::Clean), 1);
    assert_eq!(exec.count(PipelineStage::Typeset), 1);

    // Corrupt OCR artifact -> checksum detects it and re-runs ONLY OCR + downstream while keeping Detect & Segment!
    let job_dir = engine.job_dir(&job_id);
    let st = load_job_state(&job_dir).expect("state");
    let ocr_gen = st.stages[&PipelineStage::Recognize]
        .active_generation
        .expect("gen");
    let ocr_file =
        stage_generation_dir(&job_dir, PipelineStage::Recognize, ocr_gen).join("result.json");
    fs::write(&ocr_file, b"{CORRUPTED_ARTIFACT_BYTES").expect("corrupt ocr");

    let res2 = engine
        .resume_job(&job_id, &cancel, None)
        .expect("recover corrupted OCR");
    assert_eq!(res2.status, JobStatus::Completed);
    assert_eq!(
        exec.count(PipelineStage::Detect),
        1,
        "Detect must stay preserved"
    );
    assert_eq!(
        exec.count(PipelineStage::Segment),
        1,
        "Segment must stay preserved"
    );
    assert_eq!(
        exec.count(PipelineStage::Recognize),
        2,
        "Corrupted OCR must re-run"
    );
    assert_eq!(
        exec.count(PipelineStage::Translate),
        3,
        "Downstream Translate must re-run"
    );

    // Modify source file -> SourceMismatch blocks resume cleanly!
    fs::write(&input, b"TAMPERED_SOURCE_BYTES").expect("tamper source");
    let mismatch = engine
        .resume_job(&job_id, &cancel, None)
        .expect_err("must detect source change");
    assert_eq!(mismatch.code, PipelineErrorCode::SourceMismatch);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn failed_typesetting_triggers_cleaning_rollback_and_partial_success_status() {
    let root = make_temp_root("rollback");
    let input = root.join("page.png");
    let output = root.join("final.png");
    create_synthetic_manga_image(&input, 560, 420);

    let exec = ControlledStageExecutor::new(root.clone());
    exec.force_overflow_region_2.store(true, Ordering::SeqCst);
    let engine = build_test_engine(&root, Arc::clone(&exec) as Arc<dyn StageExecutor>);

    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Balanced);
    cfg.source_language = OcrLanguage::English;
    cfg.failure_policy = FailurePolicy::PreserveAndReview;
    // Set min_font_size_px = 20 so short "DİKKAT ET!" fits cleanly while the 130-char paragraph in det-0002 overflows & rolls back!
    cfg.typesetting.font_size_policy.min_font_size_px = 20.0;
    cfg.sync_downstream_engine_configs();

    let req = PipelineRequest {
        input_path: input,
        output_path: output,
        config: cfg,
    };
    let res = engine
        .run_new_job(&req, &CancellationToken::new(), None)
        .expect("partial completion");
    assert_eq!(res.status, JobStatus::PartiallyCompleted);
    assert_eq!(res.statistics.rendered_regions, 1);
    assert_eq!(res.statistics.rolled_back_regions, 1);
    let val = res.validation.expect("val");
    assert!(val.passed);
    assert_eq!(val.outside_allowed_changed_pixels, 0);
    assert_eq!(val.unrendered_cleaned_regions, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stage_cache_hit_miss_and_incremental_font_translation_ocr_edits() {
    let root = make_temp_root("cache_inc");
    let input = root.join("page.png");
    let out1 = root.join("out1.png");
    let out2 = root.join("out2.png");
    create_synthetic_manga_image(&input, 560, 420);

    let exec = ControlledStageExecutor::new(root.clone());
    let engine = build_test_engine(&root, Arc::clone(&exec) as Arc<dyn StageExecutor>);

    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Balanced);
    cfg.source_language = OcrLanguage::English;
    cfg.cache_enabled = true;
    cfg.sync_downstream_engine_configs();

    let r1 = engine
        .run_new_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: out1,
                config: cfg.clone(),
            },
            &CancellationToken::new(),
            None,
        )
        .expect("cold run");
    assert_eq!(r1.status, JobStatus::Completed);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Typeset), 1);

    let r2 = engine
        .run_new_job(
            &PipelineRequest {
                input_path: input,
                output_path: out2,
                config: cfg.clone(),
            },
            &CancellationToken::new(),
            None,
        )
        .expect("warm cache run");
    assert_eq!(r2.status, JobStatus::Completed);
    assert_eq!(r2.statistics.stage_cache_hits, 6);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Segment), 1);
    assert_eq!(exec.count(PipelineStage::Recognize), 1);
    assert_eq!(exec.count(PipelineStage::Translate), 1);
    assert_eq!(exec.count(PipelineStage::Clean), 1);
    assert_eq!(exec.count(PipelineStage::Typeset), 1);

    let jid = JobId::parse(&r1.job_id).expect("jid");
    let mut cfg_font = cfg;
    cfg_font.typesetting.default_style.font_family = Some("Patrick Hand".to_owned());
    let font_plan = engine
        .update_job_config_and_invalidate(&jid, &cfg_font, None)
        .expect("update font");
    assert!(font_plan.preserved_stages.contains(&PipelineStage::Detect));
    assert!(
        font_plan
            .preserved_stages
            .contains(&PipelineStage::Translate)
    );
    assert!(
        font_plan
            .invalidated_stages
            .contains(&PipelineStage::Typeset)
    );

    let r_font = engine
        .resume_job(&jid, &CancellationToken::new(), None)
        .expect("resume after font edit");
    assert_eq!(r_font.status, JobStatus::Completed);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Segment), 1);
    assert_eq!(exec.count(PipelineStage::Recognize), 1);
    assert_eq!(exec.count(PipelineStage::Translate), 1);
    assert_eq!(exec.count(PipelineStage::Clean), 1);
    assert_eq!(exec.count(PipelineStage::Typeset), 2);

    let tr_plan = engine
        .apply_manual_translation_edit(&jid, "det-0001", "MANUEL TÜRKÇE ÇEVİRİ!")
        .expect("edit tr");
    assert!(tr_plan.preserved_stages.contains(&PipelineStage::Recognize));
    assert!(tr_plan.preserved_stages.contains(&PipelineStage::Translate));
    let r_tr = engine
        .resume_job(&jid, &CancellationToken::new(), None)
        .expect("resume after manual tr edit");
    assert_eq!(r_tr.status, JobStatus::Completed);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Recognize), 1);
    assert_eq!(
        exec.count(PipelineStage::Translate),
        1,
        "Manual translation must NOT be overwritten!"
    );
    assert_eq!(exec.count(PipelineStage::Clean), 2);
    assert_eq!(exec.count(PipelineStage::Typeset), 3);

    let ocr_plan = engine
        .apply_manual_ocr_edit(&jid, "det-0001", "CORRECTED OCR SOURCE")
        .expect("edit ocr");
    assert!(ocr_plan.preserved_stages.contains(&PipelineStage::Detect));
    assert!(
        ocr_plan
            .invalidated_stages
            .contains(&PipelineStage::Translate)
    );
    assert!(
        ocr_plan
            .context_affected_region_ids
            .contains(&"det-0002".to_owned())
    );
    let r_ocr = engine
        .resume_job(&jid, &CancellationToken::new(), None)
        .expect("resume after ocr edit");
    assert_eq!(r_ocr.status, JobStatus::Completed);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Recognize), 1);
    assert_eq!(exec.count(PipelineStage::Translate), 2);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cooperative_cancel_pause_events_eta_and_gui_background_worker() {
    let mut eta = EtaEstimator::new();
    assert!(!eta.estimate_remaining(Some(5)).available);
    eta.record_warm_unit_ms(100.0);
    assert!(!eta.estimate_remaining(Some(5)).available);
    eta.record_warm_unit_ms(200.0);
    let est = eta.estimate_remaining(Some(4));
    assert!(est.available);
    assert!((est.remaining_seconds.expect("sec") - 0.6).abs() < 0.01);

    let root = make_temp_root("cancel_pause");
    let input = root.join("page.png");
    let out_cancel = root.join("out_cancel.png");
    let out_pause = root.join("out_pause.png");
    let out_bg = root.join("out_bg.png");
    create_synthetic_manga_image(&input, 560, 420);

    let exec = ControlledStageExecutor::new(root.clone());
    let engine = build_test_engine(&root, Arc::clone(&exec) as Arc<dyn StageExecutor>);
    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Balanced);
    cfg.cache_enabled = false;
    cfg.source_language = OcrLanguage::English;
    cfg.sync_downstream_engine_configs();

    let pre_cancel = CancellationToken::new();
    pre_cancel.request_cancel();
    let r_can = engine
        .run_new_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: out_cancel,
                config: cfg.clone(),
            },
            &pre_cancel,
            None,
        )
        .expect("cancelled result");
    assert_eq!(r_can.status, JobStatus::Cancelled);
    assert_eq!(exec.count(PipelineStage::Detect), 0);

    let pause_tok = CancellationToken::new();
    exec.set_pause_after(PipelineStage::Detect, pause_tok.clone());
    let r_p = engine
        .run_new_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: out_pause,
                config: cfg.clone(),
            },
            &pause_tok,
            None,
        )
        .expect("paused result");
    assert_eq!(r_p.status, JobStatus::Paused);
    assert_eq!(exec.count(PipelineStage::Detect), 1);
    assert_eq!(exec.count(PipelineStage::Segment), 0);

    let jid = JobId::parse(&r_p.job_id).expect("jid");
    let r_resumed = engine
        .resume_job(&jid, &pause_tok, None)
        .expect("resumed from pause");
    assert_eq!(r_resumed.status, JobStatus::Completed);
    assert_eq!(
        exec.count(PipelineStage::Detect),
        1,
        "Detect reused after pause!"
    );

    let seen = Arc::new(AtomicUsize::new(0));
    let seen_cb = Arc::clone(&seen);
    let bus = Arc::new(EventBus::new(128).with_callback(move |_evt| {
        seen_cb.fetch_add(1, Ordering::SeqCst);
    }));
    let handle = engine
        .run_job_in_background(
            PipelineRequest {
                input_path: input,
                output_path: out_bg,
                config: cfg,
            },
            Arc::clone(&bus),
        )
        .expect("spawn bg worker");
    let bg_res = handle.join().expect("bg complete");
    assert_eq!(bg_res.status, JobStatus::Completed);
    assert!(seen.load(Ordering::SeqCst) >= 10);
    assert!(!bus.snapshot().is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn output_safety_forbids_source_overwrite_and_preserves_source_on_job_remove() {
    let root = make_temp_root("safety");
    let input = root.join("Türkçe_Sayfa_01.png");
    let out = root.join("Türkçe_Çıktı_01.png");
    create_synthetic_manga_image(&input, 560, 420);

    let exec = ControlledStageExecutor::new(root.clone());
    let engine = build_test_engine(&root, Arc::clone(&exec) as Arc<dyn StageExecutor>);
    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Balanced);
    cfg.source_language = OcrLanguage::English;
    cfg.sync_downstream_engine_configs();

    let same_err = engine
        .create_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: input.clone(),
                config: cfg.clone(),
            },
            None,
        )
        .expect_err("must forbid overwriting input");
    assert_eq!(same_err.code, PipelineErrorCode::InvalidInput);

    let res = engine
        .run_new_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: out.clone(),
                config: cfg.clone(),
            },
            &CancellationToken::new(),
            None,
        )
        .expect("unicode run");
    assert_eq!(res.status, JobStatus::Completed);
    assert!(out.is_file());

    let ow_err = engine
        .create_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: out,
                config: cfg,
            },
            None,
        )
        .expect_err("must refuse overwriting existing output");
    assert_eq!(ow_err.code, PipelineErrorCode::InvalidInput);

    let jid = JobId::parse(&res.job_id).expect("jid");
    let verify_rep = engine.verify_job(&jid).expect("verify job");
    assert!(verify_rep.passed);
    assert!(verify_rep.original_source_file_unchanged);

    engine.remove_job_artifacts(&jid).expect("remove job");
    assert!(
        input.is_file(),
        "removing job MUST NEVER delete original source file!"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn incomplete_generation_rollback_interrupted_clean_and_no_cache_bypass() {
    let root = make_temp_root("gen_rollback");
    let input = root.join("page.png");
    let out1 = root.join("final1.png");
    let out2 = root.join("final2.png");
    create_synthetic_manga_image(&input, 560, 420);

    let exec = ControlledStageExecutor::new(root.clone());
    let engine = build_test_engine(&root, Arc::clone(&exec) as Arc<dyn StageExecutor>);
    let mut cfg = PipelineConfig::for_preset(PipelinePreset::Balanced);
    cfg.source_language = OcrLanguage::English;
    cfg.cache_enabled = true;
    cfg.sync_downstream_engine_configs();

    // 1. Interrupt during Clean -> final output must NOT exist on disk until resume succeeds.
    exec.set_fail_once(PipelineStage::Clean, PipelineErrorCode::Interrupted);
    let (jid, _, _) = engine
        .create_job(
            &PipelineRequest {
                input_path: input.clone(),
                output_path: out1.clone(),
                config: cfg.clone(),
            },
            None,
        )
        .expect("create");
    let err = engine
        .resume_job(&jid, &CancellationToken::new(), None)
        .expect_err("interrupted at clean");
    assert_eq!(err.code, PipelineErrorCode::Interrupted);
    assert!(!out1.exists(), "partial run must not publish final output");

    // 2. Simulate crashed partial write of gen-0002 (no commit.json) in Detect -> loader must roll back to gen-0001!
    let job_dir = engine.job_dir(&jid);
    let incomplete_gen = stage_generation_dir(&job_dir, PipelineStage::Detect, 2);
    fs::create_dir_all(&incomplete_gen).expect("mk incomplete");
    fs::write(incomplete_gen.join("result.json"), b"{partial crash write").expect("write");

    let res = engine
        .resume_job(&jid, &CancellationToken::new(), None)
        .expect("resume recovers cleanly from incomplete gen-0002 and interrupted Clean");
    assert_eq!(res.status, JobStatus::Completed);
    assert!(out1.is_file());
    assert_eq!(
        exec.count(PipelineStage::Detect),
        1,
        "valid gen-0001 must be reused despite incomplete gen-0002"
    );

    // 3. `--no-cache` (`cache_enabled = false`) must bypass the populated cache and run all 6 AI stages freshly.
    let mut no_cache_cfg = cfg;
    no_cache_cfg.cache_enabled = false;
    let r_nocache = engine
        .run_new_job(
            &PipelineRequest {
                input_path: input,
                output_path: out2,
                config: no_cache_cfg,
            },
            &CancellationToken::new(),
            None,
        )
        .expect("no-cache run");
    assert_eq!(r_nocache.status, JobStatus::Completed);
    assert_eq!(r_nocache.statistics.stage_cache_hits, 0);
    assert_eq!(exec.count(PipelineStage::Detect), 2);
    assert_eq!(exec.count(PipelineStage::Typeset), 2);

    let _ = fs::remove_dir_all(&root);
}
