//! Translation completeness (Phase L), hallucination heuristics (Phase N),
//! number & placeholder preservation (Phase O), and Turkish language quality checks (Phase P).
//!
//! Reuses `ruhmanga_translation` normalization/quality helpers cleanly without duplicating
//! inference code. Never treats Turkish grammatical fluency regexes as deterministic proof.

use std::collections::BTreeSet;

use ruhmanga_detection::DetectionClass;
use ruhmanga_image::PixelRect;
use ruhmanga_storage::now_unix_ms;
use ruhmanga_translation::{
    TranslationLanguage, TranslationProfile, TranslationReviewReason, evaluate_translation_quality,
    extract_placeholders,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use unicode_normalization::UnicodeNormalization;

use crate::config::QualityConfig;
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

/// Input unit representing one OCR region + its mapped Turkish translation (if any).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationRegionInput {
    pub region_id: String,
    pub mapped_source_region_id: Option<String>,
    pub assigned_page_id: Option<String>,
    pub rect: Option<PixelRect>,
    pub class: DetectionClass,
    pub source_text: String,
    pub translated_text: Option<String>,
    pub source_language: TranslationLanguage,
    pub profile: TranslationProfile,
    pub finish_reason: Option<String>,
    pub manual_edited: bool,
    pub locked: bool,
    pub approved: bool,
    pub intentionally_preserved: bool,
    pub excluded: bool,
    pub source_ocr_flagged: bool,
    pub model_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TranslationCheckContext<'a> {
    pub scope_anchor: &'a str,
    pub source_fingerprint: &'a str,
    pub expected_page_id: Option<&'a str>,
    pub series_id: Option<&'a str>,
    pub chapter_id: Option<&'a str>,
    pub batch_chapter_id: Option<&'a str>,
    pub page_id: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub document_id: Option<&'a str>,
    pub document_revision: Option<u64>,
}

/// Extracted numeric token preserving sign (`+`/`-`), decimal normalization (`,` -> `.`), and percent flag.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NormalizedNumber {
    pub raw: String,
    pub canonical: String,
    pub signed: Option<char>,
    pub is_percent: bool,
}

/// Extracts numbers with sign, decimal, and Turkish `%80` / English `80%` equivalence!
#[must_use]
pub fn extract_rich_numbers(text: &str) -> Vec<NormalizedNumber> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < n {
        if chars[i].is_ascii_digit() {
            let start = i;
            let mut is_percent = start > 0 && chars[start - 1] == '%';
            let signed = if start > 0 && matches!(chars[start - 1], '+' | '-') {
                Some(chars[start - 1])
            } else {
                None
            };
            while i < n
                && (chars[i].is_ascii_digit()
                    || ((chars[i] == '.' || chars[i] == ',')
                        && i + 1 < n
                        && chars[i + 1].is_ascii_digit()))
            {
                i += 1;
            }
            if i < n && chars[i] == '%' {
                is_percent = true;
            }
            let digits_raw: String = chars[start..i].iter().collect();
            let raw = match signed {
                Some(s) => format!("{s}{digits_raw}{}", if is_percent { "%" } else { "" }),
                None => format!("{digits_raw}{}", if is_percent { "%" } else { "" }),
            };
            // Normalize thousand separators vs decimal commas cleanly:
            // "1,500" (3 digits after comma) -> "1500"; "12,5" -> "12.5"
            let canonical = normalize_number_digits(&digits_raw);
            out.push(NormalizedNumber {
                raw,
                canonical,
                signed,
                is_percent,
            });
        } else {
            i += 1;
        }
    }
    out
}

fn normalize_number_digits(raw: &str) -> String {
    if let Some((left, right)) = raw.split_once(',') {
        if right.len() == 3 && !left.contains('.') && !right.contains(',') {
            return format!("{left}{right}");
        }
        return format!("{left}.{right}");
    }
    // Strip trailing ".0" only if exact integer decimal? Keep exact precision to catch 1.5 vs 1.50?
    // Keep canonical digits so +25 vs +52 is always exact.
    raw.to_owned()
}

fn has_cjk_spoken_number(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '一' | '二'
                | '三'
                | '四'
                | '五'
                | '六'
                | '七'
                | '八'
                | '九'
                | '十'
                | '百'
                | '千'
                | '万'
                | '萬'
                | '둘'
                | '셋'
                | '백'
                | '천'
                | '만'
        )
    }) || text.contains("하나")
}

fn turkish_spoken_small_number(text: &str, canonical: &str) -> bool {
    let lower = ruhmanga_typesetting::turkish_lowercase(text);
    let words: &[&str] = match canonical {
        "0" => &["sıfır"],
        "1" => &["bir"],
        "2" => &["iki"],
        "3" => &["üç"],
        "4" => &["dört"],
        "5" => &["beş"],
        "6" => &["altı"],
        "7" => &["yedi"],
        "8" => &["sekiz"],
        "9" => &["dokuz"],
        "10" => &["on"],
        _ => return false,
    };
    words.iter().any(|w| {
        lower
            .split(|c: char| !c.is_alphabetic())
            .any(|tok| tok == *w)
    })
}

/// Checks for classic Turkish dotted/dotless I corruption (`I` where `İ` belongs or `i` after uppercase).
#[must_use]
pub fn detect_turkish_dotted_i_anomaly(text: &str) -> Option<String> {
    // 1. Decomposed combining dot above on `I` (`I\u{0307}`) instead of NFC `İ`.
    if text.contains("I\u{0307}") {
        return Some("Ayrışmış `I + U+0307` dizisi tespit edildi (NFC `İ` olmalı).".to_owned());
    }
    // 2. All-caps Turkish words containing lowercase `i` (broken ASCII `.to_uppercase()` bug!).
    for word in text.split_whitespace() {
        let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
        if letters.len() >= 3 {
            let upper_count = letters.iter().filter(|c| c.is_uppercase()).count();
            if upper_count >= letters.len() - 1 && letters.contains(&'i') {
                return Some(format!(
                    "Büyük harfli `{word}` kelimesinde küçük `i` kaldı (Türkçe `İ` dönüşüm hatası)."
                ));
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn make_tr_issue(
    ctx: &TranslationCheckContext<'_>,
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
        category: QualityCategory::Translation,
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
        detection_method: "translation_rule_verifier".to_owned(),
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

/// Runs deterministic completeness, region mapping, number/placeholder preservation,
/// hallucination heuristics, and Turkish language checks across all translation units.
#[must_use]
pub fn check_translation_regions(
    ctx: &TranslationCheckContext<'_>,
    units: &[TranslationRegionInput],
    config: &QualityConfig,
) -> Vec<QualityIssue> {
    let mut issues = Vec::new();
    let mut seen_region_ids = BTreeSet::new();
    let preserved_set: BTreeSet<String> = config
        .preserved_terms
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();

    for u in units {
        if u.excluded {
            continue;
        }
        let src = u.source_text.trim();

        // 1. Duplicate region ID & wrong region/page mapping (mandatory integrity).
        if !seen_region_ids.insert(u.region_id.clone()) {
            issues.push(make_tr_issue(
                ctx,
                "integrity.region_mapping",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &u.region_id,
                "duplicate_translation_region",
                u.rect,
                format!(
                    "Bölge `{}` için yinelenen çeviri kaydı tespit edildi.",
                    u.region_id
                ),
                json!({ "region_id": u.region_id }),
                "Yinelenen çeviri birimini kaldırıp bölge eşleştirmesini doğrulayın.",
                true,
            ));
        }

        if let Some(ref mapped) = u.mapped_source_region_id
            && mapped != &u.region_id
        {
            issues.push(make_tr_issue(
                ctx,
                "integrity.region_mapping",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &u.region_id,
                "wrong_source_region_id",
                u.rect,
                format!(
                    "Çeviri birimi `{}` yanlış kaynak bölge kimliğine (`{mapped}`) eşlenmiş.",
                    u.region_id
                ),
                json!({ "expected_region_id": u.region_id, "mapped_source_region_id": mapped }),
                "Bölge kimliği eşleştirmesini onarın; yanlış balona çeviri yerleşmesini engelleyin.",
                true,
            ));
        }

        if let (Some(exp_page), Some(got_page)) =
            (ctx.expected_page_id, u.assigned_page_id.as_deref())
            && exp_page != got_page
        {
            issues.push(make_tr_issue(
                ctx,
                "integrity.region_mapping",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &u.region_id,
                "wrong_page_assignment",
                u.rect,
                format!(
                    "Bölge `{}` çevirisi yanlış sayfaya atanmış (beklenen=`{exp_page}`, bulunan=`{got_page}`).",
                    u.region_id
                ),
                json!({ "expected_page_id": exp_page, "assigned_page_id": got_page }),
                "Sayfa-çeviri eşleştirmesini düzeltin.",
                true,
            ));
        }

        if u.intentionally_preserved
            || (u.class == DetectionClass::FreeText && src.chars().count() <= 3)
            || preserved_set.contains(&src.to_ascii_lowercase())
        {
            continue;
        }

        // 2. Missing / empty translation (mandatory).
        let Some(ref raw_tgt) = u.translated_text else {
            if !src.is_empty() {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.missing",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    &u.region_id,
                    "missing_translation",
                    u.rect,
                    format!(
                        "Bölge `{}` için kaynak metin mevcut ancak Türkçe çeviri eksik.",
                        u.region_id
                    ),
                    json!({ "source_char_count": src.chars().count() }),
                    "Bölgeyi yeniden çevirin veya editörde Türkçe çevirisini girin.",
                    true,
                ));
            }
            continue;
        };

        let tgt = raw_tgt.trim();
        if tgt.is_empty() && !src.is_empty() {
            issues.push(make_tr_issue(
                ctx,
                "translation.empty_target",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &u.region_id,
                "empty_target_text",
                u.rect,
                format!("Bölge `{}` Türkçe çevirisi boş.", u.region_id),
                json!({ "source_char_count": src.chars().count() }),
                "Bölge için geçerli bir Türkçe çeviri sağlayın.",
                true,
            ));
            continue;
        }

        // Reuse Task 007 measurable quality evaluator!
        let base_q = evaluate_translation_quality(
            src,
            tgt,
            u.source_language,
            TranslationLanguage::Turkish,
            u.profile,
            &[],
            u.finish_reason.as_deref(),
            u.source_ocr_flagged,
        );

        // 3. Number & sign & percentage preservation (Phase O — mandatory).
        let src_nums = extract_rich_numbers(src);
        let tgt_nums = extract_rich_numbers(tgt);
        let strict_system = u.profile == TranslationProfile::System
            || src.contains("HP")
            || src.contains("MP")
            || src.contains("LV")
            || src.contains('+')
            || src.contains('%');

        for sn in &src_nums {
            let exact_match = tgt_nums.iter().any(|tn| {
                tn.canonical == sn.canonical
                    && (sn.signed.is_none() || tn.signed == sn.signed)
                    && (!sn.is_percent || tn.is_percent)
            });
            let spoken_ok = !strict_system
                && sn.signed.is_none()
                && !sn.is_percent
                && turkish_spoken_small_number(tgt, &sn.canonical);

            if !exact_match && !spoken_ok {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.number_preservation",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    &u.region_id,
                    &format!("number_mismatch_{}", sn.raw),
                    u.rect,
                    format!(
                        "Bölge `{}` sayısal değeri korunmamış: kaynakta `{}` var ancak Türkçe çeviride eşleşen değer bulunamadı.",
                        u.region_id, sn.raw
                    ),
                    json!({
                        "expected_number": sn,
                        "source_numbers": src_nums,
                        "target_numbers": tgt_nums,
                        "source_text": src,
                        "target_text": tgt
                    }),
                    "Sayısal değeri/işareti kaynak metinle birebir eşleşecek şekilde düzeltin.",
                    true,
                ));
            }
        }

        // Check invented numbers in target that never existed in source (Phase N hallucination).
        if !config.is_rule_disabled("translation.hallucination_heuristics") {
            let cjk_spoken = has_cjk_spoken_number(src);
            for tn in &tgt_nums {
                let in_source = src_nums.iter().any(|sn| sn.canonical == tn.canonical);
                if !in_source {
                    let (sev, kind, msg) = if cjk_spoken {
                        (
                            QualitySeverity::Minor,
                            EvidenceKind::HeuristicSuspicion,
                            format!(
                                "Bölge `{}` hedefinde `{}` sayısı var; kaynakta yazıyla ifade edilmiş CJK sayı olabilir (inceleme gerekir).",
                                u.region_id, tn.raw
                            ),
                        )
                    } else {
                        (
                            QualitySeverity::Major,
                            EvidenceKind::MeasuredQualityRisk,
                            format!(
                                "Bölge `{}` Türkçe çevirisinde kaynakta bulunmayan `{}` sayısı tespit edildi (olası sayı değişikliği/halüsinasyon).",
                                u.region_id, tn.raw
                            ),
                        )
                    };
                    issues.push(make_tr_issue(
                        ctx,
                        "translation.hallucination_heuristics",
                        sev,
                        kind,
                        &u.region_id,
                        &format!("extra_number_{}", tn.raw),
                        u.rect,
                        msg,
                        json!({
                            "extra_target_number": tn,
                            "source_numbers": src_nums,
                            "target_numbers": tgt_nums,
                            "cjk_spoken_number_hint": cjk_spoken
                        }),
                        "Çevirideki sayısal değerin kaynak metinle örtüştüğünü doğrulayın.",
                        false,
                    ));
                }
            }
        }

        // 4. Placeholder preservation (Phase O — mandatory).
        let src_ph = extract_placeholders(src);
        let missing_ph: Vec<&String> = src_ph
            .iter()
            .filter(|ph| !tgt.contains(ph.as_str()))
            .collect();
        if !missing_ph.is_empty() {
            issues.push(make_tr_issue(
                ctx,
                "translation.placeholder_preservation",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                &u.region_id,
                "missing_placeholders",
                u.rect,
                format!(
                    "Bölge `{}` kaynak yer tutucuları çeviride korunmamış: {:?}.",
                    u.region_id, missing_ph
                ),
                json!({ "expected_placeholders": src_ph, "missing": missing_ph }),
                "Eksik yer tutucuları/biçim etiketlerini Türkçe çeviriye geri ekleyin.",
                true,
            ));
        }

        // 5. Untranslated source / wrong script / truncation.
        if !config.is_rule_disabled("translation.untranslated_source") {
            if base_q
                .review_reasons
                .contains(&TranslationReviewReason::UntranslatedSource)
            {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.untranslated_source",
                    QualitySeverity::Major,
                    EvidenceKind::MeasuredQualityRisk,
                    &u.region_id,
                    "untranslated_source",
                    u.rect,
                    format!(
                        "Bölge `{}` çevirisi kaynak metinle birebir aynı kalmış.",
                        u.region_id
                    ),
                    json!({ "source_text": src, "target_text": tgt }),
                    "Bölgeyi Türkçeye çevirin veya kasıtlı korunuyorsa istisna olarak işaretleyin.",
                    false,
                ));
            }
            if base_q
                .review_reasons
                .contains(&TranslationReviewReason::WrongLanguage)
            {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.untranslated_source",
                    QualitySeverity::Major,
                    EvidenceKind::DeterministicViolation,
                    &u.region_id,
                    "remaining_source_script",
                    u.rect,
                    format!(
                        "Bölge `{}` Türkçe çevirisinde çevrilmemiş CJK/Hangul/Kana parçaları kalmış.",
                        u.region_id
                    ),
                    json!({ "target_text": tgt }),
                    "Çevrilmemiş yabancı karakterleri Türkçeye çevirin.",
                    false,
                ));
            }
            if base_q
                .review_reasons
                .contains(&TranslationReviewReason::TruncatedOutput)
            {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.untranslated_source",
                    QualitySeverity::Major,
                    EvidenceKind::MeasuredQualityRisk,
                    &u.region_id,
                    "truncated_translation",
                    u.rect,
                    format!(
                        "Bölge `{}` çeviri çıktısı maksimum token sınırında kesilmiş.",
                        u.region_id
                    ),
                    json!({ "finish_reason": u.finish_reason }),
                    "Daha geniş token bütçesiyle yeniden çevirin.",
                    false,
                ));
            }
        }

        // 6. Hallucination / commentary / degenerate repetition heuristics (Phase N).
        if !config.is_rule_disabled("translation.hallucination_heuristics") {
            if base_q
                .review_reasons
                .contains(&TranslationReviewReason::UnexpectedExplanation)
            {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.hallucination_heuristics",
                    QualitySeverity::Major,
                    EvidenceKind::MeasuredQualityRisk,
                    &u.region_id,
                    "model_commentary_leak",
                    u.rect,
                    format!(
                        "Bölge `{}` çevirisine model açıklaması veya istenmeyen çevirmen notu sızmış.",
                        u.region_id
                    ),
                    json!({ "target_text": tgt }),
                    "Model yorumunu kaldırıp yalnızca diyalog çevirisini bırakın.",
                    false,
                ));
            }
            if base_q
                .review_reasons
                .contains(&TranslationReviewReason::RepeatedOutput)
                || base_q
                    .review_reasons
                    .contains(&TranslationReviewReason::PotentialHallucination)
            {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.hallucination_heuristics",
                    QualitySeverity::Major,
                    EvidenceKind::HeuristicSuspicion,
                    &u.region_id,
                    "repetition_or_bloat",
                    u.rect,
                    format!(
                        "Bölge `{}` çevirisinde aşırı uzunluk şişmesi veya tekrarlayan döngü şüphesi var.",
                        u.region_id
                    ),
                    json!({ "source_chars": src.chars().count(), "target_chars": tgt.chars().count() }),
                    "Kaynak diyalogla karşılaştırarak olası halüsinasyonu temizleyin.",
                    false,
                ));
            }
        }

        // 7. Turkish language quality checks (Phase P — clearly labeled deterministic Unicode vs heuristic).
        if !config.is_rule_disabled("translation.turkish_language") {
            if tgt.contains('\u{FFFD}') {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.turkish_language",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    &u.region_id,
                    "invalid_unicode_target",
                    u.rect,
                    format!(
                        "Bölge `{}` Türkçe çevirisinde geçersiz Unicode (U+FFFD) karakteri var.",
                        u.region_id
                    ),
                    json!({ "target_text": tgt }),
                    "Bozuk karakterleri geçerli Türkçe karakterlerle değiştirin.",
                    true,
                ));
            }
            let nfc: String = tgt.nfc().collect();
            if nfc != tgt {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.turkish_language",
                    QualitySeverity::Minor,
                    EvidenceKind::DeterministicViolation,
                    &u.region_id,
                    "non_nfc_turkish",
                    u.rect,
                    format!(
                        "Bölge `{}` Türkçe metni NFC biçiminde değil; Türkçe harfler bozuk çizilebilir.",
                        u.region_id
                    ),
                    json!({ "target_text": tgt }),
                    "Metni Unicode NFC biçimine normalize edin.",
                    false,
                ));
            }
            if let Some(anomaly) = detect_turkish_dotted_i_anomaly(tgt) {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.turkish_language",
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    &u.region_id,
                    "dotted_dotless_i",
                    u.rect,
                    format!("Bölge `{}`: {anomaly}", u.region_id),
                    json!({ "target_text": tgt }),
                    "Türkçe `İ`/`I` ve `i`/`ı` harf dönüşümünü düzeltin.",
                    false,
                ));
            }
            if tgt.contains("  ") || tgt.contains(" ,") || tgt.contains(" .") {
                issues.push(make_tr_issue(
                    ctx,
                    "translation.turkish_language",
                    QualitySeverity::Minor,
                    EvidenceKind::HeuristicSuspicion,
                    &u.region_id,
                    "whitespace_punctuation",
                    u.rect,
                    format!(
                        "Bölge `{}` metninde gereksiz boşluk veya noktalama öncesi boşluk var.",
                        u.region_id
                    ),
                    json!({ "target_text": tgt }),
                    "Fazla boşluk ve noktalama biçimini temizleyin.",
                    false,
                ));
            }
        }
    }

    issues
}
