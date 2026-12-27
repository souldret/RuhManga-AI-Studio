//! Series, Chapter, Page, Pipeline Job link, and Editor Document link management.

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};

use crate::error::{MemoryError, MemoryResult};
use crate::normalize::next_entity_id;
use crate::types::{
    AssignJobToPageInput, ChapterRecord, CreateChapterInput, CreateSeriesInput, PageRecord,
    SeriesDetail, SeriesListItem, SeriesRecord, SeriesSettings, SeriesStats, SeriesStatus,
    UpdateChapterInput, UpdateSeriesInput,
};

pub fn create_series(db: &StorageDatabase, input: CreateSeriesInput) -> MemoryResult<SeriesDetail> {
    let title = input.turkish_title.trim();
    if title.is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "series Turkish title cannot be empty".to_owned(),
        });
    }
    let series_id = next_entity_id("ser");
    let now = now_unix_ms();
    let alt_json = serde_json::to_string(&input.alternative_titles)?;

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO series
             (series_id, turkish_title, original_title, alternative_titles_json, source_language,
              target_language, genre, translation_profile, description, cover_image_path,
              status, memory_revision, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', 1, ?11, ?11)",
            params![
                series_id,
                title,
                input.original_title.trim(),
                alt_json,
                input.source_language.trim(),
                input.target_language.trim(),
                input.genre.trim(),
                input.translation_profile.trim(),
                input.description.trim(),
                input.cover_image_path,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        let settings = SeriesSettings::default_for(&series_id, now);
        tx.execute(
            "INSERT INTO series_settings
             (series_id, default_translation_model, default_ocr_language, default_font_family,
              default_style_preset, context_token_budget, include_glossary, include_characters,
              include_translation_memory, include_chapter_summaries, include_story_facts,
              allow_future_chapter_context, enforce_locked_terminology, series_notes, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1, 1, 1, 1, 0, 1, '', ?7)",
            params![
                settings.series_id,
                settings.default_translation_model,
                settings.default_ocr_language,
                settings.default_font_family,
                settings.default_style_preset,
                i64::from(settings.context_token_budget),
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;

    get_series_detail(db, &series_id)
}

pub fn update_series(
    db: &StorageDatabase,
    series_id: &str,
    input: UpdateSeriesInput,
) -> MemoryResult<SeriesDetail> {
    let mut cur = get_series_record(db, series_id)?;
    if let Some(t) = input.turkish_title {
        if t.trim().is_empty() {
            return Err(MemoryError::InvalidInput {
                detail: "series Turkish title cannot be empty".to_owned(),
            });
        }
        cur.turkish_title = t.trim().to_owned();
    }
    if let Some(o) = input.original_title {
        cur.original_title = o.trim().to_owned();
    }
    if let Some(alt) = input.alternative_titles {
        cur.alternative_titles = alt;
    }
    if let Some(l) = input.source_language {
        cur.source_language = l.trim().to_owned();
    }
    if let Some(g) = input.genre {
        cur.genre = g.trim().to_owned();
    }
    if let Some(p) = input.translation_profile {
        cur.translation_profile = p.trim().to_owned();
    }
    if let Some(d) = input.description {
        cur.description = d.trim().to_owned();
    }
    if let Some(c) = input.cover_image_path {
        cur.cover_image_path = c;
    }
    let now = now_unix_ms();
    let alt_json = serde_json::to_string(&cur.alternative_titles)?;

    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE series SET
                turkish_title = ?2, original_title = ?3, alternative_titles_json = ?4,
                source_language = ?5, genre = ?6, translation_profile = ?7,
                description = ?8, cover_image_path = ?9, updated_unix_ms = ?10
             WHERE series_id = ?1",
            params![
                series_id,
                cur.turkish_title,
                cur.original_title,
                alt_json,
                cur.source_language,
                cur.genre,
                cur.translation_profile,
                cur.description,
                cur.cover_image_path,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    get_series_detail(db, series_id)
}

pub fn update_series_settings(
    db: &StorageDatabase,
    mut settings: SeriesSettings,
) -> MemoryResult<SeriesSettings> {
    let _ = get_series_record(db, &settings.series_id)?;
    settings.context_token_budget = settings.context_token_budget.clamp(256, 16384);
    settings.updated_unix_ms = now_unix_ms();
    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO series_settings
             (series_id, default_translation_model, default_ocr_language, default_font_family,
              default_style_preset, context_token_budget, include_glossary, include_characters,
              include_translation_memory, include_chapter_summaries, include_story_facts,
              allow_future_chapter_context, enforce_locked_terminology, series_notes, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(series_id) DO UPDATE SET
               default_translation_model = excluded.default_translation_model,
               default_ocr_language = excluded.default_ocr_language,
               default_font_family = excluded.default_font_family,
               default_style_preset = excluded.default_style_preset,
               context_token_budget = excluded.context_token_budget,
               include_glossary = excluded.include_glossary,
               include_characters = excluded.include_characters,
               include_translation_memory = excluded.include_translation_memory,
               include_chapter_summaries = excluded.include_chapter_summaries,
               include_story_facts = excluded.include_story_facts,
               allow_future_chapter_context = excluded.allow_future_chapter_context,
               enforce_locked_terminology = excluded.enforce_locked_terminology,
               series_notes = excluded.series_notes,
               updated_unix_ms = excluded.updated_unix_ms",
            params![
                settings.series_id,
                settings.default_translation_model,
                settings.default_ocr_language,
                settings.default_font_family,
                settings.default_style_preset,
                i64::from(settings.context_token_budget),
                i64::from(settings.include_glossary),
                i64::from(settings.include_characters),
                i64::from(settings.include_translation_memory),
                i64::from(settings.include_chapter_summaries),
                i64::from(settings.include_story_facts),
                i64::from(settings.allow_future_chapter_context),
                i64::from(settings.enforce_locked_terminology),
                settings.series_notes,
                settings.updated_unix_ms as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(settings)
}

pub fn set_series_status(
    db: &StorageDatabase,
    series_id: &str,
    status: SeriesStatus,
) -> MemoryResult<SeriesDetail> {
    let _ = get_series_record(db, series_id)?;
    let now = now_unix_ms();
    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE series SET status = ?2, updated_unix_ms = ?3 WHERE series_id = ?1",
            params![series_id, status.as_str(), now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    get_series_detail(db, series_id)
}

pub fn list_series(
    db: &StorageDatabase,
    include_archived: bool,
    query: Option<&str>,
) -> MemoryResult<Vec<SeriesListItem>> {
    let records = db.with_conn(|conn| {
        let sql = if include_archived {
            "SELECT series_id, turkish_title, original_title, alternative_titles_json,
                    source_language, target_language, genre, translation_profile, description,
                    cover_image_path, status, memory_revision, created_unix_ms, updated_unix_ms
             FROM series ORDER BY updated_unix_ms DESC"
        } else {
            "SELECT series_id, turkish_title, original_title, alternative_titles_json,
                    source_language, target_language, genre, translation_profile, description,
                    cover_image_path, status, memory_revision, created_unix_ms, updated_unix_ms
             FROM series WHERE status = 'active' ORDER BY updated_unix_ms DESC"
        };
        let mut stmt = conn.prepare(sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([], map_series_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;

    let q_lower = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ruhmanga_translation::turkish_lowercase);

    let mut out = Vec::with_capacity(records.len());
    for s in records {
        if let Some(ref q) = q_lower {
            let matches = ruhmanga_translation::turkish_lowercase(&s.turkish_title).contains(q)
                || ruhmanga_translation::turkish_lowercase(&s.original_title).contains(q)
                || s.alternative_titles
                    .iter()
                    .any(|a| ruhmanga_translation::turkish_lowercase(a).contains(q));
            if !matches {
                continue;
            }
        }
        let stats = load_series_stats(db, &s.series_id)?;
        out.push(SeriesListItem { series: s, stats });
    }
    Ok(out)
}

pub fn get_series_detail(db: &StorageDatabase, series_id: &str) -> MemoryResult<SeriesDetail> {
    let series = get_series_record(db, series_id)?;
    let settings = get_series_settings(db, series_id)?;
    let stats = load_series_stats(db, series_id)?;
    Ok(SeriesDetail {
        series,
        settings,
        stats,
    })
}

pub fn get_series_record(db: &StorageDatabase, series_id: &str) -> MemoryResult<SeriesRecord> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT series_id, turkish_title, original_title, alternative_titles_json,
                    source_language, target_language, genre, translation_profile, description,
                    cover_image_path, status, memory_revision, created_unix_ms, updated_unix_ms
             FROM series WHERE series_id = ?1",
            [series_id],
            map_series_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "series".to_owned(),
        id: series_id.to_owned(),
    })
}

pub fn get_series_settings(db: &StorageDatabase, series_id: &str) -> MemoryResult<SeriesSettings> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT series_id, default_translation_model, default_ocr_language, default_font_family,
                    default_style_preset, context_token_budget, include_glossary, include_characters,
                    include_translation_memory, include_chapter_summaries, include_story_facts,
                    allow_future_chapter_context, enforce_locked_terminology, series_notes, updated_unix_ms
             FROM series_settings WHERE series_id = ?1",
            [series_id],
            |r| {
                Ok(SeriesSettings {
                    series_id: r.get(0)?,
                    default_translation_model: r.get(1)?,
                    default_ocr_language: r.get(2)?,
                    default_font_family: r.get(3)?,
                    default_style_preset: r.get(4)?,
                    context_token_budget: r.get::<_, i64>(5)?.clamp(256, 16384) as u32,
                    include_glossary: r.get::<_, i64>(6)? != 0,
                    include_characters: r.get::<_, i64>(7)? != 0,
                    include_translation_memory: r.get::<_, i64>(8)? != 0,
                    include_chapter_summaries: r.get::<_, i64>(9)? != 0,
                    include_story_facts: r.get::<_, i64>(10)? != 0,
                    allow_future_chapter_context: r.get::<_, i64>(11)? != 0,
                    enforce_locked_terminology: r.get::<_, i64>(12)? != 0,
                    series_notes: r.get(13)?,
                    updated_unix_ms: r.get::<_, i64>(14)?.max(0) as u64,
                })
            },
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    Ok(opt.unwrap_or_else(|| SeriesSettings::default_for(series_id, now_unix_ms())))
}

pub(crate) fn bump_series_memory_revision(
    tx: &ruhmanga_storage::rusqlite::Transaction<'_>,
    series_id: &str,
) -> Result<i64, StorageError> {
    let now = now_unix_ms() as i64;
    tx.execute(
        "UPDATE series SET memory_revision = memory_revision + 1, updated_unix_ms = ?2 WHERE series_id = ?1",
        params![series_id, now],
    )
    .map_err(StorageError::from_rusqlite)?;
    let rev: i64 = tx
        .query_row(
            "SELECT memory_revision FROM series WHERE series_id = ?1",
            [series_id],
            |r| r.get(0),
        )
        .map_err(StorageError::from_rusqlite)?;
    Ok(rev)
}

fn load_series_stats(db: &StorageDatabase, series_id: &str) -> MemoryResult<SeriesStats> {
    db.with_conn(|conn| {
        let count_q = |sql: &str| -> Result<u64, StorageError> {
            let n: i64 = conn
                .query_row(sql, [series_id], |r| r.get(0))
                .map_err(StorageError::from_rusqlite)?;
            Ok(n.max(0) as u64)
        };
        Ok(SeriesStats {
            chapter_count: count_q("SELECT COUNT(*) FROM chapters WHERE series_id = ?1")?,
            completed_chapter_count: count_q(
                "SELECT COUNT(*) FROM chapters WHERE series_id = ?1 AND translation_status = 'completed'",
            )?,
            review_chapter_count: count_q(
                "SELECT COUNT(*) FROM chapters WHERE series_id = ?1 AND (translation_status = 'review_required' OR review_status = 'needs_review')",
            )?,
            page_count: count_q("SELECT COUNT(*) FROM pages WHERE series_id = ?1")?,
            character_count: count_q("SELECT COUNT(*) FROM characters WHERE series_id = ?1")?,
            approved_glossary_count: count_q(
                "SELECT COUNT(*) FROM glossary_entries WHERE series_id = ?1 AND approval_status IN ('approved', 'locked')",
            )?,
            locked_glossary_count: count_q(
                "SELECT COUNT(*) FROM glossary_entries WHERE series_id = ?1 AND locked = 1",
            )?,
            translation_memory_count: count_q(
                "SELECT COUNT(*) FROM translation_memory WHERE series_id = ?1 AND approval_status IN ('approved', 'locked')",
            )?,
            pending_candidate_count: count_q(
                "SELECT COUNT(*) FROM memory_candidates WHERE series_id = ?1 AND status = 'pending_review'",
            )?,
            open_conflict_count: count_q(
                "SELECT COUNT(*) FROM memory_conflicts WHERE series_id = ?1 AND status = 'open'",
            )?,
        })
    })
    .map_err(MemoryError::from)
}

// ---------------------------------------------------------------------------
// Chapters & Pages
// ---------------------------------------------------------------------------

pub fn create_chapter(
    db: &StorageDatabase,
    input: CreateChapterInput,
) -> MemoryResult<ChapterRecord> {
    let _ = get_series_record(db, &input.series_id)?;
    let label = input.chapter_label.trim();
    if label.is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "chapter label cannot be empty".to_owned(),
        });
    }
    let chapter_id = next_entity_id("ch");
    let now = now_unix_ms();

    let order = match input.chronological_order {
        Some(o) => o,
        None => db.with_conn(|conn| {
            let max_ord: Option<i64> = conn
                .query_row(
                    "SELECT MAX(chronological_order) FROM chapters WHERE series_id = ?1",
                    [&input.series_id],
                    |r| r.get(0),
                )
                .map_err(StorageError::from_rusqlite)?;
            // Step by 100 so users can easily insert 10.5, 10.10, Extra 1 in between!
            Ok(max_ord.map_or(100, |m| m + 100))
        })?,
    };

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO chapters
             (chapter_id, series_id, chapter_label, chapter_title, chronological_order,
              source_language, translation_status, review_status, summary_status,
              created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 'unreviewed', 'none', ?7, ?7)",
            params![
                chapter_id,
                input.series_id,
                label,
                input.chapter_title.trim(),
                order,
                input.source_language,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;

    get_chapter(db, &chapter_id)
}

pub fn update_chapter(
    db: &StorageDatabase,
    chapter_id: &str,
    input: UpdateChapterInput,
) -> MemoryResult<ChapterRecord> {
    let mut cur = get_chapter(db, chapter_id)?;
    if let Some(l) = input.chapter_label {
        if l.trim().is_empty() {
            return Err(MemoryError::InvalidInput {
                detail: "chapter label cannot be empty".to_owned(),
            });
        }
        cur.chapter_label = l.trim().to_owned();
    }
    if let Some(t) = input.chapter_title {
        cur.chapter_title = t.trim().to_owned();
    }
    let order_changed = input
        .chronological_order
        .is_some_and(|o| o != cur.chronological_order);
    if let Some(o) = input.chronological_order {
        cur.chronological_order = o;
    }
    if let Some(ts) = input.translation_status {
        cur.translation_status = ts;
    }
    if let Some(rs) = input.review_status {
        cur.review_status = rs;
    }
    let now = now_unix_ms();

    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE chapters SET
               chapter_label = ?2, chapter_title = ?3, chronological_order = ?4,
               translation_status = ?5, review_status = ?6, updated_unix_ms = ?7
             WHERE chapter_id = ?1",
            params![
                chapter_id,
                cur.chapter_label,
                cur.chapter_title,
                cur.chronological_order,
                cur.translation_status,
                cur.review_status,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        if order_changed {
            // Re-evaluate spoiler-aware snapshots when chapter chronology changes!
            tx.execute(
                "UPDATE context_snapshots
                 SET stale = 1, stale_reason = 'Bölüm kronolojik sırası değişti; bağlam yeniden doğrulanmalı.'
                 WHERE series_id = ?1",
                [&cur.series_id],
            )
            .map_err(StorageError::from_rusqlite)?;
            tx.execute(
                "UPDATE chapter_summaries SET chapter_order = ?2 WHERE chapter_id = ?1",
                params![chapter_id, cur.chronological_order],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(())
    })?;

    get_chapter(db, chapter_id)
}

pub fn get_chapter(db: &StorageDatabase, chapter_id: &str) -> MemoryResult<ChapterRecord> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT c.chapter_id, c.series_id, c.chapter_label, c.chapter_title,
                    c.chronological_order, c.source_language, c.translation_status,
                    c.review_status, c.summary_status,
                    (SELECT COUNT(*) FROM pages p WHERE p.chapter_id = c.chapter_id) AS page_count,
                    c.created_unix_ms, c.updated_unix_ms
             FROM chapters c WHERE c.chapter_id = ?1",
            [chapter_id],
            map_chapter_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "chapter".to_owned(),
        id: chapter_id.to_owned(),
    })
}

pub fn list_chapters(db: &StorageDatabase, series_id: &str) -> MemoryResult<Vec<ChapterRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT c.chapter_id, c.series_id, c.chapter_label, c.chapter_title,
                        c.chronological_order, c.source_language, c.translation_status,
                        c.review_status, c.summary_status,
                        (SELECT COUNT(*) FROM pages p WHERE p.chapter_id = c.chapter_id) AS page_count,
                        c.created_unix_ms, c.updated_unix_ms
                 FROM chapters c
                 WHERE c.series_id = ?1
                 ORDER BY c.chronological_order ASC, c.created_unix_ms ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([series_id], map_chapter_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

/// Idempotently assigns an existing pipeline job (and optional editor document) to a chapter page.
/// Re-importing the exact same `job_id` updates metadata cleanly without creating duplicate pages!
pub fn assign_job_to_page(
    db: &StorageDatabase,
    input: AssignJobToPageInput,
) -> MemoryResult<PageRecord> {
    let ch = get_chapter(db, &input.chapter_id)?;
    if ch.series_id != input.series_id {
        return Err(MemoryError::SeriesIsolationViolation {
            detail: format!(
                "chapter `{}` belongs to series `{}`, not `{}`",
                ch.chapter_id, ch.series_id, input.series_id
            ),
        });
    }
    let now = now_unix_ms();

    let page_id = db.with_transaction(|tx| {
        // Idempotency check: if `job_id` is already linked, reuse its `page_id`!
        let existing: Option<(String, String, String)> = tx
            .query_row(
                "SELECT page_id, series_id, chapter_id FROM project_job_links WHERE job_id = ?1",
                [&input.job_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(StorageError::from_rusqlite)?;

        if let Some((pid, linked_series, linked_chapter)) = existing {
            if linked_series != input.series_id {
                return Err(StorageError::ForeignKeyViolation {
                    detail: format!(
                        "job `{}` is already linked to another series `{linked_series}`",
                        input.job_id
                    ),
                });
            }
            if linked_chapter != input.chapter_id {
                return Err(StorageError::ForeignKeyViolation {
                    detail: format!(
                        "job `{}` is already linked to chapter `{linked_chapter}`, refusing to relink to chapter `{}`",
                        input.job_id, input.chapter_id
                    ),
                });
            }
            if let Some(ref ts) = input.translation_status {
                tx.execute(
                    "UPDATE pages SET translation_status = ?2, updated_unix_ms = ?3 WHERE page_id = ?1",
                    params![pid, ts, now as i64],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
            if let Some(ref doc_id) = input.editor_document_id {
                tx.execute(
                    "INSERT INTO editor_document_links
                     (document_id, series_id, chapter_id, page_id, job_id, linked_unix_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(document_id) DO UPDATE SET last_known_revision = last_known_revision",
                    params![doc_id, input.series_id, input.chapter_id, pid, input.job_id, now as i64],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
            return Ok(pid);
        }

        let page_order = match input.page_order {
            Some(po) => po.max(0),
            None => {
                let max_p: Option<i64> = tx
                    .query_row(
                        "SELECT MAX(page_order) FROM pages WHERE chapter_id = ?1",
                        [&input.chapter_id],
                        |r| r.get(0),
                    )
                    .map_err(StorageError::from_rusqlite)?;
                max_p.map_or(1, |m| m + 1)
            }
        };

        let pid = next_entity_id("pg");
        let t_status = input
            .translation_status
            .as_deref()
            .unwrap_or("completed");
        tx.execute(
            "INSERT INTO pages
             (page_id, series_id, chapter_id, page_order, source_fingerprint, source_image_path,
              translation_status, review_status, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'unreviewed', ?8, ?8)",
            params![
                pid,
                input.series_id,
                input.chapter_id,
                page_order,
                input.source_fingerprint,
                input.source_image_path,
                t_status,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        tx.execute(
            "INSERT INTO project_job_links
             (job_id, series_id, chapter_id, page_id, source_fingerprint, linked_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                input.job_id,
                input.series_id,
                input.chapter_id,
                pid,
                input.source_fingerprint,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        if let Some(ref doc_id) = input.editor_document_id {
            tx.execute(
                "INSERT OR IGNORE INTO editor_document_links
                 (document_id, series_id, chapter_id, page_id, job_id, linked_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    doc_id,
                    input.series_id,
                    input.chapter_id,
                    pid,
                    input.job_id,
                    now as i64
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        }

        // Update chapter status when pages are completed.
        if t_status == "completed" {
            tx.execute(
                "UPDATE chapters SET translation_status = 'completed', updated_unix_ms = ?2
                 WHERE chapter_id = ?1 AND translation_status = 'pending'",
                params![input.chapter_id, now as i64],
            )
            .map_err(StorageError::from_rusqlite)?;
        }

        Ok(pid)
    })?;

    get_page(db, &page_id)
}

pub fn get_page(db: &StorageDatabase, page_id: &str) -> MemoryResult<PageRecord> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT p.page_id, p.series_id, p.chapter_id, p.page_order,
                    p.source_fingerprint, p.source_image_path, p.translation_status, p.review_status,
                    (SELECT job_id FROM project_job_links j WHERE j.page_id = p.page_id LIMIT 1),
                    (SELECT document_id FROM editor_document_links e WHERE e.page_id = p.page_id LIMIT 1),
                    p.created_unix_ms, p.updated_unix_ms
             FROM pages p WHERE p.page_id = ?1",
            [page_id],
            map_page_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "page".to_owned(),
        id: page_id.to_owned(),
    })
}

pub fn list_chapter_pages(db: &StorageDatabase, chapter_id: &str) -> MemoryResult<Vec<PageRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT p.page_id, p.series_id, p.chapter_id, p.page_order,
                        p.source_fingerprint, p.source_image_path, p.translation_status, p.review_status,
                        (SELECT job_id FROM project_job_links j WHERE j.page_id = p.page_id LIMIT 1),
                        (SELECT document_id FROM editor_document_links e WHERE e.page_id = p.page_id LIMIT 1),
                        p.created_unix_ms, p.updated_unix_ms
                 FROM pages p
                 WHERE p.chapter_id = ?1
                 ORDER BY p.page_order ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([chapter_id], map_page_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

/// Finds the linked `(series_id, chapter_id, page_id)` for a `job_id`, if any.
pub fn find_job_series_link(
    db: &StorageDatabase,
    job_id: &str,
) -> MemoryResult<Option<(String, String, String)>> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT series_id, chapter_id, page_id FROM project_job_links WHERE job_id = ?1",
            [job_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(MemoryError::from)
}

fn map_series_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<SeriesRecord> {
    let alt_raw: String = r.get(3)?;
    let alternative_titles: Vec<String> = serde_json::from_str(&alt_raw).unwrap_or_default();
    Ok(SeriesRecord {
        series_id: r.get(0)?,
        turkish_title: r.get(1)?,
        original_title: r.get(2)?,
        alternative_titles,
        source_language: r.get(4)?,
        target_language: r.get(5)?,
        genre: r.get(6)?,
        translation_profile: r.get(7)?,
        description: r.get(8)?,
        cover_image_path: r.get(9)?,
        status: SeriesStatus::parse(&r.get::<_, String>(10)?),
        memory_revision: r.get(11)?,
        created_unix_ms: r.get::<_, i64>(12)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(13)?.max(0) as u64,
    })
}

fn map_chapter_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<ChapterRecord> {
    Ok(ChapterRecord {
        chapter_id: r.get(0)?,
        series_id: r.get(1)?,
        chapter_label: r.get(2)?,
        chapter_title: r.get(3)?,
        chronological_order: r.get(4)?,
        source_language: r.get(5)?,
        translation_status: r.get(6)?,
        review_status: r.get(7)?,
        summary_status: r.get(8)?,
        page_count: r.get::<_, i64>(9)?.max(0) as u64,
        created_unix_ms: r.get::<_, i64>(10)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
    })
}

fn map_page_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<PageRecord> {
    Ok(PageRecord {
        page_id: r.get(0)?,
        series_id: r.get(1)?,
        chapter_id: r.get(2)?,
        page_order: r.get(3)?,
        source_fingerprint: r.get(4)?,
        source_image_path: r.get(5)?,
        translation_status: r.get(6)?,
        review_status: r.get(7)?,
        linked_job_id: r.get(8)?,
        linked_editor_document_id: r.get(9)?,
        created_unix_ms: r.get::<_, i64>(10)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
    })
}
