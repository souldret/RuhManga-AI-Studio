//! Lazy-loading multilingual OCR engine supporting Japanese Manga OCR (ViT encoder-decoder)
//! and Korean / Simplified Chinese / Traditional Chinese / English PP-OCRv5 (CTC), with
//! controlled language routing, multi-line extraction, quality control, retries, and debug exports.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use ruhmanga_detection::{
    DetectionClass, DetectionRegion, DetectionResult, compute_image_fingerprint,
};
use ruhmanga_image::{
    CropBoundsPolicy, FloatRect, ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind,
    OutputFormat, PixelFormat, PixelRect, PngCompression, RoundingPolicy, SaveOptions,
    decode_image_file, rasterize_float_rect, save_image_file,
};
use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{
    DEFAULT_CHINESE_OCR_MODEL_ID, DEFAULT_ENGLISH_OCR_MODEL_ID, DEFAULT_JAPANESE_OCR_MODEL_ID,
    DEFAULT_KOREAN_OCR_MODEL_ID, ModelRegistry, ModelStorage,
};
use ruhmanga_segmentation::{SegmentationResult, SerializedRect, SourceValidationPolicy};
use tracing::warn;

use crate::config::{OcrConfig, OcrFreeTextPolicy, OcrLanguage, TextOrientation};
use crate::error::{OcrError, OcrResultError};
use crate::lines::{
    enhance_contrast_for_retry, estimate_crop_ink_std, extract_text_lines,
    normalize_crop_polarity_for_ocr, rotate_90_ccw,
};
use crate::manga_ocr::MangaOcrSession;
use crate::normalization::{
    analyze_unicode_script, normalize_ocr_text, repair_latin_digit_confusables,
};
use crate::paddle_ocr::PaddleRecognizerSession;
use crate::quality::{evaluate_ocr_quality, prefer_candidate_b};
use crate::types::{
    DetectedScript, LoadedOcrModelSummary, OCR_SCHEMA_VERSION, OcrCandidateRecord,
    OcrConfidenceKind, OcrImageIdentity, OcrLanguageSummary, OcrLineRecord, OcrQualityReport,
    OcrRegionRecord, OcrRegionStatus, OcrResult, OcrReviewReason, OcrStatistics, OcrTimingMs,
    OcrUpstreamRef,
};

#[derive(Debug)]
enum LoadedBackend {
    MangaOcr(Box<MangaOcrSession>),
    Paddle(Box<PaddleRecognizerSession>),
}

impl LoadedBackend {
    fn summary(&self) -> LoadedOcrModelSummary {
        match self {
            Self::MangaOcr(s) => {
                let m = s.manifest();
                LoadedOcrModelSummary {
                    model_id: m.model_id.clone(),
                    revision: m.revision.clone(),
                    sha256: m.sha256.clone(),
                    vocabulary_sha256: s.vocabulary_sha256().map(ToOwned::to_owned),
                    architecture: m.architecture.clone(),
                    license: m.license.clone(),
                    effective_provider: s.effective_provider(),
                    fallback_reason: s.fallback_reason().map(ToOwned::to_owned),
                    kv_cache_used: false,
                }
            }
            Self::Paddle(s) => {
                let m = s.manifest();
                LoadedOcrModelSummary {
                    model_id: m.model_id.clone(),
                    revision: m.revision.clone(),
                    sha256: m.sha256.clone(),
                    vocabulary_sha256: s.vocabulary_sha256().map(ToOwned::to_owned),
                    architecture: m.architecture.clone(),
                    license: m.license.clone(),
                    effective_provider: s.effective_provider(),
                    fallback_reason: s.fallback_reason().map(ToOwned::to_owned),
                    kv_cache_used: false,
                }
            }
        }
    }
}

struct SingleRecognitionPass {
    model_id: String,
    model_revision: String,
    model_sha256: String,
    vocabulary_sha256: Option<String>,
    effective_language: OcrLanguage,
    orientation: TextOrientation,
    raw_text: String,
    normalized_text: String,
    has_line_boxes: bool,
    lines: Vec<OcrLineRecord>,
    confidence: Option<f32>,
    confidence_kind: OcrConfidenceKind,
    unknown_token_count: usize,
    truncated: bool,
    repetition_detected: bool,
    tokens_generated: usize,
}

/// Lazy-loading, session-reusing multilingual OCR engine.
///
/// Only loads the specific OCR model(s) required for the active language(s) and reuses
/// every loaded ONNX session across all lines, regions, and pages.
#[derive(Debug)]
pub struct OcrEngine {
    registry: ModelRegistry,
    storage: ModelStorage,
    runtime_config: RuntimeConfig,
    config: OcrConfig,
    backends: HashMap<String, LoadedBackend>,
    last_auto_language: Option<OcrLanguage>,
}

impl OcrEngine {
    /// Creates a lazy OCR engine (no heavy OCR models loaded until first recognition call).
    pub fn new(
        registry: ModelRegistry,
        storage: ModelStorage,
        runtime_config: RuntimeConfig,
        config: OcrConfig,
    ) -> OcrResultError<Self> {
        config.validate()?;
        Ok(Self {
            registry,
            storage,
            runtime_config,
            config,
            backends: HashMap::new(),
            last_auto_language: None,
        })
    }

    /// Returns metadata for all OCR models currently loaded in this engine.
    #[must_use]
    pub fn loaded_models(&self) -> Vec<LoadedOcrModelSummary> {
        let mut list: Vec<LoadedOcrModelSummary> =
            self.backends.values().map(LoadedBackend::summary).collect();
        list.sort_by(|a, b| a.model_id.cmp(&b.model_id));
        list
    }

    /// Eagerly verifies and loads the model for `model_id` (or returns cached session).
    pub fn ensure_model_loaded(&mut self, model_id: &str) -> OcrResultError<f64> {
        if self.backends.contains_key(model_id) {
            return Ok(0.0);
        }
        let manifest = self.registry.get(model_id)?.clone();
        let is_manga_ocr = manifest
            .files
            .iter()
            .any(|f| f.filename == "decoder_model.onnx");

        let backend = if is_manga_ocr {
            let sess = MangaOcrSession::load(
                &manifest,
                &self.storage,
                &self.runtime_config,
                self.config.device,
                self.config.cuda_device_id,
            )?;
            LoadedBackend::MangaOcr(Box::new(sess))
        } else {
            let sess = PaddleRecognizerSession::load(
                &manifest,
                &self.storage,
                &self.runtime_config,
                self.config.device,
                self.config.cuda_device_id,
            )?;
            LoadedBackend::Paddle(Box::new(sess))
        };

        let load_ms = match &backend {
            LoadedBackend::MangaOcr(s) => s.load_duration().as_secs_f64() * 1000.0,
            LoadedBackend::Paddle(s) => s.load_duration().as_secs_f64() * 1000.0,
        };
        self.backends.insert(model_id.to_owned(), backend);
        Ok(load_ms)
    }

    /// Recognizes a single standalone crop image (manual crop / CLI `ocr recognize`).
    pub fn recognize_single_crop(
        &mut self,
        crop: &ImageBuffer,
        limits: &ImageLimits,
    ) -> OcrResultError<OcrRegionRecord> {
        let cfg = self.config.clone();
        let mut timing = OcrTimingMs::default();
        let mut stats = OcrStatistics::default();
        let full_rect = crop.size().full_rect();
        let det = DetectionRegion {
            id: "crop-0001".to_owned(),
            class: DetectionClass::TextInBubble,
            raw_class_id: 1,
            confidence: 1.0,
            bbox: ruhmanga_detection::DetectionBBox::new(
                0.0,
                0.0,
                f64::from(crop.width()),
                f64::from(crop.height()),
            )?,
            source_tile_id: None,
            model_id: "manual-crop".to_owned(),
            model_revision: "manual".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: Some(0),
            review_required: false,
            review_reasons: Vec::new(),
        };

        let rec = self.process_single_region(
            crop,
            full_rect,
            &det,
            None,
            None,
            0,
            &cfg,
            limits,
            &mut timing,
            &mut stats,
        );
        Ok(rec)
    }

    /// Runs page-level OCR using Task 004 `DetectionResult` and optional Task 005
    /// `SegmentationResult` (+ optional `seg_dir` to load region-local masks on demand).
    ///
    /// Original `image` is strictly borrowed read-only and never modified.
    pub fn recognize_page(
        &mut self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        segmentation: Option<(&SegmentationResult, Option<&Path>)>,
        limits: &ImageLimits,
    ) -> OcrResultError<OcrResult> {
        let cfg = self.config.clone();
        self.recognize_page_with_config(image, detections, segmentation, limits, &cfg)
    }

    /// Runs page-level OCR with an explicit config override while reusing loaded sessions.
    pub fn recognize_page_with_config(
        &mut self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        segmentation: Option<(&SegmentationResult, Option<&Path>)>,
        limits: &ImageLimits,
        cfg: &OcrConfig,
    ) -> OcrResultError<OcrResult> {
        cfg.validate()?;
        let total_start = Instant::now();

        let img_size = image.size();
        let actual_fp = compute_image_fingerprint(image);
        let det_fp_verified =
            validate_detection_source(img_size, &actual_fp, detections, cfg.source_validation)?;

        // Map detection ID -> optional segmentation region record (for mask-assisted line extraction).
        let mut seg_lookup: HashMap<
            &str,
            (
                &ruhmanga_segmentation::SegmentationRegionRecord,
                Option<&Path>,
            ),
        > = HashMap::new();
        if let Some((seg_res, seg_dir)) = segmentation {
            if seg_res.image.width != img_size.width() || seg_res.image.height != img_size.height()
            {
                return Err(OcrError::SourceImageMismatch {
                    detail: format!(
                        "segmentation result ({}x{}) does not match image ({}x{})",
                        seg_res.image.width,
                        seg_res.image.height,
                        img_size.width(),
                        img_size.height()
                    ),
                });
            }
            for sr in &seg_res.regions {
                seg_lookup.insert(sr.source_detection_id.as_str(), (sr, seg_dir));
            }
        }

        let has_explicit_text_regions = detections
            .regions
            .iter()
            .any(|r| r.class != DetectionClass::Bubble);

        // Sort regions deterministically preserving Task 004 reading order when present.
        let mut ordered_indices: Vec<usize> = (0..detections.regions.len()).collect();
        ordered_indices.sort_by(|&ia, &ib| {
            let a = &detections.regions[ia];
            let b = &detections.regions[ib];
            match (a.reading_order_index, b.reading_order_index) {
                (Some(oa), Some(ob)) => oa.cmp(&ob).then_with(|| a.id.cmp(&b.id)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.id.cmp(&b.id),
            }
        });

        let mut stats = OcrStatistics {
            total_input_regions: detections.regions.len(),
            ..OcrStatistics::default()
        };
        let mut timing = OcrTimingMs::default();
        let mut records = Vec::with_capacity(detections.regions.len());

        let mut ocr_counter = 0usize;
        for &idx in &ordered_indices {
            let det = &detections.regions[idx];

            // Policy: Do not recognize whole Bubble containers when explicit text regions exist.
            if det.class == DetectionClass::Bubble && has_explicit_text_regions {
                stats.skipped_regions += 1;
                records.push(build_skipped_record(
                    det,
                    cfg.language,
                    "bubble container skipped because explicit text regions exist on page",
                ));
                continue;
            }

            if det.class == DetectionClass::FreeText
                && cfg.free_text_policy == OcrFreeTextPolicy::Skip
            {
                stats.skipped_regions += 1;
                records.push(build_skipped_record(
                    det,
                    cfg.language,
                    "free_text skipped per OcrFreeTextPolicy::Skip",
                ));
                continue;
            }

            ocr_counter += 1;
            let t_crop = Instant::now();
            let crop_rect = match compute_ocr_crop_rect(det, img_size, cfg) {
                Ok(r) => r,
                Err(err) => {
                    stats.failed_regions += 1;
                    records.push(build_failed_record(
                        ocr_counter,
                        det,
                        cfg.language,
                        err.to_string(),
                    ));
                    continue;
                }
            };
            let crop_buf = match image.crop(crop_rect, CropBoundsPolicy::Strict) {
                Ok(b) => b,
                Err(err) => {
                    stats.failed_regions += 1;
                    records.push(build_failed_record(
                        ocr_counter,
                        det,
                        cfg.language,
                        err.to_string(),
                    ));
                    continue;
                }
            };
            timing.crop_extraction_ms += t_crop.elapsed().as_secs_f64() * 1000.0;

            // Load optional region-local segmentation mask on demand and project it via exact
            // full-image pixel intersection onto `crop_rect` (handles differing crop margins).
            let (seg_id, seg_mask_opt) =
                if let Some(&(sr, seg_dir)) = seg_lookup.get(det.id.as_str()) {
                    let loaded_mask = if let (Some(dir), Some(mref), Some(seg_rect)) =
                        (seg_dir, &sr.mask, sr.expanded_crop_rect.as_ref())
                    {
                        let mp = dir.join(&mref.path);
                        decode_image_file(&mp, limits).ok().and_then(|dec| {
                            if dec.buffer.format() != PixelFormat::Grayscale8 {
                                return None;
                            }
                            project_segmentation_mask(&dec.buffer, seg_rect, crop_rect)
                        })
                    } else {
                        None
                    };
                    (Some(sr.region_id.clone()), loaded_mask)
                } else {
                    (None, None)
                };

            let rec = self.process_single_region(
                &crop_buf,
                crop_rect,
                det,
                seg_id,
                seg_mask_opt.as_ref(),
                ocr_counter,
                cfg,
                limits,
                &mut timing,
                &mut stats,
            );
            records.push(rec);
        }

        // Write optional debug artifacts (crops, line overlay, reading-order overlay, UTF-8 text report).
        if let Some(dbg_dir) = &cfg.debug_dir {
            write_ocr_debug_artifacts(image, &records, dbg_dir, cfg.overwrite, limits)?;
        }

        timing.total_ms = total_start.elapsed().as_secs_f64() * 1000.0;

        let effective_page_lang = resolve_effective_page_language(cfg, &records);

        let result = OcrResult {
            schema_version: OCR_SCHEMA_VERSION,
            image: OcrImageIdentity {
                width: img_size.width(),
                height: img_size.height(),
                pixel_format: format!("{:?}", image.format()).to_ascii_lowercase(),
                image_fingerprint_sha256: actual_fp,
                detection_fingerprint_verified: det_fp_verified,
            },
            upstream: OcrUpstreamRef {
                detection_schema_version: detections.schema_version,
                detector_model_id: detections.model.id.clone(),
                detector_model_revision: detections.model.revision.clone(),
                segmentation_used: segmentation.is_some(),
                segmentation_model_id: segmentation.map(|(s, _)| s.model.id.clone()),
            },
            language: OcrLanguageSummary {
                requested: cfg.language,
                effective: effective_page_lang,
                series_hint: cfg.series_language_hint,
                page_hint: cfg.page_language_hint,
            },
            preset: cfg.preset,
            models_used: self.loaded_models(),
            statistics: stats,
            timing_ms: timing,
            regions: records,
        };

        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn process_single_region(
        &mut self,
        crop_buf: &ImageBuffer,
        crop_rect: PixelRect,
        det: &DetectionRegion,
        seg_id: Option<String>,
        seg_mask: Option<&MaskBuffer>,
        ocr_counter: usize,
        cfg: &OcrConfig,
        limits: &ImageLimits,
        timing: &mut OcrTimingMs,
        stats: &mut OcrStatistics,
    ) -> OcrRegionRecord {
        let reg_start = Instant::now();
        let ocr_id = format!("ocr-{ocr_counter:04}");
        let crop_ser = SerializedRect {
            x0: crop_rect.x0(),
            y0: crop_rect.y0(),
            x1: crop_rect.x1(),
            y1: crop_rect.y1(),
        };

        // Guard against text-free/blank crops BEFORE running autoregressive decoders!
        let ink_std = estimate_crop_ink_std(crop_buf);
        let blank_crop = ink_std < cfg.quality.min_crop_ink_std;
        if blank_crop {
            stats.recognized_regions += 1;
            stats.empty_recognitions += 1;
            stats.review_required_regions += 1;
            let q = evaluate_ocr_quality(
                "",
                cfg.language,
                None,
                OcrConfidenceKind::Unavailable,
                0,
                false,
                false,
                true,
                false,
                false,
                0,
                &cfg.quality,
            );
            return OcrRegionRecord {
                ocr_region_id: ocr_id,
                source_detection_id: det.id.clone(),
                source_segmentation_id: seg_id,
                parent_bubble_id: det.parent_bubble_id.clone(),
                source_class: det.class,
                status: OcrRegionStatus::Recognized,
                original_bbox: det.bbox,
                crop_rect: Some(crop_ser),
                requested_language: cfg.language,
                effective_language: cfg.language,
                detected_script: DetectedScript::Unknown,
                orientation: TextOrientation::Unknown,
                raw_text: String::new(),
                normalized_text: String::new(),
                has_line_boxes: false,
                lines: Vec::new(),
                model_id: "blank-guard".to_owned(),
                model_revision: "n/a".to_owned(),
                model_sha256: String::new(),
                vocabulary_sha256: None,
                confidence: None,
                confidence_kind: OcrConfidenceKind::Unavailable,
                candidates: Vec::new(),
                quality: q,
                reading_order_index: det.reading_order_index,
                processing_ms: reg_start.elapsed().as_secs_f64() * 1000.0,
                error: None,
                skip_reason: None,
            };
        }

        // Resolve target language & model ID (explicit selection always takes priority!).
        let (primary_lang, ambiguous_lang_initial) = self.resolve_initial_language(cfg);
        let primary_model_id = match self.select_model_id(primary_lang, cfg) {
            Ok(id) => id,
            Err(err) => {
                stats.failed_regions += 1;
                return build_failed_record(ocr_counter, det, cfg.language, err.to_string());
            }
        };

        let mut candidates = Vec::new();
        let mut ambiguous_lang = ambiguous_lang_initial;

        // Primary recognition pass
        let primary_pass = match self.run_recognition_pass(
            crop_buf,
            crop_rect,
            seg_mask,
            &primary_model_id,
            primary_lang,
            cfg,
            limits,
            timing,
        ) {
            Ok(p) => p,
            Err(err) => {
                warn!(region_id = %det.id, error = %err, "OCR recognition pass failed");
                stats.failed_regions += 1;
                return build_failed_record(ocr_counter, det, cfg.language, err.to_string());
            }
        };

        let mut best_pass = primary_pass;
        let mut best_quality = evaluate_ocr_quality(
            &best_pass.normalized_text,
            best_pass.effective_language,
            best_pass.confidence,
            best_pass.confidence_kind,
            best_pass.unknown_token_count,
            best_pass.truncated,
            best_pass.repetition_detected,
            false,
            ambiguous_lang,
            best_pass.orientation == TextOrientation::Unknown,
            0,
            &cfg.quality,
        );
        candidates.push(pass_to_candidate(&best_pass, "primary", &best_quality));

        // Auto language routing refinement when no explicit language or hint was set:
        // Probe script AFTER primary recognition (never from raw pixels!) and route if needed.
        let mut retry_attempts = 0usize;
        if cfg.language == OcrLanguage::Auto
            && cfg.series_language_hint.is_none()
            && cfg.page_language_hint.is_none()
            && self.last_auto_language.is_none()
        {
            let script = best_quality.detected_script;
            match script {
                DetectedScript::JapaneseKanaHan => {
                    // Kana detected by multilingual Chinese/Japanese probe -> route to specialist Manga OCR!
                    if primary_model_id != DEFAULT_JAPANESE_OCR_MODEL_ID
                        && let Ok(ja_pass) = self.run_recognition_pass(
                            crop_buf,
                            crop_rect,
                            seg_mask,
                            DEFAULT_JAPANESE_OCR_MODEL_ID,
                            OcrLanguage::Japanese,
                            cfg,
                            limits,
                            timing,
                        )
                    {
                        retry_attempts += 1;
                        stats.retries_executed += 1;
                        let ja_q = evaluate_ocr_quality(
                            &ja_pass.normalized_text,
                            OcrLanguage::Japanese,
                            ja_pass.confidence,
                            ja_pass.confidence_kind,
                            ja_pass.unknown_token_count,
                            ja_pass.truncated,
                            ja_pass.repetition_detected,
                            false,
                            false,
                            false,
                            retry_attempts,
                            &cfg.quality,
                        );
                        candidates.push(pass_to_candidate(&ja_pass, "auto_route_japanese", &ja_q));
                        best_pass = ja_pass;
                        best_quality = ja_q;
                        ambiguous_lang = false;
                        self.last_auto_language = Some(OcrLanguage::Japanese);
                    }
                }
                DetectedScript::Latin => {
                    // Pure Latin -> if Korean model isn't needed, route to specialist English model
                    if primary_model_id != DEFAULT_ENGLISH_OCR_MODEL_ID
                        && let Ok(en_pass) = self.run_recognition_pass(
                            crop_buf,
                            crop_rect,
                            seg_mask,
                            DEFAULT_ENGLISH_OCR_MODEL_ID,
                            OcrLanguage::English,
                            cfg,
                            limits,
                            timing,
                        )
                    {
                        retry_attempts += 1;
                        stats.retries_executed += 1;
                        let en_q = evaluate_ocr_quality(
                            &en_pass.normalized_text,
                            OcrLanguage::English,
                            en_pass.confidence,
                            en_pass.confidence_kind,
                            en_pass.unknown_token_count,
                            en_pass.truncated,
                            en_pass.repetition_detected,
                            false,
                            false,
                            false,
                            retry_attempts,
                            &cfg.quality,
                        );
                        let c_best = pass_to_candidate(&best_pass, "primary", &best_quality);
                        let c_en = pass_to_candidate(&en_pass, "auto_route_english", &en_q);
                        candidates.push(c_en.clone());
                        if prefer_candidate_b(&c_best, &c_en) {
                            best_pass = en_pass;
                            best_quality = en_q;
                        }
                        ambiguous_lang = false;
                        self.last_auto_language = Some(OcrLanguage::English);
                    } else {
                        best_pass.effective_language = OcrLanguage::English;
                        ambiguous_lang = false;
                        self.last_auto_language = Some(OcrLanguage::English);
                    }
                }
                DetectedScript::HanOnly => {
                    // Han characters alone cannot distinguish Japanese vs Chinese reliably!
                    ambiguous_lang = true;
                    best_quality
                        .review_reasons
                        .push(OcrReviewReason::AmbiguousLanguage);
                    best_quality.review_reasons.sort();
                    best_quality.review_reasons.dedup();
                    best_quality.requires_review = true;
                }
                DetectedScript::Unknown
                | DetectedScript::NumericPunctuationOnly
                | DetectedScript::Mixed => {
                    // Try Korean candidate if primary Chinese probe gave low confidence or empty
                    if best_quality.requires_review
                        && primary_model_id != DEFAULT_KOREAN_OCR_MODEL_ID
                        && let Ok(ko_pass) = self.run_recognition_pass(
                            crop_buf,
                            crop_rect,
                            seg_mask,
                            DEFAULT_KOREAN_OCR_MODEL_ID,
                            OcrLanguage::Korean,
                            cfg,
                            limits,
                            timing,
                        )
                    {
                        retry_attempts += 1;
                        stats.retries_executed += 1;
                        let ko_q = evaluate_ocr_quality(
                            &ko_pass.normalized_text,
                            OcrLanguage::Korean,
                            ko_pass.confidence,
                            ko_pass.confidence_kind,
                            ko_pass.unknown_token_count,
                            ko_pass.truncated,
                            ko_pass.repetition_detected,
                            false,
                            false,
                            false,
                            retry_attempts,
                            &cfg.quality,
                        );
                        let c_best = pass_to_candidate(&best_pass, "primary", &best_quality);
                        let c_ko = pass_to_candidate(&ko_pass, "auto_route_korean", &ko_q);
                        candidates.push(c_ko.clone());
                        if ko_q.detected_script == DetectedScript::Hangul
                            || prefer_candidate_b(&c_best, &c_ko)
                        {
                            best_pass = ko_pass;
                            best_quality = ko_q;
                            ambiguous_lang = false;
                            self.last_auto_language = Some(OcrLanguage::Korean);
                        }
                    }
                }
                DetectedScript::Hangul => {
                    ambiguous_lang = false;
                    self.last_auto_language = Some(OcrLanguage::Korean);
                }
            }
        }

        // Controlled preprocessing retry if quality is suspicious and retry budget remains.
        let retry_budget = cfg.effective_retry_budget();
        if best_quality.requires_review && retry_attempts < retry_budget {
            let t_retry = Instant::now();
            if let Ok(enhanced) = enhance_contrast_for_retry(crop_buf)
                && let Ok(alt_pass) = self.run_recognition_pass(
                    &enhanced,
                    crop_rect,
                    seg_mask,
                    &best_pass.model_id,
                    best_pass.effective_language,
                    cfg,
                    limits,
                    timing,
                )
            {
                retry_attempts += 1;
                stats.retries_executed += 1;
                let alt_q = evaluate_ocr_quality(
                    &alt_pass.normalized_text,
                    alt_pass.effective_language,
                    alt_pass.confidence,
                    alt_pass.confidence_kind,
                    alt_pass.unknown_token_count,
                    alt_pass.truncated,
                    alt_pass.repetition_detected,
                    false,
                    ambiguous_lang,
                    alt_pass.orientation == TextOrientation::Unknown,
                    retry_attempts,
                    &cfg.quality,
                );
                let c_best = pass_to_candidate(&best_pass, "current_best", &best_quality);
                let c_alt = pass_to_candidate(&alt_pass, "contrast_retry", &alt_q);
                candidates.push(c_alt.clone());
                if prefer_candidate_b(&c_best, &c_alt) {
                    best_pass = alt_pass;
                    best_quality = alt_q;
                }
            }
            timing.retry_ms += t_retry.elapsed().as_secs_f64() * 1000.0;
        }

        // Incomplete line recognition check: if >= 2 lines were extracted and any line remained
        // empty after per-line retry, flag for review so partial recognition is never silently passed.
        if best_pass.has_line_boxes && best_pass.lines.len() >= 2 {
            let empty_lines = best_pass
                .lines
                .iter()
                .filter(|l| l.normalized_text.trim().is_empty())
                .count();
            if empty_lines > 0 {
                best_quality
                    .review_reasons
                    .push(OcrReviewReason::LowConfidence);
                best_quality.review_reasons.sort();
                best_quality.review_reasons.dedup();
                best_quality.requires_review = true;
            }
        }

        best_quality.retry_attempts = retry_attempts;

        stats.recognized_regions += 1;
        stats.total_lines_recognized += best_pass.lines.len();
        stats.total_tokens_generated += best_pass.tokens_generated;
        if best_pass.normalized_text.is_empty() {
            stats.empty_recognitions += 1;
        }
        if best_quality.requires_review {
            stats.review_required_regions += 1;
        }

        OcrRegionRecord {
            ocr_region_id: ocr_id,
            source_detection_id: det.id.clone(),
            source_segmentation_id: seg_id,
            parent_bubble_id: det.parent_bubble_id.clone(),
            source_class: det.class,
            status: OcrRegionStatus::Recognized,
            original_bbox: det.bbox,
            crop_rect: Some(crop_ser),
            requested_language: cfg.language,
            effective_language: best_pass.effective_language,
            detected_script: best_quality.detected_script,
            orientation: best_pass.orientation,
            raw_text: best_pass.raw_text,
            normalized_text: best_pass.normalized_text,
            has_line_boxes: best_pass.has_line_boxes,
            lines: best_pass.lines,
            model_id: best_pass.model_id,
            model_revision: best_pass.model_revision,
            model_sha256: best_pass.model_sha256,
            vocabulary_sha256: best_pass.vocabulary_sha256,
            confidence: best_pass.confidence,
            confidence_kind: best_pass.confidence_kind,
            candidates,
            quality: best_quality,
            reading_order_index: det.reading_order_index,
            processing_ms: reg_start.elapsed().as_secs_f64() * 1000.0,
            error: None,
            skip_reason: None,
        }
    }

    fn resolve_initial_language(&self, cfg: &OcrConfig) -> (OcrLanguage, bool) {
        if cfg.language != OcrLanguage::Auto {
            return (cfg.language, false);
        }
        if let Some(hint) = cfg.page_language_hint
            && hint != OcrLanguage::Auto
        {
            return (hint, false);
        }
        if let Some(hint) = cfg.series_language_hint
            && hint != OcrLanguage::Auto
        {
            return (hint, false);
        }
        if let Some(prev) = self.last_auto_language {
            return (prev, false);
        }
        // Unhinted Auto starts with multilingual PP-OCRv5 Chinese/Japanese/English probe,
        // then routes to Manga OCR / Korean / English based on observed script!
        (OcrLanguage::ChineseSimplified, true)
    }

    fn select_model_id(&self, lang: OcrLanguage, cfg: &OcrConfig) -> OcrResultError<String> {
        if let Some(over) = &cfg.model_id_override {
            return Ok(over.clone());
        }
        match lang.default_model_id() {
            Some(id) => Ok(id.to_owned()),
            None => Ok(DEFAULT_CHINESE_OCR_MODEL_ID.to_owned()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_recognition_pass(
        &mut self,
        crop_buf: &ImageBuffer,
        crop_rect: PixelRect,
        seg_mask: Option<&MaskBuffer>,
        model_id: &str,
        effective_lang: OcrLanguage,
        cfg: &OcrConfig,
        limits: &ImageLimits,
        timing: &mut OcrTimingMs,
    ) -> OcrResultError<SingleRecognitionPass> {
        timing.model_load_ms += self.ensure_model_loaded(model_id)?;

        let backend =
            self.backends
                .get_mut(model_id)
                .ok_or_else(|| OcrError::InvalidModelContract {
                    detail: format!("OCR backend `{model_id}` failed to register after load"),
                })?;

        match backend {
            LoadedBackend::MangaOcr(manga) => {
                // Manga OCR reads both vertical & horizontal multi-column Japanese blocks natively!
                // Never rotate Japanese vertical text unnecessarily; never fabricate line boxes!
                let out = manga.recognize_crop(
                    crop_buf,
                    cfg.max_manga_ocr_tokens,
                    cfg.apply_nfkc,
                    limits,
                )?;
                timing.preprocessing_ms += out.preprocess_duration.as_secs_f64() * 1000.0;
                timing.encoder_ms += out.encoder_duration.as_secs_f64() * 1000.0;
                timing.decoder_ms += out.decoder_duration.as_secs_f64() * 1000.0;
                timing.decoding_ms += out.decode_text_duration.as_secs_f64() * 1000.0;

                let orient = match cfg.orientation {
                    TextOrientation::Auto => {
                        if crop_buf.height() > crop_buf.width().saturating_mul(2) {
                            TextOrientation::Vertical
                        } else {
                            TextOrientation::Horizontal
                        }
                    }
                    other => other,
                };
                let m = manga.manifest();
                Ok(SingleRecognitionPass {
                    model_id: m.model_id.clone(),
                    model_revision: m.revision.clone(),
                    model_sha256: m.sha256.clone(),
                    vocabulary_sha256: manga.vocabulary_sha256().map(ToOwned::to_owned),
                    effective_language: effective_lang,
                    orientation: orient,
                    raw_text: out.raw_text,
                    normalized_text: out.normalized_text,
                    has_line_boxes: false,
                    lines: Vec::new(),
                    confidence: out.mean_token_probability,
                    confidence_kind: OcrConfidenceKind::AutoregressiveTokenMeanProbability,
                    unknown_token_count: out.unknown_token_count,
                    truncated: out.truncated,
                    repetition_detected: out.repetition_detected,
                    tokens_generated: out.token_ids.len(),
                })
            }
            LoadedBackend::Paddle(paddle) => {
                // Split multi-line bubbles into individual horizontal lines (or vertical columns).
                // English manga dialogue inside tall narrow bubbles is stacked horizontally —
                // never auto-classify English as vertical and rotate it 90 degrees CCW!
                let requested_orient =
                    if matches!(effective_lang, OcrLanguage::English | OcrLanguage::Korean)
                        && matches!(
                            cfg.orientation,
                            TextOrientation::Auto | TextOrientation::Unknown
                        )
                    {
                        TextOrientation::Horizontal
                    } else {
                        cfg.orientation
                    };
                // Region-local polarity normalization: invert white-on-black dark bubbles locally
                // so horizontal PaddleOCR reads dark-on-light glyphs accurately.
                let (ocr_crop_owned, _polarity_inverted) =
                    normalize_crop_polarity_for_ocr(crop_buf)?;
                let ocr_crop = &ocr_crop_owned;
                let t_line = Instant::now();
                let (extracted_lines, orient) =
                    extract_text_lines(ocr_crop, seg_mask, requested_orient)?;
                timing.line_extraction_ms += t_line.elapsed().as_secs_f64() * 1000.0;

                let mut line_records = Vec::with_capacity(extracted_lines.len());
                let mut raw_parts = Vec::with_capacity(extracted_lines.len());
                let mut norm_parts = Vec::with_capacity(extracted_lines.len());
                let mut conf_sum = 0.0_f64;
                let mut conf_count = 0usize;
                let mut total_tokens = 0usize;

                for (lidx, line) in extracted_lines.iter().enumerate() {
                    let sub_crop = ocr_crop.crop(line.local_rect, CropBoundsPolicy::Strict)?;
                    // For vertical columns fed to a horizontal PaddleOCR recognizer, recognize upright
                    // characters or rotate 90 CCW if aspect is extreme vertical Latin.
                    let (line_input, rot_deg) = if orient == TextOrientation::Vertical
                        && effective_lang == OcrLanguage::English
                    {
                        (rotate_90_ccw(&sub_crop)?, -90)
                    } else if orient == TextOrientation::Vertical
                        && matches!(
                            effective_lang,
                            OcrLanguage::ChineseSimplified | OcrLanguage::ChineseTraditional
                        )
                    {
                        // Vertical Chinese characters are upright; split into vertical column or
                        // recognize directly (flagging orientation honestly).
                        (sub_crop, 0)
                    } else {
                        (sub_crop, 0)
                    };

                    let mut out = paddle.recognize_line(&line_input, cfg.apply_nfkc, limits)?;
                    timing.preprocessing_ms += out.preprocess_duration.as_secs_f64() * 1000.0;
                    timing.ctc_recognition_ms += out.inference_duration.as_secs_f64() * 1000.0;
                    timing.decoding_ms += out.ctc_decode_duration.as_secs_f64() * 1000.0;

                    // Targeted per-line contrast retry if a single line came back empty or low-confidence
                    // without discarding already-successful sibling lines in the same bubble.
                    let line_needs_retry = out.decoded.normalized_text.trim().is_empty()
                        || out
                            .decoded
                            .mean_non_blank_probability
                            .is_some_and(|c| c < cfg.quality.min_ctc_confidence);
                    if line_needs_retry
                        && cfg.effective_retry_budget() > 0
                        && let Ok(enhanced_line) = enhance_contrast_for_retry(&line_input)
                        && let Ok(retry_out) =
                            paddle.recognize_line(&enhanced_line, cfg.apply_nfkc, limits)
                    {
                        timing.preprocessing_ms +=
                            retry_out.preprocess_duration.as_secs_f64() * 1000.0;
                        timing.ctc_recognition_ms +=
                            retry_out.inference_duration.as_secs_f64() * 1000.0;
                        timing.decoding_ms += retry_out.ctc_decode_duration.as_secs_f64() * 1000.0;

                        let orig_empty = out.decoded.normalized_text.trim().is_empty();
                        let retry_empty = retry_out.decoded.normalized_text.trim().is_empty();
                        let retry_better = (!retry_empty && orig_empty)
                            || (!retry_empty
                                && retry_out.decoded.mean_non_blank_probability.unwrap_or(0.0)
                                    > out.decoded.mean_non_blank_probability.unwrap_or(0.0) + 0.03);
                        if retry_better {
                            out = retry_out;
                        }
                    }

                    if let Some(c) = out.decoded.mean_non_blank_probability {
                        conf_sum += f64::from(c);
                        conf_count += 1;
                    }
                    total_tokens += out.decoded.decoded_token_ids.len();

                    if !out.decoded.raw_text.is_empty() {
                        raw_parts.push(out.decoded.raw_text.clone());
                    }
                    if !out.decoded.normalized_text.is_empty() {
                        norm_parts.push(out.decoded.normalized_text.clone());
                    }

                    let local_ser = SerializedRect {
                        x0: line.local_rect.x0(),
                        y0: line.local_rect.y0(),
                        x1: line.local_rect.x1(),
                        y1: line.local_rect.y1(),
                    };
                    let img_ser = SerializedRect {
                        x0: crop_rect.x0() + line.local_rect.x0(),
                        y0: crop_rect.y0() + line.local_rect.y0(),
                        x1: crop_rect.x0() + line.local_rect.x1(),
                        y1: crop_rect.y0() + line.local_rect.y1(),
                    };
                    line_records.push(OcrLineRecord {
                        line_index: lidx,
                        bbox_image: img_ser,
                        bbox_region_local: local_ser,
                        orientation: orient,
                        rotation_degrees: rot_deg,
                        raw_text: out.decoded.raw_text,
                        normalized_text: out.decoded.normalized_text,
                        confidence: out.decoded.mean_non_blank_probability,
                        confidence_kind: OcrConfidenceKind::CtcNonBlankMeanProbability,
                        token_count: out.decoded.decoded_token_ids.len(),
                    });
                }

                let raw_text = raw_parts.join("\n");
                let normalized_base = normalize_ocr_text(&norm_parts.join("\n"), cfg.apply_nfkc);
                let normalized_text = if effective_lang == OcrLanguage::English
                    || analyze_unicode_script(&normalized_base).classify() == DetectedScript::Latin
                {
                    repair_latin_digit_confusables(&normalized_base)
                } else {
                    normalized_base
                };
                let confidence = if conf_count > 0 {
                    Some((conf_sum / (conf_count as f64)) as f32)
                } else {
                    None
                };
                let m = paddle.manifest();
                Ok(SingleRecognitionPass {
                    model_id: m.model_id.clone(),
                    model_revision: m.revision.clone(),
                    model_sha256: m.sha256.clone(),
                    vocabulary_sha256: paddle.vocabulary_sha256().map(ToOwned::to_owned),
                    effective_language: effective_lang,
                    orientation: orient,
                    raw_text,
                    normalized_text,
                    has_line_boxes: true,
                    lines: line_records,
                    confidence,
                    confidence_kind: OcrConfidenceKind::CtcNonBlankMeanProbability,
                    unknown_token_count: 0,
                    truncated: false,
                    repetition_detected: false,
                    tokens_generated: total_tokens,
                })
            }
        }
    }
}

fn pass_to_candidate(
    pass: &SingleRecognitionPass,
    variant_label: &str,
    quality: &OcrQualityReport,
) -> OcrCandidateRecord {
    OcrCandidateRecord {
        model_id: pass.model_id.clone(),
        language: pass.effective_language,
        variant_label: variant_label.to_owned(),
        raw_text: pass.raw_text.clone(),
        normalized_text: pass.normalized_text.clone(),
        confidence: pass.confidence,
        confidence_kind: pass.confidence_kind,
        detected_script: quality.detected_script,
        review_reasons: quality.review_reasons.clone(),
    }
}

fn compute_ocr_crop_rect(
    det: &DetectionRegion,
    image_size: ImageSize,
    cfg: &OcrConfig,
) -> OcrResultError<PixelRect> {
    let b = det.bbox;
    let fr = FloatRect::from_edges(b.x1, b.y1, b.x2, b.y2)?;
    let tight = rasterize_float_rect(
        fr,
        RoundingPolicy::Outward,
        image_size,
        CropBoundsPolicy::Clamped,
    )?;
    let mx = ((f64::from(tight.width()) * cfg.crop_margin_ratio).round() as u32)
        .clamp(cfg.crop_min_margin_px, cfg.crop_max_margin_px);
    let my = ((f64::from(tight.height()) * cfg.crop_margin_ratio).round() as u32)
        .clamp(cfg.crop_min_margin_px, cfg.crop_max_margin_px);
    let rect = PixelRect::from_edges(
        tight.x0().saturating_sub(mx),
        tight.y0().saturating_sub(my),
        tight.x1().saturating_add(mx).min(image_size.width()),
        tight.y1().saturating_add(my).min(image_size.height()),
    )?;
    Ok(rect)
}

fn validate_detection_source(
    image_size: ImageSize,
    actual_fp: &str,
    detections: &DetectionResult,
    policy: SourceValidationPolicy,
) -> OcrResultError<bool> {
    if detections.image.width != image_size.width()
        || detections.image.height != image_size.height()
    {
        return Err(OcrError::SourceImageMismatch {
            detail: format!(
                "image is {}x{}, but detection JSON targets {}x{}",
                image_size.width(),
                image_size.height(),
                detections.image.width,
                detections.image.height
            ),
        });
    }
    match detections.image.source_fingerprint.as_deref() {
        Some(expected) => {
            if expected != actual_fp {
                return Err(OcrError::SourceImageMismatch {
                    detail: "image pixel fingerprint does not match detection JSON fingerprint"
                        .to_owned(),
                });
            }
            Ok(true)
        }
        None => match policy {
            SourceValidationPolicy::Strict => Err(OcrError::UnverifiedSourceImage {
                detail: format!(
                    "dimensions match ({}x{}) but legacy detection JSON has no source_fingerprint",
                    image_size.width(),
                    image_size.height()
                ),
            }),
            SourceValidationPolicy::AllowUnverifiedLegacy => Ok(false),
        },
    }
}

fn resolve_effective_page_language(cfg: &OcrConfig, records: &[OcrRegionRecord]) -> OcrLanguage {
    if cfg.language != OcrLanguage::Auto {
        return cfg.language;
    }
    let mut counts: HashMap<OcrLanguage, usize> = HashMap::new();
    for r in records {
        if r.status == OcrRegionStatus::Recognized && !r.normalized_text.is_empty() {
            *counts.entry(r.effective_language).or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|&(_, c)| c)
        .map(|(l, _)| l)
        .unwrap_or(OcrLanguage::Auto)
}

fn build_skipped_record(det: &DetectionRegion, lang: OcrLanguage, reason: &str) -> OcrRegionRecord {
    OcrRegionRecord {
        ocr_region_id: format!("skip-{}", det.id),
        source_detection_id: det.id.clone(),
        source_segmentation_id: None,
        parent_bubble_id: det.parent_bubble_id.clone(),
        source_class: det.class,
        status: OcrRegionStatus::Skipped,
        original_bbox: det.bbox,
        crop_rect: None,
        requested_language: lang,
        effective_language: lang,
        detected_script: DetectedScript::Unknown,
        orientation: TextOrientation::Unknown,
        raw_text: String::new(),
        normalized_text: String::new(),
        has_line_boxes: false,
        lines: Vec::new(),
        model_id: String::new(),
        model_revision: String::new(),
        model_sha256: String::new(),
        vocabulary_sha256: None,
        confidence: None,
        confidence_kind: OcrConfidenceKind::Unavailable,
        candidates: Vec::new(),
        quality: OcrQualityReport {
            detected_script: DetectedScript::Unknown,
            char_count: 0,
            unknown_token_count: 0,
            replacement_char_count: 0,
            truncated: false,
            repetition_detected: false,
            potential_hallucination: false,
            retry_attempts: 0,
            requires_review: false,
            review_reasons: Vec::new(),
        },
        reading_order_index: det.reading_order_index,
        processing_ms: 0.0,
        error: None,
        skip_reason: Some(reason.to_owned()),
    }
}

fn build_failed_record(
    counter: usize,
    det: &DetectionRegion,
    lang: OcrLanguage,
    error_msg: String,
) -> OcrRegionRecord {
    OcrRegionRecord {
        ocr_region_id: format!("ocr-{counter:04}"),
        source_detection_id: det.id.clone(),
        source_segmentation_id: None,
        parent_bubble_id: det.parent_bubble_id.clone(),
        source_class: det.class,
        status: OcrRegionStatus::Failed,
        original_bbox: det.bbox,
        crop_rect: None,
        requested_language: lang,
        effective_language: lang,
        detected_script: DetectedScript::Unknown,
        orientation: TextOrientation::Unknown,
        raw_text: String::new(),
        normalized_text: String::new(),
        has_line_boxes: false,
        lines: Vec::new(),
        model_id: String::new(),
        model_revision: String::new(),
        model_sha256: String::new(),
        vocabulary_sha256: None,
        confidence: None,
        confidence_kind: OcrConfidenceKind::Unavailable,
        candidates: Vec::new(),
        quality: OcrQualityReport {
            detected_script: DetectedScript::Unknown,
            char_count: 0,
            unknown_token_count: 0,
            replacement_char_count: 0,
            truncated: false,
            repetition_detected: false,
            potential_hallucination: false,
            retry_attempts: 0,
            requires_review: true,
            review_reasons: vec![OcrReviewReason::ModelInferenceFailed],
        },
        reading_order_index: det.reading_order_index,
        processing_ms: 0.0,
        error: Some(error_msg),
        skip_reason: None,
    }
}

/// Writes optional non-destructive OCR debug artifacts: region crops, line & reading-order
/// bounding-box overlays, and a clean UTF-8 text report (preserving all JA/KO/ZH/EN characters).
fn write_ocr_debug_artifacts(
    source: &ImageBuffer,
    records: &[OcrRegionRecord],
    debug_dir: &Path,
    overwrite: bool,
    limits: &ImageLimits,
) -> OcrResultError<()> {
    let crops_dir = debug_dir.join("crops");
    std::fs::create_dir_all(&crops_dir).map_err(|err| OcrError::io(&crops_dir, err))?;

    let png_opts = SaveOptions {
        format: OutputFormat::Png {
            compression: PngCompression::Fast,
        },
        overwrite,
        jpeg_alpha_background: [255, 255, 255],
        verify_after_save: true,
    };

    let mut overlay = match source.format() {
        PixelFormat::Rgb8 => source.clone(),
        PixelFormat::Rgba8 | PixelFormat::Grayscale8 => source.to_rgb8(Some([255, 255, 255]))?,
    };
    let mut report = String::new();
    let _ = writeln!(report, "RuhManga AI Studio — OCR UTF-8 Text Report");
    let _ = writeln!(report, "==========================================");

    for rec in records {
        if rec.status != OcrRegionStatus::Recognized {
            continue;
        }
        if let Some(cr) = rec.crop_rect
            && let Ok(pr) = PixelRect::from_edges(cr.x0, cr.y0, cr.x1, cr.y1)
        {
            if let Ok(crop_img) = source.crop(pr, CropBoundsPolicy::Strict) {
                let cp = crops_dir.join(format!(
                    "{}_{}.png",
                    rec.ocr_region_id, rec.source_detection_id
                ));
                let _ = save_image_file(&crop_img, &cp, None, &png_opts, limits);
            }
            let reg_color = if rec.quality.requires_review {
                [249u8, 115, 22] // orange for review
            } else {
                [34u8, 197, 94] // green for clean
            };
            draw_rect_outline(&mut overlay, cr, reg_color, 3);
            for line in &rec.lines {
                draw_rect_outline(&mut overlay, line.bbox_image, [59, 130, 246], 2);
            }
        }
        let _ = writeln!(
            report,
            "[order={:?}] {} (det={}, parent={:?}, lang={:?}, model={}, conf={:?}, review={})",
            rec.reading_order_index,
            rec.ocr_region_id,
            rec.source_detection_id,
            rec.parent_bubble_id,
            rec.effective_language,
            rec.model_id,
            rec.confidence,
            rec.quality.requires_review
        );
        let _ = writeln!(report, "  RAW : {}", rec.raw_text.replace('\n', " \\n "));
        let _ = writeln!(
            report,
            "  NORM: {}",
            rec.normalized_text.replace('\n', " \\n ")
        );
        if !rec.quality.review_reasons.is_empty() {
            let _ = writeln!(report, "  FLAGS: {:?}", rec.quality.review_reasons);
        }
        let _ = writeln!(report);
    }

    let overlay_path = debug_dir.join("ocr_lines_and_order_overlay.png");
    save_image_file(&overlay, &overlay_path, None, &png_opts, limits)?;

    let report_path = debug_dir.join("ocr_text_report.txt");
    std::fs::write(&report_path, report).map_err(|err| OcrError::io(&report_path, err))?;

    let _ = analyze_unicode_script("");
    Ok(())
}

fn draw_rect_outline(img: &mut ImageBuffer, rect: SerializedRect, color: [u8; 3], thickness: u32) {
    let w = img.width();
    let h = img.height();
    let bytes = img.as_bytes_mut();
    let x0 = rect.x0.min(w.saturating_sub(1));
    let y0 = rect.y0.min(h.saturating_sub(1));
    let x1 = rect.x1.min(w).max(x0.saturating_add(1));
    let y1 = rect.y1.min(h).max(y0.saturating_add(1));

    for t in 0..thickness {
        let top = (y0 + t).min(h - 1);
        let bot = y1.saturating_sub(1 + t).min(h - 1);
        for x in x0..x1 {
            let off_t = ((top as usize) * (w as usize) + (x as usize)) * 3;
            let off_b = ((bot as usize) * (w as usize) + (x as usize)) * 3;
            bytes[off_t..off_t + 3].copy_from_slice(&color);
            bytes[off_b..off_b + 3].copy_from_slice(&color);
        }
        let left = (x0 + t).min(w - 1);
        let right = x1.saturating_sub(1 + t).min(w - 1);
        for y in y0..y1 {
            let off_l = ((y as usize) * (w as usize) + (left as usize)) * 3;
            let off_r = ((y as usize) * (w as usize) + (right as usize)) * 3;
            bytes[off_l..off_l + 3].copy_from_slice(&color);
            bytes[off_r..off_r + 3].copy_from_slice(&color);
        }
    }
}

/// Projects a Task 005 region-local binary mask (spanning `seg_rect` in full-image coordinates)
/// onto OCR's `crop_rect` using exact pixel-coordinate intersection (zero resizing).
fn project_segmentation_mask(
    seg_img: &ImageBuffer,
    seg_rect: &SerializedRect,
    crop_rect: PixelRect,
) -> Option<MaskBuffer> {
    let seg_w = seg_rect.x1.saturating_sub(seg_rect.x0);
    let seg_h = seg_rect.y1.saturating_sub(seg_rect.y0);
    if seg_w != seg_img.width() || seg_h != seg_img.height() {
        return None;
    }

    let cw = crop_rect.width() as usize;
    let ch = crop_rect.height() as usize;
    let mut dst = vec![0u8; cw * ch];

    let ix0 = seg_rect.x0.max(crop_rect.x0());
    let iy0 = seg_rect.y0.max(crop_rect.y0());
    let ix1 = seg_rect.x1.min(crop_rect.x1());
    let iy1 = seg_rect.y1.min(crop_rect.y1());

    if ix1 <= ix0 || iy1 <= iy0 {
        return None;
    }

    let sbytes = seg_img.as_bytes();
    let sw = seg_img.width() as usize;
    for y in iy0..iy1 {
        let sy = (y - seg_rect.y0) as usize;
        let dy = (y - crop_rect.y0()) as usize;
        for x in ix0..ix1 {
            let sx = (x - seg_rect.x0) as usize;
            let dx = (x - crop_rect.x0()) as usize;
            if sbytes[sy * sw + sx] != 0 {
                dst[dy * cw + dx] = 255;
            }
        }
    }

    MaskBuffer::from_raw(crop_rect.size(), MaskKind::Binary, dst).ok()
}
