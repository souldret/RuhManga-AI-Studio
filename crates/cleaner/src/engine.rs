//! Adaptive `CleanerEngine` orchestrator:
//! - Lazy LaMa ONNX session loading (never loaded on solid-fill / classical-only pages!).
//! - Single-session reuse across all AI regions on a page or across sequential pages.
//! - Translation-aware dry-run `plan_page` + full `clean_page` with bounded retries & escalation.
//! - Explicit `clean_manual_mask` mode separated cleanly from automatic authorization.
//! - Real `run_self_test` verifying both model-free SolidFill and real LaMa ONNX dynamic inference.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ruhmanga_detection::{
    DetectionBBox, DetectionClass, DetectionResult, compute_image_fingerprint,
};
use ruhmanga_image::{
    CropBoundsPolicy, ImageBuffer, ImageLimits, MaskBuffer, MaskKind, OutputFormat, PixelFormat,
    PixelRect, PngCompression, SaveOptions, save_image_file,
};
use ruhmanga_models::{ModelRegistry, ModelStorage, bytes_to_lower_hex};
use ruhmanga_segmentation::{SegmentationResult, SerializedRect};
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::authorization::{build_page_authorization, count_nonzero_mask_pixels};
use crate::background_analysis::{
    analyze_region_background, build_crop_exclusion_mask, compute_context_crop,
    project_local_mask_to_crop,
};
use crate::classical::{classical_inpaint_region, gradient_reconstruct_region, solid_fill_region};
use crate::config::{CleanerConfig, CleaningMode, CleaningStrategy};
use crate::error::{CleanerError, CleanerResultError};
use crate::lama::{LamaInpainter, build_synthetic_lama_self_test_fixture};
use crate::patches::{compose_patch_into_canvas, save_patch_assets, verify_pixel_integrity};
use crate::quality::evaluate_region_cleaning_quality;
use crate::types::{
    BackgroundAnalysis, CLEANER_SCHEMA_VERSION, CleanerImageSummary, CleanerOutputAssets,
    CleanerResult, CleaningAuthorization, CleaningPatchMetadata, CleaningPlan, CleaningPlanEntry,
    CleaningQualityReport, CleaningRegionRecord, CleaningRegionStatus, CleaningRetryRecord,
    CleaningReviewReason, CleaningStatistics, CleaningTimingMs, OcrCleanerInput,
    TranslationCleanerInput,
};
use crate::visualization::{render_difference_map, render_review_overlay, render_strategy_overlay};

/// Output of `CleanerEngine::clean_page` carrying both the cleaned image buffer and structured JSON result.
#[derive(Debug, Clone)]
pub struct PageCleaningOutput {
    pub cleaned_image: ImageBuffer,
    pub effective_mask: MaskBuffer,
    pub authorized_mask: MaskBuffer,
    pub protected_mask: MaskBuffer,
    pub result: CleanerResult,
}

/// Summary of `ruhmanga cleaner self-test`.
#[derive(Debug, Clone)]
pub struct CleanerSelfTestReport {
    pub model_id: String,
    pub model_revision: String,
    pub requested_device: String,
    pub effective_provider: String,
    pub fallback_reason: Option<String>,
    pub solid_fill_outside_diff: u64,
    pub solid_fill_rgb: [u8; 3],
    pub lama_load_ms: f64,
    pub lama_inference_ms: f64,
    pub lama_outside_diff: u64,
    pub lama_changed_inside: u64,
    pub json_round_trip_ok: bool,
}

/// Adaptive manga/manhwa/webtoon cleaner engine with lazy reusable LaMa ONNX session.
pub struct CleanerEngine {
    config: CleanerConfig,
    registry: ModelRegistry,
    storage: ModelStorage,
    runtime_path: Option<PathBuf>,
    lama: Option<LamaInpainter>,
    cancel_flag: Arc<AtomicBool>,
}

impl std::fmt::Debug for CleanerEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CleanerEngine")
            .field("mode", &self.config.mode)
            .field("lama_loaded", &self.lama.is_some())
            .finish()
    }
}

impl CleanerEngine {
    /// Creates a new `CleanerEngine` without eagerly loading LaMa ONNX (true lazy initialization).
    pub fn new(
        config: CleanerConfig,
        registry: ModelRegistry,
        storage: ModelStorage,
        runtime_path: Option<PathBuf>,
    ) -> CleanerResultError<Self> {
        config.validate()?;
        Ok(Self {
            config,
            registry,
            storage,
            runtime_path,
            lama: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
        })
    }

    #[must_use]
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_flag)
    }

    #[must_use]
    pub fn is_lama_loaded(&self) -> bool {
        self.lama.is_some()
    }

    /// Lazily verifies & initializes the single reusable LaMa ONNX session on first AI demand.
    fn ensure_lama_loaded(&mut self) -> CleanerResultError<&mut LamaInpainter> {
        if self.lama.is_none() {
            let manifest = self.registry.get(&self.config.inpainting.model_id)?.clone();
            let loaded = LamaInpainter::load(
                &manifest,
                &self.storage,
                self.config.inpainting.clone(),
                self.runtime_path.as_deref(),
            )?;
            self.lama = Some(loaded);
        }
        self.lama
            .as_mut()
            .ok_or_else(|| CleanerError::InferenceFailed {
                detail: "LaMa session unavailable after initialization".to_owned(),
            })
    }

    /// Dry-run authorization & background strategy planning (ZERO image mutation, ZERO LaMa load).
    #[allow(clippy::too_many_arguments)]
    pub fn plan_page(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        segmentation: &SegmentationResult,
        segmentation_base_dir: Option<&Path>,
        ocr: &OcrCleanerInput,
        translation: &TranslationCleanerInput,
        in_memory_masks: Option<&HashMap<String, (PixelRect, MaskBuffer)>>,
    ) -> CleanerResultError<CleaningPlan> {
        let bundle = build_page_authorization(
            image,
            detections,
            segmentation,
            segmentation_base_dir,
            ocr,
            translation,
            &self.config,
            in_memory_masks,
        )?;

        let mut entries = Vec::with_capacity(bundle.items.len());
        let mut authorized_count = 0usize;
        let mut preserved_count = 0usize;
        let mut review_required_count = 0usize;
        let mut requires_lama_model = false;

        for item in &bundle.items {
            if !item.authorization.is_authorized() {
                if matches!(
                    item.authorization,
                    CleaningAuthorization::ReviewRequired | CleaningAuthorization::ProtectedRegion
                ) {
                    review_required_count += 1;
                } else {
                    preserved_count += 1;
                }
                entries.push(CleaningPlanEntry {
                    cleaning_id: item.cleaning_id.clone(),
                    source_detection_id: item.detection.id.clone(),
                    source_segmentation_id: item.segmentation.as_ref().map(|s| s.region_id.clone()),
                    source_ocr_id: item.ocr.as_ref().map(|o| o.ocr_region_id.clone()),
                    source_translation_id: item
                        .translation
                        .as_ref()
                        .map(|t| t.translation_id.clone()),
                    parent_bubble_id: item.detection.parent_bubble_id.clone(),
                    source_class: item.detection.class,
                    authorization: item.authorization,
                    authorization_reason: item.authorization_reason.clone(),
                    planned_strategy: CleaningStrategy::Preserve,
                    strategy_reason: item.authorization_reason.clone(),
                    background_analysis: None,
                });
                continue;
            }

            authorized_count += 1;
            let (mask_rect, local_mask) =
                item.local_mask
                    .as_ref()
                    .ok_or_else(|| CleanerError::InvalidUpstreamInput {
                        artifact: "segmentation_mask",
                        detail: "authorized item missing loaded local mask".to_owned(),
                    })?;
            let crop_rect = compute_context_crop(
                *mask_rect,
                image.size(),
                self.config.inpainting.base_context_padding,
            )?;
            let crop_img = image.crop(crop_rect, CropBoundsPolicy::Strict)?;
            let eff_crop = project_local_mask_to_crop(*mask_rect, local_mask, crop_rect)?;
            let all_text_crop = bundle
                .all_text_mask_page
                .crop(crop_rect, CropBoundsPolicy::Strict)?;
            let bubble_local = item
                .parent_bubble_bbox
                .and_then(|b| clip_rect_to_crop(b, crop_rect));

            let bg = analyze_region_background(
                &crop_img,
                &eff_crop,
                &all_text_crop,
                bubble_local,
                &self.config,
            )?;
            if bg.recommended_strategy == CleaningStrategy::LaMaAi {
                requires_lama_model = true;
            }
            if bg.recommended_strategy == CleaningStrategy::ManualReview {
                review_required_count += 1;
            }

            entries.push(CleaningPlanEntry {
                cleaning_id: item.cleaning_id.clone(),
                source_detection_id: item.detection.id.clone(),
                source_segmentation_id: item.segmentation.as_ref().map(|s| s.region_id.clone()),
                source_ocr_id: item.ocr.as_ref().map(|o| o.ocr_region_id.clone()),
                source_translation_id: item.translation.as_ref().map(|t| t.translation_id.clone()),
                parent_bubble_id: item.detection.parent_bubble_id.clone(),
                source_class: item.detection.class,
                authorization: item.authorization,
                authorization_reason: item.authorization_reason.clone(),
                planned_strategy: bg.recommended_strategy,
                strategy_reason: bg.reason.clone(),
                background_analysis: Some(bg),
            });
        }

        Ok(CleaningPlan {
            schema_version: CLEANER_SCHEMA_VERSION,
            source_image_width: image.width(),
            source_image_height: image.height(),
            source_image_fingerprint: bundle.source_fingerprint,
            authorized_count,
            preserved_count,
            review_required_count,
            requires_lama_model,
            entries,
        })
    }

    /// Executes full translation-aware adaptive cleaning on `image`, optionally saving outputs
    /// (cleaned PNG, masks, reversible region patches, debug overlays, `result.json`) into `output_dir`.
    #[allow(clippy::too_many_arguments)]
    pub fn clean_page(
        &mut self,
        image: &ImageBuffer,
        source_file_sha256: Option<String>,
        detections: &DetectionResult,
        segmentation: &SegmentationResult,
        segmentation_base_dir: Option<&Path>,
        ocr: &OcrCleanerInput,
        translation: &TranslationCleanerInput,
        output_dir: Option<&Path>,
        in_memory_masks: Option<&HashMap<String, (PixelRect, MaskBuffer)>>,
    ) -> CleanerResultError<PageCleaningOutput> {
        let total_started = Instant::now();
        let mut timing = CleaningTimingMs::default();
        let config_hash = compute_config_hash(&self.config);

        let t_auth = Instant::now();
        let bundle = build_page_authorization(
            image,
            detections,
            segmentation,
            segmentation_base_dir,
            ocr,
            translation,
            &self.config,
            in_memory_masks,
        )?;
        timing.authorization_ms = t_auth.elapsed().as_secs_f64() * 1000.0;

        let mut canvas = image.clone();
        let mut applied_effective_mask = MaskBuffer::zeros(image.size(), MaskKind::Binary)?;
        let mut regions = Vec::with_capacity(bundle.items.len());
        let mut stats = CleaningStatistics {
            total_regions: bundle.items.len(),
            ..CleaningStatistics::default()
        };

        for item in &bundle.items {
            if self.cancel_flag.load(Ordering::Relaxed) {
                return Err(CleanerError::Cancelled);
            }
            let reg_started = Instant::now();

            if !item.authorization.is_authorized() {
                stats.preserved_regions += 1;
                let rev_reason = match item.authorization {
                    CleaningAuthorization::ProtectedRegion => {
                        Some(CleaningReviewReason::ProtectedRegionConflict)
                    }
                    CleaningAuthorization::ReviewRequired => {
                        if item.detection.class == DetectionClass::FreeText {
                            Some(CleaningReviewReason::FreeTextPolicyReview)
                        } else {
                            Some(CleaningReviewReason::UpstreamReviewRequired)
                        }
                    }
                    _ => None,
                };
                let review_reasons: Vec<CleaningReviewReason> = rev_reason.into_iter().collect();
                let requires_review = !review_reasons.is_empty();
                regions.push(CleaningRegionRecord {
                    cleaning_id: item.cleaning_id.clone(),
                    source_detection_id: item.detection.id.clone(),
                    source_segmentation_id: item.segmentation.as_ref().map(|s| s.region_id.clone()),
                    source_ocr_id: item.ocr.as_ref().map(|o| o.ocr_region_id.clone()),
                    source_translation_id: item
                        .translation
                        .as_ref()
                        .map(|t| t.translation_id.clone()),
                    parent_bubble_id: item.detection.parent_bubble_id.clone(),
                    source_class: item.detection.class,
                    original_bbox: item.detection.bbox,
                    mask_bbox: item.local_mask.as_ref().map(|(r, _)| SerializedRect {
                        x0: r.x0(),
                        y0: r.y0(),
                        x1: r.x1(),
                        y1: r.y1(),
                    }),
                    context_crop: None,
                    authorization: item.authorization,
                    authorization_reason: item.authorization_reason.clone(),
                    selected_strategy: CleaningStrategy::Preserve,
                    strategy_reason: item.authorization_reason.clone(),
                    status: CleaningRegionStatus::Preserved,
                    requires_review,
                    outside_mask_changed_pixels: 0,
                    background_analysis: None,
                    model_id: None,
                    model_revision: None,
                    tile_count: None,
                    patch: None,
                    quality: CleaningQualityReport {
                        authorized_mask_pixels: item.authorized_mask_pixels,
                        effective_mask_pixels: 0,
                        protected_subtracted_pixels: item.protected_subtracted_pixels,
                        requires_review,
                        review_reasons,
                        ready_for_typesetting: false,
                        ..CleaningQualityReport::default()
                    },
                    retry_history: Vec::new(),
                    processing_ms: reg_started.elapsed().as_secs_f64() * 1000.0,
                    error: None,
                });
                continue;
            }

            stats.authorized_regions += 1;
            let (mask_rect, local_mask) =
                item.local_mask
                    .as_ref()
                    .ok_or_else(|| CleanerError::InvalidUpstreamInput {
                        artifact: "segmentation_mask",
                        detail: "authorized region missing mask".to_owned(),
                    })?;

            let mut context_pad = self.config.inpainting.base_context_padding;
            let mut crop_rect = compute_context_crop(*mask_rect, image.size(), context_pad)?;
            let crop_img = image.crop(crop_rect, CropBoundsPolicy::Strict)?;
            let eff_crop = project_local_mask_to_crop(*mask_rect, local_mask, crop_rect)?;
            let all_text_crop = bundle
                .all_text_mask_page
                .crop(crop_rect, CropBoundsPolicy::Strict)?;
            let bubble_local = item
                .parent_bubble_bbox
                .and_then(|b| clip_rect_to_crop(b, crop_rect));

            let t_bg = Instant::now();
            let bg = analyze_region_background(
                &crop_img,
                &eff_crop,
                &all_text_crop,
                bubble_local,
                &self.config,
            )?;
            timing.background_analysis_ms += t_bg.elapsed().as_secs_f64() * 1000.0;

            // If strategy is ManualReview (e.g. ClassicalOnly on ComplexArtwork), preserve safely!
            if bg.recommended_strategy == CleaningStrategy::ManualReview {
                stats.preserved_regions += 1;
                regions.push(CleaningRegionRecord {
                    cleaning_id: item.cleaning_id.clone(),
                    source_detection_id: item.detection.id.clone(),
                    source_segmentation_id: item.segmentation.as_ref().map(|s| s.region_id.clone()),
                    source_ocr_id: item.ocr.as_ref().map(|o| o.ocr_region_id.clone()),
                    source_translation_id: item
                        .translation
                        .as_ref()
                        .map(|t| t.translation_id.clone()),
                    parent_bubble_id: item.detection.parent_bubble_id.clone(),
                    source_class: item.detection.class,
                    original_bbox: item.detection.bbox,
                    mask_bbox: Some(rect_to_serialized(*mask_rect)),
                    context_crop: Some(rect_to_serialized(crop_rect)),
                    authorization: item.authorization,
                    authorization_reason: item.authorization_reason.clone(),
                    selected_strategy: CleaningStrategy::ManualReview,
                    strategy_reason: bg.reason.clone(),
                    status: CleaningRegionStatus::Preserved,
                    requires_review: true,
                    outside_mask_changed_pixels: 0,
                    background_analysis: Some(bg),
                    model_id: None,
                    model_revision: None,
                    tile_count: None,
                    patch: None,
                    quality: CleaningQualityReport {
                        authorized_mask_pixels: item.authorized_mask_pixels,
                        effective_mask_pixels: count_nonzero_mask_pixels(local_mask),
                        protected_subtracted_pixels: item.protected_subtracted_pixels,
                        requires_review: true,
                        review_reasons: vec![CleaningReviewReason::ClassicalOnlyComplexBackground],
                        ready_for_typesetting: false,
                        ..CleaningQualityReport::default()
                    },
                    retry_history: Vec::new(),
                    processing_ms: reg_started.elapsed().as_secs_f64() * 1000.0,
                    error: None,
                });
                continue;
            }

            // Execute initial strategy + bounded controlled retry escalation (up to config.max_retries).
            let mut active_strategy = bg.recommended_strategy;
            let mut strategy_reason = bg.reason.clone();
            let mut retry_history = Vec::new();
            let mut best_attempt: Option<ExecutedCleaningAttempt> = None;
            let mut last_error: Option<String> = None;

            for attempt in 0..=self.config.max_retries {
                if self.cancel_flag.load(Ordering::Relaxed) {
                    return Err(CleanerError::Cancelled);
                }
                let att_started = Instant::now();
                crop_rect = compute_context_crop(*mask_rect, image.size(), context_pad)?;
                let attempt_crop_img = image.crop(crop_rect, CropBoundsPolicy::Strict)?;
                let attempt_eff_mask =
                    project_local_mask_to_crop(*mask_rect, local_mask, crop_rect)?;
                let attempt_excl =
                    build_crop_exclusion_mask(&bundle.all_text_mask_page, crop_rect)?;

                let exec_res = self.execute_single_strategy(
                    active_strategy,
                    &attempt_crop_img,
                    &attempt_eff_mask,
                    &attempt_excl,
                    &bg,
                    &mut timing,
                );

                match exec_res {
                    Ok((cleaned_crop, grad_rmse, tile_count, used_lama)) => {
                        let t_qc = Instant::now();
                        let qc = evaluate_region_cleaning_quality(
                            &attempt_crop_img,
                            &cleaned_crop,
                            &attempt_eff_mask,
                            Some(&bg),
                            item.authorized_mask_pixels,
                            item.protected_subtracted_pixels,
                            grad_rmse,
                            false,
                        )?;
                        timing.quality_control_ms += t_qc.elapsed().as_secs_f64() * 1000.0;

                        let accepted = !qc.requires_review;
                        let candidate = ExecutedCleaningAttempt {
                            strategy: active_strategy,
                            crop_rect,
                            cleaned_crop,
                            eff_mask: attempt_eff_mask,
                            quality: qc.clone(),
                            tile_count,
                            used_lama,
                        };

                        if best_attempt
                            .as_ref()
                            .is_none_or(|prev| prefer_cleaner_b(&prev.quality, &candidate.quality))
                        {
                            best_attempt = Some(candidate);
                        }

                        if attempt > 0 {
                            retry_history.push(CleaningRetryRecord {
                                attempt,
                                strategy: active_strategy,
                                context_padding_px: context_pad,
                                trigger_reasons: qc.review_reasons.clone(),
                                accepted,
                                processing_ms: att_started.elapsed().as_secs_f64() * 1000.0,
                                error: None,
                            });
                        }

                        if accepted || attempt >= self.config.max_retries {
                            break;
                        }

                        // Escalation policy for next bounded retry attempt.
                        stats.total_retries += 1;
                        let (next_strat, next_pad, next_reason) =
                            plan_retry_escalation(active_strategy, context_pad, &self.config);
                        active_strategy = next_strat;
                        context_pad = next_pad;
                        strategy_reason = next_reason;
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        warn!(
                            cleaning_id = %item.cleaning_id,
                            strategy = ?active_strategy,
                            attempt,
                            error = %msg,
                            "Cleaning attempt failed"
                        );
                        last_error = Some(msg.clone());
                        if attempt > 0 {
                            retry_history.push(CleaningRetryRecord {
                                attempt,
                                strategy: active_strategy,
                                context_padding_px: context_pad,
                                trigger_reasons: vec![CleaningReviewReason::InferenceFailed],
                                accepted: false,
                                processing_ms: att_started.elapsed().as_secs_f64() * 1000.0,
                                error: Some(msg),
                            });
                        }

                        // Strict AI-only mode NEVER silently falls back to SolidFill if LaMa fails/missing!
                        if self.config.mode == CleaningMode::AiOnly {
                            break;
                        }
                        if attempt >= self.config.max_retries {
                            break;
                        }
                        stats.total_retries += 1;
                        let (next_strat, next_pad, next_reason) =
                            plan_retry_escalation(active_strategy, context_pad, &self.config);
                        active_strategy = next_strat;
                        context_pad = next_pad;
                        strategy_reason = next_reason;
                    }
                }
            }

            // Apply best valid candidate (or preserve original cleanly on total failure!).
            if let Some(best) = best_attempt {
                let t_comp = Instant::now();
                compose_patch_into_canvas(
                    &mut canvas,
                    best.crop_rect.x0(),
                    best.crop_rect.y0(),
                    &best.cleaned_crop,
                    &best.eff_mask,
                )?;
                crate::authorization::blit_mask_or(
                    &mut applied_effective_mask,
                    best.crop_rect,
                    &best.eff_mask,
                )?;
                timing.composition_ms += t_comp.elapsed().as_secs_f64() * 1000.0;

                match best.strategy {
                    CleaningStrategy::SolidFill => stats.solid_fill_regions += 1,
                    CleaningStrategy::GradientReconstruction => stats.gradient_regions += 1,
                    CleaningStrategy::ClassicalInpainting => {
                        stats.classical_inpainting_regions += 1
                    }
                    CleaningStrategy::LaMaAi => {
                        stats.lama_ai_regions += 1;
                        stats.total_lama_tiles += best.tile_count;
                    }
                    _ => {}
                }

                let status = if best.quality.requires_review {
                    stats.cleaned_review_required_regions += 1;
                    CleaningRegionStatus::CleanedReviewRequired
                } else {
                    stats.cleaned_regions += 1;
                    CleaningRegionStatus::Cleaned
                };

                let (model_id, model_rev) = if best.used_lama {
                    self.lama
                        .as_ref()
                        .map(|l| {
                            let s = l.model_summary();
                            (Some(s.model_id), Some(s.revision))
                        })
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };

                // Save non-destructive region-local patch crop & mask if requested.
                let patch_meta = if self.config.save_patches {
                    let meta = CleaningPatchMetadata {
                        patch_id: format!("patch-{}", item.cleaning_id),
                        source_image_fingerprint: bundle.source_fingerprint.clone(),
                        source_region_ids: vec![item.detection.id.clone()],
                        origin_x: best.crop_rect.x0(),
                        origin_y: best.crop_rect.y0(),
                        width: best.crop_rect.width(),
                        height: best.crop_rect.height(),
                        cleaned_pixel_asset: format!("patches/{}.png", item.cleaning_id),
                        mask_asset: format!("masks/{}.png", item.cleaning_id),
                        selected_strategy: best.strategy,
                        model_id: model_id.clone(),
                        model_revision: model_rev.clone(),
                        configuration_hash: config_hash.clone(),
                        quality_status: status,
                    };
                    if let Some(out_dir) = output_dir {
                        let t_io = Instant::now();
                        save_patch_assets(
                            out_dir,
                            &meta,
                            &best.cleaned_crop,
                            &best.eff_mask,
                            self.config.overwrite_outputs,
                        )?;
                        timing.encoding_and_io_ms += t_io.elapsed().as_secs_f64() * 1000.0;
                    }
                    Some(meta)
                } else {
                    None
                };

                regions.push(CleaningRegionRecord {
                    cleaning_id: item.cleaning_id.clone(),
                    source_detection_id: item.detection.id.clone(),
                    source_segmentation_id: item.segmentation.as_ref().map(|s| s.region_id.clone()),
                    source_ocr_id: item.ocr.as_ref().map(|o| o.ocr_region_id.clone()),
                    source_translation_id: item
                        .translation
                        .as_ref()
                        .map(|t| t.translation_id.clone()),
                    parent_bubble_id: item.detection.parent_bubble_id.clone(),
                    source_class: item.detection.class,
                    original_bbox: item.detection.bbox,
                    mask_bbox: Some(rect_to_serialized(*mask_rect)),
                    context_crop: Some(rect_to_serialized(best.crop_rect)),
                    authorization: item.authorization,
                    authorization_reason: item.authorization_reason.clone(),
                    selected_strategy: best.strategy,
                    strategy_reason,
                    status,
                    requires_review: best.quality.requires_review,
                    outside_mask_changed_pixels: best.quality.outside_mask_changed_pixels,
                    background_analysis: Some(bg),
                    model_id,
                    model_revision: model_rev,
                    tile_count: if best.used_lama {
                        Some(best.tile_count)
                    } else {
                        None
                    },
                    patch: patch_meta,
                    quality: best.quality,
                    retry_history,
                    processing_ms: reg_started.elapsed().as_secs_f64() * 1000.0,
                    error: None,
                });
            } else {
                // Total failure on this region -> original image pixels stay untouched!
                stats.failed_regions += 1;
                regions.push(CleaningRegionRecord {
                    cleaning_id: item.cleaning_id.clone(),
                    source_detection_id: item.detection.id.clone(),
                    source_segmentation_id: item.segmentation.as_ref().map(|s| s.region_id.clone()),
                    source_ocr_id: item.ocr.as_ref().map(|o| o.ocr_region_id.clone()),
                    source_translation_id: item
                        .translation
                        .as_ref()
                        .map(|t| t.translation_id.clone()),
                    parent_bubble_id: item.detection.parent_bubble_id.clone(),
                    source_class: item.detection.class,
                    original_bbox: item.detection.bbox,
                    mask_bbox: Some(rect_to_serialized(*mask_rect)),
                    context_crop: Some(rect_to_serialized(crop_rect)),
                    authorization: item.authorization,
                    authorization_reason: item.authorization_reason.clone(),
                    selected_strategy: active_strategy,
                    strategy_reason,
                    status: CleaningRegionStatus::Failed,
                    requires_review: true,
                    outside_mask_changed_pixels: 0,
                    background_analysis: Some(bg),
                    model_id: None,
                    model_revision: None,
                    tile_count: None,
                    patch: None,
                    quality: CleaningQualityReport {
                        authorized_mask_pixels: item.authorized_mask_pixels,
                        effective_mask_pixels: count_nonzero_mask_pixels(local_mask),
                        protected_subtracted_pixels: item.protected_subtracted_pixels,
                        requires_review: true,
                        review_reasons: vec![CleaningReviewReason::InferenceFailed],
                        ready_for_typesetting: false,
                        ..CleaningQualityReport::default()
                    },
                    retry_history,
                    processing_ms: reg_started.elapsed().as_secs_f64() * 1000.0,
                    error: last_error,
                });
            }
        }

        // Page-wide mandatory pixel-integrity invariant check (MUST be 0 outside-mask diffs!).
        let pixel_integrity = verify_pixel_integrity(
            image,
            &canvas,
            &applied_effective_mask,
            Some(&bundle.protected_mask_page),
        )?;
        if !pixel_integrity.integrity_passed {
            return Err(CleanerError::PixelIntegrityViolation {
                detail: format!(
                    "outside_mask_changed={}, protected_changed={}, alpha_outside_changed={}",
                    pixel_integrity.outside_mask_changed_pixels,
                    pixel_integrity.protected_pixels_changed,
                    pixel_integrity.alpha_pixels_changed_outside_mask
                ),
            });
        }

        // Persist lossless PNG outputs & optional debug visualizations if output_dir is provided.
        let mut assets = CleanerOutputAssets::default();
        if let Some(out_dir) = output_dir {
            let t_io = Instant::now();
            std::fs::create_dir_all(out_dir).map_err(|err| CleanerError::io(out_dir, err))?;
            let save_opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Default,
            })
            .with_overwrite(self.config.overwrite_outputs);

            let limits = ImageLimits::default();
            let cleaned_path = out_dir.join("cleaned.png");
            save_image_file(&canvas, &cleaned_path, None, &save_opts, &limits)?;
            assets.cleaned_image_path = Some("cleaned.png".to_owned());

            save_mask_png(
                &applied_effective_mask,
                &out_dir.join("effective-mask.png"),
                &save_opts,
            )?;
            assets.effective_mask_path = Some("effective-mask.png".to_owned());

            save_mask_png(
                &bundle.authorized_raw_mask_page,
                &out_dir.join("authorized-mask.png"),
                &save_opts,
            )?;
            assets.authorized_mask_path = Some("authorized-mask.png".to_owned());

            save_mask_png(
                &bundle.protected_mask_page,
                &out_dir.join("protected-mask.png"),
                &save_opts,
            )?;
            assets.protected_mask_path = Some("protected-mask.png".to_owned());

            if self.config.debug_outputs {
                let strat_ov = render_strategy_overlay(image, &regions)?;
                save_image_file(
                    &strat_ov,
                    &out_dir.join("cleaning-strategy-overlay.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.strategy_overlay_path = Some("cleaning-strategy-overlay.png".to_owned());

                let diff_map = render_difference_map(image, &canvas)?;
                save_image_file(
                    &diff_map,
                    &out_dir.join("difference-map.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.difference_map_path = Some("difference-map.png".to_owned());

                let rev_ov = render_review_overlay(&canvas, &regions)?;
                save_image_file(
                    &rev_ov,
                    &out_dir.join("review-overlay.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.review_overlay_path = Some("review-overlay.png".to_owned());
            }

            timing.encoding_and_io_ms += t_io.elapsed().as_secs_f64() * 1000.0;
        }

        timing.total_ms = total_started.elapsed().as_secs_f64() * 1000.0;

        let result = CleanerResult {
            schema_version: CLEANER_SCHEMA_VERSION,
            manual_mode: false,
            image: CleanerImageSummary {
                width: image.width(),
                height: image.height(),
                pixel_format: format!("{:?}", image.format()),
                source_image_fingerprint: bundle.source_fingerprint,
                source_file_sha256,
                detection_identity: Some(detections.model.id.clone()),
                segmentation_identity: Some(segmentation.model.id.clone()),
                ocr_identity: Some(format!("ocr-regions:{}", ocr.regions.len())),
                translation_identity: Some(format!(
                    "translation-units:{}",
                    translation.units.len()
                )),
            },
            config: self.config.clone(),
            model: self.lama.as_ref().map(LamaInpainter::model_summary),
            statistics: stats,
            timing_ms: timing,
            pixel_integrity,
            assets,
            regions,
        };

        if let Some(out_dir) = output_dir {
            let json_path = out_dir.join("result.json");
            let json = result.to_pretty_json()?;
            std::fs::write(&json_path, json).map_err(|err| CleanerError::io(&json_path, err))?;
        }

        Ok(PageCleaningOutput {
            cleaned_image: canvas,
            effective_mask: applied_effective_mask,
            authorized_mask: bundle.authorized_raw_mask_page,
            protected_mask: bundle.protected_mask_page,
            result,
        })
    }

    /// Explicit manual mask cleanup mode — clearly separated from translation authorization and
    /// explicitly marked `manual_mode = true` + `CleaningReviewReason::ManualModeUnverified`.
    pub fn clean_manual_mask(
        &mut self,
        image: &ImageBuffer,
        mask: &MaskBuffer,
        method: CleaningStrategy,
    ) -> CleanerResultError<PageCleaningOutput> {
        let started = Instant::now();
        mask.validate_alignment(image.size())?;
        let mut timing = CleaningTimingMs::default();
        let fp = compute_image_fingerprint(image);
        let mask_px = count_nonzero_mask_pixels(mask);

        if mask_px == 0 {
            let integrity = verify_pixel_integrity(image, image, mask, None)?;
            let empty_mask = MaskBuffer::zeros(image.size(), MaskKind::Binary)?;
            return Ok(PageCleaningOutput {
                cleaned_image: image.clone(),
                effective_mask: mask.clone(),
                authorized_mask: mask.clone(),
                protected_mask: empty_mask,
                result: CleanerResult {
                    schema_version: CLEANER_SCHEMA_VERSION,
                    manual_mode: true,
                    image: CleanerImageSummary {
                        width: image.width(),
                        height: image.height(),
                        pixel_format: format!("{:?}", image.format()),
                        source_image_fingerprint: fp,
                        source_file_sha256: None,
                        detection_identity: None,
                        segmentation_identity: None,
                        ocr_identity: None,
                        translation_identity: None,
                    },
                    config: self.config.clone(),
                    model: None,
                    statistics: CleaningStatistics {
                        total_regions: 1,
                        skipped_regions: 1,
                        ..CleaningStatistics::default()
                    },
                    timing_ms: timing,
                    pixel_integrity: integrity,
                    assets: CleanerOutputAssets::default(),
                    regions: Vec::new(),
                },
            });
        }

        let mask_bbox = compute_mask_bbox(mask).ok_or_else(|| CleanerError::InvalidConfig {
            detail: "non-empty mask produced no bounding box".to_owned(),
        })?;
        let crop_rect = compute_context_crop(
            mask_bbox,
            image.size(),
            self.config.inpainting.base_context_padding,
        )?;
        let crop_img = image.crop(crop_rect, CropBoundsPolicy::Strict)?;
        let crop_mask = mask.crop(crop_rect, CropBoundsPolicy::Strict)?;
        let crop_excl = crop_mask.dilate(1)?;

        let bg = analyze_region_background(&crop_img, &crop_mask, &crop_mask, None, &self.config)?;
        let chosen = if method == CleaningStrategy::Preserve {
            bg.recommended_strategy
        } else {
            method
        };

        let (cleaned_crop, grad_rmse, tile_count, used_lama) = self.execute_single_strategy(
            chosen,
            &crop_img,
            &crop_mask,
            &crop_excl,
            &bg,
            &mut timing,
        )?;
        let qc = evaluate_region_cleaning_quality(
            &crop_img,
            &cleaned_crop,
            &crop_mask,
            Some(&bg),
            mask_px,
            0,
            grad_rmse,
            true,
        )?;

        let mut canvas = image.clone();
        compose_patch_into_canvas(
            &mut canvas,
            crop_rect.x0(),
            crop_rect.y0(),
            &cleaned_crop,
            &crop_mask,
        )?;
        let integrity = verify_pixel_integrity(image, &canvas, mask, None)?;
        if !integrity.integrity_passed {
            return Err(CleanerError::PixelIntegrityViolation {
                detail: format!(
                    "manual mode outside_mask_changed={}",
                    integrity.outside_mask_changed_pixels
                ),
            });
        }

        let (model_id, model_rev) = if used_lama {
            self.lama
                .as_ref()
                .map(|l| {
                    let s = l.model_summary();
                    (Some(s.model_id), Some(s.revision))
                })
                .unwrap_or((None, None))
        } else {
            (None, None)
        };

        timing.total_ms = started.elapsed().as_secs_f64() * 1000.0;
        let region = CleaningRegionRecord {
            cleaning_id: "manual-0001".to_owned(),
            source_detection_id: "manual-selection".to_owned(),
            source_segmentation_id: None,
            source_ocr_id: None,
            source_translation_id: None,
            parent_bubble_id: None,
            source_class: DetectionClass::FreeText,
            original_bbox: DetectionBBox::new(
                f64::from(mask_bbox.x0()),
                f64::from(mask_bbox.y0()),
                f64::from(mask_bbox.x1()),
                f64::from(mask_bbox.y1()),
            )?,
            mask_bbox: Some(rect_to_serialized(mask_bbox)),
            context_crop: Some(rect_to_serialized(crop_rect)),
            authorization: CleaningAuthorization::Authorized,
            authorization_reason: "explicit manual mask mode (bypasses automatic translation gate)"
                .to_owned(),
            selected_strategy: chosen,
            strategy_reason: format!("manual explicit method={chosen:?}"),
            status: CleaningRegionStatus::CleanedReviewRequired,
            requires_review: true,
            outside_mask_changed_pixels: qc.outside_mask_changed_pixels,
            background_analysis: Some(bg),
            model_id,
            model_revision: model_rev,
            tile_count: if used_lama { Some(tile_count) } else { None },
            patch: None,
            quality: qc,
            retry_history: Vec::new(),
            processing_ms: timing.total_ms,
            error: None,
        };

        let mut stats = CleaningStatistics {
            total_regions: 1,
            authorized_regions: 1,
            cleaned_review_required_regions: 1,
            ..CleaningStatistics::default()
        };
        match chosen {
            CleaningStrategy::SolidFill => stats.solid_fill_regions = 1,
            CleaningStrategy::GradientReconstruction => stats.gradient_regions = 1,
            CleaningStrategy::ClassicalInpainting => stats.classical_inpainting_regions = 1,
            CleaningStrategy::LaMaAi => {
                stats.lama_ai_regions = 1;
                stats.total_lama_tiles = tile_count;
            }
            _ => {}
        }

        let empty_prot = MaskBuffer::zeros(image.size(), MaskKind::Binary)?;
        Ok(PageCleaningOutput {
            cleaned_image: canvas,
            effective_mask: mask.clone(),
            authorized_mask: mask.clone(),
            protected_mask: empty_prot,
            result: CleanerResult {
                schema_version: CLEANER_SCHEMA_VERSION,
                manual_mode: true,
                image: CleanerImageSummary {
                    width: image.width(),
                    height: image.height(),
                    pixel_format: format!("{:?}", image.format()),
                    source_image_fingerprint: fp,
                    source_file_sha256: None,
                    detection_identity: None,
                    segmentation_identity: None,
                    ocr_identity: None,
                    translation_identity: None,
                },
                config: self.config.clone(),
                model: self.lama.as_ref().map(LamaInpainter::model_summary),
                statistics: stats,
                timing_ms: timing,
                pixel_integrity: integrity,
                assets: CleanerOutputAssets::default(),
                regions: vec![region],
            },
        })
    }

    /// Executes real self-test covering model-free SolidFill AND real verified LaMa ONNX inference,
    /// pixel integrity (0 outside-mask diffs), and JSON schema round-trip.
    pub fn run_self_test(&mut self) -> CleanerResultError<CleanerSelfTestReport> {
        // 1. Model-free off-white bubble SolidFill verification (must NOT load LaMa).
        let (solid_img, solid_mask) = build_offwhite_bubble_fixture()?;
        let solid_bg =
            analyze_region_background(&solid_img, &solid_mask, &solid_mask, None, &self.config)?;
        let solid_cleaned = solid_fill_region(&solid_img, &solid_mask, solid_bg.median_rgb)?;
        let solid_integrity =
            verify_pixel_integrity(&solid_img, &solid_cleaned, &solid_mask, None)?;
        if !solid_integrity.integrity_passed {
            return Err(CleanerError::PixelIntegrityViolation {
                detail: "SolidFill self-test modified pixels outside mask".to_owned(),
            });
        }

        // 2. Real LaMa ONNX inference verification on textured gradient crop.
        let (lama_img, lama_mask) = build_synthetic_lama_self_test_fixture()?;
        let lama_out = self.clean_manual_mask(&lama_img, &lama_mask, CleaningStrategy::LaMaAi)?;
        let summary =
            lama_out
                .result
                .model
                .as_ref()
                .ok_or_else(|| CleanerError::InferenceFailed {
                    detail: "LaMa model summary missing after AI self-test".to_owned(),
                })?;

        let json = lama_out.result.to_pretty_json()?;
        let parsed = CleanerResult::from_json_str(&json)?;
        let json_round_trip_ok = parsed.schema_version == CLEANER_SCHEMA_VERSION
            && parsed.pixel_integrity.outside_mask_changed_pixels == 0;

        Ok(CleanerSelfTestReport {
            model_id: summary.model_id.clone(),
            model_revision: summary.revision.clone(),
            requested_device: summary.requested_device.clone(),
            effective_provider: summary.effective_provider.clone(),
            fallback_reason: summary.fallback_reason.clone(),
            solid_fill_outside_diff: solid_integrity.outside_mask_changed_pixels,
            solid_fill_rgb: solid_bg.median_rgb,
            lama_load_ms: self.lama.as_ref().map_or(0.0, LamaInpainter::load_ms),
            lama_inference_ms: lama_out.result.timing_ms.lama_inference_ms,
            lama_outside_diff: lama_out.result.pixel_integrity.outside_mask_changed_pixels,
            lama_changed_inside: lama_out.result.pixel_integrity.changed_pixels_inside_mask,
            json_round_trip_ok,
        })
    }

    fn execute_single_strategy(
        &mut self,
        strategy: CleaningStrategy,
        crop_img: &ImageBuffer,
        eff_mask: &MaskBuffer,
        excl_mask: &MaskBuffer,
        bg: &BackgroundAnalysis,
        timing: &mut CleaningTimingMs,
    ) -> CleanerResultError<(ImageBuffer, Option<f32>, usize, bool)> {
        match strategy {
            CleaningStrategy::SolidFill => {
                let t = Instant::now();
                let out = solid_fill_region(crop_img, eff_mask, bg.median_rgb)?;
                timing.classical_cleaning_ms += t.elapsed().as_secs_f64() * 1000.0;
                Ok((out, None, 0, false))
            }
            CleaningStrategy::GradientReconstruction => {
                let t = Instant::now();
                let res = gradient_reconstruct_region(crop_img, eff_mask, excl_mask, 11.0)?;
                timing.classical_cleaning_ms += t.elapsed().as_secs_f64() * 1000.0;
                Ok((res.crop, Some(res.residual_rmse), 0, false))
            }
            CleaningStrategy::ClassicalInpainting => {
                let t = Instant::now();
                let cancel = Arc::clone(&self.cancel_flag);
                let out =
                    classical_inpaint_region(crop_img, eff_mask, excl_mask, 60, Some(&cancel))?;
                timing.classical_cleaning_ms += t.elapsed().as_secs_f64() * 1000.0;
                Ok((out, None, 0, false))
            }
            CleaningStrategy::LaMaAi => {
                let was_loaded = self.lama.is_some();
                let cancel = Arc::clone(&self.cancel_flag);
                let lama = self.ensure_lama_loaded()?;
                if !was_loaded {
                    timing.model_load_ms += lama.load_ms();
                }
                let res = lama.inpaint_crop_bounded(crop_img, eff_mask, Some(&cancel))?;
                timing.lama_inference_ms += res.inference_ms;
                Ok((res.reconstructed_crop, None, res.tile_count, true))
            }
            CleaningStrategy::Preserve | CleaningStrategy::ManualReview => {
                Ok((crop_img.clone(), None, 0, false))
            }
        }
    }
}

struct ExecutedCleaningAttempt {
    strategy: CleaningStrategy,
    crop_rect: PixelRect,
    cleaned_crop: ImageBuffer,
    eff_mask: MaskBuffer,
    quality: CleaningQualityReport,
    tile_count: usize,
    used_lama: bool,
}

fn plan_retry_escalation(
    current: CleaningStrategy,
    current_pad: u32,
    config: &CleanerConfig,
) -> (CleaningStrategy, u32, String) {
    let next_pad = (current_pad.saturating_add(32)).min(config.inpainting.max_context_padding);
    match config.mode {
        CleaningMode::ClassicalOnly => match current {
            CleaningStrategy::SolidFill if config.enable_gradient_reconstruction => (
                CleaningStrategy::GradientReconstruction,
                next_pad,
                "retry escalated SolidFill -> GradientReconstruction (classical_only)".to_owned(),
            ),
            CleaningStrategy::SolidFill | CleaningStrategy::GradientReconstruction => (
                CleaningStrategy::ClassicalInpainting,
                next_pad,
                "retry escalated -> ClassicalInpainting (classical_only)".to_owned(),
            ),
            _ => (
                CleaningStrategy::ClassicalInpainting,
                next_pad,
                "retry expanded context crop for ClassicalInpainting".to_owned(),
            ),
        },
        CleaningMode::AiOnly => (
            CleaningStrategy::LaMaAi,
            next_pad,
            format!("retry expanded LaMa context padding to {next_pad}px (ai_only)"),
        ),
        CleaningMode::Auto | CleaningMode::PreserveFreeText => match current {
            CleaningStrategy::SolidFill => (
                CleaningStrategy::LaMaAi,
                next_pad,
                "retry escalated SolidFill -> LaMaAI after QC warning".to_owned(),
            ),
            CleaningStrategy::GradientReconstruction | CleaningStrategy::ClassicalInpainting => (
                CleaningStrategy::LaMaAi,
                next_pad,
                format!("retry escalated {current:?} -> LaMaAI after QC warning"),
            ),
            CleaningStrategy::LaMaAi => (
                CleaningStrategy::LaMaAi,
                next_pad,
                format!("retry expanded LaMa context padding to {next_pad}px"),
            ),
            other => (other, next_pad, "retry unchanged".to_owned()),
        },
    }
}

fn prefer_cleaner_b(a: &CleaningQualityReport, b: &CleaningQualityReport) -> bool {
    let score = |q: &CleaningQualityReport| -> f32 {
        let mut s = 100.0f32;
        if q.outside_mask_changed_pixels > 0 {
            s -= 1000.0;
        }
        s -= (q.review_reasons.len() as f32) * 20.0;
        s -= q.boundary_discontinuity * 0.5;
        s -= q.color_shift_from_ring * 0.5;
        s -= q.residual_text_evidence * 50.0;
        s
    };
    score(b) > score(a)
}

fn clip_rect_to_crop(rect: PixelRect, crop: PixelRect) -> Option<PixelRect> {
    let x0 = rect.x0().max(crop.x0());
    let y0 = rect.y0().max(crop.y0());
    let x1 = rect.x1().min(crop.x1());
    let y1 = rect.y1().min(crop.y1());
    if x1 > x0 && y1 > y0 {
        PixelRect::from_edges(
            x0 - crop.x0(),
            y0 - crop.y0(),
            x1 - crop.x0(),
            y1 - crop.y0(),
        )
        .ok()
    } else {
        None
    }
}

fn rect_to_serialized(r: PixelRect) -> SerializedRect {
    SerializedRect {
        x0: r.x0(),
        y0: r.y0(),
        x1: r.x1(),
        y1: r.y1(),
    }
}

fn compute_mask_bbox(mask: &MaskBuffer) -> Option<PixelRect> {
    let w = mask.width() as usize;
    let h = mask.height() as usize;
    let bytes = mask.as_bytes();
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            if bytes[row + x] == 255 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    PixelRect::from_edges(
        min_x as u32,
        min_y as u32,
        (max_x + 1) as u32,
        (max_y + 1) as u32,
    )
    .ok()
}

fn save_mask_png(mask: &MaskBuffer, path: &Path, opts: &SaveOptions) -> CleanerResultError<()> {
    let img = ImageBuffer::from_raw(
        mask.size(),
        PixelFormat::Grayscale8,
        mask.as_bytes().to_vec(),
    )?;
    save_image_file(&img, path, None, opts, &ImageLimits::default())?;
    Ok(())
}

fn compute_config_hash(config: &CleanerConfig) -> String {
    let serialized = serde_json::to_string(config).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(b"ruhmanga-cleaner-cfg-v1:");
    h.update(serialized.as_bytes());
    bytes_to_lower_hex(&h.finalize())
}

fn build_offwhite_bubble_fixture() -> CleanerResultError<(ImageBuffer, MaskBuffer)> {
    let size = ruhmanga_image::ImageSize::new(80, 60)?;
    let w = size.width() as usize;
    let h = size.height() as usize;
    let mut rgb = vec![0u8; w * h * 3];
    // Off-white warm paper bubble RGB(248, 246, 241)
    for i in 0..(w * h) {
        rgb[i * 3] = 248;
        rgb[i * 3 + 1] = 246;
        rgb[i * 3 + 2] = 241;
    }
    let mut mask = vec![0u8; w * h];
    for y in 20..40 {
        for x in 24..56 {
            let idx = y * w + x;
            rgb[idx * 3] = 20;
            rgb[idx * 3 + 1] = 20;
            rgb[idx * 3 + 2] = 20;
            mask[idx] = 255;
        }
    }
    Ok((
        ImageBuffer::from_raw(size, PixelFormat::Rgb8, rgb)?,
        MaskBuffer::from_raw(size, MaskKind::Binary, mask)?,
    ))
}
