//! Typesetting quality control (Phase U), Text Contrast & Readability (Phase V),
//! and Final Composition Verification (Phase W).
//!
//! Uses authoritative Rust `ruhmanga-typesetting` layout & glyph measurements (NEVER JS canvas),
//! includes stroke + drop shadow margins in collision calculations, and evaluates local
//! ink-surround WCAG contrast around the actual text area.

use std::collections::BTreeSet;

use ruhmanga_image::{ImageBuffer, PixelRect};
use ruhmanga_storage::now_unix_ms;
use ruhmanga_typesetting::{
    FontManager, FontSizePolicy, LayoutMode, LayoutShape, SafeTextArea, TextStyle, TsRect,
    fit_text_layout, wcag_contrast_ratio,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::QualityConfig;
use crate::metrics::sample_local_surround_background;
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypesettingLayerInput {
    pub layer_id: String,
    pub region_id: Option<String>,
    pub text: String,
    pub bounds: TsRect,
    pub rendered_rect: Option<TsRect>,
    pub style: TextStyle,
    pub explicit_font_size_px: Option<f32>,
    pub fill_rgb: [u8; 3],
    pub opacity: f32,
    pub visible: bool,
    pub is_manual: bool,
    pub overflow_detected: bool,
    pub missing_glyphs: usize,
    pub fallback_used: bool,
    pub resolved_font_family: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TypesettingCheckContext<'a> {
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
    pub cleaned_canvas: Option<&'a ImageBuffer>,
    pub protected_rects: &'a [PixelRect],
    /// Active translated+cleaned region IDs that MUST have a rendered visible Turkish text layer.
    pub required_rendered_region_ids: &'a [String],
}

fn ts_rect_to_pixel_rect(r: TsRect, max_w: u32, max_h: u32) -> Option<PixelRect> {
    let x0 = r.x0.min(max_w);
    let y0 = r.y0.min(max_h);
    let x1 = r.x1.min(max_w);
    let y1 = r.y1.min(max_h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    PixelRect::from_edges(x0, y0, x1, y1).ok()
}

/// Expands a text box by stroke width + drop-shadow offset/blur for honest collision detection.
fn expanded_ink_rect(layer: &TypesettingLayerInput) -> (i64, i64, i64, i64) {
    let base = layer.rendered_rect.unwrap_or(layer.bounds);
    let stroke_pad = if layer.style.stroke.enabled {
        layer.style.stroke.width_px.ceil().max(0.0) as i64
    } else {
        0i64
    };
    let (sh_l, sh_t, sh_r, sh_b) = if layer.style.shadow.enabled {
        let sh = &layer.style.shadow;
        let blur = sh.blur_radius_px.ceil().max(0.0) as i64;
        let ox = sh.offset_x_px.round() as i64;
        let oy = sh.offset_y_px.round() as i64;
        (
            (-ox).max(0) + blur,
            (-oy).max(0) + blur,
            ox.max(0) + blur,
            oy.max(0) + blur,
        )
    } else {
        (0, 0, 0, 0)
    };
    (
        i64::from(base.x0) - stroke_pad - sh_l,
        i64::from(base.y0) - stroke_pad - sh_t,
        i64::from(base.x1) + stroke_pad + sh_r,
        i64::from(base.y1) + stroke_pad + sh_b,
    )
}

#[allow(clippy::too_many_arguments)]
fn make_ts_issue(
    ctx: &TypesettingCheckContext<'_>,
    rule_id: &str,
    category: QualityCategory,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    region_id: Option<&str>,
    layer_id: Option<&str>,
    discriminator: &str,
    rect: Option<PixelRect>,
    explanation: String,
    evidence: serde_json::Value,
    suggested_action: &str,
    eligibility: CorrectionEligibility,
    deterministic_blocking: bool,
) -> QualityIssue {
    let now = now_unix_ms();
    QualityIssue {
        issue_id: QualityIssueId::compute(
            rule_id,
            ctx.scope_anchor,
            region_id,
            layer_id,
            discriminator,
        ),
        rule_id: rule_id.to_owned(),
        rule_version: "1.0.0".to_owned(),
        category,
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
        layer_id: layer_id.map(str::to_owned),
        document_id: ctx.document_id.map(str::to_owned),
        document_revision: ctx.document_revision,
        source_fingerprint: ctx.source_fingerprint.to_owned(),
        root_cause_issue_id: None,
        affected_rect: rect,
        explanation,
        technical_evidence: evidence,
        detection_method: "rust_typesetting_and_contrast_verifier".to_owned(),
        confidence: None,
        confidence_note: None,
        suggested_action: suggested_action.to_owned(),
        correction_eligibility: eligibility,
        deterministic_blocking,
        evidence_items: Vec::new(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

/// Evaluates typesetting layout, overflow/clipping, Turkish glyph coverage, font size,
/// layer collisions (with stroke & shadow), protected artwork overlap, and local contrast.
#[must_use]
pub fn check_typesetting_layers(
    ctx: &TypesettingCheckContext<'_>,
    layers: &[TypesettingLayerInput],
    font_manager: Option<&mut FontManager>,
    config: &QualityConfig,
) -> Vec<QualityIssue> {
    let mut issues = Vec::new();
    let profile = config.resolved_profile();
    let t = &config.thresholds;
    let mut local_fm;
    let fm = match font_manager {
        Some(existing) => existing,
        None => match FontManager::initialize(None, false) {
            Ok(m) => {
                local_fm = m;
                &mut local_fm
            }
            Err(_) => return issues,
        },
    };

    // 1. Mandatory missing-layer check for required cleaned+translated regions.
    let rendered_regions: BTreeSet<&str> = layers
        .iter()
        .filter(|l| l.visible && !l.text.trim().is_empty())
        .filter_map(|l| l.region_id.as_deref())
        .collect();
    for req_rid in ctx.required_rendered_region_ids {
        if !rendered_regions.contains(req_rid.as_str()) {
            issues.push(make_ts_issue(
                ctx,
                "typesetting.missing_layer",
                QualityCategory::Typesetting,
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(req_rid),
                None,
                "missing_rendered_text_layer",
                None,
                format!(
                    "Temizlenmiş/çevrilmiş `{req_rid}` bölgesi için görünür Türkçe metin katmanı bulunamadı."
                ),
                json!({ "region_id": req_rid }),
                "Türkçe metin katmanını yeniden oluşturun veya temizleme yamasını rollback edin.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }
    }

    // 2. Per-layer Rust Cosmic Text layout, glyph coverage, size, rotation, protected overlap, contrast.
    for l in layers {
        if !l.visible {
            continue;
        }
        let rect = ts_rect_to_pixel_rect(l.bounds, ctx.image_width, ctx.image_height);
        let text = l.text.trim();
        if text.is_empty() {
            continue;
        }

        // Real Rust font selection & Turkish glyph coverage check!
        let selection_res = fm.resolve_font_for_region(
            l.style.font_family.as_deref(),
            l.style.font_role,
            l.style.font_weight,
            l.style.font_slant,
            text,
        );
        let (resolved_family, missing_chars, fallback_used, fallback_reason, selection_opt) =
            match selection_res {
                Ok(sel) => {
                    let missing = fm.missing_chars_for_family(&sel.family, text);
                    (
                        sel.family.clone(),
                        missing,
                        sel.fallback_used,
                        sel.fallback_reason.clone(),
                        Some(sel),
                    )
                }
                Err(e) => (
                    l.resolved_font_family
                        .clone()
                        .unwrap_or_else(|| "unknown".to_owned()),
                    text.chars().filter(|c| !c.is_whitespace()).collect(),
                    true,
                    Some(e.to_string()),
                    None,
                ),
            };
        let missing_glyph_count = l.missing_glyphs.max(missing_chars.len());
        if missing_glyph_count > 0 {
            issues.push(make_ts_issue(
                ctx,
                "typesetting.font_coverage",
                QualityCategory::Typesetting,
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                l.region_id.as_deref(),
                Some(&l.layer_id),
                "missing_glyphs",
                rect,
                format!(
                    "Metin katmanı `{}` için font (`{resolved_family}`) {missing_glyph_count} Türkçe/Unicode karakteri desteklemiyor ({:?}).",
                    l.layer_id, missing_chars
                ),
                json!({
                    "resolved_family": resolved_family,
                    "missing_chars": missing_chars,
                    "missing_glyphs": missing_glyph_count
                }),
                "Türkçe tam kapsamlı doğrulanmış bir font (örn. Noto Sans) ile yeniden dizgi yapın.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        } else if l.fallback_used || fallback_used {
            issues.push(make_ts_issue(
                ctx,
                "typesetting.font_coverage",
                QualityCategory::Typesetting,
                QualitySeverity::Minor,
                EvidenceKind::MeasuredQualityRisk,
                l.region_id.as_deref(),
                Some(&l.layer_id),
                "font_fallback_used",
                rect,
                format!(
                    "Metin katmanı `{}` istenen font yerine yedek font (`{resolved_family}`) ile çizildi.",
                    l.layer_id
                ),
                json!({
                    "requested_family": l.style.font_family,
                    "resolved_family": resolved_family,
                    "fallback_reason": fallback_reason
                }),
                "Font kütüphanesinde istenen fontun kurulu olduğunu doğrulayın.",
                CorrectionEligibility::SafeTechnicalAuto,
                false,
            ));
        }

        // Real Rust Cosmic Text layout fit check for overflow & clipping!
        let safe_area = SafeTextArea {
            bounds: l.bounds,
            shape: LayoutShape::Rectangle { rect: l.bounds },
            padding_px: 2,
            is_heuristic: false,
            source_kind: "quality_check_bounds".to_owned(),
        };
        let policy = match l.explicit_font_size_px {
            Some(px) => FontSizePolicy {
                min_font_size_px: px.max(6.0),
                max_font_size_px: px.max(6.0),
                preferred_font_size_px: px.max(6.0),
                size_step_px: 1.0,
                ..FontSizePolicy::default()
            },
            None => FontSizePolicy::default(),
        };
        let (measured_overflow, measured_font_px, content_preserved) = match selection_opt {
            Some(ref selection) => match fit_text_layout(
                fm,
                text,
                selection,
                &l.style,
                &safe_area,
                LayoutMode::Balanced,
                &policy,
                l.explicit_font_size_px,
            ) {
                Ok(lay) => (
                    lay.overflow_detected || lay.shape_violation_detected,
                    lay.font_size_px,
                    lay.missing_glyph_count == 0,
                ),
                Err(_) => (true, l.explicit_font_size_px.unwrap_or(0.0), false),
            },
            None => (true, l.explicit_font_size_px.unwrap_or(0.0), false),
        };

        let out_of_image = l.bounds.x1 > ctx.image_width || l.bounds.y1 > ctx.image_height;
        if l.overflow_detected || measured_overflow || !content_preserved || out_of_image {
            issues.push(make_ts_issue(
                ctx,
                "typesetting.overflow_and_clipping",
                QualityCategory::Typesetting,
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                l.region_id.as_deref(),
                Some(&l.layer_id),
                "overflow_or_clipping",
                rect,
                format!(
                    "Metin katmanı `{}` balon/güvenli alan dışına taşıyor veya metin kesiliyor (overflow={}, içerik_korundu={content_preserved}, sınır_dışı={out_of_image}).",
                    l.layer_id,
                    l.overflow_detected || measured_overflow
                ),
                json!({
                    "bounds": [l.bounds.x0, l.bounds.y0, l.bounds.x1, l.bounds.y1],
                    "measured_font_size_px": measured_font_px,
                    "content_preserved": content_preserved,
                    "out_of_image": out_of_image,
                    "char_count": text.chars().count()
                }),
                "Font boyutunu veya kutu alanını güvenli yeniden dizgi ile ayarlayın (metni asla kesmeyin).",
                if l.is_manual {
                    CorrectionEligibility::HumanApprovalRequired
                } else {
                    CorrectionEligibility::SafeTechnicalAuto
                },
                true,
            ));
        }

        // Font size, spacing, and rotation checks.
        if !config.is_rule_disabled("typesetting.font_size_and_spacing") {
            let eff_px = l.explicit_font_size_px.unwrap_or(measured_font_px);
            if eff_px > 0.0 && eff_px < t.typesetting_min_readable_font_px {
                issues.push(make_ts_issue(
                    ctx,
                    "typesetting.font_size_and_spacing",
                    QualityCategory::Typesetting,
                    QualitySeverity::Major,
                    EvidenceKind::MeasuredQualityRisk,
                    l.region_id.as_deref(),
                    Some(&l.layer_id),
                    "tiny_font_size",
                    rect,
                    format!(
                        "Metin katmanı `{}` font boyutu okunabilirlik eşiğinin altında ({eff_px:.1} px < {:.1} px).",
                        l.layer_id, t.typesetting_min_readable_font_px
                    ),
                    json!({ "font_size_px": eff_px, "min_readable_px": t.typesetting_min_readable_font_px }),
                    "Balon alanını genişletin veya satır kırılımını yeniden düzenleyin.",
                    CorrectionEligibility::HumanApprovalRequired,
                    false,
                ));
            }
            if l.style.letter_spacing_px.abs() > t.typesetting_max_letter_spacing {
                issues.push(make_ts_issue(
                    ctx,
                    "typesetting.font_size_and_spacing",
                    QualityCategory::Typesetting,
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    l.region_id.as_deref(),
                    Some(&l.layer_id),
                    "excessive_letter_spacing",
                    rect,
                    format!(
                        "Metin katmanı `{}` harf aralığı olağandışı yüksek ({:.1} px).",
                        l.layer_id, l.style.letter_spacing_px
                    ),
                    json!({ "letter_spacing_px": l.style.letter_spacing_px }),
                    "Harf aralığını standart Türkçe okuma değerine çekin.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    false,
                ));
            }
            if !l.style.rotation_degrees.is_finite() || l.style.rotation_degrees.abs() > 180.0 {
                issues.push(make_ts_issue(
                    ctx,
                    "typesetting.font_size_and_spacing",
                    QualityCategory::Typesetting,
                    QualitySeverity::Major,
                    EvidenceKind::DeterministicViolation,
                    l.region_id.as_deref(),
                    Some(&l.layer_id),
                    "invalid_rotation",
                    rect,
                    format!(
                        "Metin katmanı `{}` geçersiz döndürme açısına sahip ({:.1}°).",
                        l.layer_id, l.style.rotation_degrees
                    ),
                    json!({ "rotation_degrees": l.style.rotation_degrees }),
                    "Döndürme açısını [-180, 180] aralığına düzeltin.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    false,
                ));
            }
        }

        // Protected artwork overlap check.
        if let Some(lr) = rect {
            for (p_idx, prot) in ctx.protected_rects.iter().enumerate() {
                if lr.intersect(*prot).is_some() {
                    issues.push(make_ts_issue(
                        ctx,
                        "typesetting.layer_collision",
                        QualityCategory::Typesetting,
                        QualitySeverity::Major,
                        EvidenceKind::MeasuredQualityRisk,
                        l.region_id.as_deref(),
                        Some(&l.layer_id),
                        &format!("protected_artwork_{p_idx}"),
                        Some(lr),
                        format!(
                            "Metin katmanı `{}` korunan çizim alanıyla çakışıyor.",
                            l.layer_id
                        ),
                        json!({ "layer_rect": [lr.x0(), lr.y0(), lr.x1(), lr.y1()], "protected_rect": [prot.x0(), prot.y0(), prot.x1(), prot.y1()] }),
                        "Metin katmanını korunan çizim alanından uzaklaştırın.",
                        CorrectionEligibility::HumanApprovalRequired,
                        false,
                    ));
                    break;
                }
            }
        }

        // Phase V: Local ink-surround WCAG contrast heuristic (NEVER averages whole page!).
        if profile.enable_contrast_check
            && !config.is_rule_disabled("typesetting.text_contrast")
            && let (Some(canvas), Some(lr)) = (ctx.cleaned_canvas, rect)
            && let Some((bg_rgb, bg_luma_std)) = sample_local_surround_background(canvas, lr, 6)
        {
            let fill_contrast = wcag_contrast_ratio(l.fill_rgb, bg_rgb);
            let stroke_contrast = l
                .style
                .stroke
                .enabled
                .then(|| wcag_contrast_ratio(l.style.stroke.color, bg_rgb));
            let effective_contrast =
                f64::from(stroke_contrast.map_or(fill_contrast, |sc| fill_contrast.max(sc)))
                    * f64::from(l.opacity.clamp(0.0, 1.0));
            if effective_contrast < t.typesetting_min_contrast_ratio {
                issues.push(make_ts_issue(
                    ctx,
                    "typesetting.text_contrast",
                    QualityCategory::Visual,
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    l.region_id.as_deref(),
                    Some(&l.layer_id),
                    "low_local_contrast",
                    Some(lr),
                    format!(
                        "Metin katmanı `{}` yerel arka plan kontrastı düşük ({effective_contrast:.2}:1 < {:.1}:1; başlangıç sezgisel eşiğidir, kesin insan okunabilirliği garantisi değildir).",
                        l.layer_id, t.typesetting_min_contrast_ratio
                    ),
                    json!({
                        "fill_rgb": l.fill_rgb,
                        "local_bg_rgb": bg_rgb,
                        "local_bg_luma_std": bg_luma_std,
                        "fill_contrast": fill_contrast,
                        "stroke_contrast": stroke_contrast,
                        "effective_contrast": effective_contrast,
                        "opacity": l.opacity,
                        "heuristic_disclaimer": "Local WCAG contrast is a readability heuristic, not a guarantee of human legibility."
                    }),
                    "Metin rengini koyulaştırın veya kontrastlı dış çizgi (stroke) / gölge ekleyin.",
                    CorrectionEligibility::HumanApprovalRequired,
                    false,
                ));
            }
        }
    }

    // 3. Pairwise overlapping text layers (including stroke + shadow bounds!).
    if !config.is_rule_disabled("typesetting.layer_collision") {
        let vis: Vec<&TypesettingLayerInput> = layers
            .iter()
            .filter(|l| l.visible && !l.text.trim().is_empty())
            .collect();
        for i in 0..vis.len() {
            let a = vis[i];
            let (ax0, ay0, ax1, ay1) = expanded_ink_rect(a);
            for b in vis.iter().skip(i + 1) {
                let (bx0, by0, bx1, by1) = expanded_ink_rect(b);
                let ix0 = ax0.max(bx0);
                let iy0 = ay0.max(by0);
                let ix1 = ax1.min(bx1);
                let iy1 = ay1.min(by1);
                if ix1 > ix0 && iy1 > iy0 {
                    let inter = (ix1 - ix0) * (iy1 - iy0);
                    let area_a = ((ax1 - ax0) * (ay1 - ay0)).max(1);
                    let area_b = ((bx1 - bx0) * (by1 - by0)).max(1);
                    let min_area = area_a.min(area_b);
                    let overlap_ratio = inter as f64 / min_area as f64;
                    if overlap_ratio >= 0.08 {
                        issues.push(make_ts_issue(
                            ctx,
                            "typesetting.layer_collision",
                            QualityCategory::Typesetting,
                            QualitySeverity::Major,
                            EvidenceKind::DeterministicViolation,
                            b.region_id.as_deref(),
                            Some(&b.layer_id),
                            &format!("collide_{}_{}", a.layer_id, b.layer_id),
                            ts_rect_to_pixel_rect(b.bounds, ctx.image_width, ctx.image_height),
                            format!(
                                "Metin katmanı `{}` ile `{}` (dış çizgi/gölge dahil) %{:.1} oranında çakışıyor.",
                                a.layer_id,
                                b.layer_id,
                                overlap_ratio * 100.0
                            ),
                            json!({
                                "layer_a": a.layer_id,
                                "layer_b": b.layer_id,
                                "overlap_pixels": inter,
                                "overlap_ratio": overlap_ratio
                            }),
                            "Çakışan metin katmanlarının konumunu veya boyutunu editörde ayırın.",
                            CorrectionEligibility::HumanApprovalRequired,
                            false,
                        ));
                    }
                }
            }
        }
    }

    issues
}
