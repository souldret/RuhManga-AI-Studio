//! Translation-aware cleaning authorization, upstream source identity verification,
//! safe region-local mask loading, and protected-region mask subtraction.
//!
//! Security & Artwork-Preservation Principle:
//! Never trust a page-level `automatic_cleaning_mask` blindly. Always authorize each region
//! individually across Detection -> Segmentation -> OCR -> Translation, build explicit
//! `protected_mask` from unauthorized / review / FreeText / preserved regions, and enforce
//! `effective_mask = authorized_mask \ protected_mask`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ruhmanga_detection::{
    DetectionClass, DetectionRegion, DetectionResult, compute_image_fingerprint,
};
use ruhmanga_image::{
    CropBoundsPolicy, ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, PixelRect,
    decode_image_file,
};
use ruhmanga_models::{bytes_to_lower_hex, compute_file_sha256_streaming};
use ruhmanga_segmentation::{
    MaskAssetRef, RegionSegmentationStatus, SegmentationRegionRecord, SegmentationResult,
};
use sha2::{Digest, Sha256};

use crate::config::{CleanerConfig, CleaningMode, FreeTextCleaningPolicy};
use crate::error::{CleanerError, CleanerResultError};
use crate::types::{
    CleaningAuthorization, OcrCleanerInput, OcrCleanerRegion, TranslationCleanerInput,
    TranslationCleanerUnit, validate_safe_relative_asset_path,
};

/// Resolved authorization decision and loaded local mask for one candidate text region.
#[derive(Debug, Clone)]
pub struct AuthorizedRegionWorkItem {
    pub cleaning_id: String,
    pub detection: DetectionRegion,
    pub segmentation: Option<SegmentationRegionRecord>,
    pub ocr: Option<OcrCleanerRegion>,
    pub translation: Option<TranslationCleanerUnit>,
    pub parent_bubble_bbox: Option<PixelRect>,
    pub authorization: CleaningAuthorization,
    pub authorization_reason: String,
    /// Loaded region-local binary mask (origin = `(origin_x, origin_y)`, values `{0, 255}`).
    pub local_mask: Option<(PixelRect, MaskBuffer)>,
    pub authorized_mask_pixels: u64,
    pub protected_subtracted_pixels: u64,
}

/// Complete page-level authorization plan and masks.
#[derive(Debug, Clone)]
pub struct PageAuthorizationBundle {
    pub source_fingerprint: String,
    pub items: Vec<AuthorizedRegionWorkItem>,
    /// Union of all segmentation candidate masks (used to avoid sampling neighboring text as background).
    pub all_text_mask_page: MaskBuffer,
    /// Union of all unauthorized / preserved / review-required text masks (NEVER modified!).
    pub protected_mask_page: MaskBuffer,
    /// Union of authorized masks BEFORE protected subtraction.
    pub authorized_raw_mask_page: MaskBuffer,
    /// Final allowed cleaning mask: `authorized_raw_mask_page \ protected_mask_page`.
    pub effective_mask_page: MaskBuffer,
}

/// Validates source image dimensions & SHA-256 fingerprint across all four upstream artifacts,
/// evaluates per-region translation-aware authorization, loads region-local binary masks safely,
/// and computes `protected_mask_page` and `effective_mask_page`.
#[allow(clippy::too_many_arguments)]
pub fn build_page_authorization(
    image: &ImageBuffer,
    detections: &DetectionResult,
    segmentation: &SegmentationResult,
    segmentation_base_dir: Option<&Path>,
    ocr: &OcrCleanerInput,
    translation: &TranslationCleanerInput,
    config: &CleanerConfig,
    in_memory_masks: Option<&HashMap<String, (PixelRect, MaskBuffer)>>,
) -> CleanerResultError<PageAuthorizationBundle> {
    let img_size = image.size();
    let fingerprint = compute_image_fingerprint(image);

    validate_upstream_identities(
        img_size,
        &fingerprint,
        detections,
        segmentation,
        ocr,
        translation,
        config.allow_unverified_source_fingerprint,
    )?;

    // Build lookup maps keyed by canonical upstream IDs.
    let mut bubble_bboxes: HashMap<&str, PixelRect> = HashMap::new();
    for det in &detections.regions {
        if det.class == DetectionClass::Bubble
            && let Ok(rect) = bbox_to_clamped_pixel_rect(det.bbox, img_size)
        {
            bubble_bboxes.insert(det.id.as_str(), rect);
        }
    }

    let seg_by_det: HashMap<&str, &SegmentationRegionRecord> = segmentation
        .regions
        .iter()
        .map(|r| (r.source_detection_id.as_str(), r))
        .collect();
    let ocr_by_det: HashMap<&str, &OcrCleanerRegion> = ocr
        .regions
        .iter()
        .map(|r| (r.source_detection_id.as_str(), r))
        .collect();
    let tr_by_det: HashMap<&str, &TranslationCleanerUnit> = translation
        .units
        .iter()
        .map(|u| (u.source_detection_id.as_str(), u))
        .collect();
    let preserve_set: HashSet<&str> = config
        .preserve_region_ids
        .iter()
        .map(String::as_str)
        .collect();

    let mut all_text_mask_page = MaskBuffer::zeros(img_size, MaskKind::Binary)?;
    let mut protected_mask_page = MaskBuffer::zeros(img_size, MaskKind::Binary)?;
    let mut authorized_raw_mask_page = MaskBuffer::zeros(img_size, MaskKind::Binary)?;
    let mut items = Vec::new();
    let mut seq = 0usize;

    // Evaluate every non-bubble detection region deterministically.
    for det in &detections.regions {
        if det.class == DetectionClass::Bubble {
            continue;
        }
        seq += 1;
        let cleaning_id = format!("cleaning-{seq:04}");
        let seg = seg_by_det.get(det.id.as_str()).copied();
        let ocr_reg = ocr_by_det.get(det.id.as_str()).copied();
        let tr_unit = tr_by_det.get(det.id.as_str()).copied();
        let parent_bubble_bbox = det
            .parent_bubble_id
            .as_deref()
            .and_then(|bid| bubble_bboxes.get(bid).copied());

        // Attempt to load region mask safely (if segmentation provided one).
        let loaded_mask_res: CleanerResultError<Option<(PixelRect, MaskBuffer)>> =
            if let Some(s) = seg {
                if let Some(mem_map) = in_memory_masks
                    && let Some((rect, mask)) = mem_map.get(&s.region_id)
                {
                    validate_mask_within_image(*rect, mask, img_size)?;
                    Ok(Some((*rect, mask.clone())))
                } else if let Some(ref mask_ref) = s.mask {
                    if let Some(base_dir) = segmentation_base_dir {
                        load_region_mask_asset(base_dir, mask_ref, img_size).map(Some)
                    } else {
                        Ok(None)
                    }
                } else {
                    Ok(None)
                }
            } else {
                Ok(None)
            };

        let (local_mask, mask_load_err) = match loaded_mask_res {
            Ok(m) => (m, None),
            Err(err) => (None, Some(err.to_string())),
        };

        // Paint into all_text_mask_page whenever a mask exists so background analysis excludes it.
        if let Some((rect, m)) = &local_mask {
            blit_mask_or(&mut all_text_mask_page, *rect, m)?;
        }

        // Evaluate strict translation-aware authorization rules.
        let (authorization, authorization_reason) = evaluate_region_authorization(
            det,
            seg,
            ocr_reg,
            tr_unit,
            local_mask.as_ref(),
            mask_load_err.as_deref(),
            &preserve_set,
            config,
        );

        let authorized_mask_pixels = local_mask
            .as_ref()
            .map_or(0, |(_, m)| count_nonzero_mask_pixels(m));

        if let Some((rect, m)) = &local_mask {
            if authorization.is_authorized() {
                blit_mask_or(&mut authorized_raw_mask_page, *rect, m)?;
            } else {
                // Unauthorized / review / preserved text pixels are explicitly PROTECTED!
                blit_mask_or(&mut protected_mask_page, *rect, m)?;
            }
        }

        items.push(AuthorizedRegionWorkItem {
            cleaning_id,
            detection: det.clone(),
            segmentation: seg.cloned(),
            ocr: ocr_reg.cloned(),
            translation: tr_unit.cloned(),
            parent_bubble_bbox,
            authorization,
            authorization_reason,
            local_mask,
            authorized_mask_pixels,
            protected_subtracted_pixels: 0,
        });
    }

    // Subtract protected pixels from each authorized region's local mask and detect severe conflicts!
    for item in &mut items {
        if !item.authorization.is_authorized() {
            continue;
        }
        if let Some((rect, local)) = &mut item.local_mask {
            let prot_crop = protected_mask_page.crop(*rect, CropBoundsPolicy::Strict)?;
            let mut subtracted = 0u64;
            let mut remaining = 0u64;
            let new_bytes: Vec<u8> = local
                .as_bytes()
                .iter()
                .zip(prot_crop.as_bytes().iter())
                .map(|(&a, &p)| {
                    if a == 255 && p == 255 {
                        subtracted += 1;
                        0
                    } else if a == 255 {
                        remaining += 1;
                        255
                    } else {
                        0
                    }
                })
                .collect();
            *local = MaskBuffer::from_raw(local.size(), MaskKind::Binary, new_bytes)?;
            item.protected_subtracted_pixels = subtracted;

            let orig = item.authorized_mask_pixels.max(1);
            let lost_ratio = (subtracted as f32) / (orig as f32);
            if remaining == 0 || lost_ratio > config.max_protected_subtraction_ratio {
                // Significant overlap with a protected region -> cannot safely claim clean removal!
                item.authorization = CleaningAuthorization::ProtectedRegion;
                item.authorization_reason = format!(
                    "protected-region mask conflict removed {subtracted}/{orig} pixels ({:.1}% > {:.1}% limit); preserving region for manual review",
                    lost_ratio * 100.0,
                    config.max_protected_subtraction_ratio * 100.0
                );
            }
        }
    }

    // Recompute final effective_mask_page after any conflict downgrades so page mask stays 100% consistent.
    let mut final_eff = MaskBuffer::zeros(img_size, MaskKind::Binary)?;
    for item in &items {
        if item.authorization.is_authorized()
            && let Some((rect, local)) = &item.local_mask
        {
            blit_mask_or(&mut final_eff, *rect, local)?;
        }
    }

    // Sanity check: final_eff must have zero overlap with protected_mask_page.
    let conflict_overlap = final_eff
        .as_bytes()
        .iter()
        .zip(protected_mask_page.as_bytes().iter())
        .filter(|&(&e, &p)| e == 255 && p == 255)
        .count();
    if conflict_overlap > 0 {
        return Err(CleanerError::PixelIntegrityViolation {
            detail: format!(
                "internal authorization invariant broken: {conflict_overlap} effective mask pixels overlap protected_mask_page"
            ),
        });
    }

    Ok(PageAuthorizationBundle {
        source_fingerprint: fingerprint,
        items,
        all_text_mask_page,
        protected_mask_page,
        authorized_raw_mask_page,
        effective_mask_page: final_eff,
    })
}

#[allow(clippy::too_many_arguments)]
fn evaluate_region_authorization(
    det: &DetectionRegion,
    seg: Option<&SegmentationRegionRecord>,
    ocr: Option<&OcrCleanerRegion>,
    tr: Option<&TranslationCleanerUnit>,
    local_mask: Option<&(PixelRect, MaskBuffer)>,
    mask_load_err: Option<&str>,
    preserve_set: &HashSet<&str>,
    config: &CleanerConfig,
) -> (CleaningAuthorization, String) {
    // 1. Explicit user preserve list takes absolute priority.
    if preserve_set.contains(det.id.as_str()) {
        return (
            CleaningAuthorization::Preserved,
            "explicitly preserved by user preserve_region_ids".to_owned(),
        );
    }

    // 2. FreeText policy check.
    if det.class == DetectionClass::FreeText {
        if config.mode == CleaningMode::PreserveFreeText {
            return (
                CleaningAuthorization::Preserved,
                "mode=preserve_free_text protects all FreeText/SFX regions".to_owned(),
            );
        }
        match config.free_text_policy {
            FreeTextCleaningPolicy::Preserve => {
                return (
                    CleaningAuthorization::Preserved,
                    "free_text_policy=preserve protects non-bubble FreeText/SFX regions".to_owned(),
                );
            }
            FreeTextCleaningPolicy::ReviewOnly => {
                return (
                    CleaningAuthorization::ReviewRequired,
                    "free_text_policy=review_only requires manual review before cleaning FreeText"
                        .to_owned(),
                );
            }
            FreeTextCleaningPolicy::ManualSelection => {
                return (
                    CleaningAuthorization::ProtectedRegion,
                    "free_text_policy=manual_selection restricts FreeText cleaning to manual mode"
                        .to_owned(),
                );
            }
            FreeTextCleaningPolicy::DialogueAndNarration => {
                let text = ocr.map(|o| o.normalized_text.as_str()).unwrap_or("");
                if !is_free_text_dialogue_or_narration(text) {
                    return (
                        CleaningAuthorization::Preserved,
                        "free_text_policy=dialogue_and_narration preserved non-dialogue SFX/credits/noise FreeText"
                            .to_owned(),
                    );
                }
            }
            FreeTextCleaningPolicy::AuthorizedOnly => {}
        }
    }

    // 3. Upstream detection review flag.
    if det.review_required {
        return (
            CleaningAuthorization::ReviewRequired,
            "upstream detection region flagged requires_review=true".to_owned(),
        );
    }

    // 4. Segmentation presence, status, and automatic-cleaning policy eligibility.
    let Some(s) = seg else {
        return (
            CleaningAuthorization::MissingSegmentation,
            format!("no segmentation record found for detection `{}`", det.id),
        );
    };
    if s.source_detection_id != det.id {
        return (
            CleaningAuthorization::InvalidRegionMapping,
            format!(
                "segmentation `{}` source_detection_id `{}` != `{}`",
                s.region_id, s.source_detection_id, det.id
            ),
        );
    }
    if s.status == RegionSegmentationStatus::Preserved {
        return (
            CleaningAuthorization::Preserved,
            "segmentation marked region status=preserved".to_owned(),
        );
    }
    if s.status != RegionSegmentationStatus::Segmented {
        return (
            CleaningAuthorization::InvalidMask,
            format!("segmentation status is {:?} (not segmented)", s.status),
        );
    }
    if !s.automatic_cleaning_eligible {
        return (
            CleaningAuthorization::ReviewRequired,
            "segmentation automatic_cleaning_eligible=false (review-required mask)".to_owned(),
        );
    }
    if let Some(err) = mask_load_err {
        return (
            CleaningAuthorization::InvalidMask,
            format!("failed to load verified region mask: {err}"),
        );
    }
    let Some((_, mask_buf)) = local_mask else {
        return (
            CleaningAuthorization::InvalidMask,
            "segmentation mask asset missing or not loaded".to_owned(),
        );
    };
    if count_nonzero_mask_pixels(mask_buf) == 0 {
        return (
            CleaningAuthorization::InvalidMask,
            "segmentation mask has 0 foreground pixels".to_owned(),
        );
    }

    // 5. OCR validation & cross-ID consistency.
    let Some(o) = ocr else {
        return (
            CleaningAuthorization::MissingOcr,
            format!("no OCR region found for detection `{}`", det.id),
        );
    };
    if o.source_detection_id != det.id {
        return (
            CleaningAuthorization::InvalidRegionMapping,
            format!(
                "OCR `{}` source_detection_id `{}` != `{}`",
                o.ocr_region_id, o.source_detection_id, det.id
            ),
        );
    }
    if let Some(ref o_seg_id) = o.source_segmentation_id
        && o_seg_id != &s.region_id
    {
        return (
            CleaningAuthorization::InvalidRegionMapping,
            format!(
                "OCR `{}` source_segmentation_id `{o_seg_id}` != segmentation `{}`",
                o.ocr_region_id, s.region_id
            ),
        );
    }
    if o.status != "recognized" || o.normalized_text.trim().is_empty() {
        return (
            CleaningAuthorization::MissingOcr,
            format!(
                "OCR region `{}` status=`{}` or empty text (preserving source artwork)",
                o.ocr_region_id, o.status
            ),
        );
    }

    // 6. Translation validation & cross-ID consistency (translation-aware gate!).
    let Some(t) = tr else {
        return (
            CleaningAuthorization::MissingTranslation,
            format!("no translation unit found for detection `{}`", det.id),
        );
    };
    if t.source_detection_id != det.id || t.source_ocr_id != o.ocr_region_id {
        return (
            CleaningAuthorization::InvalidRegionMapping,
            format!(
                "translation `{}` mapping (det=`{}`, ocr=`{}`) does not match (det=`{}`, ocr=`{}`)",
                t.translation_id, t.source_detection_id, t.source_ocr_id, det.id, o.ocr_region_id
            ),
        );
    }
    if let Some(ref t_seg_id) = t.source_segmentation_id
        && t_seg_id != &s.region_id
    {
        return (
            CleaningAuthorization::InvalidRegionMapping,
            format!(
                "translation `{}` source_segmentation_id `{t_seg_id}` != `{}`",
                t.translation_id, s.region_id
            ),
        );
    }
    if t.status == "failed" || t.status == "skipped" {
        return (
            CleaningAuthorization::TranslationFailed,
            format!(
                "translation `{}` status=`{}`; refusing to delete source text",
                t.translation_id, t.status
            ),
        );
    }
    let Some(ref translated_text) = t.translated_text else {
        return (
            CleaningAuthorization::MissingTranslation,
            format!(
                "translation `{}` has null translated_text",
                t.translation_id
            ),
        );
    };
    if translated_text.trim().is_empty() {
        return (
            CleaningAuthorization::TranslationFailed,
            format!(
                "translation `{}` has empty translated_text; preserving source text",
                t.translation_id
            ),
        );
    }
    // Allow non-blocking review notes (e.g. upstream OCR confidence hint) when translation quality
    // explicitly verified `ready_for_downstream_typesetting == true` with a valid Turkish output.
    let downstream_ready = t
        .quality
        .as_ref()
        .map(|q| q.ready_for_downstream_typesetting)
        .unwrap_or(false);
    let tr_review = (t.requires_review
        || t.status == "review_required"
        || t.quality.as_ref().is_some_and(|q| q.requires_review))
        && !downstream_ready;
    if tr_review && !config.allow_translation_review_regions {
        return (
            CleaningAuthorization::ReviewRequired,
            format!(
                "translation `{}` flagged requires_review=true (blocking); preserving source text until reviewed",
                t.translation_id
            ),
        );
    }
    // Note: identical source & translated text (e.g. proper nouns "Jinwoo", "HP 500") is VALID when
    // status == "success" and !requires_review — we never falsely reject identical proper names!

    (
        CleaningAuthorization::Authorized,
        format!(
            "verified detection={}, segmentation={}, ocr={}, translation={}",
            det.id, s.region_id, o.ocr_region_id, t.translation_id
        ),
    )
}

/// Semantic heuristic separating readable multi-word dialogue / internal monologue / narration
/// outside speech bubbles from scanlation credits, URLs, short SFX, and stray OCR noise.
fn is_free_text_dialogue_or_narration(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("ko-fi.com")
        || lower.contains("paypal.me")
        || lower.contains("trakteer.id")
        || lower.contains("patreon.com")
        || lower.contains("discord.gg")
        || lower.contains("roliascan")
        || lower.contains(".com/")
        || lower.contains(".net/")
        || lower.contains(".org/")
    {
        return false;
    }
    let words: Vec<&str> = trimmed
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_alphabetic()))
        .collect();
    let alpha_count = trimmed.chars().filter(|c| c.is_alphabetic()).count();
    // Require at least 2 alphabetic words and >= 8 letters to distinguish real dialogue/narration
    // from single-word SFX ("JUMP!", "THMP", "Wowww") or stray characters ("T", "W", "N / N").
    if words.len() < 2 || alpha_count < 8 {
        return false;
    }
    // Reject repeated-word sound effects like "Nod nod" or "Ha ha".
    if words.len() == 2 && words[0].eq_ignore_ascii_case(words[1]) {
        return false;
    }
    true
}

fn validate_upstream_identities(
    img_size: ImageSize,
    fingerprint: &str,
    detections: &DetectionResult,
    segmentation: &SegmentationResult,
    ocr: &OcrCleanerInput,
    translation: &TranslationCleanerInput,
    allow_unverified_fingerprint: bool,
) -> CleanerResultError<()> {
    // 1. Dimensions must match exactly across all stages.
    if detections.image.width != img_size.width() || detections.image.height != img_size.height() {
        return Err(CleanerError::SourceMismatch {
            artifact: "detections",
            detail: format!(
                "detection dimensions {}x{} != target image {}x{}",
                detections.image.width,
                detections.image.height,
                img_size.width(),
                img_size.height()
            ),
        });
    }
    if segmentation.image.width != img_size.width()
        || segmentation.image.height != img_size.height()
    {
        return Err(CleanerError::SourceMismatch {
            artifact: "segmentation",
            detail: format!(
                "segmentation dimensions {}x{} != target image {}x{}",
                segmentation.image.width,
                segmentation.image.height,
                img_size.width(),
                img_size.height()
            ),
        });
    }
    if ocr.image.width != img_size.width() || ocr.image.height != img_size.height() {
        return Err(CleanerError::SourceMismatch {
            artifact: "ocr",
            detail: format!(
                "OCR dimensions {}x{} != target image {}x{}",
                ocr.image.width,
                ocr.image.height,
                img_size.width(),
                img_size.height()
            ),
        });
    }
    if let Some((tw, th)) = translation.effective_dimensions()
        && (tw != img_size.width() || th != img_size.height())
    {
        return Err(CleanerError::SourceMismatch {
            artifact: "translation",
            detail: format!(
                "translation dimensions {tw}x{th} != target image {}x{}",
                img_size.width(),
                img_size.height()
            ),
        });
    }

    // 2. Source image SHA-256 fingerprint verification prevents cross-image contamination!
    match detections.image.source_fingerprint.as_deref() {
        Some(fp) if fp != fingerprint => {
            return Err(CleanerError::SourceMismatch {
                artifact: "detections",
                detail: format!(
                    "detection source_fingerprint `{fp}` != target image `{fingerprint}`"
                ),
            });
        }
        None if !allow_unverified_fingerprint => {
            return Err(CleanerError::SourceMismatch {
                artifact: "detections",
                detail: "detection result missing source_fingerprint (use allow_unverified_source_fingerprint to override legacy JSON)".to_owned(),
            });
        }
        _ => {}
    }

    if segmentation.image.image_fingerprint_sha256 != fingerprint {
        return Err(CleanerError::SourceMismatch {
            artifact: "segmentation",
            detail: format!(
                "segmentation fingerprint `{}` != target image `{fingerprint}`",
                segmentation.image.image_fingerprint_sha256
            ),
        });
    }
    if ocr.image.image_fingerprint_sha256 != fingerprint {
        return Err(CleanerError::SourceMismatch {
            artifact: "ocr",
            detail: format!(
                "OCR fingerprint `{}` != target image `{fingerprint}`",
                ocr.image.image_fingerprint_sha256
            ),
        });
    }
    if let Some(tfp) = translation.effective_fingerprint()
        && tfp != fingerprint
    {
        return Err(CleanerError::SourceMismatch {
            artifact: "translation",
            detail: format!(
                "translation source_image_fingerprint `{tfp}` != target image `{fingerprint}`"
            ),
        });
    }

    Ok(())
}

/// Safely resolves, verifies optional SHA-256, and loads a region-local binary mask PNG.
pub fn load_region_mask_asset(
    base_dir: &Path,
    asset: &MaskAssetRef,
    page_size: ImageSize,
) -> CleanerResultError<(PixelRect, MaskBuffer)> {
    validate_safe_relative_asset_path(&asset.path)?;
    let full_path = base_dir.join(&asset.path);
    if !full_path.is_file() {
        return Err(CleanerError::InvalidUpstreamInput {
            artifact: "segmentation_mask",
            detail: format!("mask asset not found at `{}`", full_path.display()),
        });
    }

    // Canonicalize containment check to prevent symlink escape outside segmentation directory.
    let canon_base =
        std::fs::canonicalize(base_dir).map_err(|err| CleanerError::io(base_dir, err))?;
    let canon_file =
        std::fs::canonicalize(&full_path).map_err(|err| CleanerError::io(&full_path, err))?;
    if !canon_file.starts_with(&canon_base) {
        return Err(CleanerError::UnsafeAssetPath {
            path: asset.path.clone(),
            detail: "resolved mask asset escapes segmentation directory".to_owned(),
        });
    }

    let loaded = decode_image_file(&canon_file, &ImageLimits::default())?;
    let mask = MaskBuffer::from_image_threshold(&loaded.buffer, 128)?;

    if let Some(ref expected_sha) = asset.sha256 {
        // Task 005 segmentation records SHA-256 of the canonical decoded binary mask buffer
        // (`Sha256::digest(mask.as_bytes())`); also accept raw file SHA-256 if externally generated.
        let pixel_sha = bytes_to_lower_hex(&Sha256::digest(mask.as_bytes()));
        if !pixel_sha.eq_ignore_ascii_case(expected_sha) {
            let (file_sha, _) = compute_file_sha256_streaming(&canon_file)?;
            if !file_sha.eq_ignore_ascii_case(expected_sha) {
                return Err(CleanerError::InvalidUpstreamInput {
                    artifact: "segmentation_mask",
                    detail: format!(
                        "mask asset `{}` SHA-256 mismatch: expected `{expected_sha}`, got pixel_sha=`{pixel_sha}` / file_sha=`{file_sha}`",
                        asset.path
                    ),
                });
            }
        }
    }
    if mask.width() != asset.width || mask.height() != asset.height {
        return Err(CleanerError::InvalidUpstreamInput {
            artifact: "segmentation_mask",
            detail: format!(
                "mask asset `{}` actual dimensions {}x{} != metadata {}x{}",
                asset.path,
                mask.width(),
                mask.height(),
                asset.width,
                asset.height
            ),
        });
    }
    let x1 = asset.origin_x.checked_add(asset.width).ok_or_else(|| {
        CleanerError::InvalidUpstreamInput {
            artifact: "segmentation_mask",
            detail: "mask x1 overflow".to_owned(),
        }
    })?;
    let y1 = asset.origin_y.checked_add(asset.height).ok_or_else(|| {
        CleanerError::InvalidUpstreamInput {
            artifact: "segmentation_mask",
            detail: "mask y1 overflow".to_owned(),
        }
    })?;
    let rect = PixelRect::from_edges(asset.origin_x, asset.origin_y, x1, y1)?;
    validate_mask_within_image(rect, &mask, page_size)?;
    Ok((rect, mask))
}

fn validate_mask_within_image(
    rect: PixelRect,
    mask: &MaskBuffer,
    page_size: ImageSize,
) -> CleanerResultError<()> {
    if rect.width() != mask.width() || rect.height() != mask.height() {
        return Err(CleanerError::InvalidUpstreamInput {
            artifact: "segmentation_mask",
            detail: format!(
                "mask rect {}x{} != buffer {}x{}",
                rect.width(),
                rect.height(),
                mask.width(),
                mask.height()
            ),
        });
    }
    if rect.x1() > page_size.width() || rect.y1() > page_size.height() {
        return Err(CleanerError::InvalidUpstreamInput {
            artifact: "segmentation_mask",
            detail: format!(
                "mask rect [{}, {})x[{}, {}) exceeds page {}x{}",
                rect.x0(),
                rect.x1(),
                rect.y0(),
                rect.y1(),
                page_size.width(),
                page_size.height()
            ),
        });
    }
    Ok(())
}

/// OR-blits a region-local binary mask into a page-level binary mask at `rect`.
pub fn blit_mask_or(
    page_mask: &mut MaskBuffer,
    rect: PixelRect,
    local: &MaskBuffer,
) -> CleanerResultError<()> {
    validate_mask_within_image(rect, local, page_mask.size())?;
    let pw = page_mask.width() as usize;
    let lw = local.width() as usize;
    let lh = local.height() as usize;
    let mut dst = page_mask.as_bytes().to_vec();
    let src = local.as_bytes();
    for ly in 0..lh {
        let py = (rect.y0() as usize) + ly;
        let dst_row = py * pw + (rect.x0() as usize);
        let src_row = ly * lw;
        for lx in 0..lw {
            if src[src_row + lx] == 255 {
                dst[dst_row + lx] = 255;
            }
        }
    }
    *page_mask = MaskBuffer::from_raw(page_mask.size(), MaskKind::Binary, dst)?;
    Ok(())
}

#[must_use]
pub fn count_nonzero_mask_pixels(mask: &MaskBuffer) -> u64 {
    mask.as_bytes().iter().filter(|&&v| v > 0).count() as u64
}

pub fn bbox_to_clamped_pixel_rect(
    bbox: ruhmanga_detection::DetectionBBox,
    page_size: ImageSize,
) -> CleanerResultError<PixelRect> {
    let x0 = (bbox.x1.floor().max(0.0) as u32).min(page_size.width().saturating_sub(1));
    let y0 = (bbox.y1.floor().max(0.0) as u32).min(page_size.height().saturating_sub(1));
    let x1 = (bbox.x2.ceil().max(f64::from(x0 + 1)) as u32).min(page_size.width());
    let y1 = (bbox.y2.ceil().max(f64::from(y0 + 1)) as u32).min(page_size.height());
    Ok(PixelRect::from_edges(x0, y0, x1, y1)?)
}
