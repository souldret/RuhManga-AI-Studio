//! Segmentation quality verification (Phase I).
//!
//! Validates mask dimensions, binary polarity, origin coordinates, alignment, empty/excessive
//! coverage, fragmentation, edge contact, protected region overlap, and optional ground-truth
//! IoU/Dice (NEVER fabricates accuracy percentages when ground truth is absent).

use ruhmanga_image::{MaskBuffer, PixelRect};
use ruhmanga_storage::now_unix_ms;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::QualityConfig;
use crate::metrics::{
    MaskGroundTruthMetrics, compute_mask_ground_truth_metrics, find_connected_components,
};
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

/// Input descriptor for checking one region's mask against real image coordinates.
#[derive(Debug, Clone)]
pub struct SegmentationRegionInput<'a> {
    pub region_id: String,
    pub region_rect: PixelRect,
    pub mask_origin: (u32, u32),
    pub mask: Option<&'a MaskBuffer>,
    pub protected_mask: Option<&'a MaskBuffer>,
    pub raw_pixel_count: Option<u64>,
    pub manual_modified: bool,
    pub excluded: bool,
    pub is_short_punctuation_or_single_char: bool,
    pub ground_truth_mask: Option<&'a MaskBuffer>,
}

#[derive(Debug, Clone)]
pub struct SegmentationCheckContext<'a> {
    pub scope_anchor: &'a str,
    pub source_fingerprint: &'a str,
    pub image_width: u32,
    pub image_height: u32,
    pub series_id: Option<&'a str>,
    pub chapter_id: Option<&'a str>,
    pub batch_chapter_id: Option<&'a str>,
    pub page_id: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub document_id: Option<&'a str>,
    pub document_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationCheckSummary {
    pub issues: Vec<QualityIssue>,
    /// Populated ONLY when ground-truth masks were explicitly supplied in test/benchmark fixtures.
    pub ground_truth_metrics: Vec<(String, MaskGroundTruthMetrics)>,
}

#[allow(clippy::too_many_arguments)]
fn make_seg_issue(
    ctx: &SegmentationCheckContext<'_>,
    rule_id: &str,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    region_id: &str,
    discriminator: &str,
    rect: Option<PixelRect>,
    explanation: String,
    evidence: serde_json::Value,
    suggested_action: &str,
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
        category: QualityCategory::Segmentation,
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
        affected_rect: rect,
        explanation,
        technical_evidence: evidence,
        detection_method: "mask_geometry_and_polarity_verifier".to_owned(),
        confidence: None,
        confidence_note: None,
        suggested_action: suggested_action.to_owned(),
        correction_eligibility: CorrectionEligibility::HumanApprovalRequired,
        deterministic_blocking,
        evidence_items: Vec::new(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

/// Validates region masks against real image bounds, binary polarity, protection masks, and heuristics.
#[must_use]
pub fn check_segmentation_regions(
    ctx: &SegmentationCheckContext<'_>,
    regions: &[SegmentationRegionInput<'_>],
    config: &QualityConfig,
) -> SegmentationCheckSummary {
    let mut issues = Vec::new();
    let mut gt_metrics = Vec::new();
    let profile = config.resolved_profile();
    let t = &config.thresholds;

    for r in regions {
        if r.excluded {
            continue;
        }
        let Some(mask) = r.mask else {
            if !config.is_rule_disabled("segmentation.empty_mask") {
                issues.push(make_seg_issue(
                    ctx,
                    "segmentation.empty_mask",
                    QualitySeverity::Major,
                    EvidenceKind::DeterministicViolation,
                    &r.region_id,
                    "missing_mask",
                    Some(r.region_rect),
                    format!(
                        "Bölge `{}` için geçerli bir metin maskesi bulunamadı.",
                        r.region_id
                    ),
                    json!({ "manual_modified": r.manual_modified }),
                    "Bölge için segmentasyonu yeniden çalıştırın veya editörde maske boyayın.",
                    false,
                ));
            }
            continue;
        };

        let mw = mask.width();
        let mh = mask.height();
        let (ox, oy) = r.mask_origin;

        // 1. Mandatory alignment, origin bounds, and binary polarity check.
        let out_of_bounds = ox.saturating_add(mw) > ctx.image_width
            || oy.saturating_add(mh) > ctx.image_height
            || mw == 0
            || mh == 0;
        if out_of_bounds {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.mask_alignment",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "mask_origin_out_of_bounds",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maskesi ({}x{} @ {},{}) görsel sınırları ({}x{}) dışına taşıyor.",
                    r.region_id, mw, mh, ox, oy, ctx.image_width, ctx.image_height
                ),
                json!({ "origin": [ox, oy], "mask_size": [mw, mh], "image_size": [ctx.image_width, ctx.image_height] }),
                "Maske koordinat başlangıcını bölge koordinatlarıyla yeniden hizalayın.",
                true,
            ));
            continue;
        }

        let origin_mismatch = ox != r.region_rect.x0()
            || oy != r.region_rect.y0()
            || mw != r.region_rect.width()
            || mh != r.region_rect.height();
        if origin_mismatch {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.mask_alignment",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "mask_region_misaligned",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maske alanı ({},{} {}x{}) ile bölge kutusu ({},{} {}x{}) uyuşmuyor.",
                    r.region_id,
                    ox,
                    oy,
                    mw,
                    mh,
                    r.region_rect.x0(),
                    r.region_rect.y0(),
                    r.region_rect.width(),
                    r.region_rect.height()
                ),
                json!({
                    "mask_origin": [ox, oy],
                    "mask_size": [mw, mh],
                    "region_rect": [r.region_rect.x0(), r.region_rect.y0(), r.region_rect.x1(), r.region_rect.y1()]
                }),
                "Maskeyi bölge kutusuyla aynı koordinat uzayında yeniden üretin.",
                true,
            ));
        }

        // Check binary polarity (expected 0 / 255).
        let bytes = mask.as_bytes();
        let non_binary_count = bytes.iter().filter(|&&b| b != 0 && b != 255).count();
        if non_binary_count > 0 {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.mask_alignment",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "non_binary_polarity",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maskesinde ikili (0/255) olmayan {non_binary_count} piksel var.",
                    r.region_id
                ),
                json!({ "non_binary_pixels": non_binary_count }),
                "Maskeyi ikili eşik (0/255) standardına normalize edin.",
                false,
            ));
        }

        let fg_pixels = bytes.iter().filter(|&&b| b > 0).count() as u64;
        let total_pixels = (u64::from(mw) * u64::from(mh)).max(1);
        let coverage = fg_pixels as f32 / total_pixels as f32;

        // 2. Empty mask check.
        if fg_pixels == 0 && !config.is_rule_disabled("segmentation.empty_mask") {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.empty_mask",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "zero_foreground_pixels",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` etkin maskesi tamamen boş (0 ön plan pikseli).",
                    r.region_id
                ),
                json!({ "foreground_pixels": 0, "manual_modified": r.manual_modified }),
                "Maskeyi editörde manuel olarak boyayın veya segmentasyonu yeniden deneyin.",
                false,
            ));
        }

        // 3. Mandatory protected region overlap check.
        if let Some(prot) = r.protected_mask
            && prot.size() == mask.size()
        {
            let overlap = bytes
                .iter()
                .zip(prot.as_bytes())
                .filter(|&(&m, &p)| m > 0 && p > 0)
                .count() as u64;
            if overlap > 0 {
                issues.push(make_seg_issue(
                    ctx,
                    "segmentation.protected_overlap",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    &r.region_id,
                    "protected_mask_intersection",
                    Some(r.region_rect),
                    format!(
                        "Bölge `{}` etkin temizleme maskesi korunan çizim pikselleriyle ({overlap} px) çakışıyor.",
                        r.region_id
                    ),
                    json!({ "protected_overlap_pixels": overlap, "manual_modified": r.manual_modified }),
                    "Etkin maskeden koruma maskesi piksellerini çıkarın (effective = mask \\ protected).",
                    true,
                ));
            }
        }

        // Optional ground-truth metrics (strictly when GT supplied).
        if let Some(gt) = r.ground_truth_mask
            && let Some(m) = compute_mask_ground_truth_metrics(mask, gt)
        {
            gt_metrics.push((r.region_id.clone(), m));
        }

        if !profile.enable_segmentation_heuristics
            || config.is_rule_disabled("segmentation.coverage_and_fragmentation")
        {
            continue;
        }

        // 4. Heuristic coverage, dilation, edge contact, and fragmentation checks.
        if coverage >= t.segmentation_excessive_coverage {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.coverage_and_fragmentation",
                QualitySeverity::Major,
                EvidenceKind::MeasuredQualityRisk,
                &r.region_id,
                "excessive_coverage",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maskesi alanın %{:.1} kısmını kaplıyor (balon kenarı veya çizim silinme riski).",
                    r.region_id,
                    coverage * 100.0
                ),
                json!({ "coverage_ratio": coverage, "manual_modified": r.manual_modified }),
                "Maske kapsamını editörde daraltın; konuşma balonu kenarlarını koruyun.",
                false,
            ));
        } else if fg_pixels > 0
            && coverage < t.segmentation_low_coverage
            && !r.is_short_punctuation_or_single_char
        {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.coverage_and_fragmentation",
                QualitySeverity::Minor,
                EvidenceKind::HeuristicSuspicion,
                &r.region_id,
                "low_coverage",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maske kapsamı çok düşük (%{:.2}); metin bileşenleri eksik olabilir.",
                    r.region_id,
                    coverage * 100.0
                ),
                json!({ "coverage_ratio": coverage, "foreground_pixels": fg_pixels, "manual_modified": r.manual_modified }),
                "Eksik metin parçası kalmadığından emin olun.",
                false,
            ));
        }

        if let Some(raw_px) = r.raw_pixel_count
            && raw_px > 0
        {
            let ratio = fg_pixels as f32 / raw_px as f32;
            if ratio > t.segmentation_excessive_expansion_ratio && !r.manual_modified {
                issues.push(make_seg_issue(
                    ctx,
                    "segmentation.coverage_and_fragmentation",
                    QualitySeverity::Major,
                    EvidenceKind::MeasuredQualityRisk,
                    &r.region_id,
                    "excessive_dilation",
                    Some(r.region_rect),
                    format!(
                        "Bölge `{}` maskesi ham segmentasyona göre {:.2}x genişlemiş (aşırı dilation riski).",
                        r.region_id, ratio
                    ),
                    json!({ "raw_pixels": raw_px, "effective_pixels": fg_pixels, "expansion_ratio": ratio }),
                    "Daha muhafazakâr maske ön ayarı seçin veya editörde silgiyle daraltın.",
                    false,
                ));
            }
        }

        // Edge contact check (mask touching crop boundary may clip text or bleed into bubble borders).
        let mut border_fg = 0u64;
        let mut border_total = 0u64;
        let wu = mw as usize;
        let hu = mh as usize;
        for x in 0..wu {
            border_total += 2;
            if bytes[x] > 0 {
                border_fg += 1;
            }
            if bytes[(hu - 1) * wu + x] > 0 {
                border_fg += 1;
            }
        }
        for y in 1..hu.saturating_sub(1) {
            border_total += 2;
            if bytes[y * wu] > 0 {
                border_fg += 1;
            }
            if bytes[y * wu + (wu - 1)] > 0 {
                border_fg += 1;
            }
        }
        let edge_ratio = border_fg as f32 / border_total.max(1) as f32;
        if edge_ratio > t.segmentation_edge_contact_ratio {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.coverage_and_fragmentation",
                QualitySeverity::Minor,
                EvidenceKind::HeuristicSuspicion,
                &r.region_id,
                "edge_contact",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maskesi kenarların %{:.1} kısmına temas ediyor (balon kenarı taşma riski).",
                    r.region_id,
                    edge_ratio * 100.0
                ),
                json!({ "edge_contact_ratio": edge_ratio, "border_fg_pixels": border_fg }),
                "Maskenin konuşma balonu sınır çizgisine taşmadığını doğrulayın.",
                false,
            ));
        }

        // Fragmentation check.
        let comps = find_connected_components(bytes, mw, mh, 1);
        if comps.len() > t.segmentation_max_components {
            issues.push(make_seg_issue(
                ctx,
                "segmentation.coverage_and_fragmentation",
                QualitySeverity::Minor,
                EvidenceKind::HeuristicSuspicion,
                &r.region_id,
                "mask_fragmentation",
                Some(r.region_rect),
                format!(
                    "Bölge `{}` maskesi aşırı parçalanmış ({} bağlı bileşen); gürültü/screentone kalıntısı olabilir.",
                    r.region_id,
                    comps.len()
                ),
                json!({ "connected_components": comps.len(), "threshold": t.segmentation_max_components }),
                "Maskeyi temizleyin veya gürültülü küçük parçaları silin.",
                false,
            ));
        }
    }

    SegmentationCheckSummary {
        issues,
        ground_truth_metrics: gt_metrics,
    }
}
