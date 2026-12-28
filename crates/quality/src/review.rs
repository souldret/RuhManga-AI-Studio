//! Human review workflow and deterministic-violation bypass protection (Phase Z).
//!
//! Hard laws:
//! - Viewing an issue NEVER resolves it.
//! - Deterministic `Critical` violations (`deterministic_blocking == true` + `DeterministicViolation`)
//!   CANNOT be bypassed via `FalsePositive` or `AcceptedWithWarning`!
//! - `CorrectionApplied` ONLY transitions to `Resolved` after an actual recheck verifies the defect is gone.

use ruhmanga_batch::generate_entity_id;
use ruhmanga_storage::{StorageDatabase, now_unix_ms};

use crate::error::{QualityError, QualityResult};
use crate::store;
use crate::types::{EvidenceKind, IssueStatus, QualityIssue, QualitySeverity, ReviewDecision};

/// Validates and records a human review decision for `issue_id` in SQLite.
pub fn record_review_decision(
    db: &StorageDatabase,
    issue_id: &str,
    target_status: IssueStatus,
    note: &str,
    reviewer: Option<&str>,
) -> QualityResult<(QualityIssue, ReviewDecision)> {
    let mut issue = store::get_issue(db, issue_id)?;

    // Hard law: deterministic critical violations CANNOT be bypassed via FalsePositive / AcceptedWithWarning!
    let is_det_critical = issue.deterministic_blocking
        || (issue.severity == QualitySeverity::Critical
            && issue.evidence_kind == EvidenceKind::DeterministicViolation);

    if is_det_critical
        && matches!(
            target_status,
            IssueStatus::FalsePositive | IssueStatus::AcceptedWithWarning | IssueStatus::Resolved
        )
    {
        return Err(QualityError::DeterministicBypassForbidden {
            issue_id: issue_id.to_owned(),
            decision: target_status.as_str().to_owned(),
        });
    }

    // Also forbid directly jumping to `Resolved` via manual button without recheck if still open.
    if target_status == IssueStatus::Resolved && issue.status != IssueStatus::CorrectionApplied {
        return Err(QualityError::invalid_input(
            "issues can only become `resolved` after rechecking verifies the defect is fixed",
        ));
    }

    let previous_status = issue.status;
    let now = now_unix_ms();
    issue.status = target_status;
    issue.updated_unix_ms = now;

    let decision = ReviewDecision {
        decision_id: generate_entity_id("qrev"),
        issue_id: issue_id.to_owned(),
        previous_status,
        new_status: target_status,
        decision_kind: target_status.as_str().to_owned(),
        note: note.trim().to_owned(),
        document_revision: issue.document_revision,
        reviewer: reviewer.unwrap_or("local_user").to_owned(),
        created_unix_ms: now,
    };

    store::update_issue_status_and_insert_decision(db, &issue, &decision)?;
    Ok((issue, decision))
}

/// Marks an issue `Resolved` strictly after a recheck confirmed the rule now passes.
pub fn mark_issue_resolved_after_recheck(
    db: &StorageDatabase,
    issue_id: &str,
    note: &str,
) -> QualityResult<(QualityIssue, ReviewDecision)> {
    let mut issue = store::get_issue(db, issue_id)?;
    let previous_status = issue.status;
    let now = now_unix_ms();
    issue.status = IssueStatus::Resolved;
    issue.updated_unix_ms = now;

    let decision = ReviewDecision {
        decision_id: generate_entity_id("qrev"),
        issue_id: issue_id.to_owned(),
        previous_status,
        new_status: IssueStatus::Resolved,
        decision_kind: "recheck_verified_resolved".to_owned(),
        note: note.to_owned(),
        document_revision: issue.document_revision,
        reviewer: "quality_recheck".to_owned(),
        created_unix_ms: now,
    };

    store::update_issue_status_and_insert_decision(db, &issue, &decision)?;
    Ok((issue, decision))
}
