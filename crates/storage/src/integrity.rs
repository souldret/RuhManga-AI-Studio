//! SQLite integrity check, foreign-key verification, FTS consistency check, and
//! external filesystem job/editor artifact link reconciliation.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{StorageError, StorageResult};

/// Audit summary of filesystem artifacts referenced by `project_job_links` and `editor_document_links`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactLinkAudit {
    pub total_job_links: usize,
    pub missing_job_ids: Vec<String>,
    pub total_editor_links: usize,
    pub missing_editor_doc_ids: Vec<String>,
}

/// Complete database health & consistency verification report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrityReport {
    pub ok: bool,
    pub integrity_messages: Vec<String>,
    pub foreign_key_violations: Vec<String>,
    pub fts_consistent: bool,
    pub fts_details: Vec<String>,
    pub artifact_audit: Option<ArtifactLinkAudit>,
}

/// Public helper for verifying any open `StorageDatabase`.
pub fn verify_database_integrity(
    db: &crate::database::StorageDatabase,
    jobs_dir: Option<&Path>,
) -> StorageResult<IntegrityReport> {
    db.verify_integrity(jobs_dir)
}

pub(crate) fn verify_connection_integrity(
    conn: &Connection,
    jobs_dir: Option<&Path>,
) -> StorageResult<IntegrityReport> {
    let mut integrity_messages = Vec::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA integrity_check")
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(StorageError::from_rusqlite)?;
        for r in rows {
            integrity_messages.push(r.map_err(StorageError::from_rusqlite)?);
        }
    }
    let integrity_ok =
        integrity_messages.len() == 1 && integrity_messages[0].eq_ignore_ascii_case("ok");

    let mut foreign_key_violations = Vec::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA foreign_key_check")
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([], |row| {
                let table: String = row.get(0)?;
                let rowid: i64 = row.get(1)?;
                let parent: String = row.get(2)?;
                let fkid: i64 = row.get(3)?;
                Ok(format!(
                    "table `{table}` rowid {rowid} references missing parent `{parent}` (fk {fkid})"
                ))
            })
            .map_err(StorageError::from_rusqlite)?;
        for r in rows {
            foreign_key_violations.push(r.map_err(StorageError::from_rusqlite)?);
        }
    }

    let (fts_consistent, fts_details) = check_fts_row_counts(conn)?;

    let artifact_audit = match jobs_dir {
        Some(dir) => Some(audit_external_artifacts(conn, dir)?),
        None => None,
    };

    let ok = integrity_ok && foreign_key_violations.is_empty() && fts_consistent;
    Ok(IntegrityReport {
        ok,
        integrity_messages,
        foreign_key_violations,
        fts_consistent,
        fts_details,
        artifact_audit,
    })
}

fn check_fts_row_counts(conn: &Connection) -> StorageResult<(bool, Vec<String>)> {
    let pairs = [
        ("glossary_entries", "glossary_fts"),
        ("translation_memory", "tm_fts"),
        ("character_aliases", "character_alias_fts"),
    ];
    let mut consistent = true;
    let mut details = Vec::new();
    for (base, fts) in pairs {
        let fts_exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [fts],
                |_| Ok(true),
            )
            .optional()
            .map_err(StorageError::from_rusqlite)?
            .unwrap_or(false);
        if !fts_exists {
            continue;
        }
        let c_base: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {base}"), [], |r| r.get(0))
            .map_err(StorageError::from_rusqlite)?;
        let c_fts: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {fts}"), [], |r| r.get(0))
            .map_err(StorageError::from_rusqlite)?;
        if c_base != c_fts {
            consistent = false;
            details.push(format!(
                "FTS drift: `{base}` has {c_base} rows, `{fts}` has {c_fts} rows"
            ));
        }
    }
    Ok((consistent, details))
}

fn audit_external_artifacts(
    conn: &Connection,
    jobs_dir: &Path,
) -> StorageResult<ArtifactLinkAudit> {
    let mut audit = ArtifactLinkAudit::default();

    let jobs_tbl: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'project_job_links'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)?
        .unwrap_or(false);
    if !jobs_tbl {
        return Ok(audit);
    }

    {
        let mut stmt = conn
            .prepare("SELECT job_id FROM project_job_links")
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(StorageError::from_rusqlite)?;
        for r in rows {
            let jid = r.map_err(StorageError::from_rusqlite)?;
            audit.total_job_links += 1;
            if !jobs_dir.join(&jid).is_dir() {
                audit.missing_job_ids.push(jid);
            }
        }
    }

    {
        let mut stmt = conn
            .prepare("SELECT document_id, job_id FROM editor_document_links")
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(StorageError::from_rusqlite)?;
        for r in rows {
            let (doc_id, job_id) = r.map_err(StorageError::from_rusqlite)?;
            audit.total_editor_links += 1;
            let exists = match job_id {
                Some(jid) => jobs_dir.join(&jid).join("editor").is_dir(),
                None => jobs_dir.join("_standalone_editor").join(&doc_id).is_dir(),
            };
            if !exists {
                audit.missing_editor_doc_ids.push(doc_id);
            }
        }
    }

    Ok(audit)
}
