//! Persistent SQLite batch queue: transactional task claiming, stale-claim recovery,
//! priority/reordering, chapter/page pause & cancellation, and state transitions.
//!
//! AI inference NEVER runs while a database transaction is open: every function performs a
//! short synchronous transaction and returns immediately.

use std::collections::HashSet;

use ruhmanga_storage::rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};

use crate::config::{BatchConfig, ExportFormat, ExportPolicy};
use crate::error::{BatchError, BatchResult};
use crate::state::{
    BatchStatus, ChapterReadiness, ChapterStatus, ContextDependencyPolicy, GroupingSource,
    ImportStatus, QueuePriority, QueueStatus,
};
use crate::types::{
    BatchChapterId, BatchChapterRecord, BatchCheckpointRecord, BatchContextSnapshotRecord,
    BatchEventRecord, BatchId, BatchProgress, BatchRecord, BatchStatistics, ExportManifest,
    ExportResultRecord, ImportPlan, ImportPlanId, PageTaskId, PageTaskRecord, QueueReorderAction,
    TaskAttemptRecord, generate_entity_id,
};

// ---------------------------------------------------------------------------
// Insert specs
// ---------------------------------------------------------------------------

/// One new page task to insert (already published to immutable batch assets).
#[derive(Debug, Clone)]
pub struct NewBatchPage {
    pub task_id: PageTaskId,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub explicit_order: i64,
    pub priority: QueuePriority,
    pub source_kind: String,
    pub source_origin: String,
    pub source_staged_path: String,
    pub source_file_name: String,
    pub source_sha256: String,
    pub source_size_bytes: u64,
    pub image_width: u32,
    pub image_height: u32,
    pub image_format: String,
    pub max_attempts: u32,
}

/// One new batch chapter to insert.
#[derive(Debug, Clone)]
pub struct NewBatchChapter {
    pub batch_chapter_id: BatchChapterId,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    pub group_label: String,
    pub grouping_source: GroupingSource,
    pub grouping_ambiguous: bool,
    pub chronological_order: i64,
    pub explicit_order: i64,
    pub priority: QueuePriority,
    pub pages: Vec<NewBatchPage>,
}

/// Complete new batch insert specification.
#[derive(Debug, Clone)]
pub struct NewBatchSpec {
    pub batch_id: BatchId,
    pub name: String,
    pub series_id: Option<String>,
    pub source_import_id: Option<String>,
    pub status: BatchStatus,
    pub config: BatchConfig,
    pub pipeline_config_json: String,
    pub hardware_profile: String,
    pub quality_preset: String,
    pub context_policy_json: String,
    pub priority: QueuePriority,
    pub explicit_order: i64,
    pub chapters: Vec<NewBatchChapter>,
}

/// Claimed task bundle returned by [`claim_next_eligible_task`].
#[derive(Debug, Clone)]
pub struct ClaimedPageTask {
    pub task: PageTaskRecord,
    pub chapter: BatchChapterRecord,
    pub claim_owner: String,
    pub claim_token: String,
    pub attempt: TaskAttemptRecord,
    /// True when the chapter was promoted ahead of earlier chapters under `ReducedContext`.
    pub reduced_context: bool,
}

/// Completion details committed after verifying a claimed page task.
#[derive(Debug, Clone)]
pub struct CompletePageOutcome {
    pub status: QueueStatus,
    pub pipeline_job_id: Option<String>,
    pub last_checkpoint_ref: Option<String>,
    pub context_snapshot_id: Option<String>,
    pub output_path: Option<String>,
    pub output_sha256: Option<String>,
    pub output_revision: i64,
    pub review_required: bool,
    pub review_reasons: Vec<String>,
    pub elapsed_ms: f64,
    pub processed_regions: usize,
    pub stage_cache_hits: u32,
    pub stage_executions: u32,
    pub model_load_ms: f64,
    pub model_load_count: u32,
    pub stages_json: String,
}

// ---------------------------------------------------------------------------
// Row mapping
// ---------------------------------------------------------------------------

const BATCH_COLS: &str = "batch_id, name, series_id, source_import_id, status, pipeline_config_json, batch_config_json, hardware_profile, quality_preset, priority, explicit_order, pause_requested, cancel_requested, current_chapter_id, current_page_id, current_stage, memory_snapshot_ref, memory_snapshot_ids_json, created_unix_ms, updated_unix_ms, started_unix_ms, completed_unix_ms, last_error";

fn map_batch(row: &Row<'_>) -> ruhmanga_storage::rusqlite::Result<BatchRecord> {
    let cfg_raw: String = row.get(6)?;
    let config: BatchConfig = serde_json::from_str(&cfg_raw).unwrap_or_default();
    let snap_raw: String = row.get(17)?;
    let memory_snapshot_ids: Vec<String> = serde_json::from_str(&snap_raw).unwrap_or_default();
    Ok(BatchRecord {
        batch_id: BatchId::from_trusted_db(row.get::<_, String>(0)?),
        name: row.get(1)?,
        series_id: row.get(2)?,
        source_import_id: row.get(3)?,
        status: BatchStatus::parse(&row.get::<_, String>(4)?),
        pipeline_config_json: row.get(5)?,
        config,
        hardware_profile: row.get(7)?,
        quality_preset: row.get(8)?,
        priority: QueuePriority::from_rank(row.get::<_, i64>(9)?),
        explicit_order: row.get(10)?,
        pause_requested: row.get::<_, i64>(11)? != 0,
        cancel_requested: row.get::<_, i64>(12)? != 0,
        current_chapter_id: row.get(13)?,
        current_page_id: row.get(14)?,
        current_stage: row.get(15)?,
        memory_snapshot_ref: row.get(16)?,
        memory_snapshot_ids,
        created_unix_ms: row.get::<_, i64>(18)?.max(0) as u64,
        updated_unix_ms: row.get::<_, i64>(19)?.max(0) as u64,
        started_unix_ms: row.get::<_, Option<i64>>(20)?.map(|v| v.max(0) as u64),
        completed_unix_ms: row.get::<_, Option<i64>>(21)?.map(|v| v.max(0) as u64),
        last_error: row.get(22)?,
    })
}

const CHAPTER_COLS: &str = "batch_chapter_id, batch_id, chapter_id, chapter_label, group_label, grouping_source, grouping_ambiguous, chronological_order, explicit_order, priority, status, page_count, completed_pages, review_pages, failed_pages, cancelled_pages, paused, current_stage, started_unix_ms, completed_unix_ms, readiness, export_status, last_error";

fn map_chapter(row: &Row<'_>) -> ruhmanga_storage::rusqlite::Result<BatchChapterRecord> {
    Ok(BatchChapterRecord {
        batch_chapter_id: BatchChapterId::from_trusted_db(row.get::<_, String>(0)?),
        batch_id: BatchId::from_trusted_db(row.get::<_, String>(1)?),
        chapter_id: row.get(2)?,
        chapter_label: row.get(3)?,
        group_label: row.get(4)?,
        grouping_source: GroupingSource::parse(&row.get::<_, String>(5)?),
        grouping_ambiguous: row.get::<_, i64>(6)? != 0,
        chronological_order: row.get(7)?,
        explicit_order: row.get(8)?,
        priority: QueuePriority::from_rank(row.get::<_, i64>(9)?),
        status: ChapterStatus::parse(&row.get::<_, String>(10)?),
        page_count: row.get::<_, i64>(11)?.max(0) as usize,
        completed_pages: row.get::<_, i64>(12)?.max(0) as usize,
        review_pages: row.get::<_, i64>(13)?.max(0) as usize,
        failed_pages: row.get::<_, i64>(14)?.max(0) as usize,
        cancelled_pages: row.get::<_, i64>(15)?.max(0) as usize,
        paused: row.get::<_, i64>(16)? != 0,
        current_stage: row.get(17)?,
        started_unix_ms: row.get::<_, Option<i64>>(18)?.map(|v| v.max(0) as u64),
        completed_unix_ms: row.get::<_, Option<i64>>(19)?.map(|v| v.max(0) as u64),
        readiness: ChapterReadiness::parse(&row.get::<_, String>(20)?),
        export_status: row.get(21)?,
        last_error: row.get(22)?,
    })
}

const TASK_COLS: &str = "task_id, batch_id, batch_chapter_id, chapter_id, page_id, page_order, explicit_order, priority, source_kind, source_origin, source_staged_path, source_file_name, source_sha256, source_size_bytes, image_width, image_height, image_format, status, stage, claim_owner, claim_expires_unix_ms, cancel_requested, attempt_count, max_attempts, active_attempt_id, pipeline_job_id, retry_from_stage, last_checkpoint_ref, context_snapshot_id, output_path, output_sha256, output_revision, editor_document_id, editor_revision, review_required, review_acknowledged, review_reasons_json, last_error, last_error_code, elapsed_ms, processed_regions, stage_cache_hits, stage_executions, model_load_ms, model_load_count, created_unix_ms, updated_unix_ms, started_unix_ms, completed_unix_ms";

fn map_task(row: &Row<'_>) -> ruhmanga_storage::rusqlite::Result<PageTaskRecord> {
    let reasons_raw: String = row.get(36)?;
    let review_reasons: Vec<String> = serde_json::from_str(&reasons_raw).unwrap_or_default();
    Ok(PageTaskRecord {
        task_id: PageTaskId::from_trusted_db(row.get::<_, String>(0)?),
        batch_id: BatchId::from_trusted_db(row.get::<_, String>(1)?),
        batch_chapter_id: BatchChapterId::from_trusted_db(row.get::<_, String>(2)?),
        chapter_id: row.get(3)?,
        page_id: row.get(4)?,
        page_order: row.get(5)?,
        explicit_order: row.get(6)?,
        priority: QueuePriority::from_rank(row.get::<_, i64>(7)?),
        source_kind: row.get(8)?,
        source_origin: row.get(9)?,
        source_staged_path: row.get(10)?,
        source_file_name: row.get(11)?,
        source_sha256: row.get(12)?,
        source_size_bytes: row.get::<_, i64>(13)?.max(0) as u64,
        image_width: row.get::<_, i64>(14)?.max(0) as u32,
        image_height: row.get::<_, i64>(15)?.max(0) as u32,
        image_format: row.get(16)?,
        status: QueueStatus::parse(&row.get::<_, String>(17)?),
        stage: row.get(18)?,
        claim_owner: row.get(19)?,
        claim_expires_unix_ms: row.get::<_, Option<i64>>(20)?.map(|v| v.max(0) as u64),
        cancel_requested: row.get::<_, i64>(21)? != 0,
        attempt_count: row.get::<_, i64>(22)?.max(0) as u32,
        max_attempts: row.get::<_, i64>(23)?.max(1) as u32,
        active_attempt_id: row.get(24)?,
        pipeline_job_id: row.get(25)?,
        retry_from_stage: row.get(26)?,
        last_checkpoint_ref: row.get(27)?,
        context_snapshot_id: row.get(28)?,
        output_path: row.get(29)?,
        output_sha256: row.get(30)?,
        output_revision: row.get(31)?,
        editor_document_id: row.get(32)?,
        editor_revision: row.get(33)?,
        review_required: row.get::<_, i64>(34)? != 0,
        review_acknowledged: row.get::<_, i64>(35)? != 0,
        review_reasons,
        last_error: row.get(37)?,
        last_error_code: row.get(38)?,
        elapsed_ms: row.get(39)?,
        processed_regions: row.get::<_, i64>(40)?.max(0) as usize,
        stage_cache_hits: row.get::<_, i64>(41)?.max(0) as u32,
        stage_executions: row.get::<_, i64>(42)?.max(0) as u32,
        model_load_ms: row.get(43)?,
        model_load_count: row.get::<_, i64>(44)?.max(0) as u32,
        created_unix_ms: row.get::<_, i64>(45)?.max(0) as u64,
        updated_unix_ms: row.get::<_, i64>(46)?.max(0) as u64,
        started_unix_ms: row.get::<_, Option<i64>>(47)?.map(|v| v.max(0) as u64),
        completed_unix_ms: row.get::<_, Option<i64>>(48)?.map(|v| v.max(0) as u64),
    })
}

fn fetch_batch_conn(conn: &Connection, batch_id: &str) -> BatchResult<BatchRecord> {
    let sql = format!("SELECT {BATCH_COLS} FROM batch_jobs WHERE batch_id = ?1");
    conn.query_row(&sql, [batch_id], map_batch)
        .optional()
        .map_err(StorageError::from_rusqlite)?
        .ok_or_else(|| BatchError::not_found("batch", batch_id))
}

fn fetch_chapter_conn(
    conn: &Connection,
    batch_chapter_id: &str,
) -> BatchResult<BatchChapterRecord> {
    let sql = format!("SELECT {CHAPTER_COLS} FROM batch_chapters WHERE batch_chapter_id = ?1");
    conn.query_row(&sql, [batch_chapter_id], map_chapter)
        .optional()
        .map_err(StorageError::from_rusqlite)?
        .ok_or_else(|| BatchError::not_found("batch chapter", batch_chapter_id))
}

fn fetch_task_conn(conn: &Connection, task_id: &str) -> BatchResult<PageTaskRecord> {
    let sql = format!("SELECT {TASK_COLS} FROM batch_page_tasks WHERE task_id = ?1");
    conn.query_row(&sql, [task_id], map_task)
        .optional()
        .map_err(StorageError::from_rusqlite)?
        .ok_or_else(|| BatchError::not_found("page task", task_id))
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

/// Structured batch event input.
#[derive(Debug, Clone)]
pub struct NewBatchEvent {
    pub batch_id: Option<String>,
    pub chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub pipeline_job_id: Option<String>,
    pub attempt_id: Option<String>,
    pub event_kind: &'static str,
    pub message: String,
    pub payload_json: String,
}

/// Appends a batch event and prunes oldest progress events so telemetry stays bounded.
pub fn append_event(db: &StorageDatabase, event: &NewBatchEvent) -> BatchResult<i64> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<i64, BatchError, _>(|tx| {
        tx.execute(
            "INSERT INTO batch_events
             (batch_id, chapter_id, page_id, pipeline_job_id, task_attempt_id, event_kind,
              message, payload_json, timestamp_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                event.batch_id,
                event.chapter_id,
                event.page_id,
                event.pipeline_job_id,
                event.attempt_id,
                event.event_kind,
                event.message,
                event.payload_json,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        let seq = tx.last_insert_rowid();
        if let Some(ref bid) = event.batch_id {
            tx.execute(
                "DELETE FROM batch_events
                 WHERE batch_id = ?1 AND event_kind IN ('page_stage_changed', 'import_progress', 'batch_progress')
                   AND event_seq NOT IN (
                       SELECT event_seq FROM batch_events
                       WHERE batch_id = ?1 AND event_kind IN ('page_stage_changed', 'import_progress', 'batch_progress')
                       ORDER BY event_seq DESC LIMIT 250
                   )",
                [bid],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(seq)
    })
}

/// Lists persisted events for a batch in ascending sequence order.
pub fn list_events(
    db: &StorageDatabase,
    batch_id: &str,
    limit: usize,
) -> BatchResult<Vec<BatchEventRecord>> {
    let lim = limit.clamp(1, 2_000) as i64;
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT event_seq, batch_id, chapter_id, page_id, pipeline_job_id, task_attempt_id,
                        event_kind, message, payload_json, timestamp_unix_ms
                 FROM batch_events WHERE batch_id = ?1
                 ORDER BY event_seq DESC LIMIT ?2",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map(params![batch_id, lim], |row| {
                Ok(BatchEventRecord {
                    event_seq: row.get(0)?,
                    batch_id: row.get(1)?,
                    chapter_id: row.get(2)?,
                    page_id: row.get(3)?,
                    pipeline_job_id: row.get(4)?,
                    attempt_id: row.get(5)?,
                    event_kind: row.get(6)?,
                    message: row.get(7)?,
                    payload_json: row.get(8)?,
                    timestamp_unix_ms: row.get::<_, i64>(9)?.max(0) as u64,
                })
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        out.reverse();
        Ok(out)
    })
    .map_err(BatchError::from)
}

// ---------------------------------------------------------------------------
// Import & Export manifest persistence
// ---------------------------------------------------------------------------

pub fn save_import_manifest(db: &StorageDatabase, plan: &ImportPlan) -> BatchResult<()> {
    let plan_json = serde_json::to_string(plan).map_err(BatchError::serialization)?;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "INSERT INTO import_manifests
             (import_id, status, display_name, source_kind, source_root, series_id,
              plan_revision, plan_fingerprint, plan_json, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(import_id) DO UPDATE SET
              status = excluded.status,
              display_name = excluded.display_name,
              series_id = excluded.series_id,
              plan_revision = excluded.plan_revision,
              plan_fingerprint = excluded.plan_fingerprint,
              plan_json = excluded.plan_json,
              updated_unix_ms = excluded.updated_unix_ms",
            params![
                plan.plan_id.as_str(),
                plan.status.as_str(),
                plan.display_name,
                plan.source_kind.as_str(),
                plan.source_root,
                plan.series_id,
                plan.revision as i64,
                plan.fingerprint,
                plan_json,
                plan.created_unix_ms as i64,
                plan.updated_unix_ms as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
}

pub fn load_import_manifest(
    db: &StorageDatabase,
    plan_id: &ImportPlanId,
) -> BatchResult<(ImportPlan, Option<String>)> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT plan_json, result_batch_id FROM import_manifests WHERE import_id = ?1",
            [plan_id.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(BatchError::from)?
    .ok_or_else(|| BatchError::not_found("import plan", plan_id.as_str()))
    .and_then(|(raw, batch_id)| {
        let plan: ImportPlan = serde_json::from_str(&raw).map_err(BatchError::serialization)?;
        Ok((plan, batch_id))
    })
}

pub fn mark_import_manifest_committed(
    db: &StorageDatabase,
    plan_id: &ImportPlanId,
    batch_id: &BatchId,
    plan: &ImportPlan,
) -> BatchResult<()> {
    let now = now_unix_ms() as i64;
    let plan_json = serde_json::to_string(plan).map_err(BatchError::serialization)?;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "UPDATE import_manifests
             SET status = ?2, result_batch_id = ?3, plan_json = ?4, updated_unix_ms = ?5
             WHERE import_id = ?1",
            params![
                plan_id.as_str(),
                ImportStatus::Committed.as_str(),
                batch_id.as_str(),
                plan_json,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
}

pub fn mark_import_manifest_status(
    db: &StorageDatabase,
    plan_id: &ImportPlanId,
    status: ImportStatus,
    error: Option<&str>,
) -> BatchResult<()> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let affected = tx
            .execute(
                "UPDATE import_manifests SET status = ?2, error = ?3, updated_unix_ms = ?4 WHERE import_id = ?1",
                params![plan_id.as_str(), status.as_str(), error, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        if affected == 0 {
            return Err(BatchError::not_found("import plan", plan_id.as_str()));
        }
        Ok(())
    })
}

pub fn save_export_manifest(
    db: &StorageDatabase,
    manifest: &ExportManifest,
) -> BatchResult<ExportResultRecord> {
    let now = manifest.created_unix_ms as i64;
    let manifest_json = serde_json::to_string(manifest).map_err(BatchError::serialization)?;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "INSERT INTO export_manifests
             (export_id, batch_id, chapter_id, format, status, policy, output_path, manifest_path,
              archive_sha256, manifest_json, expected_pages, exported_pages, translated_pages,
              fallback_pages, publication_ready, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16)",
            params![
                manifest.export_id.as_str(),
                manifest.batch_id.as_str(),
                manifest.chapter_id,
                manifest.format.as_str(),
                manifest.status,
                manifest.policy.as_str(),
                manifest.output_path,
                manifest.manifest_path,
                manifest.archive_sha256,
                manifest_json,
                manifest.expected_pages as i64,
                manifest.exported_pages as i64,
                manifest.translated_pages as i64,
                manifest.original_fallback_pages as i64,
                i64::from(manifest.publication_ready),
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(ExportResultRecord {
        export_id: manifest.export_id.clone(),
        batch_id: manifest.batch_id.clone(),
        chapter_id: manifest.chapter_id.clone(),
        format: manifest.format,
        status: manifest.status.clone(),
        policy: manifest.policy,
        output_path: Some(manifest.output_path.clone()),
        manifest_path: Some(manifest.manifest_path.clone()),
        archive_sha256: manifest.archive_sha256.clone(),
        expected_pages: manifest.expected_pages,
        exported_pages: manifest.exported_pages,
        translated_pages: manifest.translated_pages,
        fallback_pages: manifest.original_fallback_pages,
        publication_ready: manifest.publication_ready,
        manifest: manifest.clone(),
        created_unix_ms: manifest.created_unix_ms,
    })
}

pub fn get_export_manifest(
    db: &StorageDatabase,
    export_id: &str,
) -> BatchResult<ExportResultRecord> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT manifest_json FROM export_manifests WHERE export_id = ?1",
            [export_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(BatchError::from)?
    .ok_or_else(|| BatchError::not_found("export", export_id))
    .and_then(|raw| {
        let manifest: ExportManifest =
            serde_json::from_str(&raw).map_err(BatchError::serialization)?;
        Ok(ExportResultRecord {
            export_id: manifest.export_id.clone(),
            batch_id: manifest.batch_id.clone(),
            chapter_id: manifest.chapter_id.clone(),
            format: manifest.format,
            status: manifest.status.clone(),
            policy: manifest.policy,
            output_path: Some(manifest.output_path.clone()),
            manifest_path: Some(manifest.manifest_path.clone()),
            archive_sha256: manifest.archive_sha256.clone(),
            expected_pages: manifest.expected_pages,
            exported_pages: manifest.exported_pages,
            translated_pages: manifest.translated_pages,
            fallback_pages: manifest.original_fallback_pages,
            publication_ready: manifest.publication_ready,
            manifest: manifest.clone(),
            created_unix_ms: manifest.created_unix_ms,
        })
    })
}

pub fn list_export_manifests(
    db: &StorageDatabase,
    batch_id: Option<&str>,
    chapter_id: Option<&str>,
) -> BatchResult<Vec<ExportResultRecord>> {
    db.with_conn(|conn| {
        let mut out = Vec::new();
        let (sql, param): (&str, Option<&str>) = match (batch_id, chapter_id) {
            (Some(b), _) => (
                "SELECT manifest_json FROM export_manifests WHERE batch_id = ?1 ORDER BY created_unix_ms DESC",
                Some(b),
            ),
            (None, Some(c)) => (
                "SELECT manifest_json FROM export_manifests WHERE chapter_id = ?1 ORDER BY created_unix_ms DESC",
                Some(c),
            ),
            (None, None) => (
                "SELECT manifest_json FROM export_manifests ORDER BY created_unix_ms DESC LIMIT 200",
                None,
            ),
        };
        let mut stmt = conn.prepare(sql).map_err(StorageError::from_rusqlite)?;
        let rows: Vec<String> = match param {
            Some(p) => stmt
                .query_map([p], |r| r.get::<_, String>(0))
                .map_err(StorageError::from_rusqlite)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(StorageError::from_rusqlite)?,
            None => stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(StorageError::from_rusqlite)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(StorageError::from_rusqlite)?,
        };
        for raw in rows {
            if let Ok(manifest) = serde_json::from_str::<ExportManifest>(&raw) {
                out.push(ExportResultRecord {
                    export_id: manifest.export_id.clone(),
                    batch_id: manifest.batch_id.clone(),
                    chapter_id: manifest.chapter_id.clone(),
                    format: ExportFormat::parse(manifest.format.as_str()),
                    status: manifest.status.clone(),
                    policy: match manifest.policy.as_str() {
                        "failed_pages_as_original" => ExportPolicy::FailedPagesAsOriginal,
                        "successful_pages_only" => ExportPolicy::SuccessfulPagesOnly,
                        _ => ExportPolicy::OnlyEligible,
                    },
                    output_path: Some(manifest.output_path.clone()),
                    manifest_path: Some(manifest.manifest_path.clone()),
                    archive_sha256: manifest.archive_sha256.clone(),
                    expected_pages: manifest.expected_pages,
                    exported_pages: manifest.exported_pages,
                    translated_pages: manifest.translated_pages,
                    fallback_pages: manifest.original_fallback_pages,
                    publication_ready: manifest.publication_ready,
                    manifest: manifest.clone(),
                    created_unix_ms: manifest.created_unix_ms,
                });
            }
        }
        Ok(out)
    })
    .map_err(BatchError::from)
}

// ---------------------------------------------------------------------------
// Batch CRUD / creation
// ---------------------------------------------------------------------------

/// Inserts a complete new batch + chapters + page tasks atomically.
pub fn insert_new_batch(db: &StorageDatabase, spec: &NewBatchSpec) -> BatchResult<BatchRecord> {
    let now = now_unix_ms() as i64;
    let cfg_json = serde_json::to_string(&spec.config).map_err(BatchError::serialization)?;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let next_order: i64 = if spec.explicit_order > 0 {
            spec.explicit_order
        } else {
            tx.query_row(
                "SELECT COALESCE(MAX(explicit_order), 0) + 1 FROM batch_jobs",
                [],
                |r| r.get(0),
            )
            .map_err(StorageError::from_rusqlite)?
        };
        tx.execute(
            "INSERT INTO batch_jobs
             (batch_id, name, series_id, source_import_id, status, pipeline_config_json,
              batch_config_json, hardware_profile, quality_preset, context_policy_json,
              priority, explicit_order, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                spec.batch_id.as_str(),
                spec.name,
                spec.series_id,
                spec.source_import_id,
                spec.status.as_str(),
                spec.pipeline_config_json,
                cfg_json,
                spec.hardware_profile,
                spec.quality_preset,
                spec.context_policy_json,
                spec.priority.rank(),
                next_order,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        for ch in &spec.chapters {
            tx.execute(
                "INSERT INTO batch_chapters
                 (batch_chapter_id, batch_id, chapter_id, chapter_label, group_label, grouping_source,
                  grouping_ambiguous, chronological_order, explicit_order, priority, status, page_count,
                  readiness, export_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'queued', ?11, 'incomplete', 'not_exported')",
                params![
                    ch.batch_chapter_id.as_str(),
                    spec.batch_id.as_str(),
                    ch.chapter_id,
                    ch.chapter_label,
                    ch.group_label,
                    ch.grouping_source.as_str(),
                    i64::from(ch.grouping_ambiguous),
                    ch.chronological_order,
                    ch.explicit_order,
                    ch.priority.rank(),
                    ch.pages.len() as i64,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;

            for page in &ch.pages {
                tx.execute(
                    "INSERT INTO batch_page_tasks
                     (task_id, batch_id, batch_chapter_id, chapter_id, page_id, page_order,
                      explicit_order, priority, source_kind, source_origin, source_staged_path,
                      source_file_name, source_sha256, source_size_bytes, image_width,
                      image_height, image_format, status, max_attempts, created_unix_ms, updated_unix_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 'queued', ?18, ?19, ?19)",
                    params![
                        page.task_id.as_str(),
                        spec.batch_id.as_str(),
                        ch.batch_chapter_id.as_str(),
                        ch.chapter_id,
                        page.page_id,
                        page.page_order,
                        page.explicit_order,
                        page.priority.rank(),
                        page.source_kind,
                        page.source_origin,
                        page.source_staged_path,
                        page.source_file_name,
                        page.source_sha256,
                        page.source_size_bytes as i64,
                        i64::from(page.image_width),
                        i64::from(page.image_height),
                        page.image_format,
                        i64::from(page.max_attempts.max(1)),
                        now,
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
        }
        Ok(())
    })?;
    get_batch(db, spec.batch_id.as_str())
}

pub fn get_batch(db: &StorageDatabase, batch_id: &str) -> BatchResult<BatchRecord> {
    db.with_conn(|conn| {
        let sql = format!("SELECT {BATCH_COLS} FROM batch_jobs WHERE batch_id = ?1");
        conn.query_row(&sql, [batch_id], map_batch)
            .optional()
            .map_err(StorageError::from_rusqlite)
    })
    .map_err(BatchError::from)?
    .ok_or_else(|| BatchError::not_found("batch", batch_id))
}

pub fn list_batches(db: &StorageDatabase, limit: usize) -> BatchResult<Vec<BatchRecord>> {
    let lim = limit.clamp(1, 500) as i64;
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {BATCH_COLS} FROM batch_jobs ORDER BY priority DESC, explicit_order ASC, created_unix_ms DESC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([lim], map_batch)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(BatchError::from)
}

pub fn list_batch_chapters(
    db: &StorageDatabase,
    batch_id: &str,
) -> BatchResult<Vec<BatchChapterRecord>> {
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {CHAPTER_COLS} FROM batch_chapters WHERE batch_id = ?1
             ORDER BY priority DESC, explicit_order ASC, chronological_order ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([batch_id], map_chapter)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(BatchError::from)
}

pub fn get_batch_chapter(
    db: &StorageDatabase,
    batch_chapter_id: &str,
) -> BatchResult<BatchChapterRecord> {
    db.with_conn(|conn| {
        let sql = format!("SELECT {CHAPTER_COLS} FROM batch_chapters WHERE batch_chapter_id = ?1");
        conn.query_row(&sql, [batch_chapter_id], map_chapter)
            .optional()
            .map_err(StorageError::from_rusqlite)
    })
    .map_err(BatchError::from)?
    .ok_or_else(|| BatchError::not_found("batch chapter", batch_chapter_id))
}

pub fn find_batch_chapter_by_canonical_id(
    db: &StorageDatabase,
    chapter_id: &str,
) -> BatchResult<BatchChapterRecord> {
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {CHAPTER_COLS} FROM batch_chapters WHERE chapter_id = ?1 OR batch_chapter_id = ?1
             ORDER BY batch_chapter_id DESC LIMIT 1"
        );
        conn.query_row(&sql, [chapter_id], map_chapter)
            .optional()
            .map_err(StorageError::from_rusqlite)
    })
    .map_err(BatchError::from)?
    .ok_or_else(|| BatchError::not_found("chapter", chapter_id))
}

pub fn list_chapter_pages(
    db: &StorageDatabase,
    batch_chapter_id: &str,
) -> BatchResult<Vec<PageTaskRecord>> {
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {TASK_COLS} FROM batch_page_tasks WHERE batch_chapter_id = ?1
             ORDER BY page_order ASC, explicit_order ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([batch_chapter_id], map_task)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(BatchError::from)
}

pub fn list_batch_pages(db: &StorageDatabase, batch_id: &str) -> BatchResult<Vec<PageTaskRecord>> {
    db.with_conn(|conn| {
        let sql = format!(
            "SELECT {TASK_COLS} FROM batch_page_tasks WHERE batch_id = ?1
             ORDER BY explicit_order ASC, page_order ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([batch_id], map_task)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(BatchError::from)
}

pub fn get_page_task(db: &StorageDatabase, task_id: &str) -> BatchResult<PageTaskRecord> {
    db.with_conn(|conn| {
        let sql = format!("SELECT {TASK_COLS} FROM batch_page_tasks WHERE task_id = ?1");
        conn.query_row(&sql, [task_id], map_task)
            .optional()
            .map_err(StorageError::from_rusqlite)
    })
    .map_err(BatchError::from)?
    .ok_or_else(|| BatchError::not_found("page task", task_id))
}

pub fn list_task_attempts(
    db: &StorageDatabase,
    task_id: &str,
) -> BatchResult<Vec<TaskAttemptRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT attempt_id, task_id, attempt_number, claim_owner, status, pipeline_job_id,
                        started_unix_ms, completed_unix_ms, error_code, error_message
                 FROM batch_task_attempts WHERE task_id = ?1 ORDER BY attempt_number ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([task_id], |r| {
                Ok(TaskAttemptRecord {
                    attempt_id: r.get(0)?,
                    task_id: PageTaskId::from_trusted_db(r.get::<_, String>(1)?),
                    attempt_number: r.get::<_, i64>(2)?.max(0) as u32,
                    claim_owner: r.get(3)?,
                    status: r.get(4)?,
                    pipeline_job_id: r.get(5)?,
                    started_unix_ms: r.get::<_, i64>(6)?.max(0) as u64,
                    completed_unix_ms: r.get::<_, Option<i64>>(7)?.map(|v| v.max(0) as u64),
                    error_code: r.get(8)?,
                    error_message: r.get(9)?,
                })
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(BatchError::from)
}

// ---------------------------------------------------------------------------
// State transitions, priority, reordering, pause/cancel/retry
// ---------------------------------------------------------------------------

pub fn transition_batch_status(
    db: &StorageDatabase,
    batch_id: &str,
    next: BatchStatus,
    last_error: Option<&str>,
) -> BatchResult<BatchRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let current = fetch_batch_conn(tx, batch_id)?;
        let verified = current.status.transition(next, batch_id)?;
        let started = if verified == BatchStatus::Running && current.started_unix_ms.is_none() {
            Some(now)
        } else {
            current.started_unix_ms.map(|v| v as i64)
        };
        let completed = if verified.is_terminal() {
            Some(now)
        } else {
            None
        };
        let pause_req = match verified {
            BatchStatus::PauseRequested => 1,
            BatchStatus::Running | BatchStatus::Queued | BatchStatus::Ready => 0,
            _ => i64::from(current.pause_requested),
        };
        let cancel_req = match verified {
            BatchStatus::CancelRequested => 1,
            BatchStatus::Running | BatchStatus::Queued | BatchStatus::Ready => 0,
            _ => i64::from(current.cancel_requested),
        };
        tx.execute(
            "UPDATE batch_jobs
             SET status = ?2, pause_requested = ?3, cancel_requested = ?4,
                 started_unix_ms = ?5, completed_unix_ms = ?6,
                 last_error = COALESCE(?7, last_error), updated_unix_ms = ?8
             WHERE batch_id = ?1",
            params![
                batch_id,
                verified.as_str(),
                pause_req,
                cancel_req,
                started,
                completed,
                last_error,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    get_batch(db, batch_id)
}

pub fn set_batch_memory_snapshot(
    db: &StorageDatabase,
    batch_id: &str,
    snapshot_db_path: &str,
    policy: &str,
    series_memory_revision: Option<i64>,
    glossary_revision: Option<i64>,
) -> BatchResult<BatchContextSnapshotRecord> {
    let now = now_unix_ms();
    let rec_id = generate_entity_id("bcs");
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "UPDATE batch_jobs SET memory_snapshot_ref = ?2, updated_unix_ms = ?3 WHERE batch_id = ?1",
            params![batch_id, snapshot_db_path, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "INSERT INTO batch_context_snapshots
             (id, batch_id, policy, memory_snapshot_db, series_memory_revision, glossary_revision,
              frozen, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
            params![
                rec_id,
                batch_id,
                policy,
                snapshot_db_path,
                series_memory_revision,
                glossary_revision,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(BatchContextSnapshotRecord {
        id: rec_id,
        batch_id: BatchId::from_trusted_db(batch_id),
        chapter_id: None,
        task_id: None,
        page_id: None,
        policy: policy.to_owned(),
        memory_snapshot_db: Some(snapshot_db_path.to_owned()),
        series_memory_revision,
        glossary_revision,
        context_snapshot_id: None,
        dependency_fingerprint: None,
        frozen: true,
        created_unix_ms: now,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn record_page_context_snapshot(
    db: &StorageDatabase,
    batch_id: &str,
    chapter_id: Option<&str>,
    task_id: &str,
    page_id: Option<&str>,
    policy: &str,
    context_snapshot_id: &str,
    dependency_fingerprint: Option<&str>,
) -> BatchResult<()> {
    let now = now_unix_ms() as i64;
    let rec_id = generate_entity_id("bcs");
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "INSERT INTO batch_context_snapshots
             (id, batch_id, chapter_id, task_id, page_id, policy, context_snapshot_id,
              dependency_fingerprint, frozen, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
            params![
                rec_id,
                batch_id,
                chapter_id,
                task_id,
                page_id,
                policy,
                context_snapshot_id,
                dependency_fingerprint,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        let existing_raw: String = tx
            .query_row(
                "SELECT memory_snapshot_ids_json FROM batch_jobs WHERE batch_id = ?1",
                [batch_id],
                |r| r.get(0),
            )
            .map_err(StorageError::from_rusqlite)?;
        let mut ids: Vec<String> = serde_json::from_str(&existing_raw).unwrap_or_default();
        if !ids.iter().any(|s| s == context_snapshot_id) {
            ids.push(context_snapshot_id.to_owned());
        }
        let next_raw = serde_json::to_string(&ids).map_err(BatchError::serialization)?;
        tx.execute(
            "UPDATE batch_jobs SET memory_snapshot_ids_json = ?2, updated_unix_ms = ?3 WHERE batch_id = ?1",
            params![batch_id, next_raw, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
}

pub fn update_batch_config(
    db: &StorageDatabase,
    batch_id: &str,
    config: &BatchConfig,
) -> BatchResult<BatchRecord> {
    config.validate()?;
    let now = now_unix_ms() as i64;
    let cfg_json = serde_json::to_string(config).map_err(BatchError::serialization)?;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let affected = tx
            .execute(
                "UPDATE batch_jobs
                 SET batch_config_json = ?2, hardware_profile = ?3, quality_preset = ?4, updated_unix_ms = ?5
                 WHERE batch_id = ?1",
                params![
                    batch_id,
                    cfg_json,
                    format!("{:?}", config.hardware_profile).to_lowercase(),
                    format!("{:?}", config.preset).to_lowercase(),
                    now,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        if affected == 0 {
            return Err(BatchError::not_found("batch", batch_id));
        }
        Ok(())
    })?;
    get_batch(db, batch_id)
}

pub fn update_chapter_priority(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    priority: QueuePriority,
) -> BatchResult<BatchChapterRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let ch = fetch_chapter_conn(tx, batch_chapter_id)?;
        tx.execute(
            "UPDATE batch_chapters SET priority = ?2 WHERE batch_chapter_id = ?1",
            params![batch_chapter_id, priority.rank()],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_page_tasks SET priority = ?2, updated_unix_ms = ?3
             WHERE batch_chapter_id = ?1 AND status IN ('queued', 'paused', 'interrupted')",
            params![batch_chapter_id, priority.rank(), now],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_jobs SET updated_unix_ms = ?2 WHERE batch_id = ?1",
            params![ch.batch_id.as_str(), now],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    get_batch_chapter(db, batch_chapter_id)
}

pub fn reorder_batch_chapter(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    action: QueueReorderAction,
) -> BatchResult<Vec<BatchChapterRecord>> {
    let ch = get_batch_chapter(db, batch_chapter_id)?;
    let batch_id = ch.batch_id.as_str().to_owned();
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let mut stmt = tx
            .prepare(
                "SELECT batch_chapter_id FROM batch_chapters WHERE batch_id = ?1 ORDER BY explicit_order ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mut ids: Vec<String> = stmt
            .query_map([&batch_id], |r| r.get::<_, String>(0))
            .map_err(StorageError::from_rusqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from_rusqlite)?;
        drop(stmt);

        let Some(pos) = ids.iter().position(|id| id == batch_chapter_id) else {
            return Err(BatchError::not_found("batch chapter", batch_chapter_id));
        };
        let len = ids.len();
        match action {
            QueueReorderAction::MoveUp if pos > 0 => ids.swap(pos, pos - 1),
            QueueReorderAction::MoveDown if pos + 1 < len => ids.swap(pos, pos + 1),
            QueueReorderAction::MoveToTop if pos > 0 => {
                let item = ids.remove(pos);
                ids.insert(0, item);
            }
            QueueReorderAction::MoveToBottom if pos + 1 < len => {
                let item = ids.remove(pos);
                ids.push(item);
            }
            _ => {}
        }
        // Two-pass shift avoids UNIQUE(batch_id, explicit_order) collisions during reorder.
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE batch_chapters SET explicit_order = ?2 WHERE batch_chapter_id = ?1",
                params![id, -((i as i64) + 1)],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        for (i, id) in ids.iter().enumerate() {
            let ord = (i as i64) + 1;
            tx.execute(
                "UPDATE batch_chapters SET explicit_order = ?2 WHERE batch_chapter_id = ?1",
                params![id, ord],
            )
            .map_err(StorageError::from_rusqlite)?;
            tx.execute(
                "UPDATE batch_page_tasks SET explicit_order = (?2 * 100000) + page_order WHERE batch_chapter_id = ?1",
                params![id, ord],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(())
    })?;
    list_batch_chapters(db, &batch_id)
}

pub fn set_chapter_paused(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    paused: bool,
) -> BatchResult<BatchChapterRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let ch = fetch_chapter_conn(tx, batch_chapter_id)?;
        tx.execute(
            "UPDATE batch_chapters SET paused = ?2, status = CASE
                 WHEN ?2 = 1 AND status IN ('pending', 'queued', 'running') THEN 'paused'
                 WHEN ?2 = 0 AND status = 'paused' THEN 'queued'
                 ELSE status END
             WHERE batch_chapter_id = ?1",
            params![batch_chapter_id, i64::from(paused)],
        )
        .map_err(StorageError::from_rusqlite)?;
        if paused {
            tx.execute(
                "UPDATE batch_page_tasks SET status = 'paused', updated_unix_ms = ?2
                 WHERE batch_chapter_id = ?1 AND status = 'queued'",
                params![batch_chapter_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        } else {
            tx.execute(
                "UPDATE batch_page_tasks SET status = 'queued', updated_unix_ms = ?2
                 WHERE batch_chapter_id = ?1 AND status IN ('paused', 'interrupted')",
                params![batch_chapter_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        recompute_chapter_tx(tx, batch_chapter_id)?;
        recompute_batch_tx(tx, ch.batch_id.as_str())?;
        Ok(())
    })?;
    get_batch_chapter(db, batch_chapter_id)
}

pub fn cancel_chapter_tasks(
    db: &StorageDatabase,
    batch_chapter_id: &str,
) -> BatchResult<BatchChapterRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let ch = fetch_chapter_conn(tx, batch_chapter_id)?;
        tx.execute(
            "UPDATE batch_page_tasks
             SET status = CASE WHEN status IN ('queued', 'paused', 'interrupted') THEN 'cancelled' ELSE status END,
                 cancel_requested = CASE WHEN status = 'running' THEN 1 ELSE cancel_requested END,
                 updated_unix_ms = ?2
             WHERE batch_chapter_id = ?1 AND status NOT IN ('completed', 'completed_with_review')",
            params![batch_chapter_id, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        recompute_chapter_tx(tx, batch_chapter_id)?;
        recompute_batch_tx(tx, ch.batch_id.as_str())?;
        Ok(())
    })?;
    get_batch_chapter(db, batch_chapter_id)
}

pub fn cancel_page_task(db: &StorageDatabase, task_id: &str) -> BatchResult<PageTaskRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let task = fetch_task_conn(tx, task_id)?;
        if task.status.is_success() {
            return Err(BatchError::InvalidStateTransition {
                entity: "page_task".to_owned(),
                id: task_id.to_owned(),
                from: task.status.as_str().to_owned(),
                to: "cancelled".to_owned(),
            });
        }
        if task.status == QueueStatus::Running {
            tx.execute(
                "UPDATE batch_page_tasks SET cancel_requested = 1, updated_unix_ms = ?2 WHERE task_id = ?1",
                params![task_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        } else {
            tx.execute(
                "UPDATE batch_page_tasks SET status = 'cancelled', cancel_requested = 1, claim_owner = NULL, claim_token = NULL, updated_unix_ms = ?2 WHERE task_id = ?1",
                params![task_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        recompute_chapter_tx(tx, task.batch_chapter_id.as_str())?;
        recompute_batch_tx(tx, task.batch_id.as_str())?;
        Ok(())
    })?;
    get_page_task(db, task_id)
}

pub fn retry_page_task(
    db: &StorageDatabase,
    task_id: &str,
    from_stage: Option<&str>,
    allow_overwrite_manual_edits: bool,
) -> BatchResult<PageTaskRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let task = fetch_task_conn(tx, task_id)?;
        if task.status == QueueStatus::Running {
            return Err(BatchError::InvalidStateTransition {
                entity: "page_task".to_owned(),
                id: task_id.to_owned(),
                from: "running".to_owned(),
                to: "queued".to_owned(),
            });
        }
        if task.editor_revision.unwrap_or(0) > 1 && !allow_overwrite_manual_edits {
            return Err(BatchError::ManualEditConflict {
                page_id: task.page_id.unwrap_or_else(|| task.task_id.as_str().to_owned()),
            });
        }
        tx.execute(
            "UPDATE batch_page_tasks
             SET status = 'queued', cancel_requested = 0, claim_owner = NULL, claim_token = NULL,
                 claim_expires_unix_ms = NULL, retry_from_stage = ?2, last_error = NULL,
                 last_error_code = NULL, updated_unix_ms = ?3
             WHERE task_id = ?1",
            params![task_id, from_stage, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_chapters SET paused = 0 WHERE batch_chapter_id = ?1",
            [task.batch_chapter_id.as_str()],
        )
        .map_err(StorageError::from_rusqlite)?;
        recompute_chapter_tx(tx, task.batch_chapter_id.as_str())?;
        tx.execute(
            "UPDATE batch_jobs SET status = 'queued', pause_requested = 0, cancel_requested = 0, updated_unix_ms = ?2 WHERE batch_id = ?1",
            params![task.batch_id.as_str(), now],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    get_page_task(db, task_id)
}

pub fn retry_chapter_tasks(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    failed_only: bool,
    allow_overwrite_manual_edits: bool,
) -> BatchResult<usize> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<usize, BatchError, _>(|tx| {
        let ch = fetch_chapter_conn(tx, batch_chapter_id)?;
        let pages = list_chapter_pages_tx(tx, batch_chapter_id)?;
        let mut count = 0usize;
        for task in pages {
            if task.status == QueueStatus::Running {
                continue;
            }
            if failed_only
                && !matches!(
                    task.status,
                    QueueStatus::Failed
                        | QueueStatus::Interrupted
                        | QueueStatus::Cancelled
                        | QueueStatus::Blocked
                )
            {
                continue;
            }
            if !failed_only && task.editor_revision.unwrap_or(0) > 1 && !allow_overwrite_manual_edits
            {
                continue;
            }
            tx.execute(
                "UPDATE batch_page_tasks
                 SET status = 'queued', cancel_requested = 0, claim_owner = NULL, claim_token = NULL,
                     claim_expires_unix_ms = NULL, last_error = NULL, last_error_code = NULL, updated_unix_ms = ?2
                 WHERE task_id = ?1",
                params![task.task_id.as_str(), now],
            )
            .map_err(StorageError::from_rusqlite)?;
            count += 1;
        }
        tx.execute(
            "UPDATE batch_chapters SET paused = 0 WHERE batch_chapter_id = ?1",
            [batch_chapter_id],
        )
        .map_err(StorageError::from_rusqlite)?;
        recompute_chapter_tx(tx, batch_chapter_id)?;
        if count > 0 {
            tx.execute(
                "UPDATE batch_jobs SET status = 'queued', pause_requested = 0, cancel_requested = 0, updated_unix_ms = ?2 WHERE batch_id = ?1",
                params![ch.batch_id.as_str(), now],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(count)
    })
}

pub fn retry_failed_batch_tasks(db: &StorageDatabase, batch_id: &str) -> BatchResult<usize> {
    let chapters = list_batch_chapters(db, batch_id)?;
    let mut total = 0usize;
    for ch in chapters {
        total += retry_chapter_tasks(db, ch.batch_chapter_id.as_str(), true, false)?;
    }
    Ok(total)
}

// ---------------------------------------------------------------------------
// Transactional task claiming & crash recovery
// ---------------------------------------------------------------------------

/// Atomically claims the next eligible page task inside a single `BEGIN IMMEDIATE` transaction.
///
/// Guarantees:
/// - Never claims a page currently held by another scheduler (`status = 'running'`).
/// - Skips paused chapters, cancelled batches, and pages locked by active interactive editing.
/// - Respects `ContextDependencyPolicy::WaitForRequiredContext` by preventing a higher-priority
///   later chapter from running before earlier same-series chapters complete.
pub fn claim_next_eligible_task(
    db: &StorageDatabase,
    batch_id: &str,
    claim_owner: &str,
    lease_ttl_ms: u64,
    locked_for_editing_task_ids: &HashSet<String>,
) -> BatchResult<Option<ClaimedPageTask>> {
    let now = now_unix_ms();
    let expires = now.saturating_add(lease_ttl_ms.max(5_000));
    db.with_transaction_generic::<Option<ClaimedPageTask>, BatchError, _>(|tx| {
        let batch = fetch_batch_conn(tx, batch_id)?;
        if batch.pause_requested || batch.cancel_requested {
            return Ok(None);
        }
        if !matches!(
            batch.status,
            BatchStatus::Running | BatchStatus::Queued | BatchStatus::Ready
        ) {
            return Ok(None);
        }

        let chapters = list_batch_chapters_tx(tx, batch_id)?;
        let dep_policy = batch.config.context.dependency_policy;
        let has_series = batch.series_id.is_some();

        // Determine highest chronological_order among incomplete earlier chapters for WaitForRequiredContext.
        let min_incomplete_chrono: Option<i64> = chapters
            .iter()
            .filter(|c| !matches!(c.status, ChapterStatus::Completed | ChapterStatus::CompletedWithReview))
            .map(|c| c.chronological_order)
            .min();

        for ch in &chapters {
            if ch.paused {
                continue;
            }
            if matches!(
                ch.status,
                ChapterStatus::Completed
                    | ChapterStatus::CompletedWithReview
                    | ChapterStatus::Cancelled
                    | ChapterStatus::Blocked
            ) {
                continue;
            }
            let is_promoted_ahead = has_series
                && min_incomplete_chrono.is_some_and(|min_ord| ch.chronological_order > min_ord);
            if is_promoted_ahead && dep_policy == ContextDependencyPolicy::WaitForRequiredContext {
                continue;
            }

            let pages = list_chapter_pages_tx(tx, ch.batch_chapter_id.as_str())?;
            for page in pages {
                if page.status != QueueStatus::Queued || page.cancel_requested {
                    continue;
                }
                if locked_for_editing_task_ids.contains(page.task_id.as_str()) {
                    continue;
                }

                let token = generate_entity_id("claim");
                let attempt_id = generate_entity_id("att");
                let next_attempt = page.attempt_count.saturating_add(1);

                // Conditional UPDATE guarantees zero duplicate active claims even under concurrency.
                let updated = tx
                    .execute(
                        "UPDATE batch_page_tasks
                         SET status = 'running', claim_owner = ?2, claim_token = ?3,
                             claim_expires_unix_ms = ?4, attempt_count = ?5, active_attempt_id = ?6,
                             started_unix_ms = COALESCE(started_unix_ms, ?7), updated_unix_ms = ?7
                         WHERE task_id = ?1 AND status = 'queued' AND claim_owner IS NULL",
                        params![
                            page.task_id.as_str(),
                            claim_owner,
                            token,
                            expires as i64,
                            i64::from(next_attempt),
                            attempt_id,
                            now as i64,
                        ],
                    )
                    .map_err(StorageError::from_rusqlite)?;
                if updated == 0 {
                    continue;
                }

                tx.execute(
                    "INSERT INTO batch_task_attempts
                     (attempt_id, task_id, attempt_number, claim_owner, status, pipeline_job_id, started_unix_ms)
                     VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6)",
                    params![
                        attempt_id,
                        page.task_id.as_str(),
                        i64::from(next_attempt),
                        claim_owner,
                        page.pipeline_job_id,
                        now as i64,
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;

                tx.execute(
                    "UPDATE batch_chapters
                     SET status = 'running', started_unix_ms = COALESCE(started_unix_ms, ?2)
                     WHERE batch_chapter_id = ?1",
                    params![ch.batch_chapter_id.as_str(), now as i64],
                )
                .map_err(StorageError::from_rusqlite)?;

                tx.execute(
                    "UPDATE batch_jobs
                     SET status = 'running', current_chapter_id = ?2, current_page_id = ?3,
                         started_unix_ms = COALESCE(started_unix_ms, ?4), updated_unix_ms = ?4
                     WHERE batch_id = ?1",
                    params![
                        batch_id,
                        ch.chapter_id.as_deref().unwrap_or(ch.batch_chapter_id.as_str()),
                        page.page_id.as_deref().unwrap_or(page.task_id.as_str()),
                        now as i64,
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;

                let claimed_task = fetch_task_conn(tx, page.task_id.as_str())?;
                let claimed_ch = fetch_chapter_conn(tx, ch.batch_chapter_id.as_str())?;
                let attempt = TaskAttemptRecord {
                    attempt_id,
                    task_id: claimed_task.task_id.clone(),
                    attempt_number: next_attempt,
                    claim_owner: claim_owner.to_owned(),
                    status: "running".to_owned(),
                    pipeline_job_id: claimed_task.pipeline_job_id.clone(),
                    started_unix_ms: now,
                    completed_unix_ms: None,
                    error_code: None,
                    error_message: None,
                };
                return Ok(Some(ClaimedPageTask {
                    task: claimed_task,
                    chapter: claimed_ch,
                    claim_owner: claim_owner.to_owned(),
                    claim_token: token,
                    attempt,
                    reduced_context: is_promoted_ahead
                        && dep_policy == ContextDependencyPolicy::ReducedContext,
                }));
            }
        }
        Ok(None)
    })
}

/// Validates active claim token and updates live stage progress.
pub fn update_claimed_stage(
    db: &StorageDatabase,
    task_id: &str,
    claim_token: &str,
    stage: &str,
    pipeline_job_id: Option<&str>,
) -> BatchResult<()> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let updated = tx
            .execute(
                "UPDATE batch_page_tasks
                 SET stage = ?3, pipeline_job_id = COALESCE(?4, pipeline_job_id), updated_unix_ms = ?5
                 WHERE task_id = ?1 AND claim_token = ?2 AND status = 'running'",
                params![task_id, claim_token, stage, pipeline_job_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        if updated == 0 {
            return Err(BatchError::StaleClaim {
                task_id: task_id.to_owned(),
            });
        }
        let task = fetch_task_conn(tx, task_id)?;
        tx.execute(
            "UPDATE batch_chapters SET current_stage = ?2 WHERE batch_chapter_id = ?1",
            params![task.batch_chapter_id.as_str(), stage],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_jobs SET current_stage = ?2, updated_unix_ms = ?3 WHERE batch_id = ?1",
            params![task.batch_id.as_str(), stage, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
}

/// Completes a claimed page task ONLY if `claim_token` matches the live active claim (rejects stale worker responses!).
pub fn complete_claimed_task(
    db: &StorageDatabase,
    task_id: &str,
    claim_token: &str,
    attempt_id: &str,
    outcome: &CompletePageOutcome,
) -> BatchResult<PageTaskRecord> {
    let now = now_unix_ms() as i64;
    let reasons_json =
        serde_json::to_string(&outcome.review_reasons).map_err(BatchError::serialization)?;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let updated = tx
            .execute(
                "UPDATE batch_page_tasks
                 SET status = ?3, stage = 'finalize', claim_owner = NULL, claim_token = NULL,
                     claim_expires_unix_ms = NULL, retry_from_stage = NULL,
                     pipeline_job_id = COALESCE(?4, pipeline_job_id),
                     last_checkpoint_ref = COALESCE(?5, last_checkpoint_ref),
                     context_snapshot_id = COALESCE(?6, context_snapshot_id),
                     output_path = ?7, output_sha256 = ?8, output_revision = ?9,
                     review_required = ?10, review_reasons_json = ?11,
                     last_error = NULL, last_error_code = NULL,
                     elapsed_ms = ?12, processed_regions = ?13,
                     stage_cache_hits = ?14, stage_executions = ?15,
                     model_load_ms = ?16, model_load_count = ?17,
                     completed_unix_ms = ?18, updated_unix_ms = ?18
                 WHERE task_id = ?1 AND claim_token = ?2 AND status = 'running'",
                params![
                    task_id,
                    claim_token,
                    outcome.status.as_str(),
                    outcome.pipeline_job_id,
                    outcome.last_checkpoint_ref,
                    outcome.context_snapshot_id,
                    outcome.output_path,
                    outcome.output_sha256,
                    outcome.output_revision,
                    i64::from(outcome.review_required),
                    reasons_json,
                    outcome.elapsed_ms,
                    outcome.processed_regions as i64,
                    i64::from(outcome.stage_cache_hits),
                    i64::from(outcome.stage_executions),
                    outcome.model_load_ms,
                    i64::from(outcome.model_load_count),
                    now,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        if updated == 0 {
            return Err(BatchError::StaleClaim {
                task_id: task_id.to_owned(),
            });
        }
        tx.execute(
            "UPDATE batch_task_attempts
             SET status = ?2, pipeline_job_id = COALESCE(?3, pipeline_job_id),
                 stages_json = ?4, completed_unix_ms = ?5
             WHERE attempt_id = ?1",
            params![
                attempt_id,
                outcome.status.as_str(),
                outcome.pipeline_job_id,
                outcome.stages_json,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        let task = fetch_task_conn(tx, task_id)?;
        recompute_chapter_tx(tx, task.batch_chapter_id.as_str())?;
        recompute_batch_tx(tx, task.batch_id.as_str())?;
        Ok(())
    })?;
    get_page_task(db, task_id)
}

/// Marks a claimed page task failed/cancelled/interrupted/blocked only if `claim_token` matches.
#[allow(clippy::too_many_arguments)]
pub fn fail_claimed_task(
    db: &StorageDatabase,
    task_id: &str,
    claim_token: &str,
    attempt_id: &str,
    next_status: QueueStatus,
    error_code: &str,
    error_message: &str,
    elapsed_ms: f64,
) -> BatchResult<PageTaskRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let updated = tx
            .execute(
                "UPDATE batch_page_tasks
                 SET status = ?3, claim_owner = NULL, claim_token = NULL,
                     claim_expires_unix_ms = NULL, last_error_code = ?4, last_error = ?5,
                     elapsed_ms = ?6, updated_unix_ms = ?7
                 WHERE task_id = ?1 AND claim_token = ?2 AND status = 'running'",
                params![
                    task_id,
                    claim_token,
                    next_status.as_str(),
                    error_code,
                    error_message,
                    elapsed_ms,
                    now,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        if updated == 0 {
            return Err(BatchError::StaleClaim {
                task_id: task_id.to_owned(),
            });
        }
        tx.execute(
            "UPDATE batch_task_attempts
             SET status = ?2, error_code = ?3, error_message = ?4, completed_unix_ms = ?5
             WHERE attempt_id = ?1",
            params![
                attempt_id,
                next_status.as_str(),
                error_code,
                error_message,
                now
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        let task = fetch_task_conn(tx, task_id)?;
        recompute_chapter_tx(tx, task.batch_chapter_id.as_str())?;
        recompute_batch_tx(tx, task.batch_id.as_str())?;
        Ok(())
    })?;
    get_page_task(db, task_id)
}

#[allow(clippy::too_many_arguments)]
pub fn record_checkpoint(
    db: &StorageDatabase,
    batch_id: &str,
    task_id: &str,
    stage: &str,
    pipeline_job_id: Option<&str>,
    config_hash: Option<&str>,
    source_sha256: &str,
    output_sha256: Option<&str>,
    artifact_ref: &str,
) -> BatchResult<BatchCheckpointRecord> {
    let now = now_unix_ms();
    let checkpoint_id = generate_entity_id("bcp");
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "INSERT INTO batch_checkpoints
             (checkpoint_id, batch_id, task_id, stage, pipeline_job_id, config_hash,
              source_sha256, output_sha256, artifact_ref, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                checkpoint_id,
                batch_id,
                task_id,
                stage,
                pipeline_job_id,
                config_hash,
                source_sha256,
                output_sha256,
                artifact_ref,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_page_tasks SET last_checkpoint_ref = ?2, updated_unix_ms = ?3 WHERE task_id = ?1",
            params![task_id, checkpoint_id, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(BatchCheckpointRecord {
        checkpoint_id,
        batch_id: BatchId::from_trusted_db(batch_id),
        task_id: PageTaskId::from_trusted_db(task_id),
        stage: stage.to_owned(),
        pipeline_job_id: pipeline_job_id.map(str::to_owned),
        config_hash: config_hash.map(str::to_owned),
        source_sha256: source_sha256.to_owned(),
        output_sha256: output_sha256.map(str::to_owned),
        artifact_ref: artifact_ref.to_owned(),
        created_unix_ms: now,
    })
}

/// Marks active `running` batches/tasks from a crashed previous process as `interrupted`
/// (preserving every completed page untouched!). Returns recovered batch IDs.
pub fn recover_interrupted_on_startup(db: &StorageDatabase) -> BatchResult<Vec<String>> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<Vec<String>, BatchError, _>(|tx| {
        let mut stmt = tx
            .prepare(
                "SELECT batch_id FROM batch_jobs
                 WHERE status IN ('running', 'pause_requested', 'cancel_requested')",
            )
            .map_err(StorageError::from_rusqlite)?;
        let affected_batches: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(StorageError::from_rusqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from_rusqlite)?;
        drop(stmt);

        tx.execute(
            "UPDATE batch_page_tasks
             SET status = 'interrupted', claim_owner = NULL, claim_token = NULL,
                 claim_expires_unix_ms = NULL, updated_unix_ms = ?1
             WHERE status = 'running'",
            [now],
        )
        .map_err(StorageError::from_rusqlite)?;

        tx.execute(
            "UPDATE batch_task_attempts
             SET status = 'interrupted', error_code = 'process_interrupted',
                 error_message = 'process terminated while task was running',
                 completed_unix_ms = ?1
             WHERE status = 'running'",
            [now],
        )
        .map_err(StorageError::from_rusqlite)?;

        for bid in &affected_batches {
            tx.execute(
                "UPDATE batch_jobs
                 SET status = 'interrupted', pause_requested = 0, cancel_requested = 0,
                     claim_owner = NULL, updated_unix_ms = ?2
                 WHERE batch_id = ?1",
                params![bid, now],
            )
            .map_err(StorageError::from_rusqlite)?;
            let chs = list_batch_chapters_tx(tx, bid)?;
            for ch in chs {
                recompute_chapter_tx(tx, ch.batch_chapter_id.as_str())?;
            }
        }
        Ok(affected_batches)
    })
}

/// Reclaims expired `running` claims whose lease TTL elapsed (`claim_expires_unix_ms < now`).
pub fn reclaim_stale_claims(db: &StorageDatabase, batch_id: &str) -> BatchResult<usize> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<usize, BatchError, _>(|tx| {
        let count = tx
            .execute(
                "UPDATE batch_page_tasks
                 SET status = 'queued', claim_owner = NULL, claim_token = NULL,
                     claim_expires_unix_ms = NULL, updated_unix_ms = ?2
                 WHERE batch_id = ?1 AND status = 'running' AND claim_expires_unix_ms IS NOT NULL AND claim_expires_unix_ms < ?2",
                params![batch_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        Ok(count)
    })
}

/// Requeues `interrupted` or `paused` tasks so a resumed batch continues strictly from unfinished pages.
pub fn requeue_resumable_tasks(db: &StorageDatabase, batch_id: &str) -> BatchResult<usize> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<usize, BatchError, _>(|tx| {
        let count = tx
            .execute(
                "UPDATE batch_page_tasks
                 SET status = 'queued', claim_owner = NULL, claim_token = NULL,
                     claim_expires_unix_ms = NULL, cancel_requested = 0, updated_unix_ms = ?2
                 WHERE batch_id = ?1 AND status IN ('interrupted', 'paused')",
                params![batch_id, now],
            )
            .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_chapters SET paused = 0 WHERE batch_id = ?1 AND status IN ('paused', 'interrupted')",
            [batch_id],
        )
        .map_err(StorageError::from_rusqlite)?;
        tx.execute(
            "UPDATE batch_jobs
             SET status = 'queued', pause_requested = 0, cancel_requested = 0, updated_unix_ms = ?2
             WHERE batch_id = ?1",
            params![batch_id, now],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(count)
    })
}

pub fn update_page_editor_revision(
    db: &StorageDatabase,
    task_id: &str,
    editor_document_id: &str,
    editor_revision: i64,
    output_path: Option<&str>,
    output_sha256: Option<&str>,
) -> BatchResult<PageTaskRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let affected = tx
            .execute(
                "UPDATE batch_page_tasks
                 SET editor_document_id = ?2, editor_revision = ?3,
                     output_path = COALESCE(?4, output_path),
                     output_sha256 = COALESCE(?5, output_sha256),
                     output_revision = CASE WHEN ?4 IS NOT NULL THEN output_revision + 1 ELSE output_revision END,
                     updated_unix_ms = ?6
                 WHERE task_id = ?1",
                params![
                    task_id,
                    editor_document_id,
                    editor_revision,
                    output_path,
                    output_sha256,
                    now,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        if affected == 0 {
            return Err(BatchError::not_found("page task", task_id));
        }
        Ok(())
    })?;
    get_page_task(db, task_id)
}

pub fn update_chapter_readiness(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    readiness: ChapterReadiness,
    export_status: Option<&str>,
) -> BatchResult<()> {
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        tx.execute(
            "UPDATE batch_chapters
             SET readiness = ?2, export_status = COALESCE(?3, export_status)
             WHERE batch_chapter_id = ?1",
            params![batch_chapter_id, readiness.as_str(), export_status],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })
}

pub fn acknowledge_page_review(
    db: &StorageDatabase,
    task_id: &str,
    acknowledged: bool,
) -> BatchResult<PageTaskRecord> {
    let now = now_unix_ms() as i64;
    db.with_transaction_generic::<(), BatchError, _>(|tx| {
        let affected = tx
            .execute(
                "UPDATE batch_page_tasks SET review_acknowledged = ?2, updated_unix_ms = ?3 WHERE task_id = ?1",
                params![task_id, i64::from(acknowledged), now],
            )
            .map_err(StorageError::from_rusqlite)?;
        if affected == 0 {
            return Err(BatchError::not_found("page task", task_id));
        }
        Ok(())
    })?;
    get_page_task(db, task_id)
}

// ---------------------------------------------------------------------------
// Progress & statistics aggregation
// ---------------------------------------------------------------------------

pub fn compute_batch_progress(db: &StorageDatabase, batch_id: &str) -> BatchResult<BatchProgress> {
    let batch = get_batch(db, batch_id)?;
    let chapters = list_batch_chapters(db, batch_id)?;
    let pages = list_batch_pages(db, batch_id)?;

    let total_chapters = chapters.len();
    let completed_chapters = chapters
        .iter()
        .filter(|c| {
            matches!(
                c.status,
                ChapterStatus::Completed | ChapterStatus::CompletedWithReview
            )
        })
        .count();
    let active_chapters = chapters
        .iter()
        .filter(|c| c.status == ChapterStatus::Running)
        .count();
    let pending_chapters = chapters
        .iter()
        .filter(|c| matches!(c.status, ChapterStatus::Pending | ChapterStatus::Queued))
        .count();

    let total_pages = pages.len();
    let completed_pages = pages.iter().filter(|p| p.status.is_success()).count();
    let running_pages = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Running)
        .count();
    let failed_pages = pages
        .iter()
        .filter(|p| matches!(p.status, QueueStatus::Failed | QueueStatus::Blocked))
        .count();
    let review_required_pages = pages.iter().filter(|p| p.review_required).count();
    let cancelled_pages = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Cancelled)
        .count();
    let queued_pages = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Queued)
        .count();
    let paused_pages = pages
        .iter()
        .filter(|p| matches!(p.status, QueueStatus::Paused | QueueStatus::Interrupted))
        .count();
    let processed_text_regions: usize = pages.iter().map(|p| p.processed_regions).sum();

    let completed_durations: Vec<f64> = pages
        .iter()
        .filter(|p| p.status.is_success() && p.elapsed_ms > 0.0)
        .map(|p| p.elapsed_ms)
        .collect();
    let remaining_pages = queued_pages + running_pages + paused_pages;
    let (estimated_remaining_seconds, eta_basis) = if remaining_pages == 0 {
        (Some(0.0), "tamamlandi".to_owned())
    } else if completed_durations.len() >= 2 {
        let avg_ms = completed_durations.iter().sum::<f64>() / completed_durations.len() as f64;
        (
            Some((avg_ms * remaining_pages as f64) / 1000.0),
            format!(
                "measured_mean_of_{}_completed_pages",
                completed_durations.len()
            ),
        )
    } else {
        (
            None,
            "insufficient_samples (requires >= 2 completed pages)".to_owned(),
        )
    };

    Ok(BatchProgress {
        batch_id: batch.batch_id,
        status: batch.status,
        total_chapters,
        completed_chapters,
        active_chapters,
        pending_chapters,
        total_pages,
        completed_pages,
        running_pages,
        failed_pages,
        review_required_pages,
        cancelled_pages,
        queued_pages,
        paused_pages,
        processed_text_regions,
        current_chapter_id: batch.current_chapter_id,
        current_page_id: batch.current_page_id,
        current_stage: batch.current_stage,
        progress_method: "completed_pages / total_pages (regions reported separately)".to_owned(),
        estimated_remaining_seconds,
        eta_basis,
    })
}

pub fn compute_batch_statistics(
    db: &StorageDatabase,
    batch_id: &str,
) -> BatchResult<BatchStatistics> {
    let batch = get_batch(db, batch_id)?;
    let pages = list_batch_pages(db, batch_id)?;
    let total_pages = pages.len();
    let successful_pages = pages.iter().filter(|p| p.status.is_success()).count();
    let review_required_pages = pages.iter().filter(|p| p.review_required).count();
    let failed_pages = pages
        .iter()
        .filter(|p| matches!(p.status, QueueStatus::Failed | QueueStatus::Blocked))
        .count();
    let cancelled_pages = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Cancelled)
        .count();
    let total_attempts: u32 = pages.iter().map(|p| p.attempt_count).sum();
    let total_retries: u32 = pages
        .iter()
        .map(|p| p.attempt_count.saturating_sub(1))
        .sum();
    let sum_page_ms: f64 = pages.iter().map(|p| p.elapsed_ms).sum();
    let total_wall_ms = match (batch.started_unix_ms, batch.completed_unix_ms) {
        (Some(s), Some(e)) if e >= s => (e - s) as f64,
        (Some(s), None) => now_unix_ms().saturating_sub(s) as f64,
        _ => sum_page_ms,
    };
    let average_page_ms = if successful_pages > 0 {
        Some(sum_page_ms / successful_pages as f64)
    } else {
        None
    };
    let pages_per_minute = if successful_pages > 0 && total_wall_ms > 0.0 {
        Some((successful_pages as f64) / (total_wall_ms / 60_000.0))
    } else {
        None
    };
    let processed_text_regions: usize = pages.iter().map(|p| p.processed_regions).sum();
    let output_bytes: u64 = pages
        .iter()
        .filter_map(|p| p.output_path.as_deref())
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|m| m.len())
        .sum();
    let model_load_ms_total: f64 = pages.iter().map(|p| p.model_load_ms).sum();
    let model_load_count: u32 = pages.iter().map(|p| p.model_load_count).sum();
    let stage_cache_hits: u32 = pages.iter().map(|p| p.stage_cache_hits).sum();
    let stage_executions: u32 = pages.iter().map(|p| p.stage_executions).sum();
    let database_size_bytes = db.status().map(|s| s.db_file_size_bytes).unwrap_or(0);

    Ok(BatchStatistics {
        total_pages,
        successful_pages,
        review_required_pages,
        failed_pages,
        cancelled_pages,
        total_attempts,
        total_retries,
        total_wall_ms,
        average_page_ms,
        pages_per_minute,
        processed_text_regions,
        output_bytes,
        model_load_ms_total,
        model_load_count,
        stage_cache_hits,
        stage_executions,
        peak_memory_pressure: None,
        database_size_bytes,
    })
}

// ---------------------------------------------------------------------------
// Internal transaction aggregate recomputation
// ---------------------------------------------------------------------------

fn list_batch_chapters_tx(
    tx: &Transaction<'_>,
    batch_id: &str,
) -> BatchResult<Vec<BatchChapterRecord>> {
    let sql = format!(
        "SELECT {CHAPTER_COLS} FROM batch_chapters WHERE batch_id = ?1
         ORDER BY priority DESC, explicit_order ASC, chronological_order ASC"
    );
    let mut stmt = tx.prepare(&sql).map_err(StorageError::from_rusqlite)?;
    let rows = stmt
        .query_map([batch_id], map_chapter)
        .map_err(StorageError::from_rusqlite)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(StorageError::from_rusqlite)?);
    }
    Ok(out)
}

fn list_chapter_pages_tx(
    tx: &Transaction<'_>,
    batch_chapter_id: &str,
) -> BatchResult<Vec<PageTaskRecord>> {
    let sql = format!(
        "SELECT {TASK_COLS} FROM batch_page_tasks WHERE batch_chapter_id = ?1
         ORDER BY page_order ASC, explicit_order ASC"
    );
    let mut stmt = tx.prepare(&sql).map_err(StorageError::from_rusqlite)?;
    let rows = stmt
        .query_map([batch_chapter_id], map_task)
        .map_err(StorageError::from_rusqlite)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(StorageError::from_rusqlite)?);
    }
    Ok(out)
}

pub(crate) fn recompute_chapter_tx(
    tx: &Transaction<'_>,
    batch_chapter_id: &str,
) -> BatchResult<ChapterStatus> {
    let ch = fetch_chapter_conn(tx, batch_chapter_id)?;
    let pages = list_chapter_pages_tx(tx, batch_chapter_id)?;
    let total = pages.len();
    let completed = pages.iter().filter(|p| p.status.is_success()).count();
    let review = pages.iter().filter(|p| p.review_required).count();
    let failed = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Failed)
        .count();
    let blocked = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Blocked)
        .count();
    let cancelled = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Cancelled)
        .count();
    let running = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Running)
        .count();
    let queued = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Queued)
        .count();
    let interrupted = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Interrupted)
        .count();
    let paused = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Paused)
        .count();

    let status = if total == 0 {
        ChapterStatus::Pending
    } else if running > 0 {
        ChapterStatus::Running
    } else if blocked > 0 && completed == 0 {
        ChapterStatus::Blocked
    } else if completed == total {
        if review > 0 {
            ChapterStatus::CompletedWithReview
        } else {
            ChapterStatus::Completed
        }
    } else if cancelled == total {
        ChapterStatus::Cancelled
    } else if failed + blocked == total {
        ChapterStatus::Failed
    } else if interrupted > 0 && queued == 0 {
        ChapterStatus::Interrupted
    } else if ch.paused || (paused > 0 && queued == 0) {
        ChapterStatus::Paused
    } else if queued == 0 && (failed > 0 || blocked > 0 || cancelled > 0) && completed > 0 {
        ChapterStatus::PartiallyCompleted
    } else {
        ChapterStatus::Queued
    };

    let readiness =
        if total > 0 && completed == total && failed == 0 && blocked == 0 && cancelled == 0 {
            if review > 0 {
                ChapterReadiness::ReviewRequired
            } else {
                ChapterReadiness::Ready
            }
        } else if blocked > 0 {
            ChapterReadiness::Blocked
        } else {
            ChapterReadiness::Incomplete
        };

    let now = now_unix_ms() as i64;
    let completed_ts = if matches!(
        status,
        ChapterStatus::Completed
            | ChapterStatus::CompletedWithReview
            | ChapterStatus::PartiallyCompleted
    ) {
        Some(now)
    } else {
        None
    };

    tx.execute(
        "UPDATE batch_chapters
         SET status = ?2, page_count = ?3, completed_pages = ?4, review_pages = ?5,
             failed_pages = ?6, cancelled_pages = ?7, readiness = ?8,
             completed_unix_ms = COALESCE(completed_unix_ms, ?9)
         WHERE batch_chapter_id = ?1",
        params![
            batch_chapter_id,
            status.as_str(),
            total as i64,
            completed as i64,
            review as i64,
            (failed + blocked) as i64,
            cancelled as i64,
            readiness.as_str(),
            completed_ts,
        ],
    )
    .map_err(StorageError::from_rusqlite)?;
    Ok(status)
}

pub(crate) fn recompute_batch_tx(tx: &Transaction<'_>, batch_id: &str) -> BatchResult<BatchStatus> {
    let batch = fetch_batch_conn(tx, batch_id)?;
    let pages: Vec<PageTaskRecord> = {
        let sql = format!("SELECT {TASK_COLS} FROM batch_page_tasks WHERE batch_id = ?1");
        let mut stmt = tx.prepare(&sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([batch_id], map_task)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        out
    };
    let total = pages.len();
    let completed = pages.iter().filter(|p| p.status.is_success()).count();
    let review = pages.iter().filter(|p| p.review_required).count();
    let failed = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Failed)
        .count();
    let blocked = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Blocked)
        .count();
    let cancelled = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Cancelled)
        .count();
    let running = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Running)
        .count();
    let queued = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Queued)
        .count();
    let interrupted = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Interrupted)
        .count();
    let paused = pages
        .iter()
        .filter(|p| p.status == QueueStatus::Paused)
        .count();

    let next = if running > 0 {
        if batch.cancel_requested {
            BatchStatus::CancelRequested
        } else if batch.pause_requested {
            BatchStatus::PauseRequested
        } else {
            BatchStatus::Running
        }
    } else if batch.cancel_requested && queued == 0 {
        BatchStatus::Cancelled
    } else if batch.pause_requested {
        BatchStatus::Paused
    } else if total > 0 && completed == total {
        if review > 0 {
            BatchStatus::CompletedWithReview
        } else {
            BatchStatus::Completed
        }
    } else if total > 0 && cancelled == total {
        BatchStatus::Cancelled
    } else if total > 0 && blocked > 0 && queued == 0 && completed == 0 {
        BatchStatus::Blocked
    } else if total > 0 && failed + blocked == total {
        BatchStatus::Failed
    } else if queued == 0 && completed > 0 && (failed > 0 || blocked > 0 || cancelled > 0) {
        BatchStatus::PartiallyCompleted
    } else if interrupted > 0 && queued == 0 {
        BatchStatus::Interrupted
    } else if paused > 0 && queued == 0 {
        BatchStatus::Paused
    } else {
        batch.status
    };

    let now = now_unix_ms() as i64;
    let completed_ts = if next.is_terminal() { Some(now) } else { None };
    tx.execute(
        "UPDATE batch_jobs
         SET status = ?2, completed_unix_ms = COALESCE(?3, completed_unix_ms), updated_unix_ms = ?4
         WHERE batch_id = ?1",
        params![batch_id, next.as_str(), completed_ts, now],
    )
    .map_err(StorageError::from_rusqlite)?;
    Ok(next)
}
