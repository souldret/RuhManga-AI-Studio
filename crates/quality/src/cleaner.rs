//! Cleaner quality assessment (Phase R), Residual Source Text Detection (Phase S),
//! and Artwork Damage Verification (Phase T).
//!
//! Hard laws:
//! - `outside_mask_changed == 0` and `protected_changed == 0` are deterministic Critical violations.
//! - PSNR/SSIM NEVER replace exact pixel integrity checks.
//! - Residual source text analysis runs strictly on the CLEANED image (BEFORE Turkish text layer!).
//! - Generates real pixel-difference heatmap PNGs (`original` vs `cleaned`) as visual evidence.

use std::path::Path;

use ruhmanga_cleaner::{
    CleanerConfig, analyze_region_background, evaluate_region_cleaning_quality,
};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, OutputFormat, PixelFormat, PixelRect,
    PngCompression, SaveOptions, save_image_file,
};
use ruhmanga_storage::now_unix_ms;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::QualityConfig;
use crate::error::QualityResult;
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityEvidence,
    QualityIssue, QualityIssueId, QualitySeverity,
};

#[derive(Debug, Clone)]
pub struct CleanerRegionInput<'a> {
    pub region_id: String,
    pub patch_id: Option<String>,
    pub rect: PixelRect,
    pub original_crop: &'a ImageBuffer,
    pub cleaned_crop: &'a ImageBuffer,
    pub effective_mask: &'a MaskBuffer,
    pub protected_mask: Option<&'a MaskBuffer>,
    pub has_rendered_turkish_layer: bool,
    pub intentionally_preserved: bool,
    pub restored_original: bool,
    pub patch_committed: bool,
    pub manual_mode: bool,
}

#[derive(Debug, Clone)]
pub struct CleanerCheckContext<'a> {
    pub scope_anchor: &'a str,
    pub source_fingerprint: &'a str,
    pub series_id: Option<&'a str>,
    pub chapter_id: Option<&'a str>,
    pub batch_chapter_id: Option<&'a str>,
    pub page_id: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub document_id: Option<&'a str>,
    pub document_revision: Option<u64>,
    pub evidence_dir: Option<&'a Path>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelIntegrityMeasurement {
    pub region_id: String,
    pub authorized_mask_pixels: u64,
    pub changed_inside_mask: u64,
    pub unauthorized_outside_mask_changed: u64,
    pub protected_pixels_changed: u64,
    pub unexpected_transparent_pixels: u64,
    pub exact_integrity_passed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanerCheckSummary {
    pub issues: Vec<QualityIssue>,
    pub pixel_integrity: Vec<PixelIntegrityMeasurement>,
    pub generated_evidence_paths: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn make_cleaner_issue(
    ctx: &CleanerCheckContext<'_>,
    rule_id: &str,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    region_id: &str,
    discriminator: &str,
    rect: PixelRect,
    explanation: String,
    evidence: serde_json::Value,
    suggested_action: &str,
    correction_eligibility: CorrectionEligibility,
    deterministic_blocking: bool,
) -> QualityIssue {
    let now = now_unix_ms();
    QualityIssue {
        issue_id: QualityIssueId::compute(
            rule_id,
            ctx.scope_anchor,
            Some(region_id),
            None,
            discriminator,
        ),
        rule_id: rule_id.to_owned(),
        rule_version: "1.0.0".to_owned(),
        category: QualityCategory::Cleaner,
        severity,
        evidence_kind,
        status: IssueStatus::Open,
        series_id: ctx.series_id.map(str::to_owned),
        chapter_id: ctx.chapter_id.map(str::to_owned),
        batch_chapter_id: ctx.batch_chapter_id.map(str::to_owned),
        page_id: ctx.page_id.map(str::to_owned),
        job_id: ctx.job_id.map(str::to_owned),
        publication_id: None,
        region_id: Some(region_id.to_owned()),
        layer_id: None,
        document_id: ctx.document_id.map(str::to_owned),
        document_revision: ctx.document_revision,
        source_fingerprint: ctx.source_fingerprint.to_owned(),
        root_cause_issue_id: None,
        affected_rect: Some(rect),
        explanation,
        technical_evidence: evidence,
        detection_method: "exact_pixel_and_residual_analyzer".to_owned(),
        confidence: None,
        confidence_note: None,
        suggested_action: suggested_action.to_owned(),
        correction_eligibility,
        deterministic_blocking,
        evidence_items: Vec::new(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

/// Renders a real color-coded pixel-difference heatmap comparing `original` vs `cleaned`:
/// - Unchanged pixel: dimmed grayscale of original
/// - Authorized inside-mask change: cyan/blue intensity proportional to delta
/// - Unauthorized outside-mask or protected change: bright red (`[255, 32, 32]`)!
pub fn render_pixel_diff_heatmap(
    original: &ImageBuffer,
    cleaned: &ImageBuffer,
    effective_mask: &MaskBuffer,
    protected_mask: Option<&MaskBuffer>,
) -> QualityResult<ImageBuffer> {
    let w = original.width();
    let h = original.height();
    let fmt = original.format();
    let bpp = usize::from(fmt.channels());
    let orig = original.as_bytes();
    let cln = cleaned.as_bytes();
    let mask = effective_mask.as_bytes();
    let prot = protected_mask.map(MaskBuffer::as_bytes);

    let mut out = vec![0u8; (w as usize) * (h as usize) * 3];
    for i in 0..((w as usize) * (h as usize)) {
        let base = i * bpp;
        let [or, og, ob] = match fmt {
            PixelFormat::Rgb8 | PixelFormat::Rgba8 => [orig[base], orig[base + 1], orig[base + 2]],
            PixelFormat::Grayscale8 => [orig[base], orig[base], orig[base]],
        };
        let [cr, cg, cb] = match fmt {
            PixelFormat::Rgb8 | PixelFormat::Rgba8 => [cln[base], cln[base + 1], cln[base + 2]],
            PixelFormat::Grayscale8 => [cln[base], cln[base], cln[base]],
        };
        let diff = (i16::from(or) - i16::from(cr))
            .abs()
            .max((i16::from(og) - i16::from(cg)).abs())
            .max((i16::from(ob) - i16::from(cb)).abs()) as u8;
        let in_mask = mask.get(i).copied().unwrap_or(0) > 0;
        let in_prot = prot.and_then(|p| p.get(i).copied()).unwrap_or(0) > 0;

        let rgb = if diff > 0 && (!in_mask || in_prot) {
            [255, 28, 28]
        } else if diff > 0 && in_mask {
            let boost = diff.saturating_mul(2);
            [32, boost.max(96), 255]
        } else {
            let gray = ((u16::from(or) + u16::from(og) + u16::from(ob)) / 6) as u8;
            [gray, gray, gray]
        };
        out[i * 3] = rgb[0];
        out[i * 3 + 1] = rgb[1];
        out[i * 3 + 2] = rgb[2];
    }

    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, h)?,
        PixelFormat::Rgb8,
        out,
    )?)
}

/// Evaluates exact pixel integrity, protected pixels, residual text candidates, and seam risks.
pub fn check_cleaner_regions(
    ctx: &CleanerCheckContext<'_>,
    regions: &[CleanerRegionInput<'_>],
    config: &QualityConfig,
) -> QualityResult<CleanerCheckSummary> {
    let mut issues = Vec::new();
    let mut integrity_rows = Vec::new();
    let mut evidence_paths = Vec::new();
    let profile = config.resolved_profile();
    let t = &config.thresholds;

    for r in regions {
        if r.intentionally_preserved || r.restored_original {
            continue;
        }
        if r.original_crop.size() != r.cleaned_crop.size()
            || r.original_crop.format() != r.cleaned_crop.format()
            || r.effective_mask.size() != r.original_crop.size()
        {
            issues.push(make_cleaner_issue(
                ctx,
                "cleaner.pixel_integrity",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "crop_mask_dimension_mismatch",
                r.rect,
                format!(
                    "Bölge `{}` temizleme yaması boyut/formatı orijinal veya maske ile uyuşmuyor.",
                    r.region_id
                ),
                json!({
                    "orig_size": [r.original_crop.width(), r.original_crop.height()],
                    "cleaned_size": [r.cleaned_crop.width(), r.cleaned_crop.height()],
                    "mask_size": [r.effective_mask.width(), r.effective_mask.height()]
                }),
                "Geçersiz temizleme yamasını geri alıp yeniden oluşturun.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
            continue;
        }

        let w = r.original_crop.width() as usize;
        let h = r.original_crop.height() as usize;
        let fmt = r.original_crop.format();
        let bpp = usize::from(fmt.channels());
        let orig = r.original_crop.as_bytes();
        let cln = r.cleaned_crop.as_bytes();
        let mask = r.effective_mask.as_bytes();
        let prot = r.protected_mask.map(MaskBuffer::as_bytes);

        let mut authorized_mask_pixels = 0u64;
        let mut changed_inside = 0u64;
        let mut outside_changed = 0u64;
        let mut protected_changed = 0u64;
        let mut unexpected_transparent = 0u64;

        for (i, &mval) in mask.iter().enumerate().take(w * h) {
            let base = i * bpp;
            let pixel_changed = (0..bpp).any(|c| orig[base + c] != cln[base + c]);
            let in_mask = mval > 0;
            let in_prot = prot.and_then(|p| p.get(i).copied()).unwrap_or(0) > 0;

            if in_mask {
                authorized_mask_pixels += 1;
                if pixel_changed {
                    changed_inside += 1;
                }
            } else if pixel_changed {
                outside_changed += 1;
            }
            if in_prot && pixel_changed {
                protected_changed += 1;
            }
            if fmt == PixelFormat::Rgba8 && orig[base + 3] == 255 && cln[base + 3] < 255 {
                unexpected_transparent += 1;
            }
        }

        let exact_ok = outside_changed == 0 && protected_changed == 0;
        integrity_rows.push(PixelIntegrityMeasurement {
            region_id: r.region_id.clone(),
            authorized_mask_pixels,
            changed_inside_mask: changed_inside,
            unauthorized_outside_mask_changed: outside_changed,
            protected_pixels_changed: protected_changed,
            unexpected_transparent_pixels: unexpected_transparent,
            exact_integrity_passed: exact_ok,
        });

        let mut heatmap_evidence: Option<QualityEvidence> = None;
        if (!exact_ok || unexpected_transparent > 0)
            && config.generate_visual_evidence
            && let Some(ev_dir) = ctx.evidence_dir
        {
            let _ = std::fs::create_dir_all(ev_dir);
            let hm = render_pixel_diff_heatmap(
                r.original_crop,
                r.cleaned_crop,
                r.effective_mask,
                r.protected_mask,
            )?;
            let hm_path = ev_dir.join(format!("diff_heatmap_{}.png", r.region_id));
            let opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Fast,
            });
            let _ = save_image_file(&hm, &hm_path, None, &opts, &ImageLimits::default());
            let path_str = hm_path.display().to_string();
            evidence_paths.push(path_str.clone());
            heatmap_evidence = Some(QualityEvidence {
                evidence_id: format!("ev-hm-{}-{}", r.region_id, now_unix_ms()),
                issue_id: String::new(),
                kind: "pixel_difference_heatmap".to_owned(),
                label: format!("Piksel Fark Isı Haritası ({})", r.region_id),
                asset_path: Some(path_str),
                mime_type: Some("image/png".to_owned()),
                document_revision: ctx.document_revision,
                metadata: json!({
                    "outside_changed": outside_changed,
                    "protected_changed": protected_changed
                }),
                created_unix_ms: now_unix_ms(),
            });
        }

        // 1. Mandatory exact outside-mask pixel integrity check.
        if outside_changed > 0 {
            let mut iss = make_cleaner_issue(
                ctx,
                "cleaner.pixel_integrity",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "outside_mask_pixel_modification",
                r.rect,
                format!(
                    "Bölge `{}` yetkili temizleme maskesi dışında {outside_changed} piksel değiştirildi (kesin teknik ihlal: 0 olmalı).",
                    r.region_id
                ),
                json!({
                    "outside_mask_changed_pixels": outside_changed,
                    "authorized_mask_pixels": authorized_mask_pixels,
                    "patch_id": r.patch_id
                }),
                "Geçersiz temizleme yamasını geri alın (rollback) ve yalnızca maske içini uygulayın.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            );
            if let Some(mut ev) = heatmap_evidence.clone() {
                ev.issue_id = iss.issue_id.as_str().to_owned();
                iss.evidence_items.push(ev);
            }
            issues.push(iss);
        }

        // 2. Mandatory protected pixel check.
        if protected_changed > 0 {
            let mut iss = make_cleaner_issue(
                ctx,
                "cleaner.pixel_integrity",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "protected_pixel_violation",
                r.rect,
                format!(
                    "Bölge `{}` korunan çizim alanında {protected_changed} piksel değiştirildi (kesin teknik ihlal).",
                    r.region_id
                ),
                json!({
                    "protected_pixels_changed": protected_changed,
                    "patch_id": r.patch_id
                }),
                "Korunan piksellere dokunan temizleme yamasını geri alın.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            );
            if let Some(mut ev) = heatmap_evidence.clone() {
                ev.issue_id = iss.issue_id.as_str().to_owned();
                iss.evidence_items.push(ev);
            }
            issues.push(iss);
        }

        // 3. Unrendered auto-cleaned bubble check (Phase W: erased source + no Turkish text = Critical!).
        if !r.has_rendered_turkish_layer && changed_inside > 0 && !r.manual_mode {
            issues.push(make_cleaner_issue(
                ctx,
                "integrity.final_composition",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "erased_without_rendered_turkish",
                r.rect,
                format!(
                    "Bölge `{}` kaynak metni silinmiş ancak üzerine Türkçe metin katmanı çizilmemiş (boş temizlenmiş balon ihlali).",
                    r.region_id
                ),
                json!({ "changed_inside_mask": changed_inside, "patch_id": r.patch_id }),
                "Türkçe metin katmanını başarıyla çizin veya temizleme yamasını rollback ile geri alın.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }

        if !r.patch_committed {
            issues.push(make_cleaner_issue(
                ctx,
                "cleaner.pixel_integrity",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "uncommitted_patch",
                r.rect,
                format!(
                    "Bölge `{}` temizleme yaması kaydedilmemiş/onaylanmamış durumda.",
                    r.region_id
                ),
                json!({ "patch_id": r.patch_id }),
                "Yama işlemini tamamlayın veya geri alın.",
                CorrectionEligibility::SafeTechnicalAuto,
                false,
            ));
        }

        if unexpected_transparent > 0 {
            issues.push(make_cleaner_issue(
                ctx,
                "cleaner.artwork_seam_risk",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "unexpected_transparent_pixels",
                r.rect,
                format!(
                    "Bölge `{}` temizleme çıktısında beklenmeyen {unexpected_transparent} saydam piksel oluştu.",
                    r.region_id
                ),
                json!({ "unexpected_transparent_pixels": unexpected_transparent }),
                "Alfa kanalını koruyan temizleme stratejisiyle bölgeyi yeniden temizleyin.",
                CorrectionEligibility::HumanApprovalRequired,
                false,
            ));
        }

        // 4. Residual source text & seam/artifact heuristic checks (reusing Task 008 analyzer!).
        if !profile.enable_cleaner_heuristics && !profile.enable_residual_text_check {
            continue;
        }
        let cleaner_cfg = CleanerConfig::default();
        let bg = analyze_region_background(
            r.original_crop,
            r.effective_mask,
            r.effective_mask,
            None,
            &cleaner_cfg,
        )
        .ok();
        let report = evaluate_region_cleaning_quality(
            r.original_crop,
            r.cleaned_crop,
            r.effective_mask,
            bg.as_ref(),
            authorized_mask_pixels,
            0,
            None,
            r.manual_mode,
        );
        if let Ok(q) = report {
            if profile.enable_residual_text_check
                && !config.is_rule_disabled("cleaner.residual_source_text")
                && q.residual_text_evidence >= t.cleaner_residual_evidence_threshold
            {
                issues.push(make_cleaner_issue(
                    ctx,
                    "cleaner.residual_source_text",
                    QualitySeverity::Major,
                    EvidenceKind::HeuristicSuspicion,
                    &r.region_id,
                    "residual_source_strokes",
                    r.rect,
                    format!(
                        "Bölge `{}` temizlenmiş görselinde kalıntı kaynak yazı vuruşu şüphesi (kanıt={:.2}).",
                        r.region_id, q.residual_text_evidence
                    ),
                    json!({
                        "residual_text_evidence": q.residual_text_evidence,
                        "threshold": t.cleaner_residual_evidence_threshold,
                        "note": "Analyzed strictly on cleaned image without Turkish text layer."
                    }),
                    "Maskeyi editörde hafifçe genişletip bölgeyi yeniden temizleyin.",
                    CorrectionEligibility::HumanApprovalRequired,
                    false,
                ));
            }
            if profile.enable_cleaner_heuristics
                && !config.is_rule_disabled("cleaner.artwork_seam_risk")
                && q.seam_score >= t.cleaner_seam_threshold
            {
                issues.push(make_cleaner_issue(
                    ctx,
                    "cleaner.artwork_seam_risk",
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    &r.region_id,
                    "seam_or_color_discontinuity",
                    r.rect,
                    format!(
                        "Bölge `{}` maske sınırında renk/doku süreksizliği riski (seam={:.1}, renk sapması={:.1}).",
                        r.region_id, q.seam_score, q.color_shift_from_ring
                    ),
                    json!({
                        "seam_score": q.seam_score,
                        "color_shift_from_ring": q.color_shift_from_ring,
                        "boundary_discontinuity": q.boundary_discontinuity
                    }),
                    "Arka plan stratejisini (Gradient/LaMa) veya klon damgasını inceleyin.",
                    CorrectionEligibility::HumanApprovalRequired,
                    false,
                ));
            }
        }
    }

    Ok(CleanerCheckSummary {
        issues,
        pixel_integrity: integrity_rows,
        generated_evidence_paths: evidence_paths,
    })
}
