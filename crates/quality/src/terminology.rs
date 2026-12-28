//! Series consistency & locked terminology verification (Phase Q).
//!
//! Integrates directly with Task 014's `MemoryService`:
//! - Verifies approved character names, aliases, and locked series/global glossary terms.
//! - Respects Turkish agglutinative suffixes (`Göksel İblis'in`, `Göksel İblis'e`) via
//!   `ruhmanga_translation::turkish_term_present` and `ruhmanga_memory::text_matches_term`.
//! - Enforces strict cross-series memory isolation and spoiler-safe context snapshot checks.
//! - NEVER modifies locked manual translations automatically.

use ruhmanga_image::PixelRect;
use ruhmanga_memory::{
    ApprovalStatus, CharacterRecord, GlossaryScope, MemoryService, PersistentGlossaryEntry,
    text_matches_term,
};
use ruhmanga_storage::now_unix_ms;
use ruhmanga_translation::turkish_term_present;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::QualityConfig;
use crate::error::QualityResult;
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminologyRegionInput {
    pub region_id: String,
    pub rect: Option<PixelRect>,
    pub source_text: String,
    pub translated_text: String,
    pub manual_locked: bool,
    pub excluded: bool,
}

#[derive(Debug, Clone)]
pub struct TerminologyCheckContext<'a> {
    pub scope_anchor: &'a str,
    pub source_fingerprint: &'a str,
    pub series_id: Option<&'a str>,
    pub chapter_id: Option<&'a str>,
    pub chapter_order: Option<i64>,
    pub batch_chapter_id: Option<&'a str>,
    pub page_id: Option<&'a str>,
    pub job_id: Option<&'a str>,
    pub document_id: Option<&'a str>,
    pub document_revision: Option<u64>,
    pub context_snapshot_id: Option<&'a str>,
}

#[allow(clippy::too_many_arguments)]
fn make_term_issue(
    ctx: &TerminologyCheckContext<'_>,
    rule_id: &str,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    region_id: Option<&str>,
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
            region_id,
            None,
            discriminator,
        ),
        rule_id: rule_id.to_owned(),
        rule_version: "1.0.0".to_owned(),
        category: QualityCategory::Terminology,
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
        technical_evidence: evidence,
        detection_method: "series_memory_consistency_verifier".to_owned(),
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

/// Checks Turkish translations against approved series/global glossary, character names/aliases,
/// cross-series isolation, and spoiler/snapshot freshness.
pub fn check_series_consistency(
    memory: &MemoryService,
    ctx: &TerminologyCheckContext<'_>,
    regions: &[TerminologyRegionInput],
    config: &QualityConfig,
) -> QualityResult<Vec<QualityIssue>> {
    let mut issues = Vec::new();
    let Some(series_id) = ctx.series_id else {
        return Ok(issues);
    };

    // Load approved or locked series-scoped + global glossary entries strictly isolated to `series_id`.
    let all_glossary = memory.list_glossary_entries(Some(series_id), true, None, None, false)?;
    let is_active_status =
        |st: ApprovalStatus| matches!(st, ApprovalStatus::Approved | ApprovalStatus::Locked);
    let mut effective_glossary: Vec<PersistentGlossaryEntry> = Vec::new();
    for g in all_glossary
        .iter()
        .filter(|e| is_active_status(e.approval_status) && e.scope != GlossaryScope::Global)
    {
        if g.series_id.as_deref() == Some(series_id) {
            effective_glossary.push(g.clone());
        }
    }
    for g in all_glossary
        .into_iter()
        .filter(|e| is_active_status(e.approval_status) && e.scope == GlossaryScope::Global)
    {
        if !effective_glossary
            .iter()
            .any(|s| s.normalized_source_key == g.normalized_source_key)
        {
            effective_glossary.push(g);
        }
    }

    let characters: Vec<CharacterRecord> = memory.list_characters(series_id, None)?;

    // Check context snapshot freshness / cross-series isolation / spoiler leakage if snapshot ID present.
    if let Some(snap_id) = ctx.context_snapshot_id
        && !config.is_rule_disabled("terminology.character_consistency")
        && let Ok(snap) = memory.get_context_snapshot(snap_id)
    {
        if snap.series_id != series_id {
            issues.push(make_term_issue(
                ctx,
                "terminology.character_consistency",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                None,
                "cross_series_snapshot_leak",
                None,
                format!(
                    "Bağlam anlık görüntüsü (`{snap_id}`) başka bir seriye (`{}`) ait; seriler arası hafıza sızıntısı engellendi.",
                    snap.series_id
                ),
                json!({ "expected_series_id": series_id, "snapshot_series_id": snap.series_id, "snapshot_id": snap_id }),
                "Doğru seri için güncel bağlam anlık görüntüsü oluşturun.",
                true,
            ));
        }
        if snap.stale {
            issues.push(make_term_issue(
                ctx,
                "terminology.character_consistency",
                QualitySeverity::Minor,
                EvidenceKind::MeasuredQualityRisk,
                None,
                "stale_context_snapshot",
                None,
                format!(
                    "Çeviride kullanılan bağlam anlık görüntüsü (`{snap_id}`) sözlük/karakter güncellemeleri sonrası eskimiş.",
                ),
                json!({ "snapshot_id": snap_id, "stale_reason": snap.stale_reason }),
                "İsterseniz yalnızca etkilenen bölgeleri güncel sözlükle yeniden denetleyin.",
                false,
            ));
        }
        if let (Some(cur_ord), Some(snap_ord)) = (ctx.chapter_order, snap.chapter_order)
            && snap_ord > cur_ord
        {
            issues.push(make_term_issue(
                ctx,
                "terminology.character_consistency",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                None,
                "future_chapter_spoiler_leak",
                None,
                format!(
                    "Bağlam anlık görüntüsü (`{snap_id}`) daha ileri bir bölüm sırasından ({snap_ord} > {cur_ord}) bilgi içeriyor (spoiler sızıntısı).",
                ),
                json!({ "current_chapter_order": cur_ord, "snapshot_chapter_order": snap_ord }),
                "Bu bölüm sırasına uygun spoiler-güvenli bağlam anlık görüntüsüyle doğrulayın.",
                false,
            ));
        }
    }

    for r in regions {
        if r.excluded || r.source_text.trim().is_empty() || r.translated_text.trim().is_empty() {
            continue;
        }
        let src = r.source_text.trim();
        let tgt = r.translated_text.trim();

        // 1. Locked glossary verification (mandatory, Turkish agglutinative suffix aware!).
        for entry in &effective_glossary {
            if !text_matches_term(src, &entry.source_term, entry.case_sensitive) {
                continue;
            }
            let expected_present = turkish_term_present(tgt, &entry.approved_turkish_term);
            if expected_present {
                continue;
            }
            let alt_used = entry
                .alternative_translations
                .iter()
                .find(|f| !f.trim().is_empty() && turkish_term_present(tgt, f));

            if entry.locked {
                let note = if r.manual_locked {
                    " (Not: bölge manuel kilitli; otomatik değiştirilmez, yalnızca uyarı verilir.)"
                } else {
                    ""
                };
                issues.push(make_term_issue(
                    ctx,
                    "terminology.locked_glossary",
                    QualitySeverity::Major,
                    EvidenceKind::DeterministicViolation,
                    Some(&r.region_id),
                    &format!("locked_term_{}", entry.entry_id),
                    r.rect,
                    format!(
                        "Bölge `{}` kilitli terim uyuşmazlığı: kaynakta `{}` var, beklenen Türkçe karşılık `{}` (Türkçe ekler dahil) bulunamadı.{note}",
                        r.region_id, entry.source_term, entry.approved_turkish_term
                    ),
                    json!({
                        "entry_id": entry.entry_id,
                        "source_term": entry.source_term,
                        "approved_turkish_term": entry.approved_turkish_term,
                        "alternative_used": alt_used,
                        "manual_locked": r.manual_locked,
                        "target_text": tgt
                    }),
                    "Onaylı Türkçe terimi kullanacak şekilde inceleyip düzeltin (kilitli terimler otomatik değiştirilmez).",
                    false,
                ));
            } else if alt_used.is_none()
                && !config.is_rule_disabled("terminology.character_consistency")
            {
                issues.push(make_term_issue(
                    ctx,
                    "terminology.character_consistency",
                    QualitySeverity::Minor,
                    EvidenceKind::MeasuredQualityRisk,
                    Some(&r.region_id),
                    &format!("soft_term_{}", entry.entry_id),
                    r.rect,
                    format!(
                        "Bölge `{}` onaylı seri terimi `{}` yerine farklı bir karşılık kullanmış olabilir.",
                        r.region_id, entry.approved_turkish_term
                    ),
                    json!({
                        "entry_id": entry.entry_id,
                        "source_term": entry.source_term,
                        "approved_turkish_term": entry.approved_turkish_term
                    }),
                    "Onaylı terimi kullanmayı değerlendirin.",
                    false,
                ));
            }
        }

        // 2. Approved character name & alias verification.
        if !config.is_rule_disabled("terminology.character_consistency") {
            for ch in &characters {
                if !is_active_status(ch.approval_status) {
                    continue;
                }
                let mut source_forms: Vec<&str> = Vec::new();
                if !ch.original_name.trim().is_empty() {
                    source_forms.push(ch.original_name.as_str());
                }
                for alias in &ch.aliases {
                    if !alias.alias_text.trim().is_empty() {
                        source_forms.push(alias.alias_text.as_str());
                    }
                }
                let matched_source = source_forms
                    .into_iter()
                    .find(|sf| text_matches_term(src, sf, false));

                if let Some(matched_sf) = matched_source
                    && !turkish_term_present(tgt, &ch.approved_turkish_name)
                {
                    issues.push(make_term_issue(
                        ctx,
                        "terminology.character_consistency",
                        QualitySeverity::Major,
                        EvidenceKind::MeasuredQualityRisk,
                        Some(&r.region_id),
                        &format!("char_{}", ch.character_id),
                        r.rect,
                        format!(
                            "Bölge `{}` karakter adı tutarsızlığı: kaynakta `{matched_sf}` geçiyor ancak onaylı karakter adı `{}` Türkçe çeviride bulunamadı.",
                            r.region_id, ch.approved_turkish_name
                        ),
                        json!({
                            "character_id": ch.character_id,
                            "matched_source": matched_sf,
                            "approved_turkish_name": ch.approved_turkish_name,
                            "manual_locked": r.manual_locked
                        }),
                        "Onaylı karakter adını (Türkçe ek kurallarına uygun olarak) doğrulayın.",
                        false,
                    ));
                }
            }
        }
    }

    Ok(issues)
}
