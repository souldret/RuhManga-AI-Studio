//! Region-level real AI reprocessing hooks:
//! - Isolated single-region OCR via `WorkerSupervisor::send_request` (`WorkerOperation::Recognize`)
//!   strictly on the immutable original image (never reads from cleaned image!).
//! - Single-region AI retranslation via `TranslationEngine` / local `llama-server` with all 7
//!   Turkish instruction profiles and neighboring reading-order context.
//! - Single-region cleaning via model-free classical methods (`SolidFill`, `Gradient`,
//!   `ClassicalInpainting`) or isolated `WorkerSupervisor` LaMa AI (`WorkerOperation::Inpaint`).
//!
//! Every operation produces a non-destructive candidate tagged with `base_revision` so stale
//! responses NEVER overwrite newer manual edits!

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use ruhmanga_cleaner::{
    CleanerConfig, CleaningMode, CleaningStrategy, FreeTextCleaningPolicy,
    analyze_region_background, classical_inpaint_region, compute_context_crop,
    gradient_reconstruct_region, project_local_mask_to_crop, select_strategy_for_mode,
    solid_fill_region,
};
use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionClass, DetectionConfig, DetectionRegion, DetectionResult,
    DetectionStatistics, DetectionTimingMs, ExecutionSummary, ImageRefSummary, ModelRefSummary,
    compute_image_fingerprint,
};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, MaskBuffer, MaskKind, PixelRect, decode_image_file,
};
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{OcrConfig, OcrLanguage, OcrResult};
use ruhmanga_pipeline::{CancellationToken, WorkerSupervisor, ocr_lang_to_translation_lang};
use ruhmanga_segmentation::{
    DetectionSourceRef, MaskAssetRef, MaskPreset, MaskQualityReport, PageMaskAssets,
    PostprocessOrder, RegionSegmentationStatus, SEGMENTATION_SCHEMA_VERSION,
    SegmentationExecutionSummary, SegmentationModelSummary, SegmentationRegionRecord,
    SegmentationResult, SegmentationStatistics, SegmentationTimingMs, SerializedRect,
    SourceImageIdentity, ThresholdComparison,
};
use ruhmanga_translation::{
    SeriesContextFile, TranslationConfig, TranslationDevice, TranslationEngine, TranslationProfile,
};
use ruhmanga_worker_protocol::{InpaintStagePayload, StageWorkPayload, WorkerOperation};
use serde::{Deserialize, Serialize};

use crate::coordinates::ImageRect;
use crate::document::{AiCandidateKind, AiCandidateRecord, EditableRegion, EditorDocument};
use crate::error::{EditorError, EditorResult};
use crate::storage::EditorWorkspace;

/// Retranslation modes exposed in the Turkish editor Translation panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RetranslateAction {
    #[default]
    Retranslate,
    MoreNatural,
    Shorter,
    MoreFormal,
    MoreCasual,
    PreserveTerms,
    CustomInstruction,
}

impl RetranslateAction {
    #[must_use]
    pub const fn label_tr(self) -> &'static str {
        match self {
            Self::Retranslate => "Yeniden Çevir",
            Self::MoreNatural => "Daha Doğal Türkçe",
            Self::Shorter => "Daha Kısa Alternatif",
            Self::MoreFormal => "Daha Resmî",
            Self::MoreCasual => "Daha Samimi",
            Self::PreserveTerms => "Terimleri Koru",
            Self::CustomInstruction => "Özel Talimatla Çevir",
        }
    }

    #[must_use]
    pub fn instruction_hint(self, custom: Option<&str>) -> Option<String> {
        match self {
            Self::Retranslate => None,
            Self::MoreNatural => Some(
                "Translate into idiomatic, natural Turkish manga dialogue while preserving exact meaning."
                    .to_owned(),
            ),
            Self::Shorter => Some(
                "Produce a concise Turkish translation suitable for a tight speech bubble without dropping key facts."
                    .to_owned(),
            ),
            Self::MoreFormal => Some(
                "Use polite, formal Turkish register (siz/resmî ton) without altering meaning."
                    .to_owned(),
            ),
            Self::MoreCasual => Some(
                "Use casual, natural conversational Turkish (sen/samimi ton) without altering meaning."
                    .to_owned(),
            ),
            Self::PreserveTerms => Some(
                "Strictly preserve proper names, character names, attack/skill names, and terminology."
                    .to_owned(),
            ),
            Self::CustomInstruction => custom
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
        }
    }
}

/// Requested cleaner mode for single-region cleaning in the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegionCleanMethod {
    #[default]
    Auto,
    SolidFill,
    Gradient,
    ClassicalInpainting,
    #[serde(rename = "lama_ai")]
    LaMaAi,
}

/// Executes REAL isolated single-region OCR via `WorkerSupervisor` strictly on the immutable
/// original image (never cleaned image, never full-page detection).
pub fn run_region_ocr_via_worker(
    doc: &EditorDocument,
    region: &EditableRegion,
    workspace: &EditorWorkspace,
    supervisor: &Arc<WorkerSupervisor>,
    language_override: Option<OcrLanguage>,
    device: ComputeDevice,
    cancel: &CancellationToken,
) -> EditorResult<AiCandidateRecord> {
    let lang = language_override.unwrap_or(region.ocr.language);
    let staging = workspace.root_dir.join("staging_ocr").join(format!(
        "{}_{}",
        region.region_id,
        ruhmanga_resources::current_unix_ms()
    ));
    fs::create_dir_all(&staging).map_err(|e| EditorError::io(&staging, e))?;

    let det_doc = build_single_region_detection_result(doc, region);
    let det_path = staging.join("single_detection.json");
    let det_bytes =
        serde_json::to_vec_pretty(&det_doc).map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("serialize single-region detection: {e}"),
        })?;
    fs::write(&det_path, det_bytes).map_err(|e| EditorError::io(&det_path, e))?;

    let ocr_cfg = OcrConfig {
        device,
        language: lang,
        ..OcrConfig::default()
    };
    let ocr_cfg_json =
        serde_json::to_string(&ocr_cfg).map_err(|e| EditorError::ReprocessingFailed {
            detail: e.to_string(),
        })?;
    let limits_json = serde_json::to_string(&ImageLimits::default()).map_err(|e| {
        EditorError::ReprocessingFailed {
            detail: e.to_string(),
        }
    })?;

    let op = WorkerOperation::Recognize(StageWorkPayload {
        model_id: "auto".to_owned(),
        device: format!("{device:?}").to_ascii_lowercase(),
        cuda_device_id: 0,
        input_image_path: doc.source_image_path.display().to_string(),
        output_dir: staging.display().to_string(),
        detections_json_path: Some(det_path.display().to_string()),
        segmentation_json_path: None,
        segmentation_dir: None,
        stage_config_json: ocr_cfg_json,
        image_limits_json: limits_json,
        debug_enabled: false,
        intra_threads: None,
        inter_threads: Some(1),
        cuda_memory_limit_bytes: None,
    });

    let req_id = format!("ed-ocr-{}", ruhmanga_resources::current_unix_ms());
    let resp = supervisor
        .send_request(
            Some(&doc.job_id),
            op,
            Duration::from_secs(180),
            cancel,
            true,
        )
        .map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("region OCR worker failed: {e}"),
        })?;

    if !resp.ok {
        let _ = fs::remove_dir_all(&staging);
        return Err(EditorError::ReprocessingFailed {
            detail: resp
                .error
                .map_or_else(|| "worker returned error".to_owned(), |e| e.message),
        });
    }

    let result_path = staging.join("result.json");
    let raw = fs::read_to_string(&result_path).map_err(|e| EditorError::io(&result_path, e))?;
    let ocr_res: OcrResult =
        serde_json::from_str(&raw).map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("invalid OCR result JSON: {e}"),
        })?;
    let _ = fs::remove_dir_all(&staging);

    let rec = ocr_res
        .regions
        .into_iter()
        .find(|r| r.source_detection_id == region.region_id)
        .ok_or_else(|| EditorError::ReprocessingFailed {
            detail: format!("OCR output did not include region `{}`", region.region_id),
        })?;

    Ok(AiCandidateRecord {
        candidate_id: format!("cand-ocr-{}", ruhmanga_resources::current_unix_ms()),
        request_id: req_id,
        kind: AiCandidateKind::RegionOcr,
        region_id: region.region_id.clone(),
        base_revision: doc.revision,
        stale: false,
        stale_reason: None,
        instruction_label: format!("Bölgesel OCR ({lang:?})"),
        proposed_text: Some(rec.normalized_text),
        proposed_cleaned_asset: None,
        proposed_mask_asset: None,
        proposed_rect: None,
        proposed_strategy: None,
        model_id: Some(rec.model_id),
        created_unix_ms: ruhmanga_resources::current_unix_ms(),
    })
}

/// Executes REAL single-region AI retranslation via local `llama-server` (`TranslationEngine`),
/// injecting reading-order neighbor context and the requested Turkish style instruction.
#[allow(clippy::too_many_arguments)]
pub fn run_region_retranslation_local(
    doc: &EditorDocument,
    region: &EditableRegion,
    registry: &ModelRegistry,
    storage: &ModelStorage,
    action: RetranslateAction,
    custom_instruction: Option<&str>,
    profile_override: Option<TranslationProfile>,
    model_id_override: Option<&str>,
) -> EditorResult<AiCandidateRecord> {
    let source_text = region.ocr.effective_text().trim();
    if source_text.is_empty() {
        return Err(EditorError::ValidationFailed {
            detail: "cannot retranslate empty source OCR text".to_owned(),
        });
    }

    let profile = profile_override.unwrap_or(region.translation.profile);
    let mut cfg = TranslationConfig {
        device: TranslationDevice::Auto,
        profile,
        model_id: model_id_override
            .map(ToOwned::to_owned)
            .or_else(|| region.translation.model_id.clone()),
        use_cache: false,
        custom_profile_instructions: action.instruction_hint(custom_instruction),
        ..TranslationConfig::default()
    };
    cfg.source_language = ocr_lang_to_translation_lang(region.ocr.language);

    let mut neighbor_notes = Vec::new();
    for other in &doc.regions {
        if other.region_id != region.region_id && !other.excluded {
            let txt = other.ocr.effective_text().trim();
            if !txt.is_empty() {
                neighbor_notes.push(format!("[{}] {}", other.region_id, txt));
            }
        }
    }
    let series_ctx = if neighbor_notes.is_empty() {
        None
    } else {
        Some(SeriesContextFile {
            series_title: None,
            chapter_summary: Some(format!(
                "Surrounding page bubbles for context: {}",
                neighbor_notes
                    .into_iter()
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(" | ")
            )),
            ..SeriesContextFile::default()
        })
    };

    let mut engine = TranslationEngine::start_local(registry.clone(), storage.clone(), cfg)
        .map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("local translation runtime failed to start: {e}"),
        })?;
    let res = engine
        .translate_single_text(
            source_text,
            ocr_lang_to_translation_lang(region.ocr.language),
            None,
            series_ctx.as_ref(),
        )
        .map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("region retranslation failed: {e}"),
        })?;

    let unit = res
        .regions
        .into_iter()
        .next()
        .ok_or_else(|| EditorError::ReprocessingFailed {
            detail: "translation engine returned no unit".to_owned(),
        })?;
    let translated = unit
        .translated_text
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| EditorError::ReprocessingFailed {
            detail: "translation engine returned empty Turkish text".to_owned(),
        })?;

    Ok(AiCandidateRecord {
        candidate_id: format!("cand-tr-{}", ruhmanga_resources::current_unix_ms()),
        request_id: format!("ed-tr-{}", ruhmanga_resources::current_unix_ms()),
        kind: AiCandidateKind::RegionTranslation,
        region_id: region.region_id.clone(),
        base_revision: doc.revision,
        stale: false,
        stale_reason: None,
        instruction_label: action.label_tr().to_owned(),
        proposed_text: Some(translated),
        proposed_cleaned_asset: None,
        proposed_mask_asset: None,
        proposed_rect: None,
        proposed_strategy: None,
        model_id: Some(res.model.id),
        created_unix_ms: ruhmanga_resources::current_unix_ms(),
    })
}

/// Executes REAL single-region cleaning strictly on the selected region's edited effective mask!
#[allow(clippy::too_many_arguments)]
pub fn run_region_cleaning(
    doc: &EditorDocument,
    region: &EditableRegion,
    workspace: &EditorWorkspace,
    supervisor: &Arc<WorkerSupervisor>,
    method: RegionCleanMethod,
    device: ComputeDevice,
    cancel: &CancellationToken,
) -> EditorResult<AiCandidateRecord> {
    let mask_state = region
        .mask
        .as_ref()
        .ok_or_else(|| EditorError::InvalidMask {
            detail: format!("region `{}` has no editable mask yet", region.region_id),
        })?;
    let eff_rel =
        mask_state
            .effective_asset
            .as_deref()
            .ok_or_else(|| EditorError::InvalidMask {
                detail: format!("region `{}` effective mask is empty", region.region_id),
            })?;
    let eff_img = workspace.load_verified_png_asset(eff_rel)?;
    let original = decode_image_file(&doc.source_image_path, &ImageLimits::default())
        .map_err(|e| EditorError::SourceMismatch {
            detail: e.to_string(),
        })?
        .buffer;

    let rect = mask_state.rect;
    let region_pr =
        PixelRect::from_xywh(rect.x0, rect.y0, rect.width(), rect.height()).map_err(|e| {
            EditorError::InvalidGeometry {
                detail: e.to_string(),
            }
        })?;
    let crop_pr = compute_context_crop(region_pr, original.size(), 16).map_err(|e| {
        EditorError::ReprocessingFailed {
            detail: e.to_string(),
        }
    })?;

    let crop_box = ImageRect::new(
        crop_pr.x0(),
        crop_pr.y0(),
        crop_pr.x0() + crop_pr.width(),
        crop_pr.y0() + crop_pr.height(),
    )?;
    let orig_crop = crate::compositor::crop_canvas_tile(&original, crop_box)?;

    let local_mask = MaskBuffer::from_raw(
        eff_img.size(),
        MaskKind::Binary,
        eff_img.as_bytes().to_vec(),
    )
    .map_err(|e| EditorError::InvalidMask {
        detail: e.to_string(),
    })?;
    let crop_mask = project_local_mask_to_crop(region_pr, &local_mask, crop_pr).map_err(|e| {
        EditorError::InvalidMask {
            detail: e.to_string(),
        }
    })?;

    let cln_cfg = CleanerConfig::default();
    let parent_pr = if region.parent_bubble_id.is_some() {
        Some(crop_pr)
    } else {
        None
    };
    let bg = analyze_region_background(&orig_crop, &crop_mask, &crop_mask, parent_pr, &cln_cfg)
        .map_err(|e| EditorError::ReprocessingFailed {
            detail: e.to_string(),
        })?;

    let chosen_strategy = match method {
        RegionCleanMethod::SolidFill => CleaningStrategy::SolidFill,
        RegionCleanMethod::Gradient => CleaningStrategy::GradientReconstruction,
        RegionCleanMethod::ClassicalInpainting => CleaningStrategy::ClassicalInpainting,
        RegionCleanMethod::LaMaAi => CleaningStrategy::LaMaAi,
        RegionCleanMethod::Auto => {
            let (st, _) = select_strategy_for_mode(
                bg.background_class,
                mask_state.effective_pixel_count,
                &cln_cfg,
            );
            st
        }
    };

    let (cleaned_crop, actual_strategy, model_id) = match chosen_strategy {
        CleaningStrategy::SolidFill => {
            let out = solid_fill_region(&orig_crop, &crop_mask, bg.median_rgb).map_err(|e| {
                EditorError::ReprocessingFailed {
                    detail: e.to_string(),
                }
            })?;
            (out, CleaningStrategy::SolidFill, None)
        }
        CleaningStrategy::GradientReconstruction => {
            match gradient_reconstruct_region(&orig_crop, &crop_mask, &crop_mask, 32.0) {
                Ok(out) => (out.crop, CleaningStrategy::GradientReconstruction, None),
                Err(_) => {
                    let out =
                        solid_fill_region(&orig_crop, &crop_mask, bg.median_rgb).map_err(|e| {
                            EditorError::ReprocessingFailed {
                                detail: e.to_string(),
                            }
                        })?;
                    (out, CleaningStrategy::SolidFill, None)
                }
            }
        }
        CleaningStrategy::ClassicalInpainting => {
            let out = classical_inpaint_region(&orig_crop, &crop_mask, &crop_mask, 96, None)
                .map_err(|e| EditorError::ReprocessingFailed {
                    detail: e.to_string(),
                })?;
            (out, CleaningStrategy::ClassicalInpainting, None)
        }
        CleaningStrategy::LaMaAi => {
            let out = run_single_region_lama_via_worker(
                doc, region, workspace, supervisor, &crop_mask, crop_box, device, cancel,
            )?;
            (
                out,
                CleaningStrategy::LaMaAi,
                Some(ruhmanga_models::DEFAULT_INPAINTING_MODEL_ID.to_owned()),
            )
        }
        _ => {
            let out = solid_fill_region(&orig_crop, &crop_mask, bg.median_rgb).map_err(|e| {
                EditorError::ReprocessingFailed {
                    detail: e.to_string(),
                }
            })?;
            (out, CleaningStrategy::SolidFill, None)
        }
    };

    let cleaned_rel = workspace.store_png_asset(&cleaned_crop)?;
    let mask_buf_img = crate::masks::binary_plane_to_image(
        crop_box.width(),
        crop_box.height(),
        crop_mask.as_bytes().to_vec(),
    )?;
    let mask_rel = workspace.store_png_asset(&mask_buf_img)?;

    Ok(AiCandidateRecord {
        candidate_id: format!("cand-clean-{}", ruhmanga_resources::current_unix_ms()),
        request_id: format!("ed-clean-{}", ruhmanga_resources::current_unix_ms()),
        kind: AiCandidateKind::RegionCleaning,
        region_id: region.region_id.clone(),
        base_revision: doc.revision,
        stale: false,
        stale_reason: None,
        instruction_label: format!("Bölgesel Temizleme ({actual_strategy:?})"),
        proposed_text: None,
        proposed_cleaned_asset: Some(cleaned_rel),
        proposed_mask_asset: Some(mask_rel),
        proposed_rect: Some(crop_box),
        proposed_strategy: Some(actual_strategy),
        model_id,
        created_unix_ms: ruhmanga_resources::current_unix_ms(),
    })
}

#[allow(clippy::too_many_arguments)]
fn run_single_region_lama_via_worker(
    doc: &EditorDocument,
    region: &EditableRegion,
    workspace: &EditorWorkspace,
    supervisor: &Arc<WorkerSupervisor>,
    crop_mask: &MaskBuffer,
    crop_box: ImageRect,
    device: ComputeDevice,
    cancel: &CancellationToken,
) -> EditorResult<ImageBuffer> {
    let staging = workspace.root_dir.join("staging_clean").join(format!(
        "{}_{}",
        region.region_id,
        ruhmanga_resources::current_unix_ms()
    ));
    let seg_dir = staging.join("seg");
    let masks_dir = seg_dir.join("masks");
    let out_dir = staging.join("out");
    fs::create_dir_all(&masks_dir).map_err(|e| EditorError::io(&masks_dir, e))?;
    fs::create_dir_all(&out_dir).map_err(|e| EditorError::io(&out_dir, e))?;

    let mask_rel_name = "masks/region.png";
    let mask_img = crate::masks::binary_plane_to_image(
        crop_box.width(),
        crop_box.height(),
        crop_mask.as_bytes().to_vec(),
    )?;
    let mask_bytes = ruhmanga_image::encode_image_to_bytes(
        &mask_img,
        ruhmanga_image::OutputFormat::Png {
            compression: ruhmanga_image::PngCompression::Fast,
        },
        [255, 255, 255],
    )
    .map_err(|e| EditorError::ReprocessingFailed {
        detail: e.to_string(),
    })?;
    fs::write(seg_dir.join(mask_rel_name), mask_bytes).map_err(|e| EditorError::io(&seg_dir, e))?;

    let det_doc = build_single_region_detection_result(doc, region);
    let det_path = staging.join("det.json");
    fs::write(
        &det_path,
        serde_json::to_vec(&det_doc).map_err(|e| EditorError::ReprocessingFailed {
            detail: e.to_string(),
        })?,
    )
    .map_err(|e| EditorError::io(&det_path, e))?;

    let seg_doc = build_single_region_segmentation_result(doc, region, crop_box, mask_rel_name);
    let seg_path = seg_dir.join("result.json");
    fs::write(
        &seg_path,
        serde_json::to_vec(&seg_doc).map_err(|e| EditorError::ReprocessingFailed {
            detail: e.to_string(),
        })?,
    )
    .map_err(|e| EditorError::io(&seg_path, e))?;

    let ocr_json = serde_json::json!({
        "schema_version": 1,
        "image": {
            "width": doc.image_width,
            "height": doc.image_height,
            "pixel_format": "Rgb8",
            "image_fingerprint_sha256": doc.source_image_fingerprint,
            "detection_fingerprint_verified": true
        },
        "regions": [{
            "ocr_region_id": format!("ocr-{}", region.region_id),
            "source_detection_id": region.region_id,
            "status": "recognized",
            "normalized_text": region.ocr.effective_text(),
            "quality": { "requires_review": false, "review_reasons": [] }
        }]
    });
    let ocr_path = staging.join("ocr.json");
    fs::write(&ocr_path, ocr_json.to_string()).map_err(|e| EditorError::io(&ocr_path, e))?;

    let tr_text = region
        .translation
        .effective_text()
        .unwrap_or("çeviri")
        .to_owned();
    let tr_json = serde_json::json!({
        "schema_version": 1,
        "source": {
            "image_width": doc.image_width,
            "image_height": doc.image_height,
            "image_fingerprint_sha256": doc.source_image_fingerprint
        },
        "units": [{
            "translation_id": format!("tr-{}", region.region_id),
            "source_ocr_id": format!("ocr-{}", region.region_id),
            "source_detection_id": region.region_id,
            "source_segmentation_id": format!("seg-{}", region.region_id),
            "parent_bubble_id": region.parent_bubble_id,
            "status": "translated",
            "requires_review": false,
            "raw_source_text": region.ocr.effective_text(),
            "effective_source_text": region.ocr.effective_text(),
            "translated_text": tr_text,
            "quality": {
                "requires_review": false,
                "ready_for_downstream_typesetting": true,
                "review_reasons": []
            }
        }]
    });
    let tr_path = staging.join("tr.json");
    fs::write(&tr_path, tr_json.to_string()).map_err(|e| EditorError::io(&tr_path, e))?;

    let mut cln_cfg = CleanerConfig {
        mode: CleaningMode::AiOnly,
        free_text_policy: FreeTextCleaningPolicy::AuthorizedOnly,
        overwrite_outputs: true,
        ..CleanerConfig::default()
    };
    cln_cfg.inpainting.device = device;

    let op = WorkerOperation::Inpaint(InpaintStagePayload {
        device: format!("{device:?}").to_ascii_lowercase(),
        cuda_device_id: 0,
        input_image_path: doc.source_image_path.display().to_string(),
        source_file_sha256: doc.source_file_sha256.clone(),
        detections_json_path: det_path.display().to_string(),
        segmentation_json_path: seg_path.display().to_string(),
        segmentation_dir: seg_dir.display().to_string(),
        ocr_json_path: ocr_path.display().to_string(),
        translation_json_path: tr_path.display().to_string(),
        output_dir: out_dir.display().to_string(),
        cleaner_config_json: serde_json::to_string(&cln_cfg).map_err(|e| {
            EditorError::ReprocessingFailed {
                detail: e.to_string(),
            }
        })?,
        image_limits_json: serde_json::to_string(&ImageLimits::default()).map_err(|e| {
            EditorError::ReprocessingFailed {
                detail: e.to_string(),
            }
        })?,
        intra_threads: None,
        inter_threads: Some(1),
        cuda_memory_limit_bytes: None,
    });

    let resp = supervisor
        .send_request(
            Some(&doc.job_id),
            op,
            Duration::from_secs(240),
            cancel,
            true,
        )
        .map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("isolated LaMa worker failed: {e}"),
        })?;
    if !resp.ok {
        let _ = fs::remove_dir_all(&staging);
        return Err(EditorError::ReprocessingFailed {
            detail: resp
                .error
                .map_or_else(|| "LaMa worker returned error".to_owned(), |e| e.message),
        });
    }

    let cleaned_page_path = out_dir.join("cleaned.png");
    let cleaned_full = decode_image_file(&cleaned_page_path, &ImageLimits::default())
        .map_err(|e| EditorError::ReprocessingFailed {
            detail: format!("failed to decode LaMa output: {e}"),
        })?
        .buffer;
    let _ = fs::remove_dir_all(&staging);
    crate::compositor::crop_canvas_tile(&cleaned_full, crop_box)
}

fn build_single_region_detection_result(
    doc: &EditorDocument,
    region: &EditableRegion,
) -> DetectionResult {
    let det_cfg = DetectionConfig::default();
    DetectionResult {
        schema_version: DETECTION_SCHEMA_VERSION,
        model: ModelRefSummary {
            id: "editor-region".to_owned(),
            revision: "editor".to_owned(),
            sha256: doc.source_file_sha256.clone(),
            architecture: "editor".to_owned(),
        },
        image: ImageRefSummary {
            width: doc.image_width,
            height: doc.image_height,
            source_fingerprint: Some(doc.source_image_fingerprint.clone()),
        },
        execution: ExecutionSummary {
            requested_device: "auto".to_owned(),
            effective_provider: "editor".to_owned(),
            fallback_reason: None,
            tile_mode_requested: det_cfg.tile_mode,
            tile_mode_effective: det_cfg.tile_mode,
            tile_count: 1,
            reading_order_mode: det_cfg.reading_order,
        },
        config: det_cfg,
        statistics: DetectionStatistics {
            raw_detections: 1,
            accepted_detections: 1,
            bubble_count: usize::from(region.class == DetectionClass::Bubble),
            text_in_bubble_count: usize::from(region.class == DetectionClass::TextInBubble),
            free_text_count: usize::from(region.class == DetectionClass::FreeText),
            ..DetectionStatistics::default()
        },
        timing_ms: DetectionTimingMs::default(),
        tiles: Vec::new(),
        regions: vec![DetectionRegion {
            id: region.region_id.clone(),
            class: region.class,
            raw_class_id: region.class.rtdetr_id(),
            confidence: 1.0,
            bbox: region.bbox,
            source_tile_id: None,
            model_id: "editor-region".to_owned(),
            model_revision: "editor".to_owned(),
            parent_bubble_id: region.parent_bubble_id.clone(),
            association_confidence: Some(1.0),
            reading_order_index: region.reading_order,
            review_required: false,
            review_reasons: Vec::new(),
        }],
    }
}

fn build_single_region_segmentation_result(
    doc: &EditorDocument,
    region: &EditableRegion,
    crop_box: ImageRect,
    mask_rel_name: &str,
) -> SegmentationResult {
    let rect = SerializedRect {
        x0: crop_box.x0,
        y0: crop_box.y0,
        x1: crop_box.x1,
        y1: crop_box.y1,
    };
    SegmentationResult {
        schema_version: SEGMENTATION_SCHEMA_VERSION,
        model: SegmentationModelSummary {
            id: "editor-mask".to_owned(),
            revision: "editor".to_owned(),
            sha256: doc.source_file_sha256.clone(),
            architecture: "editor".to_owned(),
            license: "UNLICENSED".to_owned(),
            input_size: 384,
        },
        image: SourceImageIdentity {
            width: doc.image_width,
            height: doc.image_height,
            pixel_format: "Rgb8".to_owned(),
            image_fingerprint_sha256: doc.source_image_fingerprint.clone(),
            detection_fingerprint_verified: true,
        },
        detection_source: DetectionSourceRef {
            detection_schema_version: DETECTION_SCHEMA_VERSION,
            detector_model_id: "editor-region".to_owned(),
            detector_model_revision: "editor".to_owned(),
            total_detection_regions: 1,
        },
        execution: SegmentationExecutionSummary {
            requested_device: "auto".to_owned(),
            effective_provider: "editor".to_owned(),
            fallback_reason: None,
            threshold: 0.5,
            threshold_comparison: ThresholdComparison::GreaterThan,
            postprocess_order: PostprocessOrder::default(),
            preset: MaskPreset::Balanced,
            free_text_policy: ruhmanga_segmentation::FreeTextPolicy::SegmentForReview,
        },
        statistics: SegmentationStatistics {
            total_detection_regions: 1,
            segmented_regions: 1,
            automatic_cleaning_eligible_regions: 1,
            ..SegmentationStatistics::default()
        },
        timing_ms: SegmentationTimingMs::default(),
        page_masks: PageMaskAssets::default(),
        regions: vec![SegmentationRegionRecord {
            region_id: format!("seg-{}", region.region_id),
            source_detection_id: region.region_id.clone(),
            source_class: region.class,
            parent_bubble_id: region.parent_bubble_id.clone(),
            status: RegionSegmentationStatus::Segmented,
            automatic_cleaning_eligible: true,
            original_bbox: region.bbox,
            expanded_crop_rect: Some(rect),
            actual_mask_rect: Some(rect),
            sub_crop_count: 1,
            model_id: "editor-mask".to_owned(),
            model_revision: "editor".to_owned(),
            model_sha256: doc.source_file_sha256.clone(),
            threshold_used: 0.5,
            preset_used: MaskPreset::Balanced,
            mask: Some(MaskAssetRef {
                origin_x: crop_box.x0,
                origin_y: crop_box.y0,
                width: crop_box.width(),
                height: crop_box.height(),
                mask_type: "binary".to_owned(),
                convention: "0=bg,255=fg".to_owned(),
                path: mask_rel_name.to_owned(),
                sha256: None,
            }),
            raw_mask: None,
            debug_artifacts: None,
            quality: Some(MaskQualityReport {
                mask_pixel_count: 1,
                raw_pixel_count: 1,
                refined_pixel_count: 1,
                crop_total_pixels: u64::from(crop_box.width()) * u64::from(crop_box.height()),
                mask_coverage_ratio: 0.1,
                raw_vs_refined_expansion_ratio: 1.0,
                mask_bbox_local: Some(rect),
                connected_component_count: 1,
                small_component_count: 0,
                boundary_contact_pixels: 0,
                boundary_contact_ratio: 0.0,
                mean_foreground_probability: Some(1.0),
                uncertain_pixel_ratio: 0.0,
                outside_allowed_clipped_pixels: 0,
                protected_excluded_pixels: 0,
                high_gradient_overlap_ratio: 0.0,
                bubble_contour_verified: true,
                heuristic_quality_score: 1.0,
                requires_review: false,
                review_reasons: Vec::new(),
            }),
            error: None,
            skip_reason: None,
            processing_ms: 0.0,
        }],
    }
}

/// Ensures fingerprint helper stays referenced cleanly.
#[must_use]
pub fn compute_buffer_fingerprint(buf: &ImageBuffer) -> String {
    compute_image_fingerprint(buf)
}
