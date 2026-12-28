//! Detection quality verification (Phase G) & Missed Text Candidate Detection (Phase H).
//!
//! Invariants:
//! - Low confidence alone is NEVER treated as a deterministic violation.
//! - TextInBubble / FreeText inside a parent Bubble is NEVER falsely flagged as duplicate.
//! - Missed text candidates are STRICTLY `EvidenceKind::HeuristicSuspicion` for human review;
//!   they NEVER trigger automatic cleaning without human approval.

use std::collections::{BTreeMap, BTreeSet};

use ruhmanga_detection::{DetectionBBox, DetectionClass};
use ruhmanga_image::{ImageBuffer, PixelFormat, PixelRect};
use ruhmanga_storage::now_unix_ms;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::QualityConfig;
use crate::metrics::find_connected_components;
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

/// Normalized input representation of a detection region (from `DetectionResult` or `EditorDocument`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionRegionInput {
    pub region_id: String,
    pub class: DetectionClass,
    pub bbox: DetectionBBox,
    pub confidence: Option<f32>,
    pub parent_bubble_id: Option<String>,
    pub reading_order: Option<usize>,
    pub tile_origin_y: Option<u32>,
    pub excluded: bool,
}

#[derive(Debug, Clone)]
pub struct DetectionCheckContext<'a> {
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
    pub tile_seam_ys: &'a [u32],
}

fn rect_from_bbox_clamped(b: DetectionBBox, w: u32, h: u32) -> Option<PixelRect> {
    if !b.x1.is_finite() || !b.y1.is_finite() || !b.x2.is_finite() || !b.y2.is_finite() {
        return None;
    }
    let x0 = b.x1.floor().clamp(0.0, f64::from(w)) as u32;
    let y0 = b.y1.floor().clamp(0.0, f64::from(h)) as u32;
    let x1 = b.x2.ceil().clamp(0.0, f64::from(w)) as u32;
    let y1 = b.y2.ceil().clamp(0.0, f64::from(h)) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    PixelRect::from_edges(x0, y0, x1, y1).ok()
}

#[allow(clippy::too_many_arguments)]
fn make_det_issue(
    ctx: &DetectionCheckContext<'_>,
    rule_id: &str,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    region_id: Option<&str>,
    discriminator: &str,
    rect: Option<PixelRect>,
    explanation: String,
    technical_evidence: serde_json::Value,
    confidence: Option<f32>,
    suggested_action: &str,
    deterministic_blocking: bool,
) -> QualityIssue {
    let now = now_unix_ms();
    QualityIssue {
        issue_id: QualityIssueId::compute(
            rule_id,
            ctx.scope_anchor,
            region_id,
            None,
            discriminator,
        ),
        rule_id: rule_id.to_owned(),
        rule_version: "1.0.0".to_owned(),
        category: QualityCategory::Detection,
        severity,
        evidence_kind,
        status: IssueStatus::Open,
        series_id: ctx.series_id.map(str::to_owned),
        chapter_id: ctx.chapter_id.map(str::to_owned),
        batch_chapter_id: ctx.batch_chapter_id.map(str::to_owned),
        page_id: ctx.page_id.map(str::to_owned),
        job_id: ctx.job_id.map(str::to_owned),
        publication_id: None,
        region_id: region_id.map(str::to_owned),
        layer_id: None,
        document_id: ctx.document_id.map(str::to_owned),
        document_revision: ctx.document_revision,
        source_fingerprint: ctx.source_fingerprint.to_owned(),
        root_cause_issue_id: None,
        affected_rect: rect,
        explanation,
        technical_evidence,
        detection_method: "detection_geometry_verifier".to_owned(),
        confidence,
        confidence_note: confidence.map(|_| {
            "Model class score is a heuristic signal, NOT verified detection accuracy %.".to_owned()
        }),
        suggested_action: suggested_action.to_owned(),
        correction_eligibility: CorrectionEligibility::HumanApprovalRequired,
        deterministic_blocking,
        evidence_items: Vec::new(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

/// Runs deterministic & heuristic detection quality checks over `regions`.
#[must_use]
pub fn check_detection_regions(
    ctx: &DetectionCheckContext<'_>,
    regions: &[DetectionRegionInput],
    config: &QualityConfig,
) -> Vec<QualityIssue> {
    let mut issues = Vec::new();
    let profile = config.resolved_profile();
    let t = &config.thresholds;
    let img_w = f64::from(ctx.image_width.max(1));
    let img_h = f64::from(ctx.image_height.max(1));
    let img_area = img_w * img_h;

    let bubble_ids: BTreeSet<&str> = regions
        .iter()
        .filter(|r| r.class == DetectionClass::Bubble && !r.excluded)
        .map(|r| r.region_id.as_str())
        .collect();

    // 1. Mandatory deterministic bbox & OOB validation (`detection.invalid_bbox`).
    for r in regions {
        if r.excluded {
            continue;
        }
        let b = r.bbox;
        let finite = b.x1.is_finite() && b.y1.is_finite() && b.x2.is_finite() && b.y2.is_finite();
        let positive = finite && b.x2 > b.x1 && b.y2 > b.y1;
        let in_bounds =
            finite && b.x1 >= -0.5 && b.y1 >= -0.5 && b.x2 <= img_w + 0.5 && b.y2 <= img_h + 0.5;

        if !finite || !positive {
            issues.push(make_det_issue(
                ctx,
                "detection.invalid_bbox",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(&r.region_id),
                "non_finite_or_non_positive",
                None,
                format!(
                    "Bölge `{}` geçersiz veya sıfır alanlı sınırlayıcı kutuya sahip ({:.1}, {:.1}, {:.1}, {:.1}).",
                    r.region_id, b.x1, b.y1, b.x2, b.y2
                ),
                json!({ "bbox": [b.x1, b.y1, b.x2, b.y2], "image_size": [ctx.image_width, ctx.image_height] }),
                None,
                "Editörde bölgenin sınırlarını düzeltin veya geçersiz bölgeyi kaldırın.",
                true,
            ));
            continue;
        }

        if !in_bounds {
            issues.push(make_det_issue(
                ctx,
                "detection.invalid_bbox",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(&r.region_id),
                "out_of_bounds",
                rect_from_bbox_clamped(b, ctx.image_width, ctx.image_height),
                format!(
                    "Bölge `{}` görsel sınırlarının ({}x{}) dışına taşıyor.",
                    r.region_id, ctx.image_width, ctx.image_height
                ),
                json!({ "bbox": [b.x1, b.y1, b.x2, b.y2], "image_size": [ctx.image_width, ctx.image_height] }),
                None,
                "Bölge koordinatlarını görsel sınırları içine kırpın.",
                true,
            ));
        }

        if !profile.enable_detection_heuristics {
            continue;
        }

        // 2. Geometry anomalies, edge proximity, low confidence, tile boundary proximity.
        if !config.is_rule_disabled("detection.anomaly_geometry") {
            let bw = b.width();
            let bh = b.height();
            let area = b.area();
            let rect = rect_from_bbox_clamped(b, ctx.image_width, ctx.image_height);

            if bw < t.detection_min_region_px || bh < t.detection_min_region_px {
                issues.push(make_det_issue(
                    ctx,
                    "detection.anomaly_geometry",
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    Some(&r.region_id),
                    "too_small",
                    rect,
                    format!(
                        "Bölge `{}` alışılmadık derecede küçük ({:.1}x{:.1} px).",
                        r.region_id, bw, bh
                    ),
                    json!({ "width": bw, "height": bh, "threshold_px": t.detection_min_region_px }),
                    r.confidence,
                    "Bölgenin gerçek bir metin/noktalama olup olmadığını inceleyin.",
                    false,
                ));
            }

            if area / img_area > t.detection_max_area_ratio {
                issues.push(make_det_issue(
                    ctx,
                    "detection.anomaly_geometry",
                    QualitySeverity::Major,
                    EvidenceKind::HeuristicSuspicion,
                    Some(&r.region_id),
                    "oversized",
                    rect,
                    format!(
                        "Bölge `{}` sayfanın %{:.1} alanını kaplıyor (olağandışı büyük algılama).",
                        r.region_id,
                        (area / img_area) * 100.0
                    ),
                    json!({ "area_ratio": area / img_area, "threshold": t.detection_max_area_ratio }),
                    r.confidence,
                    "Yanlış büyük kutuyu editörde küçültün veya silin.",
                    false,
                ));
            }

            if r.class != DetectionClass::Bubble
                && (b.x1 < t.detection_edge_margin_px
                    || b.y1 < t.detection_edge_margin_px
                    || (img_w - b.x2) < t.detection_edge_margin_px
                    || (img_h - b.y2) < t.detection_edge_margin_px)
            {
                issues.push(make_det_issue(
                    ctx,
                    "detection.anomaly_geometry",
                    QualitySeverity::Information,
                    EvidenceKind::HeuristicSuspicion,
                    Some(&r.region_id),
                    "near_image_edge",
                    rect,
                    format!(
                        "Metin bölgesi `{}` sayfa kenarına çok yakın; kesilmiş metin olabilir.",
                        r.region_id
                    ),
                    json!({ "bbox": [b.x1, b.y1, b.x2, b.y2], "edge_margin_px": t.detection_edge_margin_px }),
                    r.confidence,
                    "Kenardaki metnin tam okunduğunu doğrulayın.",
                    false,
                ));
            }

            if let Some(conf) = r.confidence
                && conf < t.detection_low_confidence
            {
                issues.push(make_det_issue(
                    ctx,
                    "detection.anomaly_geometry",
                    QualitySeverity::Minor,
                    EvidenceKind::ModelAssessment,
                    Some(&r.region_id),
                    "low_confidence",
                    rect,
                    format!(
                        "Bölge `{}` düşük algılama skoru ({:.2}) taşıyor; tek başına kesin hata değildir, inceleme önerilir.",
                        r.region_id, conf
                    ),
                    json!({ "confidence": conf, "threshold": t.detection_low_confidence }),
                    Some(conf),
                    "Bölgenin geçerli bir metin alanı olduğunu editörde onaylayın.",
                    false,
                ));
            }

            for &seam_y in ctx.tile_seam_ys {
                let sy = f64::from(seam_y);
                if (b.y1 - sy).abs() <= 4.0 || (b.y2 - sy).abs() <= 4.0 {
                    issues.push(make_det_issue(
                        ctx,
                        "detection.anomaly_geometry",
                        QualitySeverity::Minor,
                        EvidenceKind::HeuristicSuspicion,
                        Some(&r.region_id),
                        &format!("tile_seam_{seam_y}"),
                        rect,
                        format!(
                            "Bölge `{}` tile sınırı (y={seam_y}) üzerinde sonlanıyor; bölünmüş algılama riski.",
                            r.region_id
                        ),
                        json!({ "seam_y": seam_y, "bbox_y": [b.y1, b.y2] }),
                        r.confidence,
                        "Tile sınırındaki kutunun komşu tile ile doğru birleştiğini kontrol edin.",
                        false,
                    ));
                    break;
                }
            }
        }
    }

    if !profile.enable_detection_heuristics {
        return issues;
    }

    // 3. Duplicate / suspicious overlapping detections (ONLY same class — NEVER bubble vs child text!).
    if !config.is_rule_disabled("detection.duplicate_region") {
        let active: Vec<&DetectionRegionInput> = regions.iter().filter(|r| !r.excluded).collect();
        for i in 0..active.len() {
            for j in (i + 1)..active.len() {
                let a = active[i];
                let b = active[j];
                if a.class != b.class {
                    // Text inside a Bubble or FreeText overlapping Bubble is expected, NOT a duplicate!
                    continue;
                }
                let iou = a.bbox.iou(b.bbox);
                if iou >= t.detection_duplicate_iou {
                    issues.push(make_det_issue(
                        ctx,
                        "detection.duplicate_region",
                        QualitySeverity::Major,
                        EvidenceKind::MeasuredQualityRisk,
                        Some(&b.region_id),
                        &format!("dup_{}_{}", a.region_id, b.region_id),
                        rect_from_bbox_clamped(b.bbox, ctx.image_width, ctx.image_height),
                        format!(
                            "Bölge `{}` ile `{}` aynı sınıfta yüksek örtüşme gösteriyor (IoU={:.2}); yinelenen algılama riski.",
                            a.region_id, b.region_id, iou
                        ),
                        json!({ "region_a": a.region_id, "region_b": b.region_id, "iou": iou, "class": format!("{:?}", a.class) }),
                        None,
                        "Editörde yinelenen bölgeyi inceleyip gereksiz olanı devre dışı bırakın.",
                        false,
                    ));
                }
            }
        }
    }

    // 4. Parent bubble association checks.
    if !config.is_rule_disabled("detection.bubble_association") {
        for r in regions.iter().filter(|r| !r.excluded) {
            if let Some(ref parent) = r.parent_bubble_id {
                if !bubble_ids.contains(parent.as_str()) {
                    issues.push(make_det_issue(
                        ctx,
                        "detection.bubble_association",
                        QualitySeverity::Major,
                        EvidenceKind::DeterministicViolation,
                        Some(&r.region_id),
                        "dangling_parent_bubble",
                        rect_from_bbox_clamped(r.bbox, ctx.image_width, ctx.image_height),
                        format!(
                            "Bölge `{}` mevcut olmayan bir konuşma balonuna (`{parent}`) bağlı.",
                            r.region_id
                        ),
                        json!({ "region_id": r.region_id, "parent_bubble_id": parent }),
                        None,
                        "Bölgenin üst balon bağlantısını güncelleyin.",
                        false,
                    ));
                }
            } else if r.class == DetectionClass::TextInBubble && !bubble_ids.is_empty() {
                issues.push(make_det_issue(
                    ctx,
                    "detection.bubble_association",
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    Some(&r.region_id),
                    "orphan_text_in_bubble",
                    rect_from_bbox_clamped(r.bbox, ctx.image_width, ctx.image_height),
                    format!(
                        "`TextInBubble` sınıfındaki `{}` bölgesi hiçbir konuşma balonuna bağlı değil.",
                        r.region_id
                    ),
                    json!({ "region_id": r.region_id }),
                    r.confidence,
                    "Bölgeyi uygun konuşma balonuna bağlayın veya FreeText olarak işaretleyin.",
                    false,
                ));
            }
        }
    }

    // 5. Reading order consistency checks (duplicate indices / strong vertical inversion).
    if !config.is_rule_disabled("detection.reading_order") {
        let mut seen_orders: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
        let mut ordered_text: Vec<(usize, &DetectionRegionInput)> = Vec::new();
        for r in regions
            .iter()
            .filter(|r| !r.excluded && r.class != DetectionClass::Bubble)
        {
            if let Some(ord) = r.reading_order {
                seen_orders.entry(ord).or_default().push(&r.region_id);
                ordered_text.push((ord, r));
            }
        }
        for (ord, rids) in seen_orders {
            if rids.len() > 1 {
                issues.push(make_det_issue(
                    ctx,
                    "detection.reading_order",
                    QualitySeverity::Major,
                    EvidenceKind::DeterministicViolation,
                    Some(rids[0]),
                    &format!("dup_order_{ord}"),
                    None,
                    format!(
                        "Okuma sırası indeksi {ord} birden fazla bölgeye atanmış: {}.",
                        rids.join(", ")
                    ),
                    json!({ "reading_order": ord, "regions": rids }),
                    None,
                    "Editörde bölgelerin okuma sırasını benzersiz şekilde düzenleyin.",
                    false,
                ));
            }
        }
        ordered_text.sort_by_key(|(o, _)| *o);
        for pair in ordered_text.windows(2) {
            let (o1, r1) = pair[0];
            let (o2, r2) = pair[1];
            // If r2 is far above r1 (by > 25% of page height) in vertical reading order, flag suspicion.
            if r1.bbox.y1 - r2.bbox.y2 > img_h * 0.25 {
                issues.push(make_det_issue(
                    ctx,
                    "detection.reading_order",
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    Some(&r2.region_id),
                    &format!("inversion_{o1}_{o2}"),
                    rect_from_bbox_clamped(r2.bbox, ctx.image_width, ctx.image_height),
                    format!(
                        "Okuma sırası ({o1} → {o2}) arasında belirgin dikey terslik tespit edildi (`{}` → `{}`).",
                        r1.region_id, r2.region_id
                    ),
                    json!({ "prev": r1.region_id, "next": r2.region_id, "prev_y1": r1.bbox.y1, "next_y2": r2.bbox.y2 }),
                    None,
                    "Okuma sırasının sayfa düzenine (manga/webtoon) uygunluğunu kontrol edin.",
                    false,
                ));
            }
        }
    }

    issues
}

/// Phase H: Heuristic connected-component missed-text candidate detector.
///
/// Looks for compact dark-stroke-on-bright-interior clusters (typical manga dialogue inside
/// white/light bubbles) that lie OUTSIDE all existing detection boxes.
///
/// Guarantees:
/// - STRICTLY `EvidenceKind::HeuristicSuspicion` and `CorrectionEligibility::ManualActionOnly`.
/// - NEVER claims 100% recall over all missed text and NEVER triggers auto-cleaning.
#[must_use]
pub fn detect_missed_text_candidates(
    ctx: &DetectionCheckContext<'_>,
    source_image: &ImageBuffer,
    existing_regions: &[DetectionRegionInput],
    config: &QualityConfig,
) -> Vec<QualityIssue> {
    if !config.resolved_profile().enable_missed_text_candidates
        || config.is_rule_disabled("detection.missed_text_candidate")
    {
        return Vec::new();
    }

    let w = source_image.width();
    let h = source_image.height();
    if w < 16 || h < 16 {
        return Vec::new();
    }

    // Downscale stride for fast bounded memory scanning on huge webtoons.
    let stride = if w * h > 4_000_000 { 2usize } else { 1usize };
    let sw = (w as usize) / stride;
    let sh = (h as usize) / stride;
    if sw < 8 || sh < 8 {
        return Vec::new();
    }

    let bpp = usize::from(source_image.format().channels());
    let fmt = source_image.format();
    let bytes = source_image.as_bytes();

    // Mark covered detection boxes so we only inspect uncovered areas.
    let mut covered = vec![false; sw * sh];
    for r in existing_regions.iter().filter(|r| !r.excluded) {
        if let Some(rect) = rect_from_bbox_clamped(r.bbox, w, h) {
            let x0 = (rect.x0() as usize) / stride;
            let y0 = (rect.y0() as usize) / stride;
            let x1 = ((rect.x1() as usize) / stride).min(sw);
            let y1 = ((rect.y1() as usize) / stride).min(sh);
            for y in y0..y1 {
                for x in x0..x1 {
                    covered[y * sw + x] = true;
                }
            }
        }
    }

    // Build binary map of dark ink pixels sitting inside locally bright surround (stroke-like).
    let mut luma = vec![0u8; sw * sh];
    for sy in 0..sh {
        let oy = sy * stride;
        for sx in 0..sw {
            let ox = sx * stride;
            let idx = (oy * (w as usize) + ox) * bpp;
            let lum = match fmt {
                PixelFormat::Rgb8 | PixelFormat::Rgba8 => (0.299 * f32::from(bytes[idx])
                    + 0.587 * f32::from(bytes[idx + 1])
                    + 0.114 * f32::from(bytes[idx + 2]))
                .round() as u8,
                PixelFormat::Grayscale8 => bytes[idx],
            };
            luma[sy * sw + sx] = lum;
        }
    }

    let mut ink_map = vec![0u8; sw * sh];
    for sy in 2..sh.saturating_sub(2) {
        for sx in 2..sw.saturating_sub(2) {
            let i = sy * sw + sx;
            if covered[i] || luma[i] > 85 {
                continue;
            }
            // Count bright neighboring pixels at +/-2 offset (glyph strokes sit on light bg).
            let bright_ring = [
                luma[(sy - 2) * sw + sx],
                luma[(sy + 2) * sw + sx],
                luma[sy * sw + (sx - 2)],
                luma[sy * sw + (sx + 2)],
            ]
            .into_iter()
            .filter(|&v| v >= 200)
            .count();
            if bright_ring >= 2 {
                ink_map[i] = 255;
            }
        }
    }

    // Dilate horizontally by 3px in downscaled space to group nearby glyph strokes into a word/line box.
    let mut grouped = vec![0u8; sw * sh];
    for sy in 0..sh {
        for sx in 0..sw {
            if ink_map[sy * sw + sx] == 0 {
                continue;
            }
            let x0 = sx.saturating_sub(3);
            let x1 = (sx + 4).min(sw);
            let y0 = sy.saturating_sub(1);
            let y1 = (sy + 2).min(sh);
            for gy in y0..y1 {
                for gx in x0..x1 {
                    if !covered[gy * sw + gx] {
                        grouped[gy * sw + gx] = 255;
                    }
                }
            }
        }
    }

    let comps = find_connected_components(&grouped, sw as u32, sh as u32, 36);
    let mut issues = Vec::new();
    let max_candidates = 10usize;

    for (idx, comp) in comps.into_iter().enumerate() {
        if issues.len() >= max_candidates {
            break;
        }
        let cw = comp.rect.width();
        let ch = comp.rect.height();
        let area = u64::from(cw) * u64::from(ch);
        if cw < 10 || ch < 6 || area > ((sw * sh) as u64 / 4) {
            continue;
        }
        // Measure UNDILATED ink density inside the component bbox so real glyph strokes (moderate
        // density) are distinguished from solid black panels (density ~1.0) or empty boxes.
        let mut raw_ink_pixels = 0u64;
        for gy in comp.rect.y0()..comp.rect.y1() {
            for gx in comp.rect.x0()..comp.rect.x1() {
                if ink_map[gy as usize * sw + gx as usize] != 0 {
                    raw_ink_pixels += 1;
                }
            }
        }
        let ink_ratio = raw_ink_pixels as f64 / area.max(1) as f64;
        if !(0.06..=0.78).contains(&ink_ratio) {
            continue;
        }
        let fill_ratio = ink_ratio;
        let orig_rect = PixelRect::from_edges(
            (comp.rect.x0() as usize * stride) as u32,
            (comp.rect.y0() as usize * stride) as u32,
            ((comp.rect.x1() as usize * stride) as u32).min(w),
            ((comp.rect.y1() as usize * stride) as u32).min(h),
        )
        .ok();

        let mut iss = make_det_issue(
            ctx,
            "detection.missed_text_candidate",
            QualitySeverity::Minor,
            EvidenceKind::HeuristicSuspicion,
            None,
            &format!("missed_cc_{idx}"),
            orig_rect,
            "Algılanmamış metin adayı şüphesi (bağlı bileşen vuruş yoğunluğu). Çizim/efekt kaynaklı yanlış pozitif olabilir; otomatik temizleme yapılmaz.".to_owned(),
            json!({
                "component_pixels": comp.pixel_count,
                "fill_ratio": fill_ratio,
                "stride": stride,
                "auto_clean_authorized": false
            }),
            None,
            "Bölgeyi editörde inceleyin; gerçek metinse manuel bölge olarak ekleyin.",
            false,
        );
        iss.detection_method = "connected_component_stroke_heuristic".to_owned();
        iss.correction_eligibility = CorrectionEligibility::ManualActionOnly;
        issues.push(iss);
    }

    issues
}
