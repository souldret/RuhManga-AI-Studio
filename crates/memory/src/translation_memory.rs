//! Series-isolated Translation Memory (strictly distinct from Task 007 inference cache).
//!
//! Stores explicitly approved Turkish translations with provenance, supports
//! `ExactContextMatch`, `ExactSourceMatch`, `NormalizedSourceMatch`, and conservative `FuzzyMatch`,
//! plus FTS5 + exact multilingual search strictly scoped by `series_id`.

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, fts5_escape_query, now_unix_ms};

use crate::error::{MemoryError, MemoryResult};
use crate::normalize::{conservative_fuzzy_similarity, next_entity_id, normalize_search_key};
use crate::series::{bump_series_memory_revision, get_series_record};
use crate::types::{
    ApprovalStatus, SaveTmInput, TmMatchKind, TmMatchResult, TranslationMemoryEntry,
};

pub fn save_approved_translation(
    db: &StorageDatabase,
    input: SaveTmInput,
) -> MemoryResult<TranslationMemoryEntry> {
    let series = get_series_record(db, &input.series_id)?;
    let src = input.source_text.trim();
    let tr = input.approved_translation.trim();
    if src.is_empty() || tr.is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "source_text and approved_translation cannot be empty".to_owned(),
        });
    }
    let norm = normalize_search_key(src, false);
    let tm_id = next_entity_id("tm");
    let now = now_unix_ms();
    let chars_json = serde_json::to_string(&input.related_character_ids)?;
    let prov = input.provenance.as_deref().unwrap_or("user_approved");

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO translation_memory
             (tm_id, series_id, source_language, target_language, source_text, normalized_source_text,
              approved_translation, context_signature, related_character_ids_json, glossary_revision,
              chapter_id, chapter_order, page_id, region_id, editor_document_revision,
              approval_status, provenance, revision, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, 'turkish', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'approved', ?15, 1, ?16, ?16)",
            params![
                tm_id,
                input.series_id,
                input.source_language.trim(),
                src,
                norm,
                tr,
                input.context_signature.trim(),
                chars_json,
                series.memory_revision,
                input.chapter_id,
                input.chapter_order,
                input.page_id,
                input.region_id,
                input.editor_document_revision,
                prov,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        bump_series_memory_revision(tx, &input.series_id)?;
        Ok(())
    })?;

    get_tm_entry(db, &tm_id)
}

pub fn update_translation_memory(
    db: &StorageDatabase,
    tm_id: &str,
    new_translation: &str,
    approval_status: Option<ApprovalStatus>,
) -> MemoryResult<TranslationMemoryEntry> {
    let cur = get_tm_entry(db, tm_id)?;
    let clean = new_translation.trim();
    if clean.is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "approved_translation cannot be empty".to_owned(),
        });
    }
    let next_rev = cur.revision + 1;
    let next_status = approval_status.unwrap_or(cur.approval_status);
    let now = now_unix_ms();

    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE translation_memory
             SET approved_translation = ?2, approval_status = ?3, revision = ?4, updated_unix_ms = ?5
             WHERE tm_id = ?1",
            params![tm_id, clean, next_status.as_str(), next_rev, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        if clean != cur.approved_translation {
            let rev_id = next_entity_id("tmrev");
            tx.execute(
                "INSERT INTO translation_memory_revisions
                 (revision_id, tm_id, revision, previous_translation, new_translation, changed_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    rev_id,
                    tm_id,
                    next_rev,
                    cur.approved_translation,
                    clean,
                    now as i64
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        bump_series_memory_revision(tx, &cur.series_id)?;
        Ok(())
    })?;

    if clean != cur.approved_translation {
        crate::retrieval::invalidate_snapshots_referencing_entity(
            db,
            &cur.series_id,
            "translation_memory",
            tm_id,
            "Onaylı çeviri hafızası kaydı güncellendi.",
        )?;
    }

    get_tm_entry(db, tm_id)
}

pub fn get_tm_entry(db: &StorageDatabase, tm_id: &str) -> MemoryResult<TranslationMemoryEntry> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT tm_id, series_id, source_language, target_language, source_text,
                    normalized_source_text, approved_translation, context_signature,
                    related_character_ids_json, glossary_revision, chapter_id, chapter_order,
                    page_id, region_id, editor_document_revision, approval_status,
                    provenance, revision, created_unix_ms, updated_unix_ms
             FROM translation_memory WHERE tm_id = ?1",
            [tm_id],
            map_tm_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "translation_memory".to_owned(),
        id: tm_id.to_owned(),
    })
}

/// Lists/searches Translation Memory strictly isolated to `series_id`, combining FTS5 and
/// indexed exact/substring fallback for short CJK/Korean/Turkish queries.
pub fn search_translation_memory(
    db: &StorageDatabase,
    series_id: &str,
    query: Option<&str>,
    source_language: Option<&str>,
    limit: usize,
) -> MemoryResult<Vec<TranslationMemoryEntry>> {
    let max_rows = limit.clamp(1, 500) as i64;
    let lang = source_language
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));

    if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        // 1. Try fast FTS5 query scoped strictly to series_id!
        let fts_q = fts5_escape_query(q);
        if !fts_q.is_empty() && db.fts5_available() {
            let fts_hits = db.with_conn(|conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT tm.tm_id, tm.series_id, tm.source_language, tm.target_language,
                                tm.source_text, tm.normalized_source_text, tm.approved_translation,
                                tm.context_signature, tm.related_character_ids_json, tm.glossary_revision,
                                tm.chapter_id, tm.chapter_order, tm.page_id, tm.region_id,
                                tm.editor_document_revision, tm.approval_status, tm.provenance,
                                tm.revision, tm.created_unix_ms, tm.updated_unix_ms
                         FROM tm_fts
                         JOIN translation_memory tm ON tm.tm_id = tm_fts.tm_id
                         WHERE tm_fts.series_id = ?1 AND tm_fts MATCH ?2
                         ORDER BY tm.updated_unix_ms DESC
                         LIMIT ?3",
                    )
                    .map_err(StorageError::from_rusqlite)?;
                let rows = stmt
                    .query_map(params![series_id, fts_q, max_rows], map_tm_row)
                    .map_err(StorageError::from_rusqlite)?;
                let mut out = Vec::new();
                for item in rows {
                    let rec = item.map_err(StorageError::from_rusqlite)?;
                    if lang.is_none_or(|l| rec.source_language.eq_ignore_ascii_case(l)) {
                        out.push(rec);
                    }
                }
                Ok(out)
            })?;
            if !fts_hits.is_empty() {
                return Ok(fts_hits);
            }
        }

        // 2. Unicode substring fallback for short CJK/Korean tokens where unicode61 may not split compounds.
        let norm_q = normalize_search_key(q, false);
        let like_pat = format!("%{norm_q}%");
        return db
            .with_conn(|conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT tm_id, series_id, source_language, target_language, source_text,
                                normalized_source_text, approved_translation, context_signature,
                                related_character_ids_json, glossary_revision, chapter_id, chapter_order,
                                page_id, region_id, editor_document_revision, approval_status,
                                provenance, revision, created_unix_ms, updated_unix_ms
                         FROM translation_memory
                         WHERE series_id = ?1
                           AND (normalized_source_text LIKE ?2 OR approved_translation LIKE ?3)
                         ORDER BY updated_unix_ms DESC
                         LIMIT ?4",
                    )
                    .map_err(StorageError::from_rusqlite)?;
                let rows = stmt
                    .query_map(
                        params![series_id, like_pat, format!("%{q}%"), max_rows],
                        map_tm_row,
                    )
                    .map_err(StorageError::from_rusqlite)?;
                let mut out = Vec::new();
                for item in rows {
                    let rec = item.map_err(StorageError::from_rusqlite)?;
                    if lang.is_none_or(|l| rec.source_language.eq_ignore_ascii_case(l)) {
                        out.push(rec);
                    }
                }
                Ok(out)
            })
            .map_err(MemoryError::from);
    }

    // No query: return latest entries in series_id.
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT tm_id, series_id, source_language, target_language, source_text,
                        normalized_source_text, approved_translation, context_signature,
                        related_character_ids_json, glossary_revision, chapter_id, chapter_order,
                        page_id, region_id, editor_document_revision, approval_status,
                        provenance, revision, created_unix_ms, updated_unix_ms
                 FROM translation_memory
                 WHERE series_id = ?1
                 ORDER BY updated_unix_ms DESC
                 LIMIT ?2",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map(params![series_id, max_rows], map_tm_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in rows {
            let rec = item.map_err(StorageError::from_rusqlite)?;
            if lang.is_none_or(|l| rec.source_language.eq_ignore_ascii_case(l)) {
                out.push(rec);
            }
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

/// Retrieves top approved TM matches for `source_text` strictly within `series_id` + `source_language`
/// and obeying spoiler-aware `max_chapter_order` (never returns pending/rejected or future-chapter TM!).
pub fn match_translation_memory(
    db: &StorageDatabase,
    series_id: &str,
    source_language: &str,
    source_text: &str,
    context_signature: &str,
    max_chapter_order: Option<i64>,
    max_results: usize,
) -> MemoryResult<Vec<TmMatchResult>> {
    let norm = normalize_search_key(source_text, false);
    if norm.is_empty() {
        return Ok(Vec::new());
    }

    // Step 1: Indexed exact normalized lookup (O(log N) via `idx_tm_series_lang_norm`!).
    let exact_candidates: Vec<TranslationMemoryEntry> = db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT tm_id, series_id, source_language, target_language, source_text,
                        normalized_source_text, approved_translation, context_signature,
                        related_character_ids_json, glossary_revision, chapter_id, chapter_order,
                        page_id, region_id, editor_document_revision, approval_status,
                        provenance, revision, created_unix_ms, updated_unix_ms
                 FROM translation_memory
                 WHERE series_id = ?1
                   AND source_language = ?2
                   AND approval_status IN ('approved', 'locked')
                   AND normalized_source_text = ?3
                 LIMIT 16",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map(params![series_id, source_language, norm], map_tm_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;

    let mut matches = Vec::new();
    for entry in exact_candidates {
        if let (Some(max_ord), Some(ch_ord)) = (max_chapter_order, entry.chapter_order)
            && ch_ord > max_ord
        {
            continue;
        }
        let (kind, reason) = if !context_signature.is_empty()
            && entry.context_signature == context_signature
            && entry.source_text == source_text.trim()
        {
            (
                TmMatchKind::ExactContextMatch,
                "Aynı kaynak metin ve bağlam imzası eşleşti (onaylı).".to_owned(),
            )
        } else if entry.source_text == source_text.trim() {
            (
                TmMatchKind::ExactSourceMatch,
                "Aynı kaynak metin önceki onaylı çeviride bulundu (bağlam farklı olabilir)."
                    .to_owned(),
            )
        } else {
            (
                TmMatchKind::NormalizedSourceMatch,
                "Normalize edilmiş kaynak metin eşleşti (onaylı).".to_owned(),
            )
        };
        matches.push(TmMatchResult {
            entry,
            match_kind: kind,
            similarity: 1.0,
            reason,
        });
    }

    // Step 2: Bounded FTS5-prefiltered conservative fuzzy matching (never scans 100k rows blindly!).
    if matches.len() < max_results && source_text.chars().count() > 6 {
        let mut pool =
            search_translation_memory(db, series_id, Some(source_text), Some(source_language), 40)?;
        // Also check recent approved entries in the same series (bounded to 120 rows) for CJK fuzzy hits.
        let recent = db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT tm_id, series_id, source_language, target_language, source_text,
                            normalized_source_text, approved_translation, context_signature,
                            related_character_ids_json, glossary_revision, chapter_id, chapter_order,
                            page_id, region_id, editor_document_revision, approval_status,
                            provenance, revision, created_unix_ms, updated_unix_ms
                     FROM translation_memory
                     WHERE series_id = ?1
                       AND source_language = ?2
                       AND approval_status IN ('approved', 'locked')
                     ORDER BY updated_unix_ms DESC
                     LIMIT 120",
                )
                .map_err(StorageError::from_rusqlite)?;
            let rows = stmt
                .query_map(params![series_id, source_language], map_tm_row)
                .map_err(StorageError::from_rusqlite)?;
            let mut out = Vec::new();
            for item in rows {
                out.push(item.map_err(StorageError::from_rusqlite)?);
            }
            Ok(out)
        })?;
        pool.extend(recent);

        let mut seen: std::collections::HashSet<String> =
            matches.iter().map(|m| m.entry.tm_id.clone()).collect();
        for entry in pool {
            if !entry.approval_status.is_trusted_for_retrieval() {
                continue;
            }
            if !seen.insert(entry.tm_id.clone()) {
                continue;
            }
            if let (Some(max_ord), Some(ch_ord)) = (max_chapter_order, entry.chapter_order)
                && ch_ord > max_ord
            {
                continue;
            }
            let sim = conservative_fuzzy_similarity(source_text, &entry.source_text);
            if sim >= 0.72 {
                matches.push(TmMatchResult {
                    entry,
                    match_kind: TmMatchKind::FuzzyMatch,
                    similarity: sim,
                    reason: format!(
                        "Önceki onaylı çeviriyle yüksek metin benzerliği (skor {:.2}).",
                        sim
                    ),
                });
            }
        }
    }

    matches.sort_by(|a, b| {
        b.similarity
            .total_cmp(&a.similarity)
            .then_with(|| b.entry.updated_unix_ms.cmp(&a.entry.updated_unix_ms))
    });
    matches.truncate(max_results);
    Ok(matches)
}

fn map_tm_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<TranslationMemoryEntry> {
    let chars_raw: String = r.get(8)?;
    let related_character_ids: Vec<String> = serde_json::from_str(&chars_raw).unwrap_or_default();
    Ok(TranslationMemoryEntry {
        tm_id: r.get(0)?,
        series_id: r.get(1)?,
        source_language: r.get(2)?,
        target_language: r.get(3)?,
        source_text: r.get(4)?,
        normalized_source_text: r.get(5)?,
        approved_translation: r.get(6)?,
        context_signature: r.get(7)?,
        related_character_ids,
        glossary_revision: r.get(9)?,
        chapter_id: r.get(10)?,
        chapter_order: r.get(11)?,
        page_id: r.get(12)?,
        region_id: r.get(13)?,
        editor_document_revision: r.get(14)?,
        approval_status: ApprovalStatus::parse(&r.get::<_, String>(15)?),
        provenance: r.get(16)?,
        revision: r.get(17)?,
        created_unix_ms: r.get::<_, i64>(18)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(19)?.max(0) as u64,
    })
}
