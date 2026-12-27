//! Persistent scoped glossary (`Global`, `Series`, `Chapter`, `ContextSpecific`),
//! priority & locked-conflict resolution, revision history, Turkish suffix validation,
//! and dry-run transactional JSON/CSV import & export.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};
use ruhmanga_translation::{GLOSSARY_SCHEMA_VERSION, Glossary, GlossaryEntry, GlossaryTermType};

use crate::error::{MemoryError, MemoryResult};
use crate::normalize::{escape_csv_cell, next_entity_id, normalize_search_key, parse_csv_rows};
use crate::series::{bump_series_memory_revision, get_chapter, get_series_record};
use crate::types::{
    ApprovalStatus, CreateGlossaryInput, GlossaryCategory, GlossaryImportPolicy,
    GlossaryImportPreview, GlossaryImportReport, GlossaryRevisionRecord, GlossaryScope,
    PersistentGlossaryEntry, UpdateGlossaryInput, parse_translation_language,
};

pub const MAX_IMPORT_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub fn create_glossary_entry(
    db: &StorageDatabase,
    input: CreateGlossaryInput,
) -> MemoryResult<PersistentGlossaryEntry> {
    if input.scope == GlossaryScope::Global && input.series_id.is_some() {
        return Err(MemoryError::InvalidInput {
            detail: "global glossary entry cannot specify series_id".to_owned(),
        });
    }
    if input.scope != GlossaryScope::Global {
        let sid = input
            .series_id
            .as_deref()
            .ok_or_else(|| MemoryError::InvalidInput {
                detail: "non-global glossary entry requires series_id".to_owned(),
            })?;
        let _ = get_series_record(db, sid)?;
        if let Some(ref cid) = input.chapter_id {
            let ch = get_chapter(db, cid)?;
            if ch.series_id != sid {
                return Err(MemoryError::SeriesIsolationViolation {
                    detail: format!("chapter `{cid}` does not belong to series `{sid}`"),
                });
            }
        }
    }

    let src = input.source_term.trim();
    let tgt = input.approved_turkish_term.trim();
    if src.is_empty() || tgt.is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "source_term and approved_turkish_term cannot be empty".to_owned(),
        });
    }

    let norm = normalize_search_key(src, input.case_sensitive);
    let entry_id = next_entity_id("gls");
    let now = now_unix_ms();
    let status = if input.locked {
        ApprovalStatus::Locked
    } else {
        input.approval_status.unwrap_or(ApprovalStatus::Approved)
    };
    let alts_json = serde_json::to_string(&input.alternative_translations)?;

    db.with_transaction(|tx| {
        // Check locked global vs locked series conflict (NEVER silently overwrite!).
        if input.scope == GlossaryScope::Series
            && let Some(ref sid) = input.series_id
        {
            let locked_global: Option<(String, String)> = tx
                .query_row(
                    "SELECT entry_id, approved_turkish_term FROM glossary_entries
                     WHERE scope = 'global' AND locked = 1 AND normalized_source_key = ?1
                       AND approved_turkish_term != ?2 LIMIT 1",
                    params![norm, tgt],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(StorageError::from_rusqlite)?;
            if let Some((gid, g_val)) = locked_global {
                let cfl_id = next_entity_id("cfl");
                tx.execute(
                    "INSERT INTO memory_conflicts
                     (conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                      existing_value, proposed_value, reason, status, created_unix_ms, updated_unix_ms)
                     VALUES (?1, ?2, 'glossary', ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
                    params![
                        cfl_id,
                        sid,
                        gid,
                        src,
                        g_val,
                        tgt,
                        "Kilitli küresel sözlük terimi ile seri sözlüğü çelişiyor; kullanıcı kararı gerekli.",
                        now as i64,
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
        }

        tx.execute(
            "INSERT INTO glossary_entries
             (entry_id, scope, series_id, chapter_id, source_term, normalized_source_key,
              source_language, approved_turkish_term, alternative_translations_json, category,
              notes, case_sensitive, locked, approval_status, priority,
              effective_from_chapter_order, effective_to_chapter_order, provenance,
              revision, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 'user_created', 1, ?18, ?18)",
            params![
                entry_id,
                input.scope.as_str(),
                input.series_id,
                input.chapter_id,
                src,
                norm,
                input.source_language.trim(),
                tgt,
                alts_json,
                input.category.as_str(),
                input.notes.trim(),
                i64::from(input.case_sensitive),
                i64::from(input.locked),
                status.as_str(),
                input.priority,
                input.effective_from_chapter_order,
                input.effective_to_chapter_order,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        if let Some(ref sid) = input.series_id {
            bump_series_memory_revision(tx, sid)?;
        }
        Ok(())
    })?;

    get_glossary_entry(db, &entry_id)
}

pub fn update_glossary_entry(
    db: &StorageDatabase,
    entry_id: &str,
    input: UpdateGlossaryInput,
) -> MemoryResult<PersistentGlossaryEntry> {
    let mut cur = get_glossary_entry(db, entry_id)?;
    let target_changed = input
        .approved_turkish_term
        .as_deref()
        .is_some_and(|t| t.trim() != cur.approved_turkish_term);

    if cur.locked && !input.allow_locked_override && target_changed {
        return Err(MemoryError::LockedEntryProtected {
            id: entry_id.to_owned(),
        });
    }

    let prev_term = cur.approved_turkish_term.clone();
    if let Some(t) = input.approved_turkish_term {
        if t.trim().is_empty() {
            return Err(MemoryError::InvalidInput {
                detail: "approved_turkish_term cannot be empty".to_owned(),
            });
        }
        cur.approved_turkish_term = t.trim().to_owned();
    }
    if let Some(alts) = input.alternative_translations {
        cur.alternative_translations = alts;
    }
    if let Some(cat) = input.category {
        cur.category = cat;
    }
    if let Some(n) = input.notes {
        cur.notes = n.trim().to_owned();
    }
    if let Some(l) = input.locked {
        cur.locked = l;
    }
    if let Some(st) = input.approval_status {
        cur.approval_status = st;
    } else if cur.locked {
        cur.approval_status = ApprovalStatus::Locked;
    }
    if let Some(p) = input.priority {
        cur.priority = p;
    }
    if let Some(ef) = input.effective_from_chapter_order {
        cur.effective_from_chapter_order = ef;
    }
    if let Some(et) = input.effective_to_chapter_order {
        cur.effective_to_chapter_order = et;
    }

    let next_rev = cur.revision + 1;
    let now = now_unix_ms();
    let alts_json = serde_json::to_string(&cur.alternative_translations)?;

    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE glossary_entries SET
               approved_turkish_term = ?2, alternative_translations_json = ?3, category = ?4,
               notes = ?5, locked = ?6, approval_status = ?7, priority = ?8,
               effective_from_chapter_order = ?9, effective_to_chapter_order = ?10,
               revision = ?11, updated_unix_ms = ?12
             WHERE entry_id = ?1",
            params![
                entry_id,
                cur.approved_turkish_term,
                alts_json,
                cur.category.as_str(),
                cur.notes,
                i64::from(cur.locked),
                cur.approval_status.as_str(),
                cur.priority,
                cur.effective_from_chapter_order,
                cur.effective_to_chapter_order,
                next_rev,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        if target_changed {
            let rev_id = next_entity_id("grev");
            tx.execute(
                "INSERT INTO glossary_revisions
                 (revision_id, entry_id, revision, previous_turkish_term, new_turkish_term, reason, changed_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    rev_id,
                    entry_id,
                    next_rev,
                    prev_term,
                    cur.approved_turkish_term,
                    input.reason.trim(),
                    now as i64,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        }

        if let Some(ref sid) = cur.series_id {
            bump_series_memory_revision(tx, sid)?;
        }
        Ok(())
    })?;

    if target_changed && let Some(ref sid) = cur.series_id {
        crate::retrieval::invalidate_snapshots_referencing_entity(
            db,
            sid,
            "glossary",
            entry_id,
            &format!(
                "Sözlük terimi `{}` güncellendi (`{}` -> `{}`).",
                cur.source_term, prev_term, cur.approved_turkish_term
            ),
        )?;
    }

    get_glossary_entry(db, entry_id)
}

pub fn get_glossary_entry(
    db: &StorageDatabase,
    entry_id: &str,
) -> MemoryResult<PersistentGlossaryEntry> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT entry_id, scope, series_id, chapter_id, source_term, normalized_source_key,
                    source_language, approved_turkish_term, alternative_translations_json, category,
                    notes, case_sensitive, locked, approval_status, priority,
                    effective_from_chapter_order, effective_to_chapter_order, provenance,
                    revision, created_unix_ms, updated_unix_ms
             FROM glossary_entries WHERE entry_id = ?1",
            [entry_id],
            map_glossary_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "glossary_entry".to_owned(),
        id: entry_id.to_owned(),
    })
}

pub fn list_glossary_entries(
    db: &StorageDatabase,
    series_id: Option<&str>,
    include_global: bool,
    query: Option<&str>,
    category: Option<GlossaryCategory>,
    locked_only: bool,
) -> MemoryResult<Vec<PersistentGlossaryEntry>> {
    let rows = db.with_conn(|conn| {
        let mut out = Vec::new();
        if let Some(sid) = series_id {
            let sql = if include_global {
                "SELECT entry_id, scope, series_id, chapter_id, source_term, normalized_source_key,
                        source_language, approved_turkish_term, alternative_translations_json, category,
                        notes, case_sensitive, locked, approval_status, priority,
                        effective_from_chapter_order, effective_to_chapter_order, provenance,
                        revision, created_unix_ms, updated_unix_ms
                 FROM glossary_entries
                 WHERE series_id = ?1 OR scope = 'global'
                 ORDER BY locked DESC, priority DESC, updated_unix_ms DESC"
            } else {
                "SELECT entry_id, scope, series_id, chapter_id, source_term, normalized_source_key,
                        source_language, approved_turkish_term, alternative_translations_json, category,
                        notes, case_sensitive, locked, approval_status, priority,
                        effective_from_chapter_order, effective_to_chapter_order, provenance,
                        revision, created_unix_ms, updated_unix_ms
                 FROM glossary_entries
                 WHERE series_id = ?1
                 ORDER BY locked DESC, priority DESC, updated_unix_ms DESC"
            };
            let mut stmt = conn.prepare(sql).map_err(StorageError::from_rusqlite)?;
            let mapped = stmt
                .query_map([sid], map_glossary_row)
                .map_err(StorageError::from_rusqlite)?;
            for item in mapped {
                out.push(item.map_err(StorageError::from_rusqlite)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT entry_id, scope, series_id, chapter_id, source_term, normalized_source_key,
                            source_language, approved_turkish_term, alternative_translations_json, category,
                            notes, case_sensitive, locked, approval_status, priority,
                            effective_from_chapter_order, effective_to_chapter_order, provenance,
                            revision, created_unix_ms, updated_unix_ms
                     FROM glossary_entries
                     WHERE scope = 'global'
                     ORDER BY locked DESC, priority DESC, updated_unix_ms DESC",
                )
                .map_err(StorageError::from_rusqlite)?;
            let mapped = stmt
                .query_map([], map_glossary_row)
                .map_err(StorageError::from_rusqlite)?;
            for item in mapped {
                out.push(item.map_err(StorageError::from_rusqlite)?);
            }
        }
        Ok(out)
    })?;

    let q_norm = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| normalize_search_key(s, false));

    Ok(rows
        .into_iter()
        .filter(|e| {
            if locked_only && !e.locked {
                return false;
            }
            if let Some(cat) = category
                && e.category != cat
            {
                return false;
            }
            if let Some(ref q) = q_norm {
                return e.normalized_source_key.contains(q)
                    || normalize_search_key(&e.approved_turkish_term, false).contains(q)
                    || normalize_search_key(&e.notes, false).contains(q);
            }
            true
        })
        .collect())
}

pub fn list_glossary_revisions(
    db: &StorageDatabase,
    entry_id: &str,
) -> MemoryResult<Vec<GlossaryRevisionRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT revision_id, entry_id, revision, previous_turkish_term, new_turkish_term,
                        reason, changed_unix_ms
                 FROM glossary_revisions WHERE entry_id = ?1 ORDER BY revision DESC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([entry_id], |r| {
                Ok(GlossaryRevisionRecord {
                    revision_id: r.get(0)?,
                    entry_id: r.get(1)?,
                    revision: r.get(2)?,
                    previous_turkish_term: r.get(3)?,
                    new_turkish_term: r.get(4)?,
                    reason: r.get(5)?,
                    changed_unix_ms: r.get::<_, i64>(6)?.max(0) as u64,
                })
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

/// Resolves the effective approved glossary for `(series_id, chapter_id, chapter_order)`
/// obeying strict precedence:
/// `Locked > Chapter > Series > Global` (while flagging locked-global vs locked-series conflicts!).
pub fn resolve_effective_glossary(
    db: &StorageDatabase,
    series_id: &str,
    chapter_id: Option<&str>,
    chapter_order: Option<i64>,
    source_language: Option<&str>,
) -> MemoryResult<Vec<PersistentGlossaryEntry>> {
    let candidates = list_glossary_entries(db, Some(series_id), true, None, None, false)?;
    let lang_filter = source_language
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));

    // Group by normalized source key and pick highest precedence applicable entry!
    let mut best_by_key: HashMap<String, PersistentGlossaryEntry> = HashMap::new();
    for entry in candidates {
        if !entry.approval_status.is_trusted_for_retrieval() {
            continue;
        }
        if let Some(req_lang) = lang_filter
            && !entry.source_language.eq_ignore_ascii_case("auto")
            && !entry.source_language.eq_ignore_ascii_case(req_lang)
        {
            continue;
        }
        // Chapter-specific scope applies ONLY to its chapter (never retrofits older chapters!).
        if entry.scope == GlossaryScope::Chapter && entry.chapter_id.as_deref() != chapter_id {
            continue;
        }
        // Effective chapter range enforcement (`Chapter 1-20` vs `Chapter 21+`)
        if let Some(ord) = chapter_order {
            if let Some(from) = entry.effective_from_chapter_order
                && ord < from
            {
                continue;
            }
            if let Some(to) = entry.effective_to_chapter_order
                && ord > to
            {
                continue;
            }
        }

        let rank = precedence_rank(&entry);
        match best_by_key.get(&entry.normalized_source_key) {
            Some(existing) if precedence_rank(existing) >= rank => {}
            _ => {
                best_by_key.insert(entry.normalized_source_key.clone(), entry);
            }
        }
    }

    let mut resolved: Vec<PersistentGlossaryEntry> = best_by_key.into_values().collect();
    resolved.sort_by(|a, b| {
        b.locked
            .cmp(&a.locked)
            .then_with(|| {
                b.source_term
                    .chars()
                    .count()
                    .cmp(&a.source_term.chars().count())
            })
            .then_with(|| a.source_term.cmp(&b.source_term))
    });
    Ok(resolved)
}

fn precedence_rank(e: &PersistentGlossaryEntry) -> (u8, u8, i64, i64) {
    let scope_score = match e.scope {
        GlossaryScope::ContextSpecific => 4,
        GlossaryScope::Chapter => 3,
        GlossaryScope::Series => 2,
        GlossaryScope::Global => 1,
    };
    let locked_score = u8::from(e.locked);
    // Series/Chapter specificity wins over Global unless Global is locked and Series is unlocked.
    (locked_score, scope_score, e.priority, e.revision)
}

/// Converts resolved persistent entries into Task 007 `ruhmanga_translation::Glossary`.
#[must_use]
pub fn to_translation_glossary(series_id: &str, entries: &[PersistentGlossaryEntry]) -> Glossary {
    let mapped = entries
        .iter()
        .map(|e| GlossaryEntry {
            source: e.source_term.clone(),
            target: e.approved_turkish_term.clone(),
            language: parse_translation_language(&e.source_language),
            locked: e.locked,
            term_type: map_category_to_term_type(e.category),
            case_sensitive: e.case_sensitive,
            context_note: if e.notes.is_empty() {
                None
            } else {
                Some(e.notes.clone())
            },
        })
        .collect();
    Glossary {
        schema_version: GLOSSARY_SCHEMA_VERSION,
        series_id: series_id.to_owned(),
        entries: mapped,
    }
}

fn map_category_to_term_type(cat: GlossaryCategory) -> GlossaryTermType {
    match cat {
        GlossaryCategory::Character => GlossaryTermType::Character,
        GlossaryCategory::Title | GlossaryCategory::Honorific => GlossaryTermType::Title,
        GlossaryCategory::Organization | GlossaryCategory::Sect => GlossaryTermType::Organization,
        GlossaryCategory::Location => GlossaryTermType::Place,
        GlossaryCategory::Skill => GlossaryTermType::Skill,
        GlossaryCategory::Item | GlossaryCategory::Weapon => GlossaryTermType::Item,
        GlossaryCategory::Rank => GlossaryTermType::Rank,
        GlossaryCategory::CultivationRealm => GlossaryTermType::CultivationLevel,
        GlossaryCategory::SystemTerm => GlossaryTermType::SystemTerm,
        _ => GlossaryTermType::CustomPhrase,
    }
}

// ---------------------------------------------------------------------------
// Dry-Run Preview & Transactional JSON / UTF-8 CSV Import & Export
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ParsedImportRow {
    source_term: String,
    turkish_term: String,
    source_language: String,
    category: GlossaryCategory,
    locked: bool,
    notes: String,
}

fn parse_import_payload(raw: &str, is_csv: bool) -> (Vec<ParsedImportRow>, Vec<String>) {
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    if is_csv {
        match parse_csv_rows(raw) {
            Err(e) => errors.push(format!("CSV parse error: {e}")),
            Ok(grid) => {
                if grid.is_empty() {
                    errors.push("CSV file is empty".to_owned());
                    return (rows, errors);
                }
                let start_idx = if grid[0].first().is_some_and(|h| {
                    h.trim().eq_ignore_ascii_case("source_term")
                        || h.trim().eq_ignore_ascii_case("source")
                }) {
                    1
                } else {
                    0
                };
                for (i, cols) in grid.iter().enumerate().skip(start_idx) {
                    if cols.len() < 2 {
                        errors.push(format!("row {}: expected at least 2 columns", i + 1));
                        continue;
                    }
                    let src = cols[0].trim();
                    let tgt = cols[1].trim();
                    if src.is_empty() || tgt.is_empty() {
                        errors.push(format!("row {}: empty source or target term", i + 1));
                        continue;
                    }
                    let lang = cols.get(2).map_or("auto", |s| s.trim());
                    let cat = cols.get(3).map_or(GlossaryCategory::Custom, |s| {
                        GlossaryCategory::parse(s.trim())
                    });
                    let locked = cols.get(4).is_some_and(|s| {
                        matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
                    });
                    let notes = cols.get(5).map(|s| s.trim().to_owned()).unwrap_or_default();
                    rows.push(ParsedImportRow {
                        source_term: src.to_owned(),
                        turkish_term: tgt.to_owned(),
                        source_language: if lang.is_empty() {
                            "auto".to_owned()
                        } else {
                            lang.to_owned()
                        },
                        category: cat,
                        locked,
                        notes,
                    });
                }
            }
        }
    } else {
        // Supports BOTH Task 007 Glossary JSON AND Task 014 persistent entry arrays!
        if let Ok((legacy, _)) = Glossary::from_json_str(raw) {
            for e in legacy.entries {
                rows.push(ParsedImportRow {
                    source_term: e.source,
                    turkish_term: e.target,
                    source_language: e.language.map_or_else(
                        || "auto".to_owned(),
                        |l| format!("{l:?}").to_ascii_lowercase(),
                    ),
                    category: GlossaryCategory::parse(
                        &format!("{:?}", e.term_type).to_ascii_lowercase(),
                    ),
                    locked: e.locked,
                    notes: e.context_note.unwrap_or_default(),
                });
            }
        } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
            let arr = v
                .get("entries")
                .and_then(|e| e.as_array())
                .or_else(|| v.as_array());
            if let Some(items) = arr {
                for (idx, item) in items.iter().enumerate() {
                    let src = item
                        .get("source_term")
                        .or_else(|| item.get("source"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .trim();
                    let tgt = item
                        .get("approved_turkish_term")
                        .or_else(|| item.get("target"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .trim();
                    if src.is_empty() || tgt.is_empty() {
                        errors.push(format!("entry {}: missing source or target", idx + 1));
                        continue;
                    }
                    let lang = item
                        .get("source_language")
                        .or_else(|| item.get("language"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("auto");
                    let cat = item
                        .get("category")
                        .or_else(|| item.get("type"))
                        .and_then(|s| s.as_str())
                        .map_or(GlossaryCategory::Custom, GlossaryCategory::parse);
                    let locked = item
                        .get("locked")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);
                    let notes = item
                        .get("notes")
                        .or_else(|| item.get("context_note"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_owned();
                    rows.push(ParsedImportRow {
                        source_term: src.to_owned(),
                        turkish_term: tgt.to_owned(),
                        source_language: lang.to_owned(),
                        category: cat,
                        locked,
                        notes,
                    });
                }
            } else {
                errors.push("JSON must contain an array or `entries` list".to_owned());
            }
        } else {
            errors.push("invalid JSON payload".to_owned());
        }
    }
    (rows, errors)
}

pub fn preview_glossary_import(
    db: &StorageDatabase,
    series_id: Option<&str>,
    raw: &str,
    is_csv: bool,
) -> MemoryResult<GlossaryImportPreview> {
    if (raw.len() as u64) > MAX_IMPORT_FILE_BYTES {
        return Err(MemoryError::ImportExport {
            detail: format!(
                "import payload exceeds maximum {} bytes",
                MAX_IMPORT_FILE_BYTES
            ),
        });
    }
    let existing = list_glossary_entries(db, series_id, false, None, None, false)?;
    let by_key: HashMap<String, PersistentGlossaryEntry> = existing
        .into_iter()
        .map(|e| (e.normalized_source_key.clone(), e))
        .collect();

    let (parsed, invalid_rows) = parse_import_payload(raw, is_csv);
    let mut new_entries = 0usize;
    let mut duplicate_entries = 0usize;
    let mut conflicting_entries = 0usize;
    let mut locked_conflicts = 0usize;

    for row in &parsed {
        let key = normalize_search_key(&row.source_term, false);
        match by_key.get(&key) {
            None => new_entries += 1,
            Some(ex) if ex.approved_turkish_term == row.turkish_term => duplicate_entries += 1,
            Some(ex) => {
                conflicting_entries += 1;
                if ex.locked {
                    locked_conflicts += 1;
                }
            }
        }
    }

    Ok(GlossaryImportPreview {
        total_rows: parsed.len() + invalid_rows.len(),
        new_entries,
        duplicate_entries,
        conflicting_entries,
        locked_conflicts,
        invalid_rows,
    })
}

pub fn import_glossary(
    db: &StorageDatabase,
    series_id: Option<&str>,
    raw: &str,
    is_csv: bool,
    policy: GlossaryImportPolicy,
) -> MemoryResult<GlossaryImportReport> {
    if (raw.len() as u64) > MAX_IMPORT_FILE_BYTES {
        return Err(MemoryError::ImportExport {
            detail: "import payload exceeds size limit".to_owned(),
        });
    }
    let scope = if let Some(sid) = series_id {
        let _ = get_series_record(db, sid)?;
        GlossaryScope::Series
    } else {
        GlossaryScope::Global
    };

    let (parsed, invalid_rows) = parse_import_payload(raw, is_csv);
    if !invalid_rows.is_empty() {
        return Err(MemoryError::ImportExport {
            detail: format!(
                "import aborted atomically due to {} invalid row(s): {}",
                invalid_rows.len(),
                invalid_rows[0]
            ),
        });
    }

    let existing = list_glossary_entries(db, series_id, false, None, None, false)?;
    let by_key: HashMap<String, PersistentGlossaryEntry> = existing
        .into_iter()
        .map(|e| (e.normalized_source_key.clone(), e))
        .collect();

    let now = now_unix_ms();
    let mut report = GlossaryImportReport {
        inserted: 0,
        updated: 0,
        skipped: 0,
        conflicts_created: 0,
        locked_protected: 0,
    };

    db.with_transaction(|tx| {
        for row in &parsed {
            let key = normalize_search_key(&row.source_term, false);
            match by_key.get(&key) {
                None => {
                    let eid = next_entity_id("gls");
                    let status = if row.locked { "locked" } else { "approved" };
                    tx.execute(
                        "INSERT INTO glossary_entries
                         (entry_id, scope, series_id, source_term, normalized_source_key,
                          source_language, approved_turkish_term, category, notes, locked,
                          approval_status, provenance, revision, created_unix_ms, updated_unix_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'imported', 1, ?12, ?12)",
                        params![
                            eid,
                            scope.as_str(),
                            series_id,
                            row.source_term,
                            key,
                            row.source_language,
                            row.turkish_term,
                            row.category.as_str(),
                            row.notes,
                            i64::from(row.locked),
                            status,
                            now as i64,
                        ],
                    )
                    .map_err(StorageError::from_rusqlite)?;
                    report.inserted += 1;
                }
                Some(ex) if ex.approved_turkish_term == row.turkish_term => {
                    report.skipped += 1;
                }
                Some(ex) => {
                    // NEVER silently overwrite a locked glossary entry — even under ExplicitReplace!
                    if ex.locked {
                        report.locked_protected += 1;
                        if let Some(sid) = series_id {
                            let cfl_id = next_entity_id("cfl");
                            tx.execute(
                                "INSERT INTO memory_conflicts
                                 (conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                                  existing_value, proposed_value, reason, status, created_unix_ms, updated_unix_ms)
                                 VALUES (?1, ?2, 'glossary', ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
                                params![
                                    cfl_id,
                                    sid,
                                    ex.entry_id,
                                    row.source_term,
                                    ex.approved_turkish_term,
                                    row.turkish_term,
                                    "İçe aktarılan terim kilitli sözlük kaydıyla çelişiyor; kilitli kayıt korundu.",
                                    now as i64,
                                ],
                            )
                            .map_err(StorageError::from_rusqlite)?;
                            report.conflicts_created += 1;
                        }
                        continue;
                    }
                    match policy {
                        GlossaryImportPolicy::SkipExisting
                        | GlossaryImportPolicy::MergeNonConflicting => {
                            report.skipped += 1;
                        }
                        GlossaryImportPolicy::ReviewConflicts => {
                            if let Some(sid) = series_id {
                                let cfl_id = next_entity_id("cfl");
                                tx.execute(
                                    "INSERT INTO memory_conflicts
                                     (conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                                      existing_value, proposed_value, reason, status, created_unix_ms, updated_unix_ms)
                                     VALUES (?1, ?2, 'glossary', ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
                                    params![
                                        cfl_id,
                                        sid,
                                        ex.entry_id,
                                        row.source_term,
                                        ex.approved_turkish_term,
                                        row.turkish_term,
                                        "İçe aktarma çelişkisi kullanıcı incelemesine alındı.",
                                        now as i64,
                                    ],
                                )
                                .map_err(StorageError::from_rusqlite)?;
                                report.conflicts_created += 1;
                            } else {
                                report.skipped += 1;
                            }
                        }
                        GlossaryImportPolicy::ExplicitReplace => {
                            let next_rev = ex.revision + 1;
                            tx.execute(
                                "UPDATE glossary_entries
                                 SET approved_turkish_term = ?2, notes = ?3, revision = ?4, updated_unix_ms = ?5
                                 WHERE entry_id = ?1",
                                params![
                                    ex.entry_id,
                                    row.turkish_term,
                                    row.notes,
                                    next_rev,
                                    now as i64,
                                ],
                            )
                            .map_err(StorageError::from_rusqlite)?;
                            let rev_id = next_entity_id("grev");
                            tx.execute(
                                "INSERT INTO glossary_revisions
                                 (revision_id, entry_id, revision, previous_turkish_term, new_turkish_term, reason, changed_unix_ms)
                                 VALUES (?1, ?2, ?3, ?4, ?5, 'explicit_replace_import', ?6)",
                                params![
                                    rev_id,
                                    ex.entry_id,
                                    next_rev,
                                    ex.approved_turkish_term,
                                    row.turkish_term,
                                    now as i64,
                                ],
                            )
                            .map_err(StorageError::from_rusqlite)?;
                            report.updated += 1;
                        }
                    }
                }
            }
        }
        if let Some(sid) = series_id {
            bump_series_memory_revision(tx, sid)?;
        }
        Ok(())
    })?;

    Ok(report)
}

pub fn export_glossary_string(
    db: &StorageDatabase,
    series_id: Option<&str>,
    as_csv: bool,
) -> MemoryResult<String> {
    let entries = list_glossary_entries(db, series_id, false, None, None, false)?;
    if as_csv {
        let mut out = String::from(
            "source_term,approved_turkish_term,source_language,category,locked,notes\n",
        );
        for e in entries {
            out.push_str(&format!(
                "{},{},{},{},{},{}\n",
                escape_csv_cell(&e.source_term),
                escape_csv_cell(&e.approved_turkish_term),
                escape_csv_cell(&e.source_language),
                escape_csv_cell(e.category.as_str()),
                e.locked,
                escape_csv_cell(&e.notes),
            ));
        }
        Ok(out)
    } else {
        let payload = serde_json::json!({
            "schema_version": GLOSSARY_SCHEMA_VERSION,
            "series_id": series_id.unwrap_or("global"),
            "entries": entries.iter().map(|e| serde_json::json!({
                "source": e.source_term,
                "target": e.approved_turkish_term,
                "source_term": e.source_term,
                "approved_turkish_term": e.approved_turkish_term,
                "language": parse_translation_language(&e.source_language),
                "source_language": e.source_language,
                "category": e.category,
                "type": map_category_to_term_type(e.category),
                "locked": e.locked,
                "case_sensitive": e.case_sensitive,
                "context_note": if e.notes.is_empty() { None } else { Some(&e.notes) },
                "notes": e.notes,
                "scope": e.scope,
                "revision": e.revision,
            })).collect::<Vec<_>>(),
        });
        Ok(serde_json::to_string_pretty(&payload)?)
    }
}

pub fn export_glossary_to_file(
    db: &StorageDatabase,
    series_id: Option<&str>,
    destination: &Path,
    as_csv: bool,
) -> MemoryResult<usize> {
    let data = export_glossary_string(db, series_id, as_csv)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| MemoryError::io(parent, e))?;
    }
    fs::write(destination, data.as_bytes()).map_err(|e| MemoryError::io(destination, e))?;
    Ok(data.len())
}

fn map_glossary_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<PersistentGlossaryEntry> {
    let alts_raw: String = r.get(8)?;
    let alternative_translations: Vec<String> = serde_json::from_str(&alts_raw).unwrap_or_default();
    Ok(PersistentGlossaryEntry {
        entry_id: r.get(0)?,
        scope: GlossaryScope::parse(&r.get::<_, String>(1)?),
        series_id: r.get(2)?,
        chapter_id: r.get(3)?,
        source_term: r.get(4)?,
        normalized_source_key: r.get(5)?,
        source_language: r.get(6)?,
        approved_turkish_term: r.get(7)?,
        alternative_translations,
        category: GlossaryCategory::parse(&r.get::<_, String>(9)?),
        notes: r.get(10)?,
        case_sensitive: r.get::<_, i64>(11)? != 0,
        locked: r.get::<_, i64>(12)? != 0,
        approval_status: ApprovalStatus::parse(&r.get::<_, String>(13)?),
        priority: r.get(14)?,
        effective_from_chapter_order: r.get(15)?,
        effective_to_chapter_order: r.get(16)?,
        provenance: r.get(17)?,
        revision: r.get(18)?,
        created_unix_ms: r.get::<_, i64>(19)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(20)?.max(0) as u64,
    })
}
