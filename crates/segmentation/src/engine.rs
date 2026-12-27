//! Reusable Comic Text Mask ONNX segmentation engine combining model verification,
//! single-session sequential region processing, refinement, artwork protection, quality
//! control, and page mask composition.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use ruhmanga_core::probe_native_libraries;
use ruhmanga_detection::{
    DetectionClass, DetectionRegion, DetectionResult, compute_image_fingerprint,
};
use ruhmanga_image::{
    CropBoundsPolicy, ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, OutputFormat,
    PngCompression, SaveOptions, save_image_file,
};
use ruhmanga_inference::{
    ComputeDevice, InferenceSession, RuntimeConfig, SessionConfig, TensorInput, initialize_runtime,
    provider::is_cudnn9_present,
};
use ruhmanga_models::{ModelManifest, ModelStorage};
use tracing::{info, warn};

use crate::composition::{PageMaskComposer, save_binary_mask_png};
use crate::config::{
    FreeTextPolicy, MaskPreset, SegmentationConfig, SegmentationModelContract,
    SourceValidationPolicy,
};
use crate::error::{SegmentationError, SegmentationResultError};
use crate::postprocessing::{ProbabilityMap, decode_probability_output};
use crate::preprocessing::{plan_region_crop, prepare_segmentation_input};
use crate::protection::apply_artwork_protection;
use crate::quality::evaluate_mask_quality;
use crate::refinement::refine_binary_mask;
use crate::types::{
    DetectionSourceRef, MaskQualityReport, MaskReviewReason, PageMaskAssets, RegionDebugArtifacts,
    RegionSegmentationStatus, SEGMENTATION_SCHEMA_VERSION, SegmentationExecutionSummary,
    SegmentationModelSummary, SegmentationRegionRecord, SegmentationResult, SegmentationStatistics,
    SegmentationTimingMs, SerializedRect, SourceImageIdentity,
};
use crate::visualization::{render_mask_overlay, render_probability_heatmap};

/// Reusable ONNX text segmentation engine (one loaded session across all regions and pages).
#[derive(Debug)]
pub struct TextMaskSegmenter {
    manifest: ModelManifest,
    contract: SegmentationModelContract,
    session: InferenceSession,
    config: SegmentationConfig,
    fallback_reason_override: Option<String>,
    verification_duration: Duration,
    session_load_duration: Duration,
}

impl TextMaskSegmenter {
    /// Verifies the local model (including required companion files via `ModelStorage`),
    /// initializes ONNX Runtime once, and creates a single reusable `InferenceSession`.
    ///
    /// Never downloads models automatically.
    pub fn load(
        manifest: &ModelManifest,
        storage: &ModelStorage,
        runtime_config: &RuntimeConfig,
        config: SegmentationConfig,
    ) -> SegmentationResultError<Self> {
        config.validate()?;
        let contract = SegmentationModelContract::from_manifest(manifest)?;

        let t_ver = Instant::now();
        let model_path = storage.resolve_verified_primary_path(manifest)?;
        let verification_duration = t_ver.elapsed();

        let runtime = initialize_runtime(runtime_config)?;

        // UNet-ResNet18 Conv layers lazily require cuDNN 9 (`cudnn64_9.dll`) on CUDA EP:
        // ORT session commit succeeds even when cuDNN is absent, then fails on the first Conv.
        // In `Auto` mode, detect missing cuDNN 9 upfront and fall back cleanly with an explicit reason.
        // Strict `Cuda` mode never falls back silently.
        let mut effective_request = config.device;
        let mut fallback_reason_override = None;
        if config.device == ComputeDevice::Auto {
            let extra_dirs: Vec<std::path::PathBuf> = runtime
                .library_dir()
                .map(|d| vec![d.to_path_buf()])
                .unwrap_or_default();
            let probes = probe_native_libraries(&extra_dirs);
            if !is_cudnn9_present(&probes) {
                let reason = "cuDNN 9 (cudnn64_9.dll) not detected — required for UNet/Conv segmentation on CUDAExecutionProvider; fell back to CPUExecutionProvider".to_owned();
                warn!(fallback_reason = %reason, "Auto mode: cuDNN 9 unavailable for Conv segmentation; using CPUExecutionProvider");
                effective_request = ComputeDevice::Cpu;
                fallback_reason_override = Some(reason);
            }
        }

        let session_cfg = SessionConfig {
            device: effective_request,
            cuda_device_id: config.cuda_device_id,
            ..SessionConfig::default()
        };

        let t_sess = Instant::now();
        let session = InferenceSession::from_file(&runtime, &model_path, &session_cfg)?;
        let session_load_duration = t_sess.elapsed();

        // Validate live ONNX graph input/output names against verified manifest contract.
        let meta = session.metadata();
        if !meta.inputs.iter().any(|i| i.name == contract.input_name) {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "loaded ONNX model `{}` missing expected input `{}`",
                    manifest.model_id, contract.input_name
                ),
            });
        }
        if !meta.outputs.iter().any(|o| o.name == contract.output_name) {
            return Err(SegmentationError::InvalidModelContract {
                detail: format!(
                    "loaded ONNX model `{}` missing expected output `{}`",
                    manifest.model_id, contract.output_name
                ),
            });
        }

        info!(
            model_id = %manifest.model_id,
            revision = %manifest.revision,
            input_size = contract.input_size,
            effective_provider = %session.effective_provider(),
            verify_ms = verification_duration.as_secs_f64() * 1000.0,
            session_ms = session_load_duration.as_secs_f64() * 1000.0,
            "segmentation engine loaded"
        );

        Ok(Self {
            manifest: manifest.clone(),
            contract,
            session,
            config,
            fallback_reason_override,
            verification_duration,
            session_load_duration,
        })
    }

    /// Returns the verified manifest bound to this segmenter.
    #[must_use]
    pub fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }

    /// Returns the verified I/O contract for this model.
    #[must_use]
    pub fn contract(&self) -> &SegmentationModelContract {
        &self.contract
    }

    /// Returns the effective ONNX Runtime execution provider bound to the session.
    #[must_use]
    pub fn effective_provider(&self) -> String {
        self.session.effective_provider().to_string()
    }

    /// Returns the explicit `Auto` fallback reason if CUDA fell back to CPU.
    #[must_use]
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason_override
            .as_deref()
            .or_else(|| self.session.fallback_reason())
    }

    /// Returns model verification duration from `load()`.
    #[must_use]
    pub const fn verification_duration(&self) -> Duration {
        self.verification_duration
    }

    /// Returns ONNX session creation duration from `load()`.
    #[must_use]
    pub const fn session_load_duration(&self) -> Duration {
        self.session_load_duration
    }

    /// Runs segmentation using an in-memory `DetectionResult` and writes region-local masks,
    /// page-level Candidate/Automatic-Cleaning/Review masks, optional debug outputs, and
    /// `result.json` into `output_dir` (or runs purely in memory when `output_dir` is `None`).
    ///
    /// Original `image` is strictly borrowed read-only and never modified.
    pub fn segment(
        &mut self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        output_dir: Option<&Path>,
        limits: &ImageLimits,
    ) -> SegmentationResultError<SegmentationResult> {
        self.segment_with_config(image, detections, output_dir, limits, &self.config.clone())
    }

    /// Runs segmentation with a per-call `SegmentationConfig` override while reusing the loaded session.
    pub fn segment_with_config(
        &mut self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        output_dir: Option<&Path>,
        limits: &ImageLimits,
        config: &SegmentationConfig,
    ) -> SegmentationResultError<SegmentationResult> {
        config.validate()?;
        let total_start = Instant::now();

        let img_size = image.size();
        let actual_fp = compute_image_fingerprint(image);
        let detection_fp_verified = validate_source_image_match(
            img_size,
            &actual_fp,
            detections,
            config.source_validation,
        )?;

        let threshold = config.threshold.unwrap_or(self.contract.default_threshold);

        if let Some(dir) = output_dir {
            std::fs::create_dir_all(dir).map_err(|err| SegmentationError::io(dir, err))?;
        }

        // Index bubble regions by ID so TextInBubble can look up its parent bubble cleanly.
        let bubble_map: HashMap<&str, &DetectionRegion> = detections
            .regions
            .iter()
            .filter(|r| r.class == DetectionClass::Bubble)
            .map(|r| (r.id.as_str(), r))
            .collect();

        let mut page_composer = if output_dir.is_some() {
            Some(PageMaskComposer::new(
                img_size,
                config.generate_debug_artifacts,
            )?)
        } else {
            None
        };

        let mut stats = SegmentationStatistics {
            total_detection_regions: detections.regions.len(),
            ..SegmentationStatistics::default()
        };
        let mut timing = SegmentationTimingMs {
            model_verify_ms: self.verification_duration.as_secs_f64() * 1000.0,
            session_load_ms: self.session_load_duration.as_secs_f64() * 1000.0,
            ..SegmentationTimingMs::default()
        };

        let mut region_records = Vec::with_capacity(detections.regions.len());

        // Process regions strictly ONE AT A TIME to keep peak working memory bounded.
        for det in &detections.regions {
            let reg_start = Instant::now();

            // Policy: Bubble regions are container regions, NOT text masks.
            if det.class == DetectionClass::Bubble {
                stats.skipped_regions += 1;
                region_records.push(SegmentationRegionRecord {
                    region_id: det.id.clone(),
                    source_detection_id: det.id.clone(),
                    source_class: det.class,
                    parent_bubble_id: det.parent_bubble_id.clone(),
                    status: RegionSegmentationStatus::Skipped,
                    automatic_cleaning_eligible: false,
                    original_bbox: det.bbox,
                    expanded_crop_rect: None,
                    actual_mask_rect: None,
                    sub_crop_count: 0,
                    model_id: self.manifest.model_id.clone(),
                    model_revision: self.manifest.revision.clone(),
                    model_sha256: self.manifest.sha256.clone(),
                    threshold_used: threshold,
                    preset_used: config.preset,
                    mask: None,
                    raw_mask: None,
                    debug_artifacts: None,
                    quality: None,
                    error: None,
                    skip_reason: Some(
                        "bubble container region skipped by default (not a pixel-level text region)"
                            .to_owned(),
                    ),
                    processing_ms: reg_start.elapsed().as_secs_f64() * 1000.0,
                });
                continue;
            }

            // Policy: FreeText with Preserve is retained without active cleaning mask generation.
            if det.class == DetectionClass::FreeText
                && config.free_text_policy == FreeTextPolicy::Preserve
            {
                stats.preserved_regions += 1;
                region_records.push(SegmentationRegionRecord {
                    region_id: det.id.clone(),
                    source_detection_id: det.id.clone(),
                    source_class: det.class,
                    parent_bubble_id: None,
                    status: RegionSegmentationStatus::Preserved,
                    automatic_cleaning_eligible: false,
                    original_bbox: det.bbox,
                    expanded_crop_rect: None,
                    actual_mask_rect: None,
                    sub_crop_count: 0,
                    model_id: self.manifest.model_id.clone(),
                    model_revision: self.manifest.revision.clone(),
                    model_sha256: self.manifest.sha256.clone(),
                    threshold_used: threshold,
                    preset_used: MaskPreset::Conservative,
                    mask: None,
                    raw_mask: None,
                    debug_artifacts: None,
                    quality: None,
                    error: None,
                    skip_reason: Some(
                        "free_text preserved without cleaning mask per FreeTextPolicy::Preserve"
                            .to_owned(),
                    ),
                    processing_ms: reg_start.elapsed().as_secs_f64() * 1000.0,
                });
                continue;
            }

            let parent_bubble = det
                .parent_bubble_id
                .as_deref()
                .and_then(|pid| bubble_map.get(pid).copied());

            let t_plan = Instant::now();
            let plan = match plan_region_crop(
                det,
                parent_bubble,
                img_size,
                &config.crop_expansion,
                &config.sub_crop,
                limits,
                config.quality.extreme_aspect_ratio,
            ) {
                Ok(p) => p,
                Err(err) => {
                    warn!(region_id = %det.id, error = %err, "region crop planning failed");
                    stats.failed_regions += 1;
                    region_records.push(build_failed_record(
                        det,
                        &self.manifest,
                        threshold,
                        config.preset,
                        err.to_string(),
                        reg_start.elapsed().as_secs_f64() * 1000.0,
                    ));
                    continue;
                }
            };
            timing.region_planning_ms += t_plan.elapsed().as_secs_f64() * 1000.0;

            let t_crop = Instant::now();
            let crop_buf = match image.crop(plan.expanded_crop_rect, CropBoundsPolicy::Strict) {
                Ok(c) => c,
                Err(err) => {
                    stats.failed_regions += 1;
                    region_records.push(build_failed_record(
                        det,
                        &self.manifest,
                        threshold,
                        config.preset,
                        err.to_string(),
                        reg_start.elapsed().as_secs_f64() * 1000.0,
                    ));
                    continue;
                }
            };
            timing.crop_extraction_ms += t_crop.elapsed().as_secs_f64() * 1000.0;

            // Run ONNX segmentation over 1 crop or overlapping sub-crops, reusing self.session.
            let sub_count = plan.sub_crops.len();
            stats.total_sub_crops += sub_count;

            let infer_outcome = self.infer_region_crop(
                &crop_buf,
                &plan,
                img_size,
                threshold,
                config,
                limits,
                &mut timing,
            );

            let (prob_map, raw_mask) = match infer_outcome {
                Ok(pair) => pair,
                Err(err) => {
                    warn!(region_id = %det.id, error = %err, "region segmentation inference failed");
                    stats.failed_regions += 1;
                    region_records.push(build_failed_record(
                        det,
                        &self.manifest,
                        threshold,
                        config.preset,
                        err.to_string(),
                        reg_start.elapsed().as_secs_f64() * 1000.0,
                    ));
                    continue;
                }
            };

            let t_ref = Instant::now();
            let refinement = refine_binary_mask(
                &raw_mask,
                det.class,
                config.preset,
                plan.allowed_local_rect,
                &config.refinement,
            )?;
            let protection = apply_artwork_protection(
                &crop_buf,
                &raw_mask,
                &refinement.refined_mask,
                det.class,
                plan.parent_bubble_local_rect,
                config.refinement.enable_protection,
            )?;
            let final_mask = protection.protected_mask.clone();
            timing.refinement_ms += t_ref.elapsed().as_secs_f64() * 1000.0;

            let t_qual = Instant::now();
            let (quality, auto_eligible) = evaluate_mask_quality(
                det,
                &prob_map,
                &final_mask,
                &refinement,
                &protection,
                plan.extreme_aspect_ratio,
                config.free_text_policy,
                &config.refinement,
                &config.quality,
            );
            timing.quality_analysis_ms += t_qual.elapsed().as_secs_f64() * 1000.0;

            stats.segmented_regions += 1;
            if quality.mask_pixel_count == 0 {
                stats.empty_masks += 1;
            }
            if quality.requires_review {
                stats.review_required_regions += 1;
            }
            if auto_eligible {
                stats.automatic_cleaning_eligible_regions += 1;
            }

            let t_comp = Instant::now();
            if let Some(composer) = &mut page_composer {
                composer.compose_region(
                    plan.expanded_crop_rect,
                    &final_mask,
                    auto_eligible,
                    quality.requires_review,
                    if config.generate_debug_artifacts {
                        Some(&protection.protected_area_mask)
                    } else {
                        None
                    },
                )?;
            }
            timing.composition_ms += t_comp.elapsed().as_secs_f64() * 1000.0;

            let mut mask_asset = None;
            let mut raw_mask_asset = None;
            let mut debug_artifacts = None;

            if let Some(dir) = output_dir {
                let t_io = Instant::now();
                let rel_mask = format!("masks/{}.png", sanitize_region_filename(&det.id));
                mask_asset = Some(save_binary_mask_png(
                    &final_mask,
                    dir,
                    &rel_mask,
                    plan.expanded_crop_rect.x0(),
                    plan.expanded_crop_rect.y0(),
                    "refined_binary_text_mask",
                    config.overwrite,
                    limits,
                )?);

                if config.generate_debug_artifacts {
                    let safe_id = sanitize_region_filename(&det.id);
                    let raw_rel = format!("debug/{safe_id}_raw_mask.png");
                    let ref_rel = format!("debug/{safe_id}_refined_mask.png");
                    let crop_rel = format!("debug/{safe_id}_crop.png");
                    let ov_rel = format!("debug/{safe_id}_overlay.png");

                    raw_mask_asset = Some(save_binary_mask_png(
                        &raw_mask,
                        dir,
                        &raw_rel,
                        plan.expanded_crop_rect.x0(),
                        plan.expanded_crop_rect.y0(),
                        "raw_binary_text_mask",
                        config.overwrite,
                        limits,
                    )?);
                    save_binary_mask_png(
                        &final_mask,
                        dir,
                        &ref_rel,
                        plan.expanded_crop_rect.x0(),
                        plan.expanded_crop_rect.y0(),
                        "refined_binary_text_mask",
                        config.overwrite,
                        limits,
                    )?;

                    let png_opts = SaveOptions {
                        format: OutputFormat::Png {
                            compression: PngCompression::Fast,
                        },
                        overwrite: config.overwrite,
                        jpeg_alpha_background: [255, 255, 255],
                        verify_after_save: true,
                    };
                    let dbg_dir = dir.join("debug");
                    std::fs::create_dir_all(&dbg_dir)
                        .map_err(|err| SegmentationError::io(&dbg_dir, err))?;
                    save_image_file(&crop_buf, &dir.join(&crop_rel), None, &png_opts, limits)?;

                    let empty_mask = MaskBuffer::zeros(final_mask.size(), MaskKind::Binary)?;
                    let (auto_m, rev_m) = if quality.requires_review {
                        (&empty_mask, &final_mask)
                    } else {
                        (&final_mask, &empty_mask)
                    };
                    let region_ov = render_mask_overlay(
                        &crop_buf,
                        auto_m,
                        rev_m,
                        Some(&protection.protected_area_mask),
                        config.overlay_alpha,
                        None,
                    )?;
                    save_image_file(&region_ov, &dir.join(&ov_rel), None, &png_opts, limits)?;

                    let heatmap_path = if config.generate_heatmaps {
                        let hm_rel = format!("debug/{safe_id}_heatmap.png");
                        let hm_img = render_probability_heatmap(&prob_map)?;
                        save_image_file(&hm_img, &dir.join(&hm_rel), None, &png_opts, limits)?;
                        Some(hm_rel)
                    } else {
                        None
                    };

                    debug_artifacts = Some(RegionDebugArtifacts {
                        crop_path: crop_rel,
                        raw_mask_path: raw_rel,
                        refined_mask_path: ref_rel,
                        overlay_path: ov_rel,
                        heatmap_path,
                    });
                }
                timing.io_ms += t_io.elapsed().as_secs_f64() * 1000.0;
            }

            let expanded_ser = SerializedRect {
                x0: plan.expanded_crop_rect.x0(),
                y0: plan.expanded_crop_rect.y0(),
                x1: plan.expanded_crop_rect.x1(),
                y1: plan.expanded_crop_rect.y1(),
            };
            let actual_mask_rect = quality.mask_bbox_local.map(|loc| SerializedRect {
                x0: plan.expanded_crop_rect.x0() + loc.x0,
                y0: plan.expanded_crop_rect.y0() + loc.y0,
                x1: plan.expanded_crop_rect.x0() + loc.x1,
                y1: plan.expanded_crop_rect.y0() + loc.y1,
            });

            region_records.push(SegmentationRegionRecord {
                region_id: det.id.clone(),
                source_detection_id: det.id.clone(),
                source_class: det.class,
                parent_bubble_id: det.parent_bubble_id.clone(),
                status: RegionSegmentationStatus::Segmented,
                automatic_cleaning_eligible: auto_eligible,
                original_bbox: det.bbox,
                expanded_crop_rect: Some(expanded_ser),
                actual_mask_rect,
                sub_crop_count: sub_count,
                model_id: self.manifest.model_id.clone(),
                model_revision: self.manifest.revision.clone(),
                model_sha256: self.manifest.sha256.clone(),
                threshold_used: threshold,
                preset_used: if det.class == DetectionClass::FreeText
                    && config.preset != MaskPreset::Raw
                {
                    MaskPreset::Conservative
                } else {
                    config.preset
                },
                mask: mask_asset,
                raw_mask: raw_mask_asset,
                debug_artifacts,
                quality: Some(quality),
                error: None,
                skip_reason: None,
                processing_ms: reg_start.elapsed().as_secs_f64() * 1000.0,
            });
            // `prob_map`, `crop_buf`, `raw_mask`, `final_mask` drop here immediately!
        }

        let mut page_masks = PageMaskAssets::default();
        if let (Some(dir), Some(composer)) = (output_dir, page_composer) {
            let t_io = Instant::now();
            let (cand_mask, auto_mask, rev_mask, prot_mask) = composer.finish()?;

            page_masks.candidate_mask = Some(save_binary_mask_png(
                &cand_mask,
                dir,
                "page_candidate_mask.png",
                0,
                0,
                "page_candidate_binary_mask",
                config.overwrite,
                limits,
            )?);
            page_masks.automatic_cleaning_mask = Some(save_binary_mask_png(
                &auto_mask,
                dir,
                "page_automatic_cleaning_mask.png",
                0,
                0,
                "page_automatic_cleaning_binary_mask",
                config.overwrite,
                limits,
            )?);
            page_masks.review_mask = Some(save_binary_mask_png(
                &rev_mask,
                dir,
                "page_review_mask.png",
                0,
                0,
                "page_review_binary_mask",
                config.overwrite,
                limits,
            )?);

            let png_opts = SaveOptions {
                format: OutputFormat::Png {
                    compression: PngCompression::Fast,
                },
                overwrite: config.overwrite,
                jpeg_alpha_background: [255, 255, 255],
                verify_after_save: true,
            };
            let ov_img = render_mask_overlay(
                image,
                &auto_mask,
                &rev_mask,
                prot_mask.as_ref(),
                config.overlay_alpha,
                config.max_overlay_dimension,
            )?;
            save_image_file(
                &ov_img,
                &dir.join("page_mask_overlay.png"),
                None,
                &png_opts,
                limits,
            )?;
            page_masks.mask_overlay_path = Some("page_mask_overlay.png".to_owned());

            if config.generate_debug_artifacts {
                let empty_auto = MaskBuffer::zeros(img_size, MaskKind::Binary)?;
                let rev_ov = render_mask_overlay(
                    image,
                    &empty_auto,
                    &rev_mask,
                    prot_mask.as_ref(),
                    config.overlay_alpha,
                    config.max_overlay_dimension,
                )?;
                save_image_file(
                    &rev_ov,
                    &dir.join("page_review_overlay.png"),
                    None,
                    &png_opts,
                    limits,
                )?;
                page_masks.review_overlay_path = Some("page_review_overlay.png".to_owned());
            }

            timing.io_ms += t_io.elapsed().as_secs_f64() * 1000.0;
        }

        timing.total_ms = total_start.elapsed().as_secs_f64() * 1000.0;

        let result = SegmentationResult {
            schema_version: SEGMENTATION_SCHEMA_VERSION,
            image: SourceImageIdentity {
                width: img_size.width(),
                height: img_size.height(),
                pixel_format: format!("{:?}", image.format()).to_ascii_lowercase(),
                image_fingerprint_sha256: actual_fp,
                detection_fingerprint_verified: detection_fp_verified,
            },
            detection_source: DetectionSourceRef {
                detection_schema_version: detections.schema_version,
                detector_model_id: detections.model.id.clone(),
                detector_model_revision: detections.model.revision.clone(),
                total_detection_regions: detections.regions.len(),
            },
            model: SegmentationModelSummary {
                id: self.manifest.model_id.clone(),
                revision: self.manifest.revision.clone(),
                sha256: self.manifest.sha256.clone(),
                architecture: self.manifest.architecture.clone(),
                license: self.manifest.license.clone(),
                input_size: self.contract.input_size,
            },
            execution: SegmentationExecutionSummary {
                requested_device: config.device.to_string(),
                effective_provider: self.session.effective_provider().to_string(),
                fallback_reason: self.fallback_reason().map(ToOwned::to_owned),
                threshold,
                threshold_comparison: self.contract.threshold_comparison,
                postprocess_order: config.postprocess_order,
                preset: config.preset,
                free_text_policy: config.free_text_policy,
            },
            statistics: stats,
            timing_ms: timing,
            page_masks,
            regions: region_records,
        };

        if let Some(dir) = output_dir {
            let result_path = dir.join("result.json");
            if result_path.exists() && !config.overwrite {
                return Err(SegmentationError::Io {
                    path: result_path,
                    source: std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "result.json already exists; pass `--overwrite` to replace",
                    ),
                });
            }
            let json = result.to_json_pretty()?;
            std::fs::write(&result_path, json)
                .map_err(|err| SegmentationError::io(&result_path, err))?;
        }

        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn infer_region_crop(
        &mut self,
        crop_buf: &ImageBuffer,
        plan: &crate::preprocessing::RegionCropPlan,
        source_image_size: ImageSize,
        threshold: f32,
        config: &SegmentationConfig,
        limits: &ImageLimits,
        timing: &mut SegmentationTimingMs,
    ) -> SegmentationResultError<(ProbabilityMap, MaskBuffer)> {
        if plan.sub_crops.len() == 1 {
            let t_pre = Instant::now();
            let prep = prepare_segmentation_input(
                crop_buf,
                plan.expanded_crop_rect.x0(),
                plan.expanded_crop_rect.y0(),
                source_image_size,
                &self.contract,
                limits,
            )?;
            timing.preprocessing_ms += t_pre.elapsed().as_secs_f64() * 1000.0;

            let raw_out = self.session.run_named(&[(
                self.contract.input_name.as_str(),
                TensorInput::UInt8 {
                    shape: &prep.tensor.shape,
                    data: &prep.tensor.data,
                },
            )])?;
            timing.inference_ms += raw_out.duration.as_secs_f64() * 1000.0;

            let t_post = Instant::now();
            let (out_shape, out_data) = raw_out.get_f32(&self.contract.output_name)?;
            let decoded = decode_probability_output(
                out_shape,
                out_data,
                &prep.resize,
                threshold,
                self.contract.threshold_comparison,
                config.postprocess_order,
            )?;
            timing.postprocessing_ms += t_post.elapsed().as_secs_f64() * 1000.0;
            return Ok((decoded.probability_map, decoded.raw_binary_mask));
        }

        // Multi sub-crop mode for extreme aspect ratio regions:
        // Merge sub-crop probability maps via pixel-wise maximum and binary masks via union.
        let crop_size = crop_buf.size();
        let mut merged_prob = ProbabilityMap::zeros(crop_size)?;
        let mut merged_bin =
            vec![0u8; (crop_size.width() as usize) * (crop_size.height() as usize)];
        let crop_w = crop_size.width() as usize;

        for sub in &plan.sub_crops {
            let sub_img = crop_buf.crop(sub.local_rect, CropBoundsPolicy::Strict)?;
            let t_pre = Instant::now();
            let prep = prepare_segmentation_input(
                &sub_img,
                plan.expanded_crop_rect.x0() + sub.local_rect.x0(),
                plan.expanded_crop_rect.y0() + sub.local_rect.y0(),
                source_image_size,
                &self.contract,
                limits,
            )?;
            timing.preprocessing_ms += t_pre.elapsed().as_secs_f64() * 1000.0;

            let raw_out = self.session.run_named(&[(
                self.contract.input_name.as_str(),
                TensorInput::UInt8 {
                    shape: &prep.tensor.shape,
                    data: &prep.tensor.data,
                },
            )])?;
            timing.inference_ms += raw_out.duration.as_secs_f64() * 1000.0;

            let t_post = Instant::now();
            let (out_shape, out_data) = raw_out.get_f32(&self.contract.output_name)?;
            let decoded = decode_probability_output(
                out_shape,
                out_data,
                &prep.resize,
                threshold,
                self.contract.threshold_comparison,
                config.postprocess_order,
            )?;
            merged_prob.merge_max_at(&decoded.probability_map, sub.local_rect)?;

            let sb = decoded.raw_binary_mask.as_bytes();
            let sw = sub.local_rect.width() as usize;
            let sh = sub.local_rect.height() as usize;
            let sx0 = sub.local_rect.x0() as usize;
            let sy0 = sub.local_rect.y0() as usize;
            for ry in 0..sh {
                let dst_row = (sy0 + ry) * crop_w + sx0;
                let src_row = ry * sw;
                for rx in 0..sw {
                    if sb[src_row + rx] != 0 {
                        merged_bin[dst_row + rx] = 255;
                    }
                }
            }
            timing.postprocessing_ms += t_post.elapsed().as_secs_f64() * 1000.0;
        }

        let merged_mask = MaskBuffer::from_raw(crop_size, MaskKind::Binary, merged_bin)?;
        Ok((merged_prob, merged_mask))
    }
}

/// Validates source image dimensions and canonical fingerprint against a `DetectionResult`.
pub fn validate_source_image_match(
    image_size: ImageSize,
    actual_fingerprint: &str,
    detections: &DetectionResult,
    policy: SourceValidationPolicy,
) -> SegmentationResultError<bool> {
    if detections.image.width != image_size.width()
        || detections.image.height != image_size.height()
    {
        return Err(SegmentationError::SourceImageMismatch {
            detail: format!(
                "image is {}x{}, but detection result targets {}x{}",
                image_size.width(),
                image_size.height(),
                detections.image.width,
                detections.image.height
            ),
        });
    }

    match detections.image.source_fingerprint.as_deref() {
        Some(expected_fp) => {
            if expected_fp != actual_fingerprint {
                return Err(SegmentationError::SourceImageMismatch {
                    detail: format!(
                        "image pixel fingerprint ({}) does not match detection result fingerprint ({})",
                        &actual_fingerprint[..16.min(actual_fingerprint.len())],
                        &expected_fp[..16.min(expected_fp.len())]
                    ),
                });
            }
            Ok(true)
        }
        None => match policy {
            SourceValidationPolicy::Strict => Err(SegmentationError::UnverifiedSourceImage {
                detail: format!(
                    "dimensions match ({}x{}) but legacy detection JSON has no source_fingerprint",
                    image_size.width(),
                    image_size.height()
                ),
            }),
            SourceValidationPolicy::AllowUnverifiedLegacy => {
                warn!(
                    width = image_size.width(),
                    height = image_size.height(),
                    "proceeding with legacy detection JSON lacking source_fingerprint by explicit override"
                );
                Ok(false)
            }
        },
    }
}

fn sanitize_region_filename(region_id: &str) -> String {
    let mut out = String::with_capacity(region_id.len());
    for ch in region_id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "region".to_owned()
    } else {
        out
    }
}

fn build_failed_record(
    det: &DetectionRegion,
    manifest: &ModelManifest,
    threshold: f32,
    preset: MaskPreset,
    error_msg: String,
    processing_ms: f64,
) -> SegmentationRegionRecord {
    SegmentationRegionRecord {
        region_id: det.id.clone(),
        source_detection_id: det.id.clone(),
        source_class: det.class,
        parent_bubble_id: det.parent_bubble_id.clone(),
        status: RegionSegmentationStatus::Failed,
        automatic_cleaning_eligible: false,
        original_bbox: det.bbox,
        expanded_crop_rect: None,
        actual_mask_rect: None,
        sub_crop_count: 0,
        model_id: manifest.model_id.clone(),
        model_revision: manifest.revision.clone(),
        model_sha256: manifest.sha256.clone(),
        threshold_used: threshold,
        preset_used: preset,
        mask: None,
        raw_mask: None,
        debug_artifacts: None,
        quality: Some(MaskQualityReport {
            mask_pixel_count: 0,
            raw_pixel_count: 0,
            refined_pixel_count: 0,
            crop_total_pixels: 0,
            mask_coverage_ratio: 0.0,
            raw_vs_refined_expansion_ratio: 0.0,
            mask_bbox_local: None,
            connected_component_count: 0,
            small_component_count: 0,
            boundary_contact_pixels: 0,
            boundary_contact_ratio: 0.0,
            mean_foreground_probability: None,
            uncertain_pixel_ratio: 0.0,
            outside_allowed_clipped_pixels: 0,
            protected_excluded_pixels: 0,
            high_gradient_overlap_ratio: 0.0,
            bubble_contour_verified: false,
            heuristic_quality_score: 0.0,
            requires_review: true,
            review_reasons: vec![MaskReviewReason::InvalidModelOutput],
        }),
        error: Some(error_msg),
        skip_reason: None,
        processing_ms,
    }
}
