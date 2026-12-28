//! Publication Quality Gates (Phase AH).
//!
//! Bridges `ruhmanga-quality` directly into Task 016's `ruhmanga_publication::QualityGate` trait:
//! - Deterministic `Critical` violations ALWAYS block normal publication (`Blocked`) and CANNOT
//!   be bypassed by normal user review flags.
//! - Missing pages / incomplete upstream stages produce `Incomplete`.
//! - Heuristic warnings and AI `ModelAssessment` findings produce `ReviewRequired`.
//! - Local export authorization is strictly separated from live website upload (`auto_live_upload_authorized = false`).

use std::sync::Arc;

use ruhmanga_publication::{QualityGate, QualityGateContext, QualityGateResult};
use ruhmanga_storage::StorageDatabase;

use crate::store;
use crate::types::{
    CheckExecutionStatus, EvidenceKind, PublicationGateStatus, PublicationQualityGateDecision,
    QualityCheckResult, QualityIssue, QualitySeverity,
};

/// Evaluates the authoritative publication gate verdict from real quality checks and issues.
#[must_use]
pub fn evaluate_publication_gate(
    checks: &[QualityCheckResult],
    issues: &[QualityIssue],
    chapter_incomplete: bool,
) -> PublicationQualityGateDecision {
    let mut mandatory_blockers = Vec::new();
    let mut review_items = Vec::new();
    let mut unavailable_optional = Vec::new();

    for c in checks {
        if c.status == CheckExecutionStatus::Failed && c.mandatory {
            mandatory_blockers.push(format!("Zorunlu kontrol `{}` başarısız oldu.", c.rule_id));
        } else if c.status == CheckExecutionStatus::Unavailable {
            unavailable_optional.push(format!(
                "{}: {}",
                c.rule_id,
                c.reason.as_deref().unwrap_or("kullanılamıyor")
            ));
        }
    }

    for iss in issues {
        if !iss.status.is_active_unresolved() {
            continue;
        }
        if iss.is_mandatory_blocker()
            || (iss.severity == QualitySeverity::Critical
                && iss.evidence_kind == EvidenceKind::DeterministicViolation)
        {
            mandatory_blockers.push(format!("[{}] {}", iss.rule_id, iss.explanation));
        } else if matches!(
            iss.severity,
            QualitySeverity::Critical | QualitySeverity::Major
        ) {
            review_items.push(format!("[{}] {}", iss.rule_id, iss.explanation));
        }
    }

    let status = if !mandatory_blockers.is_empty() {
        PublicationGateStatus::Blocked
    } else if chapter_incomplete {
        PublicationGateStatus::Incomplete
    } else if !review_items.is_empty() {
        PublicationGateStatus::ReviewRequired
    } else {
        PublicationGateStatus::Ready
    };

    let local_export_allowed = matches!(
        status,
        PublicationGateStatus::Ready | PublicationGateStatus::ReviewRequired
    );

    let summary_tr = match status {
        PublicationGateStatus::Ready => {
            if unavailable_optional.is_empty() {
                "Bütün zorunlu kalite kontrolleri geçti; yerel yayın paketi hazırlanabilir."
                    .to_owned()
            } else {
                format!(
                    "Zorunlu kontroller geçti ({} isteğe bağlı kontrol kullanılamadı); yerel yayın hazırlanabilir.",
                    unavailable_optional.len()
                )
            }
        }
        PublicationGateStatus::ReviewRequired => format!(
            "Teknik bütünlük sağlandı ancak {} adet inceleme gerektiren bulgu var.",
            review_items.len()
        ),
        PublicationGateStatus::Incomplete => {
            "Bölümde eksik sayfa veya tamamlanmamış aşama bulunduğu için yayına hazır değil."
                .to_owned()
        }
        PublicationGateStatus::Blocked => format!(
            "Yayın kapısı {} adet kesin kritik teknik ihlal nedeniyle kilitlendi (bypass edilemez).",
            mandatory_blockers.len()
        ),
    };

    PublicationQualityGateDecision {
        status,
        local_export_allowed,
        // Hard rule: Quality gate NEVER triggers or authorizes automatic live website upload!
        auto_live_upload_authorized: false,
        mandatory_blockers,
        review_items,
        unavailable_optional_checks: unavailable_optional,
        summary_tr,
    }
}

/// Real implementation of Task 016's `ruhmanga_publication::QualityGate` trait backed by
/// persisted SQLite quality reports in `StorageDatabase`.
#[derive(Debug, Clone)]
pub struct CentralizedPublicationQualityGate {
    db: Arc<StorageDatabase>,
}

impl CentralizedPublicationQualityGate {
    #[must_use]
    pub fn new(db: Arc<StorageDatabase>) -> Self {
        Self { db }
    }
}

impl QualityGate for CentralizedPublicationQualityGate {
    fn name(&self) -> &'static str {
        "centralized_quality_assurance_gate"
    }

    fn evaluate(&self, ctx: &QualityGateContext<'_>) -> QualityGateResult {
        match store::get_latest_report_for_chapter(&self.db, ctx.batch_chapter_id) {
            Ok(Some(report)) => {
                let mut messages = Vec::new();
                if report.stale {
                    messages.push(format!(
                        "Kalite raporu `{}` güncel değil (stale): {}.",
                        report.report_id,
                        report
                            .stale_reason
                            .as_deref()
                            .unwrap_or("belge veya master revizyonu değişmiş")
                    ));
                }
                for b in &report.gate.mandatory_blockers {
                    messages.push(b.clone());
                }
                let passed = !report.stale
                    && matches!(
                        report.gate.status,
                        PublicationGateStatus::Ready | PublicationGateStatus::ReviewRequired
                    )
                    && report.gate.mandatory_blockers.is_empty();
                QualityGateResult {
                    gate: self.name().to_owned(),
                    passed,
                    read_only: true,
                    messages,
                }
            }
            Ok(None) => QualityGateResult {
                gate: self.name().to_owned(),
                passed: true,
                read_only: true,
                messages: vec![
                    "Bu bölüm için henüz merkezi kalite kontrol raporu çalıştırılmadı.".to_owned(),
                ],
            },
            Err(e) => QualityGateResult {
                gate: self.name().to_owned(),
                passed: false,
                read_only: true,
                messages: vec![format!("Kalite raporu okunamadı: {e}")],
            },
        }
    }
}
