//! OCR quality assessment (Phase J) & Controlled Secondary OCR Verification (Phase K).
//!
//! Invariants:
//! - Preserves both raw and normalized OCR text.
//! - NEVER fabricates confidence for models that do not provide it (e.g., Manga OCR).
//! - NEVER directly compares raw uncalibrated confidences across different model families.
//! - Does NOT false-flag natural manga exclamations (`あああ`, `きゃああ`, `!!!`, `...`, `ㅋㅋㅋ`).
//! - Secondary OCR runs ONLY on suspicious/failed/selected regions and NEVER overwrites manual OCR.

use ruhmanga_image::PixelRect;
use ruhmanga_ocr::{DetectedScript, OcrConfidenceKind, OcrLanguage};
use ruhmanga_storage::now_unix_ms;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::QualityConfig;
use crate::metrics::{CerMeasurement, compute_cer};
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrAlternativeInput {
    pub model_id: String,
    pub variant_label: String,
    pub preprocessing: String,
    pub text: String,
    pub confidence: Option<f32>,
    pub confidence_kind: OcrConfidenceKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrRegionInput {
    pub region_id: String,
    pub rect: Option<PixelRect>,
    pub ocr_present: bool,
    pub raw_text: String,
    pub normalized_text: String,
    pub manual_corrected: bool,
    pub requested_language: OcrLanguage,
    pub effective_language: OcrLanguage,
    pub detected_script: DetectedScript,
    pub model_id: Option<String>,
    pub confidence: Option<f32>,
    pub confidence_kind: OcrConfidenceKind,
    pub truncated: bool,
    pub token_limit_reached: bool,
    pub excluded: bool,
    pub alternatives: Vec<OcrAlternativeInput>,
    /// Optional verified ground-truth reference (ONLY in benchmark/test fixtures!).
    pub ground_truth_reference: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OcrCheckContext<'a> {
    pub scope_anchor: &'a str,
    pub source_fingerprint: &'a str,
    pub series_id: Option<&'a str>,
    pub chapter_id: Option<&'a str>,
    pub batch_chapter_id: Option<&'a str>,
    pub page_id: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub document_id: Option<&'a str>,
    pub document_revision: Option<u64>,
}

/// Planned secondary OCR action for a suspicious region (never runs blindly on all regions).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondaryOcrPlan {
    pub region_id: String,
    pub strategies: Vec<String>,
    pub reason: String,
    pub preserves_manual_edit: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrCheckSummary {
    pub issues: Vec<QualityIssue>,
    pub secondary_ocr_plans: Vec<SecondaryOcrPlan>,
    /// Ground-truth CER measurements ONLY when ground-truth reference strings exist.
    pub cer_measurements: Vec<(String, CerMeasurement)>,
}

#[allow(clippy::too_many_arguments)]
fn make_ocr_issue(
    ctx: &OcrCheckContext<'_>,
    rule_id: &str,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    region_id: &str,
    discriminator: &str,
    rect: Option<PixelRect>,
    explanation: String,
    evidence: serde_json::Value,
    confidence: Option<f32>,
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
        category: QualityCategory::Ocr,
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
        detection_method: "ocr_quality_analyzer".to_owned(),
        confidence,
        confidence_note: confidence.map(|_| {
            "Raw OCR token probability (uncalibrated across model families; not accuracy %)."
                .to_owned()
        }),
        suggested_action: suggested_action.to_owned(),
        correction_eligibility: CorrectionEligibility::HumanApprovalRequired,
        deterministic_blocking,
        evidence_items: Vec::new(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

/// Checks whether a repeated sequence is a normal manga exclamation/ellipsis/SFX rather than OCR loop garbage.
fn is_valid_manga_exclamation_char(ch: char) -> bool {
    matches!(
        ch,
        '!' | '?'
            | '！'
            | '？'
            | '.'
            | '…'
            | '・'
            | 'ー'
            | '〜'
            | '~'
            | 'あ'
            | 'ア'
            | 'う'
            | 'ウ'
            | 'え'
            | 'エ'
            | 'お'
            | 'オ'
            | 'っ'
            | 'ッ'
            | 'は'
            | 'ハ'
            | 'ふ'
            | 'フ'
            | 'ㅋ'
            | 'ㅎ'
            | 'ㅠ'
            | 'ㅜ'
            | '하'
            | '아'
            | '으'
            | 'a'
            | 'A'
            | 'h'
            | 'H'
            | 'o'
            | 'O'
    )
}

/// Detects abnormal decoder loop repetitions while allowing natural manga exclamations.
#[must_use]
pub fn has_suspicious_ocr_repetition(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 6 {
        return false;
    }
    // 1. Single character repeated >= 8 times when NOT a manga exclamation/ellipsis/laughter char,
    //    or >= 18 times even for exclamation chars (clear decoder infinite loop).
    let mut run = 1usize;
    for i in 1..chars.len() {
        if chars[i] == chars[i - 1] && !chars[i].is_whitespace() {
            run += 1;
            let limit = if is_valid_manga_exclamation_char(chars[i]) {
                18
            } else {
                7
            };
            if run >= limit {
                return true;
            }
        } else {
            run = 1;
        }
    }
    // 2. Repeated 2..=6 char n-gram appearing >= 4 consecutive times (classic autoregressive loop).
    for period in 2..=6usize {
        if chars.len() < period * 4 {
            continue;
        }
        for start in 0..=chars.len() - period * 4 {
            let pat = &chars[start..start + period];
            if pat
                .iter()
                .all(|c| is_valid_manga_exclamation_char(*c) || c.is_whitespace())
            {
                continue;
            }
            let mut reps = 1usize;
            while start + (reps + 1) * period <= chars.len()
                && &chars[start + reps * period..start + (reps + 1) * period] == pat
            {
                reps += 1;
                if reps >= 4 {
                    return true;
                }
            }
        }
    }
    false
}

/// Inspects dominant script from characters cleanly.
#[must_use]
pub fn classify_text_script(text: &str) -> DetectedScript {
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut han = 0usize;
    let mut latin = 0usize;
    let mut other_alpha = 0usize;

    for ch in text.chars() {
        let cp = ch as u32;
        if (0x3040..=0x30FF).contains(&cp) {
            kana += 1;
        } else if (0xAC00..=0xD7AF).contains(&cp)
            || (0x1100..=0x11FF).contains(&cp)
            || (0x3130..=0x318F).contains(&cp)
        {
            hangul += 1;
        } else if (0x4E00..=0x9FFF).contains(&cp) || (0x3400..=0x4DBF).contains(&cp) {
            han += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        } else if ch.is_alphabetic() {
            other_alpha += 1;
        }
    }
    let total = kana + hangul + han + latin + other_alpha;
    if total == 0 {
        return DetectedScript::NumericPunctuationOnly;
    }
    if kana > 0 && hangul == 0 && latin * 4 < total {
        return DetectedScript::JapaneseKanaHan;
    }
    if hangul > 0 && kana == 0 && han * 3 < total {
        return DetectedScript::Hangul;
    }
    if han > 0 && kana == 0 && hangul == 0 && latin * 4 < total {
        return DetectedScript::HanOnly;
    }
    if latin > 0 && kana == 0 && hangul == 0 && han == 0 {
        return DetectedScript::Latin;
    }
    DetectedScript::Mixed
}

fn script_conflicts_with_language(lang: OcrLanguage, script: DetectedScript) -> bool {
    if matches!(
        script,
        DetectedScript::NumericPunctuationOnly | DetectedScript::Unknown
    ) {
        return false;
    }
    match lang {
        OcrLanguage::Auto => false,
        OcrLanguage::Japanese => matches!(script, DetectedScript::Hangul),
        OcrLanguage::Korean => matches!(script, DetectedScript::JapaneseKanaHan),
        OcrLanguage::ChineseSimplified | OcrLanguage::ChineseTraditional => {
            matches!(
                script,
                DetectedScript::Hangul | DetectedScript::JapaneseKanaHan
            )
        }
        OcrLanguage::English => matches!(
            script,
            DetectedScript::JapaneseKanaHan | DetectedScript::Hangul | DetectedScript::HanOnly
        ),
    }
}

/// Evaluates OCR quality rules across regions and plans controlled secondary OCR on suspicious ones.
#[must_use]
pub fn check_ocr_regions(
    ctx: &OcrCheckContext<'_>,
    regions: &[OcrRegionInput],
    config: &QualityConfig,
) -> OcrCheckSummary {
    let mut issues = Vec::new();
    let mut plans = Vec::new();
    let mut cer_measurements = Vec::new();
    let profile = config.resolved_profile();
    let t = &config.thresholds;

    for r in regions {
        if r.excluded {
            continue;
        }
        let text = r.normalized_text.trim();
        let mut suspicious_for_secondary = false;
        let mut secondary_reasons: Vec<&str> = Vec::new();

        // Ground-truth CER strictly when ground truth exists.
        if let Some(ref gt) = r.ground_truth_reference {
            cer_measurements.push((r.region_id.clone(), compute_cer(gt, text)));
        }

        // 1. Missing OCR result (mandatory).
        if !r.ocr_present {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.missing_result",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "missing_ocr_record",
                r.rect,
                format!("Bölge `{}` için OCR çıktısı bulunamadı.", r.region_id),
                json!({ "region_id": r.region_id }),
                None,
                "Bu bölge için OCR aşamasını çalıştırın.",
                true,
            ));
            if profile.enable_secondary_ocr
                && !r.manual_corrected
                && plans.len() < profile.max_secondary_ocr_regions_per_page
            {
                plans.push(SecondaryOcrPlan {
                    region_id: r.region_id.clone(),
                    strategies: vec![
                        "expanded_crop".to_owned(),
                        "upscale_2x".to_owned(),
                        "contrast_enhance".to_owned(),
                    ],
                    reason: "missing_ocr".to_owned(),
                    preserves_manual_edit: true,
                });
            }
            continue;
        }

        // 2. Empty recognized text.
        if text.is_empty() && !config.is_rule_disabled("ocr.empty_text") {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.empty_text",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "empty_recognized_text",
                r.rect,
                format!(
                    "Bölge `{}` için OCR boş metin üretti (raw=`{}`).",
                    r.region_id, r.raw_text
                ),
                json!({ "raw_text": r.raw_text, "model_id": r.model_id }),
                r.confidence,
                "Kırpmayı genişletip ikincil OCR deneyin veya metni editörde manuel girin.",
                false,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("empty_text");
        }

        // 3. Invalid Unicode replacement characters / control garbage / unknown tokens (mandatory).
        let replacement_count = r.raw_text.chars().filter(|&c| c == '\u{FFFD}').count()
            + text.chars().filter(|&c| c == '\u{FFFD}').count();
        let control_count = text
            .chars()
            .filter(|&c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
            .count();
        let has_unk_token = text.contains("[UNK]") || text.contains("<unk>");
        if replacement_count > 0 || control_count > 0 || has_unk_token {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.invalid_unicode",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &r.region_id,
                "invalid_unicode_or_unk",
                r.rect,
                format!(
                    "Bölge `{}` OCR çıktısında geçersiz Unicode/bilinmeyen belirteç var (U+FFFD={replacement_count}, kontrol={control_count}, unk={has_unk_token}).",
                    r.region_id
                ),
                json!({
                    "raw_text": r.raw_text,
                    "normalized_text": r.normalized_text,
                    "replacement_chars": replacement_count,
                    "control_chars": control_count,
                    "has_unk_token": has_unk_token
                }),
                r.confidence,
                "OCR çıktısını ikincil tanıma veya manuel düzenleme ile düzeltin.",
                true,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("invalid_unicode");
        }

        if !profile.enable_ocr_heuristics || config.is_rule_disabled("ocr.quality_heuristics") {
            continue;
        }

        // 4. Truncation / decoder token limit reached.
        if r.truncated || r.token_limit_reached {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.quality_heuristics",
                QualitySeverity::Major,
                EvidenceKind::MeasuredQualityRisk,
                &r.region_id,
                "truncated_or_token_limit",
                r.rect,
                format!(
                    "Bölge `{}` OCR çıktısı token sınırına ulaştı veya kesildi.",
                    r.region_id
                ),
                json!({ "truncated": r.truncated, "token_limit_reached": r.token_limit_reached, "char_count": text.chars().count() }),
                r.confidence,
                "Uzun metni satırlara bölerek veya ikincil OCR ile yeniden tanıyın.",
                false,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("truncated");
        }

        // 5. Suspicious repetition (decoder loop vs valid manga exclamation).
        if has_suspicious_ocr_repetition(text) {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.quality_heuristics",
                QualitySeverity::Major,
                EvidenceKind::HeuristicSuspicion,
                &r.region_id,
                "suspicious_repetition",
                r.rect,
                format!(
                    "Bölge `{}` OCR çıktısında olağandışı karakter/örüntü tekrarı tespit edildi.",
                    r.region_id
                ),
                json!({ "normalized_text": text }),
                r.confidence,
                "Orijinal kırpmayı kontrol edip OCR metnini düzeltin.",
                false,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("repetition");
        }

        // 6. Unexpected script / language switching.
        let observed_script = if r.detected_script == DetectedScript::Unknown && !text.is_empty() {
            classify_text_script(text)
        } else {
            r.detected_script
        };
        if script_conflicts_with_language(r.effective_language, observed_script) {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.quality_heuristics",
                QualitySeverity::Major,
                EvidenceKind::HeuristicSuspicion,
                &r.region_id,
                "unexpected_script",
                r.rect,
                format!(
                    "Bölge `{}` beklenen dil (`{:?}`) ile uyuşmayan yazı sistemi (`{:?}`) içeriyor.",
                    r.region_id, r.effective_language, observed_script
                ),
                json!({
                    "requested_language": format!("{:?}", r.requested_language),
                    "effective_language": format!("{:?}", r.effective_language),
                    "detected_script": format!("{:?}", observed_script)
                }),
                r.confidence,
                "Doğru dil/model yönlendirmesiyle OCR'ı yeniden çalıştırın.",
                false,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("unexpected_script");
        }

        // 7. Suspiciously long output (potential OCR hallucination).
        let char_count = text.chars().count();
        if char_count > t.ocr_max_length_chars {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.quality_heuristics",
                QualitySeverity::Minor,
                EvidenceKind::HeuristicSuspicion,
                &r.region_id,
                "suspiciously_long",
                r.rect,
                format!(
                    "Bölge `{}` OCR çıktısı olağandışı uzun ({char_count} karakter); OCR halüsinasyonu olabilir.",
                    r.region_id
                ),
                json!({ "char_count": char_count, "threshold": t.ocr_max_length_chars }),
                r.confidence,
                "Bölge kırpması ile tanınan metni karşılaştırın.",
                false,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("too_long");
        }

        // 8. Low confidence warning (ONLY when model actually provides real confidence!).
        if r.confidence_kind != OcrConfidenceKind::Unavailable
            && let Some(conf) = r.confidence
            && conf < t.ocr_min_confidence_warning
        {
            issues.push(make_ocr_issue(
                ctx,
                "ocr.quality_heuristics",
                QualitySeverity::Minor,
                EvidenceKind::ModelAssessment,
                &r.region_id,
                "low_ocr_confidence",
                r.rect,
                format!(
                    "Bölge `{}` düşük OCR güven skoru ({:.2}, {:?}) bildirdi.",
                    r.region_id, conf, r.confidence_kind
                ),
                json!({ "confidence": conf, "confidence_kind": format!("{:?}", r.confidence_kind) }),
                Some(conf),
                "Kırpma önizlemesine bakarak OCR metnini doğrulayın.",
                false,
            ));
            suspicious_for_secondary = true;
            secondary_reasons.push("low_confidence");
        }

        // 9. Conflicting OCR alternatives.
        if r.alternatives.len() >= 2 {
            let distinct: Vec<&str> = r
                .alternatives
                .iter()
                .map(|a| a.normalized_or_trimmed())
                .filter(|s| !s.is_empty())
                .collect();
            if distinct.len() >= 2 && distinct.iter().any(|&s| s != distinct[0]) {
                issues.push(make_ocr_issue(
                    ctx,
                    "ocr.quality_heuristics",
                    QualitySeverity::Minor,
                    EvidenceKind::MeasuredQualityRisk,
                    &r.region_id,
                    "conflicting_alternatives",
                    r.rect,
                    format!(
                        "Bölge `{}` için alternatif OCR denemeleri çelişkili sonuçlar üretti ({} aday).",
                        r.region_id,
                        r.alternatives.len()
                    ),
                    json!({ "alternatives": r.alternatives }),
                    None,
                    "Adaylar arasından doğru OCR metnini manuel olarak seçin.",
                    false,
                ));
            }
        }

        // Phase K: Plan controlled secondary OCR ONLY for suspicious non-manual regions.
        if profile.enable_secondary_ocr
            && suspicious_for_secondary
            && !r.manual_corrected
            && plans.len() < profile.max_secondary_ocr_regions_per_page
        {
            plans.push(SecondaryOcrPlan {
                region_id: r.region_id.clone(),
                strategies: vec![
                    "expanded_crop".to_owned(),
                    "upscale_2x".to_owned(),
                    "contrast_enhance".to_owned(),
                    "alternative_orientation".to_owned(),
                ],
                reason: secondary_reasons.join(", "),
                preserves_manual_edit: true,
            });
        }
    }

    OcrCheckSummary {
        issues,
        secondary_ocr_plans: plans,
        cer_measurements,
    }
}

impl OcrAlternativeInput {
    fn normalized_or_trimmed(&self) -> &str {
        self.text.trim()
    }
}
