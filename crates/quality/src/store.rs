//! Persistent SQLite repository for Task 017 (`0007_quality_assurance.sql`).
//!
//! Guarantees:
//! - Reports, issues, evidence, review decisions, correction candidates, attempts, rule versions,
//!   and incremental check cache survive application restart cleanly.
//! - Uses parameterized queries exclusively (zero SQL injection surface).
//! - Marks older reports stale when document/master revision changes.

use ruhmanga_image::PixelRect;
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{QualityError, QualityResult};
use crate::rules::RULE_CATALOG;
use crate::types::{
    CorrectionAttempt, CorrectionCandidate, CorrectionCandidateStatus, CorrectionEligibility,
    CorrectionPolicy, EvidenceKind, IssueStatus, QualityCategory, QualityCheckResult,
    QualityEvidence, QualityIssue, QualityIssueId, QualityProfileId, QualityReport,
    QualityRunRecord, QualityRunStatus, QualityScopeKind, QualitySeverity, ReviewDecision,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IssueQueryFilter {
    pub report_id: Option<String>,
    pub batch_chapter_id: Option<String>,
    pub chapter_id: Option<String>,
    pub job_id: Option<String>,
    pub publication_id: Option<String>,
    pub page_id: Option<String>,
    pub region_id: Option<String>,
    pub category: Option<QualityCategory>,
    pub severity: Option<QualitySeverity>,
    pub status: Option<IssueStatus>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaginatedIssues {
    pub total_count: usize,
    pub offset: usize,
    pub limit: usize,
    pub items: Vec<QualityIssue>,
}

/// Seeds / synchronizes the `quality_rule_versions` catalog table on startup.
pub fn sync_rule_catalog(db: &StorageDatabase) -> QualityResult<()> {
    let now = now_unix_ms() as i64;
    db.with_transaction(|tx| {
        for rule in RULE_CATALOG {
            let deps = serde_json::to_string(rule.dependencies).unwrap_or_else(|_| "[]".to_owned());
            tx.execute(
                "INSERT INTO quality_rule_versions
                 (rule_id, rule_version, category, mandatory, deterministic, description, dependencies_json, updated_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(rule_id) DO UPDATE SET
                   rule_version = excluded.rule_version,
                   category = excluded.category,
                   mandatory = excluded.mandatory,
                   deterministic = excluded.deterministic,
                   description = excluded.description,
                   dependencies_json = excluded.dependencies_json,
                   updated_unix_ms = excluded.updated_unix_ms",
                params![
                    rule.rule_id,
                    rule.rule_version,
                    rule.category.as_str(),
                    i32::from(rule.mandatory),
                    i32::from(rule.deterministic),
                    rule.description,
                    deps,
                    now
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(())
    })?;
    Ok(())
}

pub fn insert_run(
    db: &StorageDatabase,
    run: &QualityRunRecord,
    config_json: &str,
) -> QualityResult<()> {
    db.with_conn(|c| {
        c.execute(
            "INSERT INTO quality_runs
             (run_id, scope_kind, series_id, chapter_id, batch_chapter_id, page_id, job_id, publication_id,
              profile_id, status, config_json, total_rules, completed_rules, unavailable_rules, duration_ms,
              error_message, created_unix_ms, updated_unix_ms, completed_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                run.run_id,
                run.scope_kind.as_str(),
                run.series_id,
                run.chapter_id,
                run.batch_chapter_id,
                run.page_id,
                run.job_id,
                run.publication_id,
                run.profile_id.as_str(),
                run.status.as_str(),
                config_json,
                run.total_rules as i64,
                run.completed_rules as i64,
                run.unavailable_rules as i64,
                run.duration_ms as i64,
                run.error_message,
                run.created_unix_ms as i64,
                run.updated_unix_ms as i64,
                run.completed_unix_ms.map(|v| v as i64),
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

pub fn update_run(db: &StorageDatabase, run: &QualityRunRecord) -> QualityResult<()> {
    db.with_conn(|c| {
        c.execute(
            "UPDATE quality_runs
             SET status = ?2, total_rules = ?3, completed_rules = ?4, unavailable_rules = ?5,
                 duration_ms = ?6, error_message = ?7, updated_unix_ms = ?8, completed_unix_ms = ?9
             WHERE run_id = ?1",
            params![
                run.run_id,
                run.status.as_str(),
                run.total_rules as i64,
                run.completed_rules as i64,
                run.unavailable_rules as i64,
                run.duration_ms as i64,
                run.error_message,
                run.updated_unix_ms as i64,
                run.completed_unix_ms.map(|v| v as i64),
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

pub fn get_run(db: &StorageDatabase, run_id: &str) -> QualityResult<QualityRunRecord> {
    let row = db.with_conn(|c| {
        c.query_row(
            "SELECT run_id, scope_kind, series_id, chapter_id, batch_chapter_id, page_id, job_id,
                    publication_id, profile_id, status, total_rules, completed_rules, unavailable_rules,
                    duration_ms, error_message, created_unix_ms, updated_unix_ms, completed_unix_ms
             FROM quality_runs WHERE run_id = ?1",
            params![run_id],
            |r| {
                Ok(QualityRunRecord {
                    run_id: r.get(0)?,
                    scope_kind: QualityScopeKind::parse(&r.get::<_, String>(1)?),
                    series_id: r.get(2)?,
                    chapter_id: r.get(3)?,
                    batch_chapter_id: r.get(4)?,
                    page_id: r.get(5)?,
                    job_id: r.get(6)?,
                    publication_id: r.get(7)?,
                    profile_id: QualityProfileId::parse(&r.get::<_, String>(8)?)
                        .unwrap_or(QualityProfileId::Balanced),
                    status: QualityRunStatus::parse(&r.get::<_, String>(9)?),
                    total_rules: r.get::<_, i64>(10)?.max(0) as usize,
                    completed_rules: r.get::<_, i64>(11)?.max(0) as usize,
                    unavailable_rules: r.get::<_, i64>(12)?.max(0) as usize,
                    duration_ms: r.get::<_, i64>(13)?.max(0) as u64,
                    error_message: r.get(14)?,
                    created_unix_ms: r.get::<_, i64>(15)?.max(0) as u64,
                    updated_unix_ms: r.get::<_, i64>(16)?.max(0) as u64,
                    completed_unix_ms: r.get::<_, Option<i64>>(17)?.map(|v| v.max(0) as u64),
                })
            },
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    row.ok_or_else(|| QualityError::not_found("quality_run", run_id))
}

/// Persists a complete `QualityReport` plus its normalized `quality_issues` and `quality_issue_evidence`
/// rows atomically, preserving prior review decisions on unchanged stable issue IDs!
pub fn save_report(db: &StorageDatabase, report: &QualityReport) -> QualityResult<()> {
    let report_json = serde_json::to_string(report).map_err(QualityError::serialization)?;
    let now = now_unix_ms() as i64;
    let masters_fp = report.input_fingerprints.get("masters").cloned();
    let pub_fp = report.input_fingerprints.get("publication").cloned();

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT OR REPLACE INTO quality_reports
             (report_id, run_id, scope_kind, series_id, chapter_id, batch_chapter_id, page_id, job_id,
              publication_id, document_id, document_revision, masters_fingerprint, publication_fingerprint,
              profile_id, gate_status, critical_count, major_count, minor_count, info_count,
              checks_passed, checks_issue_found, checks_unavailable, checks_skipped, checks_failed,
              stale, stale_reason, report_json, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)",
            params![
                report.report_id,
                report.run_id,
                report.scope_kind.as_str(),
                report.series_id,
                report.chapter_id,
                report.batch_chapter_id,
                report.page_id,
                report.job_id,
                report.publication_id,
                report.document_id,
                report.document_revision.map(|v| v as i64),
                masters_fp,
                pub_fp,
                report.profile.as_str(),
                report.gate.status.as_str(),
                report.critical_issues as i64,
                report.major_issues as i64,
                report.minor_issues as i64,
                report.info_issues as i64,
                report.checks_passed as i64,
                report.checks_issue_found as i64,
                report.checks_unavailable as i64,
                report.checks_skipped as i64,
                report.checks_failed as i64,
                i32::from(report.stale),
                report.stale_reason,
                report_json,
                report.created_unix_ms as i64,
                now
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        for iss in &report.issues {
            let bbox_json = iss
                .affected_rect
                .and_then(|r| serde_json::to_string(&[r.x0(), r.y0(), r.x1(), r.y1()]).ok());
            let tech_json =
                serde_json::to_string(&iss.technical_evidence).unwrap_or_else(|_| "{}".to_owned());
            tx.execute(
                "INSERT INTO quality_issues
                 (issue_id, report_id, run_id, rule_id, rule_version, category, severity, evidence_kind,
                  status, series_id, chapter_id, batch_chapter_id, page_id, job_id, publication_id,
                  region_id, layer_id, document_id, document_revision, source_fingerprint,
                  root_cause_issue_id, bbox_json, explanation, technical_evidence_json,
                  detection_method, confidence, confidence_note, suggested_action,
                  correction_eligibility, deterministic_blocking, created_unix_ms, updated_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32)
                 ON CONFLICT(issue_id) DO UPDATE SET
                   report_id = excluded.report_id,
                   run_id = excluded.run_id,
                   rule_version = excluded.rule_version,
                   severity = excluded.severity,
                   evidence_kind = excluded.evidence_kind,
                   document_revision = excluded.document_revision,
                   source_fingerprint = excluded.source_fingerprint,
                   root_cause_issue_id = excluded.root_cause_issue_id,
                   bbox_json = excluded.bbox_json,
                   explanation = excluded.explanation,
                   technical_evidence_json = excluded.technical_evidence_json,
                   suggested_action = excluded.suggested_action,
                   deterministic_blocking = excluded.deterministic_blocking,
                   updated_unix_ms = excluded.updated_unix_ms",
                params![
                    iss.issue_id.as_str(),
                    report.report_id,
                    report.run_id,
                    iss.rule_id,
                    iss.rule_version,
                    iss.category.as_str(),
                    iss.severity.as_str(),
                    iss.evidence_kind.as_str(),
                    iss.status.as_str(),
                    iss.series_id,
                    iss.chapter_id,
                    iss.batch_chapter_id,
                    iss.page_id,
                    iss.job_id,
                    iss.publication_id,
                    iss.region_id,
                    iss.layer_id,
                    iss.document_id,
                    iss.document_revision.map(|v| v as i64),
                    iss.source_fingerprint,
                    iss.root_cause_issue_id,
                    bbox_json,
                    iss.explanation,
                    tech_json,
                    iss.detection_method,
                    iss.confidence.map(f64::from),
                    iss.confidence_note,
                    iss.suggested_action,
                    iss.correction_eligibility.as_str(),
                    i32::from(iss.deterministic_blocking),
                    iss.created_unix_ms as i64,
                    now
                ],
            )
            .map_err(StorageError::from_rusqlite)?;

            for ev in &iss.evidence_items {
                let meta_json = serde_json::to_string(&ev.metadata).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "INSERT OR REPLACE INTO quality_issue_evidence
                     (evidence_id, issue_id, kind, label, asset_path, mime_type, document_revision, metadata_json, created_unix_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        ev.evidence_id,
                        iss.issue_id.as_str(),
                        ev.kind,
                        ev.label,
                        ev.asset_path,
                        ev.mime_type,
                        ev.document_revision.map(|v| v as i64),
                        meta_json,
                        ev.created_unix_ms as i64
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
        }
        Ok(())
    })?;
    Ok(())
}

pub fn get_report(db: &StorageDatabase, report_id: &str) -> QualityResult<QualityReport> {
    let row = db.with_conn(|c| {
        c.query_row(
            "SELECT report_json, stale, stale_reason FROM quality_reports WHERE report_id = ?1",
            params![report_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i32>(1)? != 0,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    let Some((json_str, stale, stale_reason)) = row else {
        return Err(QualityError::not_found("quality_report", report_id));
    };
    let mut rep: QualityReport =
        serde_json::from_str(&json_str).map_err(QualityError::serialization)?;
    rep.stale = stale;
    rep.stale_reason = stale_reason;
    // Hydrate live issue statuses, review decisions, candidates, and attempts from SQLite!
    rep.issues = list_issues(
        db,
        &IssueQueryFilter {
            report_id: Some(report_id.to_owned()),
            limit: Some(5000),
            ..Default::default()
        },
    )?
    .items;
    rep.review_decisions = list_review_decisions_for_report(db, report_id)?;
    rep.correction_candidates = list_candidates_for_report(db, report_id)?;
    rep.correction_attempts = list_attempts_for_report(db, report_id)?;
    Ok(rep)
}

pub fn get_latest_report_for_chapter(
    db: &StorageDatabase,
    batch_chapter_id: &str,
) -> QualityResult<Option<QualityReport>> {
    let id: Option<String> = db.with_conn(|c| {
        c.query_row(
            "SELECT report_id FROM quality_reports
             WHERE batch_chapter_id = ?1 OR chapter_id = ?1
             ORDER BY created_unix_ms DESC LIMIT 1",
            params![batch_chapter_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    match id {
        Some(rid) => Ok(Some(get_report(db, &rid)?)),
        None => Ok(None),
    }
}

pub fn get_latest_report_for_job(
    db: &StorageDatabase,
    job_id: &str,
) -> QualityResult<Option<QualityReport>> {
    let id: Option<String> = db.with_conn(|c| {
        c.query_row(
            "SELECT report_id FROM quality_reports
             WHERE job_id = ?1 ORDER BY created_unix_ms DESC LIMIT 1",
            params![job_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    match id {
        Some(rid) => Ok(Some(get_report(db, &rid)?)),
        None => Ok(None),
    }
}

pub fn get_latest_report_for_publication(
    db: &StorageDatabase,
    publication_id: &str,
) -> QualityResult<Option<QualityReport>> {
    let id: Option<String> = db.with_conn(|c| {
        c.query_row(
            "SELECT report_id FROM quality_reports
             WHERE publication_id = ?1 ORDER BY created_unix_ms DESC LIMIT 1",
            params![publication_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    match id {
        Some(rid) => Ok(Some(get_report(db, &rid)?)),
        None => Ok(None),
    }
}

/// Marks older reports and open issues for a document stale when document revision advances!
pub fn mark_document_reports_stale(
    db: &StorageDatabase,
    document_id: &str,
    new_revision: u64,
    reason: &str,
) -> QualityResult<usize> {
    let now = now_unix_ms() as i64;
    let count = db.with_transaction(|tx| {
        let updated = tx
            .execute(
                "UPDATE quality_reports
                 SET stale = 1, stale_reason = ?3, updated_unix_ms = ?4
                 WHERE document_id = ?1 AND COALESCE(document_revision, -1) != ?2",
                params![document_id, new_revision as i64, reason, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE quality_issues
             SET status = 'stale', updated_unix_ms = ?3
             WHERE document_id = ?1 AND COALESCE(document_revision, -1) != ?2
               AND status IN ('open', 'under_review', 'correction_proposed')",
            params![document_id, new_revision as i64, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE quality_correction_candidates
             SET stale = 1, status = 'stale', stale_reason = ?3, updated_unix_ms = ?4
             WHERE document_id = ?1 AND COALESCE(base_revision, -1) != ?2 AND status = 'proposed'",
            params![document_id, new_revision as i64, reason, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(updated)
    })?;
    Ok(count)
}

fn parse_issue_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<QualityIssue> {
    let bbox_raw: Option<String> = r.get(21)?;
    let affected_rect = bbox_raw.and_then(|s| {
        serde_json::from_str::<[u32; 4]>(&s)
            .ok()
            .and_then(|[x0, y0, x1, y1]| PixelRect::from_edges(x0, y0, x1, y1).ok())
    });
    let tech_raw: String = r.get(23)?;
    let technical_evidence = serde_json::from_str(&tech_raw).unwrap_or(serde_json::Value::Null);
    Ok(QualityIssue {
        issue_id: QualityIssueId(r.get(0)?),
        rule_id: r.get(3)?,
        rule_version: r.get(4)?,
        category: QualityCategory::parse(&r.get::<_, String>(5)?)
            .unwrap_or(QualityCategory::Integrity),
        severity: QualitySeverity::parse(&r.get::<_, String>(6)?).unwrap_or(QualitySeverity::Minor),
        evidence_kind: EvidenceKind::parse(&r.get::<_, String>(7)?)
            .unwrap_or(EvidenceKind::HeuristicSuspicion),
        status: IssueStatus::parse(&r.get::<_, String>(8)?),
        series_id: r.get(9)?,
        chapter_id: r.get(10)?,
        batch_chapter_id: r.get(11)?,
        page_id: r.get(12)?,
        job_id: r.get(13)?,
        publication_id: r.get(14)?,
        region_id: r.get(15)?,
        layer_id: r.get(16)?,
        document_id: r.get(17)?,
        document_revision: r.get::<_, Option<i64>>(18)?.map(|v| v.max(0) as u64),
        source_fingerprint: r.get(19)?,
        root_cause_issue_id: r.get(20)?,
        affected_rect,
        explanation: r.get(22)?,
        technical_evidence,
        detection_method: r.get(24)?,
        confidence: r.get::<_, Option<f64>>(25)?.map(|v| v as f32),
        confidence_note: r.get(26)?,
        suggested_action: r.get(27)?,
        correction_eligibility: CorrectionEligibility::parse(&r.get::<_, String>(28)?),
        deterministic_blocking: r.get::<_, i32>(29)? != 0,
        evidence_items: Vec::new(),
        created_unix_ms: r.get::<_, i64>(30)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(31)?.max(0) as u64,
    })
}

pub fn get_issue(db: &StorageDatabase, issue_id: &str) -> QualityResult<QualityIssue> {
    let found = db.with_conn(|c| {
        c.query_row(
            "SELECT issue_id, report_id, run_id, rule_id, rule_version, category, severity, evidence_kind,
                    status, series_id, chapter_id, batch_chapter_id, page_id, job_id, publication_id,
                    region_id, layer_id, document_id, document_revision, source_fingerprint,
                    root_cause_issue_id, bbox_json, explanation, technical_evidence_json,
                    detection_method, confidence, confidence_note, suggested_action,
                    correction_eligibility, deterministic_blocking, created_unix_ms, updated_unix_ms
             FROM quality_issues WHERE issue_id = ?1",
            params![issue_id],
            parse_issue_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    let mut issue = found.ok_or_else(|| QualityError::not_found("quality_issue", issue_id))?;
    issue.evidence_items = list_evidence_for_issue(db, issue_id)?;
    Ok(issue)
}

pub fn list_issues(
    db: &StorageDatabase,
    filter: &IssueQueryFilter,
) -> QualityResult<PaginatedIssues> {
    let limit = filter.limit.unwrap_or(100).clamp(1, 5000);
    let offset = filter.offset.unwrap_or(0);

    let all: Vec<QualityIssue> = db.with_conn(|c| {
        let mut stmt = c
            .prepare(
                "SELECT issue_id, report_id, run_id, rule_id, rule_version, category, severity, evidence_kind,
                        status, series_id, chapter_id, batch_chapter_id, page_id, job_id, publication_id,
                        region_id, layer_id, document_id, document_revision, source_fingerprint,
                        root_cause_issue_id, bbox_json, explanation, technical_evidence_json,
                        detection_method, confidence, confidence_note, suggested_action,
                        correction_eligibility, deterministic_blocking, created_unix_ms, updated_unix_ms
                 FROM quality_issues
                 WHERE (?1 IS NULL OR report_id = ?1)
                   AND (?2 IS NULL OR batch_chapter_id = ?2 OR chapter_id = ?2)
                   AND (?3 IS NULL OR job_id = ?3)
                   AND (?4 IS NULL OR publication_id = ?4)
                   AND (?5 IS NULL OR page_id = ?5)
                   AND (?6 IS NULL OR region_id = ?6)
                   AND (?7 IS NULL OR category = ?7)
                   AND (?8 IS NULL OR severity = ?8)
                   AND (?9 IS NULL OR status = ?9)
                 ORDER BY
                   CASE severity WHEN 'critical' THEN 0 WHEN 'major' THEN 1 WHEN 'minor' THEN 2 ELSE 3 END ASC,
                   created_unix_ms DESC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map(
                params![
                    filter.report_id,
                    filter.batch_chapter_id.as_ref().or(filter.chapter_id.as_ref()),
                    filter.job_id,
                    filter.publication_id,
                    filter.page_id,
                    filter.region_id,
                    filter.category.map(QualityCategory::as_str),
                    filter.severity.map(QualitySeverity::as_str),
                    filter.status.map(IssueStatus::as_str),
                ],
                parse_issue_row,
            )
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;

    let total_count = all.len();
    let mut page_items: Vec<QualityIssue> = all.into_iter().skip(offset).take(limit).collect();
    for iss in &mut page_items {
        iss.evidence_items = list_evidence_for_issue(db, iss.issue_id.as_str())?;
    }
    Ok(PaginatedIssues {
        total_count,
        offset,
        limit,
        items: page_items,
    })
}

pub fn list_evidence_for_issue(
    db: &StorageDatabase,
    issue_id: &str,
) -> QualityResult<Vec<QualityEvidence>> {
    let rows = db.with_conn(|c| {
        let mut stmt = c
            .prepare(
                "SELECT evidence_id, issue_id, kind, label, asset_path, mime_type, document_revision,
                        metadata_json, created_unix_ms
                 FROM quality_issue_evidence WHERE issue_id = ?1 ORDER BY created_unix_ms ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mapped = stmt
            .query_map(params![issue_id], |r| {
                let meta: String = r.get(7)?;
                Ok(QualityEvidence {
                    evidence_id: r.get(0)?,
                    issue_id: r.get(1)?,
                    kind: r.get(2)?,
                    label: r.get(3)?,
                    asset_path: r.get(4)?,
                    mime_type: r.get(5)?,
                    document_revision: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                    metadata: serde_json::from_str(&meta).unwrap_or(serde_json::Value::Null),
                    created_unix_ms: r.get::<_, i64>(8)?.max(0) as u64,
                })
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for x in mapped {
            out.push(x.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

pub fn update_issue_status(db: &StorageDatabase, issue: &QualityIssue) -> QualityResult<()> {
    db.with_conn(|c| {
        c.execute(
            "UPDATE quality_issues SET status = ?2, document_revision = ?3, updated_unix_ms = ?4 WHERE issue_id = ?1",
            params![
                issue.issue_id.as_str(),
                issue.status.as_str(),
                issue.document_revision.map(|v| v as i64),
                issue.updated_unix_ms as i64
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

pub fn update_issue_status_and_insert_decision(
    db: &StorageDatabase,
    issue: &QualityIssue,
    decision: &ReviewDecision,
) -> QualityResult<()> {
    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE quality_issues SET status = ?2, updated_unix_ms = ?3 WHERE issue_id = ?1",
            params![
                issue.issue_id.as_str(),
                issue.status.as_str(),
                issue.updated_unix_ms as i64
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "INSERT INTO quality_review_decisions
             (decision_id, issue_id, previous_status, new_status, decision_kind, note, document_revision, reviewer, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                decision.decision_id,
                decision.issue_id,
                decision.previous_status.as_str(),
                decision.new_status.as_str(),
                decision.decision_kind,
                decision.note,
                decision.document_revision.map(|v| v as i64),
                decision.reviewer,
                decision.created_unix_ms as i64
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

pub fn list_review_decisions_for_report(
    db: &StorageDatabase,
    report_id: &str,
) -> QualityResult<Vec<ReviewDecision>> {
    let rows = db.with_conn(|c| {
        let mut stmt = c
            .prepare(
                "SELECT d.decision_id, d.issue_id, d.previous_status, d.new_status, d.decision_kind,
                        d.note, d.document_revision, d.reviewer, d.created_unix_ms
                 FROM quality_review_decisions d
                 INNER JOIN quality_issues i ON i.issue_id = d.issue_id
                 WHERE i.report_id = ?1 ORDER BY d.created_unix_ms DESC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mapped = stmt
            .query_map(params![report_id], |r| {
                Ok(ReviewDecision {
                    decision_id: r.get(0)?,
                    issue_id: r.get(1)?,
                    previous_status: IssueStatus::parse(&r.get::<_, String>(2)?),
                    new_status: IssueStatus::parse(&r.get::<_, String>(3)?),
                    decision_kind: r.get(4)?,
                    note: r.get(5)?,
                    document_revision: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                    reviewer: r.get(7)?,
                    created_unix_ms: r.get::<_, i64>(8)?.max(0) as u64,
                })
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for x in mapped {
            out.push(x.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

pub fn insert_correction_candidate(
    db: &StorageDatabase,
    c_item: &CorrectionCandidate,
) -> QualityResult<()> {
    let notes_json =
        serde_json::to_string(&c_item.validation_notes).map_err(QualityError::serialization)?;
    db.with_conn(|c| {
        c.execute(
            "INSERT INTO quality_correction_candidates
             (candidate_id, issue_id, document_id, base_revision, region_id, layer_id, correction_kind,
              safe_auto_eligible, original_value, suggested_value, explanation, model_id,
              context_snapshot_id, estimated_impact, validation_passed, validation_notes_json,
              status, stale, stale_reason, input_fingerprint, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
            params![
                c_item.candidate_id,
                c_item.issue_id,
                c_item.document_id,
                c_item.base_revision.map(|v| v as i64),
                c_item.region_id,
                c_item.layer_id,
                c_item.correction_kind,
                i32::from(c_item.safe_auto_eligible),
                c_item.original_value,
                c_item.suggested_value,
                c_item.explanation,
                c_item.model_id,
                c_item.context_snapshot_id,
                c_item.estimated_impact,
                i32::from(c_item.validation_passed),
                notes_json,
                c_item.status.as_str(),
                i32::from(c_item.stale),
                c_item.stale_reason,
                c_item.input_fingerprint,
                c_item.created_unix_ms as i64,
                c_item.updated_unix_ms as i64
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

pub fn update_correction_candidate(
    db: &StorageDatabase,
    c_item: &CorrectionCandidate,
) -> QualityResult<()> {
    let notes_json =
        serde_json::to_string(&c_item.validation_notes).map_err(QualityError::serialization)?;
    db.with_conn(|c| {
        c.execute(
            "UPDATE quality_correction_candidates
             SET suggested_value = ?2, validation_notes_json = ?3, status = ?4,
                 stale = ?5, stale_reason = ?6, updated_unix_ms = ?7
             WHERE candidate_id = ?1",
            params![
                c_item.candidate_id,
                c_item.suggested_value,
                notes_json,
                c_item.status.as_str(),
                i32::from(c_item.stale),
                c_item.stale_reason,
                c_item.updated_unix_ms as i64
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

fn parse_candidate_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CorrectionCandidate> {
    let notes_raw: String = r.get(15)?;
    Ok(CorrectionCandidate {
        candidate_id: r.get(0)?,
        issue_id: r.get(1)?,
        document_id: r.get(2)?,
        base_revision: r.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u64),
        region_id: r.get(4)?,
        layer_id: r.get(5)?,
        correction_kind: r.get(6)?,
        safe_auto_eligible: r.get::<_, i32>(7)? != 0,
        original_value: r.get(8)?,
        suggested_value: r.get(9)?,
        explanation: r.get(10)?,
        model_id: r.get(11)?,
        context_snapshot_id: r.get(12)?,
        estimated_impact: r.get(13)?,
        validation_passed: r.get::<_, i32>(14)? != 0,
        validation_notes: serde_json::from_str(&notes_raw).unwrap_or_default(),
        status: CorrectionCandidateStatus::parse(&r.get::<_, String>(16)?),
        stale: r.get::<_, i32>(17)? != 0,
        stale_reason: r.get(18)?,
        input_fingerprint: r.get(19)?,
        created_unix_ms: r.get::<_, i64>(20)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(21)?.max(0) as u64,
    })
}

pub fn get_correction_candidate(
    db: &StorageDatabase,
    candidate_id: &str,
) -> QualityResult<CorrectionCandidate> {
    let row = db.with_conn(|c| {
        c.query_row(
            "SELECT candidate_id, issue_id, document_id, base_revision, region_id, layer_id,
                    correction_kind, safe_auto_eligible, original_value, suggested_value,
                    explanation, model_id, context_snapshot_id, estimated_impact,
                    validation_passed, validation_notes_json, status, stale, stale_reason,
                    input_fingerprint, created_unix_ms, updated_unix_ms
             FROM quality_correction_candidates WHERE candidate_id = ?1",
            params![candidate_id],
            parse_candidate_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    row.ok_or_else(|| QualityError::not_found("correction_candidate", candidate_id))
}

pub fn list_candidates_for_issue(
    db: &StorageDatabase,
    issue_id: &str,
) -> QualityResult<Vec<CorrectionCandidate>> {
    let rows = db.with_conn(|c| {
        let mut stmt = c
            .prepare(
                "SELECT candidate_id, issue_id, document_id, base_revision, region_id, layer_id,
                        correction_kind, safe_auto_eligible, original_value, suggested_value,
                        explanation, model_id, context_snapshot_id, estimated_impact,
                        validation_passed, validation_notes_json, status, stale, stale_reason,
                        input_fingerprint, created_unix_ms, updated_unix_ms
                 FROM quality_correction_candidates WHERE issue_id = ?1 ORDER BY created_unix_ms DESC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mapped = stmt
            .query_map(params![issue_id], parse_candidate_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for x in mapped {
            out.push(x.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

pub fn list_candidates_for_report(
    db: &StorageDatabase,
    report_id: &str,
) -> QualityResult<Vec<CorrectionCandidate>> {
    let rows = db.with_conn(|c| {
        let mut stmt = c
            .prepare(
                "SELECT cc.candidate_id, cc.issue_id, cc.document_id, cc.base_revision, cc.region_id, cc.layer_id,
                        cc.correction_kind, cc.safe_auto_eligible, cc.original_value, cc.suggested_value,
                        cc.explanation, cc.model_id, cc.context_snapshot_id, cc.estimated_impact,
                        cc.validation_passed, cc.validation_notes_json, cc.status, cc.stale, cc.stale_reason,
                        cc.input_fingerprint, cc.created_unix_ms, cc.updated_unix_ms
                 FROM quality_correction_candidates cc
                 INNER JOIN quality_issues i ON i.issue_id = cc.issue_id
                 WHERE i.report_id = ?1 ORDER BY cc.created_unix_ms DESC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mapped = stmt
            .query_map(params![report_id], parse_candidate_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for x in mapped {
            out.push(x.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

pub fn insert_correction_attempt(
    db: &StorageDatabase,
    attempt: &CorrectionAttempt,
) -> QualityResult<()> {
    db.with_conn(|c| {
        c.execute(
            "INSERT INTO quality_correction_attempts
             (attempt_id, issue_id, candidate_id, attempt_number, policy_used, outcome,
              rolled_back, new_critical_introduced, before_revision, after_revision, notes, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                attempt.attempt_id,
                attempt.issue_id,
                attempt.candidate_id,
                i64::from(attempt.attempt_number),
                attempt.policy_used.as_str(),
                attempt.outcome,
                i32::from(attempt.rolled_back),
                i32::from(attempt.new_critical_introduced),
                attempt.before_revision.map(|v| v as i64),
                attempt.after_revision.map(|v| v as i64),
                attempt.notes,
                attempt.created_unix_ms as i64
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

pub fn count_attempts_for_issue(db: &StorageDatabase, issue_id: &str) -> QualityResult<u32> {
    let cnt: i64 = db.with_conn(|c| {
        c.query_row(
            "SELECT COUNT(*) FROM quality_correction_attempts WHERE issue_id = ?1",
            params![issue_id],
            |r| r.get(0),
        )
        .map_err(StorageError::from_rusqlite)
    })?;
    Ok(cnt.max(0) as u32)
}

pub fn list_attempts_for_report(
    db: &StorageDatabase,
    report_id: &str,
) -> QualityResult<Vec<CorrectionAttempt>> {
    let rows = db.with_conn(|c| {
        let mut stmt = c
            .prepare(
                "SELECT a.attempt_id, a.issue_id, a.candidate_id, a.attempt_number, a.policy_used,
                        a.outcome, a.rolled_back, a.new_critical_introduced, a.before_revision,
                        a.after_revision, a.notes, a.created_unix_ms
                 FROM quality_correction_attempts a
                 INNER JOIN quality_issues i ON i.issue_id = a.issue_id
                 WHERE i.report_id = ?1 ORDER BY a.created_unix_ms DESC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mapped = stmt
            .query_map(params![report_id], |r| {
                let pol = match r.get::<_, String>(4)?.as_str() {
                    "disabled" => CorrectionPolicy::Disabled,
                    "safe_technical_corrections" => CorrectionPolicy::SafeTechnicalCorrections,
                    "explicitly_approved_corrections" => {
                        CorrectionPolicy::ExplicitlyApprovedCorrections
                    }
                    _ => CorrectionPolicy::SuggestOnly,
                };
                Ok(CorrectionAttempt {
                    attempt_id: r.get(0)?,
                    issue_id: r.get(1)?,
                    candidate_id: r.get(2)?,
                    attempt_number: r.get::<_, i64>(3)?.max(0) as u32,
                    policy_used: pol,
                    outcome: r.get(5)?,
                    rolled_back: r.get::<_, i32>(6)? != 0,
                    new_critical_introduced: r.get::<_, i32>(7)? != 0,
                    before_revision: r.get::<_, Option<i64>>(8)?.map(|v| v.max(0) as u64),
                    after_revision: r.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u64),
                    notes: r.get(10)?,
                    created_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
                })
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for x in mapped {
            out.push(x.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Incremental Quality Check Cache
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedRulePayload {
    pub check: QualityCheckResult,
    pub issues: Vec<QualityIssue>,
}

pub fn get_cached_rule(
    db: &StorageDatabase,
    cache_key: &str,
) -> QualityResult<Option<CachedRulePayload>> {
    let raw: Option<String> = db.with_conn(|c| {
        c.query_row(
            "SELECT result_json FROM quality_check_cache WHERE cache_key = ?1",
            params![cache_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    match raw {
        Some(s) => Ok(serde_json::from_str(&s).ok()),
        None => Ok(None),
    }
}

/// Bounded row retention for the regenerable incremental quality-check cache (Task 018).
///
/// Quality reports/issues/evidence are persisted separately in their own tables and are never
/// pruned by this limit; only re-computable per-rule cache payloads are bounded.
pub const QUALITY_CHECK_CACHE_MAX_ROWS: i64 = 4096;
pub const QUALITY_CHECK_CACHE_PRUNE_TO_ROWS: i64 = 3072;

pub fn put_cached_rule(
    db: &StorageDatabase,
    cache_key: &str,
    rule_id: &str,
    rule_version: &str,
    artifact_fingerprint: &str,
    document_revision: Option<u64>,
    payload: &CachedRulePayload,
) -> QualityResult<()> {
    let json_str = serde_json::to_string(payload).map_err(QualityError::serialization)?;
    let now = now_unix_ms() as i64;
    db.with_conn(|c| {
        c.execute(
            "INSERT OR REPLACE INTO quality_check_cache
             (cache_key, rule_id, rule_version, artifact_fingerprint, document_revision, result_json, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                cache_key,
                rule_id,
                rule_version,
                artifact_fingerprint,
                document_revision.map(|v| v as i64),
                json_str,
                now
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        // Bounded retention: prune oldest cache rows only when the table exceeds the hard cap.
        let row_count: i64 = c
            .query_row("SELECT COUNT(*) FROM quality_check_cache", [], |r| r.get(0))
            .map_err(StorageError::from_rusqlite)?;
        if row_count > QUALITY_CHECK_CACHE_MAX_ROWS {
            c.execute(
                "DELETE FROM quality_check_cache
                 WHERE cache_key NOT IN (
                     SELECT cache_key FROM quality_check_cache
                     ORDER BY created_unix_ms DESC, cache_key DESC
                     LIMIT ?1
                 )",
                params![QUALITY_CHECK_CACHE_PRUNE_TO_ROWS],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(())
    })?;
    Ok(())
}

pub fn invalidate_cache_for_rules(db: &StorageDatabase, rule_ids: &[&str]) -> QualityResult<usize> {
    if rule_ids.is_empty() {
        return Ok(0);
    }
    let deleted = db.with_transaction(|tx| {
        let mut total = 0usize;
        for rid in rule_ids {
            total += tx
                .execute(
                    "DELETE FROM quality_check_cache WHERE rule_id = ?1",
                    params![rid],
                )
                .map_err(StorageError::from_rusqlite)?;
        }
        Ok(total)
    })?;
    Ok(deleted)
}
