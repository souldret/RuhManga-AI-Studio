//! Final technical validation engine enforcing ALL 5 mandatory pipeline invariants (Phase Y).
//!
//! 1. Original source file modifications == 0 (`source_file_sha256` before == after).
//! 2. Unauthorized pixel modifications == 0 (`outside_allowed_changed_pixels == 0` on lossless PNG/WebP).
//! 3. Invalid region mappings committed == 0 (cross-stage ID consistency across Detection -> OCR -> Translation -> Cleaning -> Typesetting).
//! 4. Missing translation content in committed text layers == 0 (`text_complete == true`).
//! 5. Automatically erased but unrendered source regions == 0 (every committed cleaning patch belongs to rendered layer(s)).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ruhmanga_cleaner::{CleanerResult, CleaningRegionStatus};
use ruhmanga_detection::{DetectionClass, DetectionResult, compute_image_fingerprint};
use ruhmanga_image::{ImageBuffer, ImageLimits, decode_image_file};
use ruhmanga_ocr::{OcrRegionStatus, OcrResult};
use ruhmanga_translation::{TranslationResult, TranslationUnitStatus};
use ruhmanga_typesetting::{
    TextLayerStatus, TypesettingEngine, TypesettingResult, verify_typesetting_pixel_integrity,
};

use crate::checkpoint::sha256_file;
use crate::config::PipelineOutputFormat;
use crate::types::{FinalValidationReport, PIPELINE_SCHEMA_VERSION, PipelineRegionSummary};

/// Executes full cross-stage technical validation on the rendered final output prior to publication.
#[allow(clippy::too_many_arguments)]
pub fn validate_final_output(
    original_path: &Path,
    expected_source_file_sha256: &str,
    original_image: &ImageBuffer,
    final_candidate_path: &Path,
    output_format: PipelineOutputFormat,
    detections: &DetectionResult,
    ocr: &OcrResult,
    translation: &TranslationResult,
    cleaning: &CleanerResult,
    typesetting: &TypesettingResult,
    typesetting_gen_dir: &Path,
    limits: &ImageLimits,
) -> FinalValidationReport {
    let mut issues = Vec::new();

    // Invariant 1: Original source file SHA-256 unchanged.
    let original_source_file_unchanged = sha256_file(original_path)
        .map(|(sha, _)| sha == expected_source_file_sha256)
        .unwrap_or(false);
    if !original_source_file_unchanged {
        issues.push("original source file SHA-256 changed or became unreadable".to_owned());
    }

    // Canonical image fingerprint match across all stages.
    let orig_fp = compute_image_fingerprint(original_image);
    let mut fp_ok = typesetting.image.source_image_fingerprint == orig_fp
        && cleaning.image.source_image_fingerprint == orig_fp
        && ocr.image.image_fingerprint_sha256 == orig_fp;
    if let Some(ref dfp) = detections.image.source_fingerprint
        && dfp != &orig_fp
    {
        fp_ok = false;
    }
    if let Some(ref ts) = translation.source
        && ts.image_fingerprint_sha256 != orig_fp
    {
        fp_ok = false;
    }
    if !fp_ok {
        issues.push("source_image_fingerprint mismatch across pipeline stage outputs".to_owned());
    }

    // Decode final candidate image and check dimensions & format.
    let (final_img_opt, final_sha, final_format_valid) =
        match decode_image_file(final_candidate_path, limits) {
            Ok(decoded) => {
                let sha = sha256_file(final_candidate_path).ok().map(|(s, _)| s);
                (Some(decoded.buffer), sha, true)
            }
            Err(err) => {
                issues.push(format!("final output image failed to decode: {err}"));
                (None, None, false)
            }
        };

    let final_dimensions_match = final_img_opt
        .as_ref()
        .is_some_and(|img| img.size() == original_image.size());
    if final_img_opt.is_some() && !final_dimensions_match {
        issues.push("final output image dimensions do not match source image".to_owned());
    }

    // Invariant 3: Region ID consistency across stages.
    // `OCR` and `Translation` preserve `Skipped` audit records for `Bubble` regions alongside active
    // text regions; active non-skipped records must map strictly to non-bubble text detections, and
    // every record (including skipped) must reference a real `detections.regions` ID.
    let all_det_ids: HashSet<&str> = detections.regions.iter().map(|r| r.id.as_str()).collect();
    let det_text_ids: HashSet<&str> = detections
        .regions
        .iter()
        .filter(|r| r.class != DetectionClass::Bubble)
        .map(|r| r.id.as_str())
        .collect();
    let mut invalid_mappings = 0usize;

    for r in &ocr.regions {
        let valid = if r.status == OcrRegionStatus::Skipped {
            all_det_ids.contains(r.source_detection_id.as_str())
        } else {
            det_text_ids.contains(r.source_detection_id.as_str())
        };
        if !valid {
            invalid_mappings += 1;
        }
    }
    let ocr_det_ids: HashSet<&str> = ocr
        .regions
        .iter()
        .map(|r| r.source_detection_id.as_str())
        .collect();
    for u in &translation.regions {
        let det_ok = if u.status == TranslationUnitStatus::Skipped {
            all_det_ids.contains(u.source_detection_id.as_str())
        } else {
            det_text_ids.contains(u.source_detection_id.as_str())
        };
        if !det_ok || !ocr_det_ids.contains(u.source_detection_id.as_str()) {
            invalid_mappings += 1;
        }
    }
    for c in &cleaning.regions {
        let valid = if matches!(
            c.status,
            CleaningRegionStatus::Skipped | CleaningRegionStatus::Preserved
        ) {
            all_det_ids.contains(c.source_detection_id.as_str())
        } else {
            det_text_ids.contains(c.source_detection_id.as_str())
        };
        if !valid {
            invalid_mappings += 1;
        }
    }
    for l in &typesetting.layers {
        if !det_text_ids.contains(l.source_detection_id.as_str()) {
            invalid_mappings += 1;
        }
    }
    if invalid_mappings > 0 {
        issues.push(format!(
            "found {invalid_mappings} cross-stage invalid region ID mapping(s)"
        ));
    }

    // Invariant 4: Missing translation content in committed rendered text layers == 0.
    let mut missing_tr_content = 0usize;
    for l in &typesetting.layers {
        if matches!(
            l.status,
            TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
        ) && (!l.quality.text_complete
            || l.display_text.trim().is_empty()
            || l.quality.missing_glyph_count > 0)
        {
            missing_tr_content += 1;
        }
    }
    if missing_tr_content > 0 {
        issues.push(format!(
            "{missing_tr_content} committed text layer(s) have incomplete text or missing glyphs"
        ));
    }

    // Invariant 5: Automatically erased (committed cleaning patch) but unrendered source regions == 0.
    let committed_patch_ids: HashSet<&str> = typesetting
        .committed_patches
        .iter()
        .map(|p| p.patch_id.as_str())
        .collect();
    let mut unrendered_cleaned = 0usize;
    for l in &typesetting.layers {
        if let Some(ref pid) = l.source_cleaning_patch_id
            && committed_patch_ids.contains(pid.as_str())
            && !matches!(
                l.status,
                TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
            )
        {
            unrendered_cleaned += 1;
        }
    }
    if unrendered_cleaned > 0 {
        issues.push(format!(
            "{unrendered_cleaned} committed cleaning patch(es) lack a rendered Turkish text layer"
        ));
    }

    // Invariant 2: Lossless outside-allowed pixel integrity verification.
    let lossless_mode = matches!(
        output_format,
        PipelineOutputFormat::Png | PipelineOutputFormat::WebpLossless
    );
    let mut outside_changed = typesetting.pixel_integrity.outside_allowed_changed_pixels;
    let mut protected_changed = typesetting.pixel_integrity.protected_pixels_changed;
    let mut lossless_checked = false;

    if lossless_mode && let Some(ref final_img) = final_img_opt {
        match TypesettingEngine::compose_from_saved_result(
            original_image,
            typesetting,
            typesetting_gen_dir,
        ) {
            Ok((_recomposed, allowed)) => {
                match verify_typesetting_pixel_integrity(original_image, final_img, &allowed, None)
                {
                    Ok(pi) => {
                        outside_changed = pi.outside_allowed_changed_pixels;
                        protected_changed = pi.protected_pixels_changed;
                        lossless_checked = true;
                        if !pi.integrity_passed {
                            issues.push(format!(
                                "lossless pixel integrity failed: outside_allowed_changed={} protected_changed={}",
                                pi.outside_allowed_changed_pixels, pi.protected_pixels_changed
                            ));
                        }
                    }
                    Err(err) => {
                        issues.push(format!("pixel integrity verifier error: {err}"));
                    }
                }
            }
            Err(err) => {
                issues.push(format!(
                    "failed to reconstruct allowed pixel mask from saved typesetting result: {err}"
                ));
            }
        }
    } else if !typesetting.pixel_integrity.integrity_passed {
        issues.push("typesetting in-memory pixel integrity check reported failure".to_owned());
    }

    let passed = original_source_file_unchanged
        && fp_ok
        && final_format_valid
        && final_dimensions_match
        && invalid_mappings == 0
        && missing_tr_content == 0
        && unrendered_cleaned == 0
        && outside_changed == 0
        && protected_changed == 0
        && issues.is_empty();

    FinalValidationReport {
        schema_version: PIPELINE_SCHEMA_VERSION,
        passed,
        source_image_fingerprint_verified: fp_ok,
        original_source_file_unchanged,
        final_dimensions_match,
        final_format_valid,
        region_id_consistency_ok: invalid_mappings == 0,
        invalid_region_mappings: invalid_mappings,
        missing_translation_content_in_committed_layers: missing_tr_content,
        unrendered_cleaned_regions: unrendered_cleaned,
        outside_allowed_changed_pixels: outside_changed,
        protected_pixels_changed: protected_changed,
        lossless_pixel_integrity_checked: lossless_checked,
        final_output_sha256: final_sha,
        issues,
    }
}

/// Builds per-region unified lineage summaries across Detection -> OCR -> Translation -> Cleaning -> Typesetting.
#[must_use]
pub fn build_region_summaries(
    detections: &DetectionResult,
    ocr: Option<&OcrResult>,
    translation: Option<&TranslationResult>,
    cleaning: Option<&CleanerResult>,
    typesetting: Option<&TypesettingResult>,
) -> Vec<PipelineRegionSummary> {
    let ocr_map: HashMap<&str, &ruhmanga_ocr::OcrRegionRecord> = ocr
        .map(|o| {
            o.regions
                .iter()
                .map(|r| (r.source_detection_id.as_str(), r))
                .collect()
        })
        .unwrap_or_default();
    let tr_map: HashMap<&str, &ruhmanga_translation::TranslationUnit> = translation
        .map(|t| {
            t.regions
                .iter()
                .map(|u| (u.source_detection_id.as_str(), u))
                .collect()
        })
        .unwrap_or_default();
    let cln_map: HashMap<&str, &ruhmanga_cleaner::CleaningRegionRecord> = cleaning
        .map(|c| {
            c.regions
                .iter()
                .map(|r| (r.source_detection_id.as_str(), r))
                .collect()
        })
        .unwrap_or_default();
    let ts_map: HashMap<&str, &ruhmanga_typesetting::TextLayer> = typesetting
        .map(|t| {
            t.layers
                .iter()
                .map(|l| (l.source_detection_id.as_str(), l))
                .collect()
        })
        .unwrap_or_default();

    let mut out = Vec::new();
    for d in &detections.regions {
        if d.class == DetectionClass::Bubble {
            continue;
        }
        let id = d.id.as_str();
        let o = ocr_map.get(id).copied();
        let tr = tr_map.get(id).copied();
        let cln = cln_map.get(id).copied();
        let ts = ts_map.get(id).copied();

        let rolled_back = ts.is_some_and(|l| l.status == TextLayerStatus::RolledBack);
        let requires_review = d.review_required
            || o.is_some_and(|r| r.quality.requires_review || r.status == OcrRegionStatus::Failed)
            || tr.is_some_and(|u| {
                u.requires_review
                    || matches!(
                        u.status,
                        TranslationUnitStatus::Failed | TranslationUnitStatus::ReviewRequired
                    )
            })
            || cln.is_some_and(|c| {
                c.requires_review
                    || matches!(
                        c.status,
                        CleaningRegionStatus::Failed | CleaningRegionStatus::CleanedReviewRequired
                    )
            })
            || ts.is_some_and(|l| l.requires_review || l.status == TextLayerStatus::Failed);

        out.push(PipelineRegionSummary {
            detection_id: d.id.clone(),
            class_name: format!("{:?}", d.class),
            parent_bubble_id: d.parent_bubble_id.clone(),
            reading_order: d.reading_order_index,
            ocr_status: o.map(|r| format!("{:?}", r.status)),
            translation_status: tr.map(|u| format!("{:?}", u.status)),
            cleaning_status: cln.map(|c| format!("{:?}", c.status)),
            typesetting_status: ts.map(|l| format!("{:?}", l.status)),
            rolled_back,
            requires_review,
        });
    }
    out
}
