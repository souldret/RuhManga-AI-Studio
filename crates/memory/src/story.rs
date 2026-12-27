//! Story memory (chapter summaries, verified story facts), AI/heuristic candidate extraction,
//! strict human approval & conflict resolution workflow, and versioned Series Memory export/import.

use std::collections::HashMap;

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms, sha256_str_hex};

use crate::characters::{create_character, list_characters};
use crate::error::{MemoryError, MemoryResult};
use crate::glossary::{create_glossary_entry, list_glossary_entries, update_glossary_entry};
use crate::normalize::{next_entity_id, normalize_search_key};
use crate::series::{
    bump_series_memory_revision, get_chapter, get_series_record, get_series_settings,
};
use crate::translation_memory::{save_approved_translation, search_translation_memory};
use crate::types::{
    ApprovalStatus, CandidateKind, ChapterSummaryRecord, ConflictResolution, CreateCharacterInput,
    CreateGlossaryInput, CreateStoryFactInput, GlossaryCategory, GlossaryScope, MemoryCandidate,
    MemoryConflict, SERIES_EXPORT_SCHEMA_VERSION, SaveChapterSummaryInput, SaveTmInput,
    SeriesMemoryExportBundle, SeriesMemoryExportOptions, StoryFactRecord, UpdateGlossaryInput,
};

// ---------------------------------------------------------------------------
// Chapter Summaries & Story Facts
// ---------------------------------------------------------------------------

pub fn save_chapter_summary(
    db: &StorageDatabase,
    input: SaveChapterSummaryInput,
) -> MemoryResult<ChapterSummaryRecord> {
    let ch = get_chapter(db, &input.chapter_id)?;
    if ch.series_id != input.series_id {
        return Err(MemoryError::SeriesIsolationViolation {
            detail: format!(
                "chapter `{}` belongs to series `{}`, not `{}`",
                ch.chapter_id, ch.series_id, input.series_id
            ),
        });
    }
    if input.summary_text.trim().is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "chapter summary_text cannot be empty".to_owned(),
        });
    }
    let status = input.approval_status.unwrap_or(ApprovalStatus::Approved);
    let now = now_unix_ms();
    let summary_id = next_entity_id("sum");

    let key_events = serde_json::to_string(&input.key_events)?;
    let mentioned = serde_json::to_string(&input.mentioned_characters)?;
    let new_terms = serde_json::to_string(&input.new_terminology)?;
    let rels = serde_json::to_string(&input.confirmed_relationships)?;
    let unres = serde_json::to_string(&input.unresolved_questions)?;

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO chapter_summaries
             (summary_id, series_id, chapter_id, chapter_order, summary_text, key_events_json,
              mentioned_characters_json, new_terminology_json, confirmed_relationships_json,
              unresolved_questions_json, approval_status, model_provenance, revision,
              created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1, ?13, ?13)
             ON CONFLICT(chapter_id) DO UPDATE SET
               summary_text = excluded.summary_text,
               key_events_json = excluded.key_events_json,
               mentioned_characters_json = excluded.mentioned_characters_json,
               new_terminology_json = excluded.new_terminology_json,
               confirmed_relationships_json = excluded.confirmed_relationships_json,
               unresolved_questions_json = excluded.unresolved_questions_json,
               approval_status = excluded.approval_status,
               model_provenance = excluded.model_provenance,
               revision = chapter_summaries.revision + 1,
               updated_unix_ms = excluded.updated_unix_ms",
            params![
                summary_id,
                input.series_id,
                input.chapter_id,
                ch.chronological_order,
                input.summary_text.trim(),
                key_events,
                mentioned,
                new_terms,
                rels,
                unres,
                status.as_str(),
                input.model_provenance,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        let ch_sum_st = if status.is_trusted_for_retrieval() {
            "approved"
        } else {
            "candidate"
        };
        tx.execute(
            "UPDATE chapters SET summary_status = ?2, updated_unix_ms = ?3 WHERE chapter_id = ?1",
            params![input.chapter_id, ch_sum_st, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        bump_series_memory_revision(tx, &input.series_id)?;
        Ok(())
    })?;

    get_chapter_summary(db, &input.chapter_id)?.ok_or_else(|| MemoryError::NotFound {
        entity: "chapter_summary".to_owned(),
        id: input.chapter_id,
    })
}

pub fn get_chapter_summary(
    db: &StorageDatabase,
    chapter_id: &str,
) -> MemoryResult<Option<ChapterSummaryRecord>> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT summary_id, series_id, chapter_id, chapter_order, summary_text,
                    key_events_json, mentioned_characters_json, new_terminology_json,
                    confirmed_relationships_json, unresolved_questions_json,
                    approval_status, model_provenance, revision, created_unix_ms, updated_unix_ms
             FROM chapter_summaries WHERE chapter_id = ?1",
            [chapter_id],
            map_summary_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(MemoryError::from)
}

pub fn list_chapter_summaries(
    db: &StorageDatabase,
    series_id: &str,
) -> MemoryResult<Vec<ChapterSummaryRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT summary_id, series_id, chapter_id, chapter_order, summary_text,
                        key_events_json, mentioned_characters_json, new_terminology_json,
                        confirmed_relationships_json, unresolved_questions_json,
                        approval_status, model_provenance, revision, created_unix_ms, updated_unix_ms
                 FROM chapter_summaries
                 WHERE series_id = ?1
                 ORDER BY chapter_order ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([series_id], map_summary_row)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

pub fn create_story_fact(
    db: &StorageDatabase,
    input: CreateStoryFactInput,
) -> MemoryResult<StoryFactRecord> {
    let _ = get_series_record(db, &input.series_id)?;
    if input.statement.trim().is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "story fact statement cannot be empty".to_owned(),
        });
    }
    let fact_id = next_entity_id("fct");
    let now = now_unix_ms();
    let status = input.approval_status.unwrap_or(ApprovalStatus::Approved);
    let chars_json = serde_json::to_string(&input.related_characters)?;
    let orgs_json = serde_json::to_string(&input.related_organizations)?;

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO story_facts
             (fact_id, series_id, statement, related_characters_json, related_organizations_json,
              first_confirmed_chapter_order, effective_to_chapter_order, approval_status,
              provenance, revision, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'user_created', 1, ?9, ?9)",
            params![
                fact_id,
                input.series_id,
                input.statement.trim(),
                chars_json,
                orgs_json,
                input.first_confirmed_chapter_order,
                input.effective_to_chapter_order,
                status.as_str(),
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        bump_series_memory_revision(tx, &input.series_id)?;
        Ok(())
    })?;

    Ok(StoryFactRecord {
        fact_id,
        series_id: input.series_id,
        statement: input.statement.trim().to_owned(),
        related_characters: input.related_characters,
        related_organizations: input.related_organizations,
        first_confirmed_chapter_order: input.first_confirmed_chapter_order,
        effective_to_chapter_order: input.effective_to_chapter_order,
        approval_status: status,
        provenance: "user_created".to_owned(),
        revision: 1,
        created_unix_ms: now,
        updated_unix_ms: now,
    })
}

pub fn list_story_facts(
    db: &StorageDatabase,
    series_id: &str,
) -> MemoryResult<Vec<StoryFactRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT fact_id, series_id, statement, related_characters_json,
                        related_organizations_json, first_confirmed_chapter_order,
                        effective_to_chapter_order, approval_status, provenance,
                        revision, created_unix_ms, updated_unix_ms
                 FROM story_facts
                 WHERE series_id = ?1
                 ORDER BY first_confirmed_chapter_order ASC, created_unix_ms ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([series_id], |r| {
                let rc: String = r.get(3)?;
                let ro: String = r.get(4)?;
                Ok(StoryFactRecord {
                    fact_id: r.get(0)?,
                    series_id: r.get(1)?,
                    statement: r.get(2)?,
                    related_characters: serde_json::from_str(&rc).unwrap_or_default(),
                    related_organizations: serde_json::from_str(&ro).unwrap_or_default(),
                    first_confirmed_chapter_order: r.get(5)?,
                    effective_to_chapter_order: r.get(6)?,
                    approval_status: ApprovalStatus::parse(&r.get::<_, String>(7)?),
                    provenance: r.get(8)?,
                    revision: r.get(9)?,
                    created_unix_ms: r.get::<_, i64>(10)?.max(0) as u64,
                    updated_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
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

// ---------------------------------------------------------------------------
// AI/Heuristic Candidate Extraction, Deduplication, Approval & Conflicts
// ---------------------------------------------------------------------------

/// Proposes a `MemoryCandidate` (`PendingReview` by default, NEVER auto-approved!).
/// - Deduplicates against existing candidates with identical `(dedupe_key, evidence_hash)` so
///   previously rejected unchanged evidence is NEVER re-suggested!
/// - If proposing a glossary/character value that contradicts an existing LOCKED entry,
///   automatically records a `MemoryConflict` instead of silently modifying the locked entry!
#[allow(clippy::too_many_arguments)]
pub fn propose_memory_candidate(
    db: &StorageDatabase,
    series_id: &str,
    chapter_id: Option<&str>,
    kind: CandidateKind,
    source_term: &str,
    suggested_value: &str,
    category: &str,
    evidence_regions: &[String],
    model_id: Option<&str>,
    confidence: Option<f64>,
) -> MemoryResult<Option<MemoryCandidate>> {
    let _ = get_series_record(db, series_id)?;
    let src = source_term.trim();
    let val = suggested_value.trim();
    if src.is_empty() || val.is_empty() {
        return Ok(None);
    }

    let norm_src = normalize_search_key(src, false);
    let dedupe_key = format!("{}:{norm_src}", kind.as_str());
    let mut ev_sorted = evidence_regions.to_vec();
    ev_sorted.sort();
    let evidence_json = serde_json::to_string(&ev_sorted)?;
    let evidence_hash = sha256_str_hex(&format!("{dedupe_key}|{val}|{evidence_json}"));

    // Remember rejected or existing identical candidate -> do NOT nag user again!
    let already_exists: bool = db.with_conn(|conn| {
        conn.query_row(
            "SELECT 1 FROM memory_candidates
             WHERE series_id = ?1 AND dedupe_key = ?2 AND evidence_hash = ?3 LIMIT 1",
            params![series_id, dedupe_key, evidence_hash],
            |_| Ok(true),
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
        .map(|o| o.unwrap_or(false))
    })?;
    if already_exists {
        return Ok(None);
    }

    let now = now_unix_ms();
    let cand_id = next_entity_id("cand");

    // Check against existing locked glossary/character entries -> create conflict!
    let mut status = "pending_review";
    db.with_transaction(|tx| {
        if kind == CandidateKind::Glossary {
            let locked: Option<(String, String)> = tx
                .query_row(
                    "SELECT entry_id, approved_turkish_term FROM glossary_entries
                     WHERE (series_id = ?1 OR scope = 'global') AND locked = 1
                       AND normalized_source_key = ?2 AND approved_turkish_term != ?3 LIMIT 1",
                    params![series_id, norm_src, val],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(StorageError::from_rusqlite)?;
            if let Some((eid, existing_val)) = locked {
                status = "conflict";
                let cfl_id = next_entity_id("cfl");
                tx.execute(
                    "INSERT INTO memory_conflicts
                     (conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                      existing_value, proposed_value, reason, status, created_unix_ms, updated_unix_ms)
                     VALUES (?1, ?2, 'glossary', ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
                    params![
                        cfl_id,
                        series_id,
                        eid,
                        src,
                        existing_val,
                        val,
                        "AI/otomatik terim önerisi kilitli sözlük kaydıyla çelişiyor.",
                        now as i64,
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
        } else if kind == CandidateKind::Character {
            let locked: Option<(String, String)> = tx
                .query_row(
                    "SELECT c.character_id, c.approved_turkish_name
                     FROM characters c
                     JOIN character_aliases a ON a.character_id = c.character_id
                     WHERE c.series_id = ?1 AND c.locked = 1 AND a.normalized_key = ?2
                       AND c.approved_turkish_name != ?3 LIMIT 1",
                    params![series_id, norm_src, val],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(StorageError::from_rusqlite)?;
            if let Some((cid, existing_val)) = locked {
                status = "conflict";
                let cfl_id = next_entity_id("cfl");
                tx.execute(
                    "INSERT INTO memory_conflicts
                     (conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                      existing_value, proposed_value, reason, status, created_unix_ms, updated_unix_ms)
                     VALUES (?1, ?2, 'character', ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
                    params![
                        cfl_id,
                        series_id,
                        cid,
                        src,
                        existing_val,
                        val,
                        "Karakter adı önerisi kilitli karakter kaydıyla çelişiyor.",
                        now as i64,
                    ],
                )
                .map_err(StorageError::from_rusqlite)?;
            }
        }

        tx.execute(
            "INSERT INTO memory_candidates
             (candidate_id, series_id, chapter_id, candidate_kind, dedupe_key, source_term,
              suggested_value, category, evidence_json, evidence_hash, model_id, confidence,
              status, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
            params![
                cand_id,
                series_id,
                chapter_id,
                kind.as_str(),
                dedupe_key,
                src,
                val,
                category,
                evidence_json,
                evidence_hash,
                model_id,
                confidence,
                status,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;

    Ok(Some(MemoryCandidate {
        candidate_id: cand_id,
        series_id: series_id.to_owned(),
        chapter_id: chapter_id.map(ToOwned::to_owned),
        candidate_kind: kind,
        source_term: src.to_owned(),
        suggested_value: val.to_owned(),
        category: category.to_owned(),
        evidence_regions: ev_sorted,
        model_id: model_id.map(ToOwned::to_owned),
        confidence,
        status: status.to_owned(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }))
}

/// Extracts recurring proper-noun/title terminology candidates from `(region_id, source_text, translated_text)` pairs
/// using frequency analysis & glossary comparison (completely offline, zero unapproved auto-promotion!).
pub fn extract_terminology_candidates_heuristic(
    db: &StorageDatabase,
    series_id: &str,
    chapter_id: Option<&str>,
    pairs: &[(String, String, String)],
) -> MemoryResult<Vec<MemoryCandidate>> {
    let existing = list_glossary_entries(db, Some(series_id), true, None, None, false)?;
    let existing_keys: std::collections::HashSet<String> = existing
        .into_iter()
        .map(|e| e.normalized_source_key)
        .collect();

    // Detect recurring Title-Case multi-word phrases (e.g., "Heavenly Demon", "Sword Saint")
    // or short recurring CJK/Hangul tokens appearing >= 2 times across regions!
    let mut freq: HashMap<String, (String, Vec<String>, String)> = HashMap::new();
    for (rid, src, tr) in pairs {
        let words: Vec<&str> = src.split_whitespace().collect();
        for win in words.windows(2) {
            let w0 = win[0].trim_matches(|c: char| !c.is_alphanumeric());
            let w1 = win[1].trim_matches(|c: char| !c.is_alphanumeric());
            let is_title = |w: &str| {
                w.chars().next().is_some_and(char::is_uppercase) && w.chars().count() >= 3
            };
            if is_title(w0) && is_title(w1) {
                let phrase = format!("{w0} {w1}");
                let key = normalize_search_key(&phrase, false);
                if !existing_keys.contains(&key) {
                    let entry = freq
                        .entry(key)
                        .or_insert_with(|| (phrase, Vec::new(), tr.clone()));
                    if !entry.1.contains(rid) {
                        entry.1.push(rid.clone());
                    }
                }
            }
        }
    }

    let mut created = Vec::new();
    for (_, (phrase, regions, sample_tr)) in freq {
        if regions.len() >= 2
            && let Some(c) = propose_memory_candidate(
                db,
                series_id,
                chapter_id,
                CandidateKind::Glossary,
                &phrase,
                sample_tr.trim(),
                "custom",
                &regions,
                Some("heuristic-frequency-v1"),
                None,
            )?
        {
            created.push(c);
        }
    }
    Ok(created)
}

pub fn list_memory_candidates(
    db: &StorageDatabase,
    series_id: &str,
    status_filter: Option<&str>,
) -> MemoryResult<Vec<MemoryCandidate>> {
    db.with_conn(|conn| {
        let sql = if status_filter.is_some() {
            "SELECT candidate_id, series_id, chapter_id, candidate_kind, source_term,
                    suggested_value, category, evidence_json, model_id, confidence, status,
                    created_unix_ms, updated_unix_ms
             FROM memory_candidates
             WHERE series_id = ?1 AND status = ?2
             ORDER BY updated_unix_ms DESC"
        } else {
            "SELECT candidate_id, series_id, chapter_id, candidate_kind, source_term,
                    suggested_value, category, evidence_json, model_id, confidence, status,
                    created_unix_ms, updated_unix_ms
             FROM memory_candidates
             WHERE series_id = ?1
             ORDER BY updated_unix_ms DESC"
        };
        let mut stmt = conn.prepare(sql).map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        if let Some(st) = status_filter {
            let rows = stmt
                .query_map(params![series_id, st], map_candidate_row)
                .map_err(StorageError::from_rusqlite)?;
            for item in rows {
                out.push(item.map_err(StorageError::from_rusqlite)?);
            }
        } else {
            let rows = stmt
                .query_map([series_id], map_candidate_row)
                .map_err(StorageError::from_rusqlite)?;
            for item in rows {
                out.push(item.map_err(StorageError::from_rusqlite)?);
            }
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

/// Explicitly approves a pending candidate into trusted Series Memory (with optional user edits & lock).
pub fn approve_memory_candidate(
    db: &StorageDatabase,
    candidate_id: &str,
    edited_value: Option<&str>,
    lock_entry: bool,
) -> MemoryResult<MemoryCandidate> {
    let mut cand = get_candidate(db, candidate_id)?;
    let final_val = edited_value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cand.suggested_value)
        .to_owned();

    match cand.candidate_kind {
        CandidateKind::Glossary => {
            let _ = create_glossary_entry(
                db,
                CreateGlossaryInput {
                    scope: GlossaryScope::Series,
                    series_id: Some(cand.series_id.clone()),
                    chapter_id: None,
                    source_term: cand.source_term.clone(),
                    source_language: "auto".to_owned(),
                    approved_turkish_term: final_val.clone(),
                    alternative_translations: Vec::new(),
                    category: GlossaryCategory::parse(&cand.category),
                    notes: "Onaylanmış AI/öneri adayı".to_owned(),
                    case_sensitive: false,
                    locked: lock_entry,
                    approval_status: Some(if lock_entry {
                        ApprovalStatus::Locked
                    } else {
                        ApprovalStatus::Approved
                    }),
                    priority: 0,
                    effective_from_chapter_order: None,
                    effective_to_chapter_order: None,
                },
            )?;
        }
        CandidateKind::Character => {
            let _ = create_character(
                db,
                CreateCharacterInput {
                    series_id: cand.series_id.clone(),
                    original_name: cand.source_term.clone(),
                    approved_turkish_name: final_val.clone(),
                    aliases: Vec::new(),
                    description: String::new(),
                    speaking_style: String::new(),
                    preferred_forms_of_address: String::new(),
                    confirmed_gender: None,
                    first_chapter_order: None,
                    approval_status: Some(if lock_entry {
                        ApprovalStatus::Locked
                    } else {
                        ApprovalStatus::Approved
                    }),
                    locked: lock_entry,
                },
            )?;
        }
        CandidateKind::Summary => {
            if let Some(ref cid) = cand.chapter_id {
                let _ = save_chapter_summary(
                    db,
                    SaveChapterSummaryInput {
                        series_id: cand.series_id.clone(),
                        chapter_id: cid.clone(),
                        summary_text: final_val.clone(),
                        key_events: Vec::new(),
                        mentioned_characters: Vec::new(),
                        new_terminology: Vec::new(),
                        confirmed_relationships: Vec::new(),
                        unresolved_questions: Vec::new(),
                        approval_status: Some(ApprovalStatus::Approved),
                        model_provenance: cand.model_id.clone(),
                    },
                )?;
            }
        }
        CandidateKind::StoryFact => {
            let _ = create_story_fact(
                db,
                CreateStoryFactInput {
                    series_id: cand.series_id.clone(),
                    statement: final_val.clone(),
                    related_characters: Vec::new(),
                    related_organizations: Vec::new(),
                    first_confirmed_chapter_order: 100,
                    effective_to_chapter_order: None,
                    approval_status: Some(ApprovalStatus::Approved),
                },
            )?;
        }
    }

    let now = now_unix_ms();
    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE memory_candidates
             SET status = 'approved', suggested_value = ?2, updated_unix_ms = ?3
             WHERE candidate_id = ?1",
            params![candidate_id, final_val, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    cand.status = "approved".to_owned();
    cand.suggested_value = final_val;
    cand.updated_unix_ms = now;
    Ok(cand)
}

pub fn reject_memory_candidate(
    db: &StorageDatabase,
    candidate_id: &str,
) -> MemoryResult<MemoryCandidate> {
    let mut cand = get_candidate(db, candidate_id)?;
    let now = now_unix_ms();
    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE memory_candidates SET status = 'rejected', updated_unix_ms = ?2 WHERE candidate_id = ?1",
            params![candidate_id, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    cand.status = "rejected".to_owned();
    cand.updated_unix_ms = now;
    Ok(cand)
}

pub fn list_memory_conflicts(
    db: &StorageDatabase,
    series_id: &str,
    open_only: bool,
) -> MemoryResult<Vec<MemoryConflict>> {
    db.with_conn(|conn| {
        let sql = if open_only {
            "SELECT conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                    existing_value, proposed_value, reason, status, resolution_note,
                    created_unix_ms, updated_unix_ms
             FROM memory_conflicts WHERE series_id = ?1 AND status = 'open'
             ORDER BY created_unix_ms DESC"
        } else {
            "SELECT conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                    existing_value, proposed_value, reason, status, resolution_note,
                    created_unix_ms, updated_unix_ms
             FROM memory_conflicts WHERE series_id = ?1
             ORDER BY created_unix_ms DESC"
        };
        let mut stmt = conn.prepare(sql).map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([series_id], |r| {
                Ok(MemoryConflict {
                    conflict_id: r.get(0)?,
                    series_id: r.get(1)?,
                    entity_kind: r.get(2)?,
                    existing_entity_id: r.get(3)?,
                    conflicting_source: r.get(4)?,
                    existing_value: r.get(5)?,
                    proposed_value: r.get(6)?,
                    reason: r.get(7)?,
                    status: r.get(8)?,
                    resolution_note: r.get(9)?,
                    created_unix_ms: r.get::<_, i64>(10)?.max(0) as u64,
                    updated_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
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

pub fn resolve_memory_conflict(
    db: &StorageDatabase,
    conflict_id: &str,
    resolution: ConflictResolution,
    custom_value: Option<&str>,
    note: Option<&str>,
) -> MemoryResult<MemoryConflict> {
    let cur = db.with_conn(|conn| {
        conn.query_row(
            "SELECT conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                    existing_value, proposed_value, reason, status, resolution_note,
                    created_unix_ms, updated_unix_ms
             FROM memory_conflicts WHERE conflict_id = ?1",
            [conflict_id],
            |r| {
                Ok(MemoryConflict {
                    conflict_id: r.get(0)?,
                    series_id: r.get(1)?,
                    entity_kind: r.get(2)?,
                    existing_entity_id: r.get(3)?,
                    conflicting_source: r.get(4)?,
                    existing_value: r.get(5)?,
                    proposed_value: r.get(6)?,
                    reason: r.get(7)?,
                    status: r.get(8)?,
                    resolution_note: r.get(9)?,
                    created_unix_ms: r.get::<_, i64>(10)?.max(0) as u64,
                    updated_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
                })
            },
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    let mut cfl = cur.ok_or_else(|| MemoryError::NotFound {
        entity: "memory_conflict".to_owned(),
        id: conflict_id.to_owned(),
    })?;

    let next_status = match resolution {
        ConflictResolution::KeepExisting => "resolved_keep_existing",
        ConflictResolution::AcceptProposed => {
            if cfl.entity_kind == "glossary" {
                let _ = update_glossary_entry(
                    db,
                    &cfl.existing_entity_id,
                    UpdateGlossaryInput {
                        approved_turkish_term: Some(cfl.proposed_value.clone()),
                        reason: "conflict_resolution_accept_proposed".to_owned(),
                        allow_locked_override: true,
                        ..UpdateGlossaryInput::default()
                    },
                )?;
            }
            "resolved_accept_proposed"
        }
        ConflictResolution::CustomValue => {
            let val = custom_value
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| MemoryError::InvalidInput {
                    detail: "custom_value is required for CustomValue resolution".to_owned(),
                })?;
            if cfl.entity_kind == "glossary" {
                let _ = update_glossary_entry(
                    db,
                    &cfl.existing_entity_id,
                    UpdateGlossaryInput {
                        approved_turkish_term: Some(val.to_owned()),
                        reason: "conflict_resolution_custom".to_owned(),
                        allow_locked_override: true,
                        ..UpdateGlossaryInput::default()
                    },
                )?;
            }
            "resolved_custom"
        }
    };

    let now = now_unix_ms();
    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE memory_conflicts SET status = ?2, resolution_note = ?3, updated_unix_ms = ?4
             WHERE conflict_id = ?1",
            params![conflict_id, next_status, note, now as i64],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    cfl.status = next_status.to_owned();
    cfl.resolution_note = note.map(ToOwned::to_owned);
    cfl.updated_unix_ms = now;
    Ok(cfl)
}

// ---------------------------------------------------------------------------
// Selective Series Memory Export & Import (Zero Secrets, Zero Cross-Series Clobber)
// ---------------------------------------------------------------------------

pub fn export_series_memory(
    db: &StorageDatabase,
    series_id: &str,
    opts: &SeriesMemoryExportOptions,
) -> MemoryResult<SeriesMemoryExportBundle> {
    let mut series = get_series_record(db, series_id)?;
    // Strip local personal filesystem path before sharing/exporting!
    series.cover_image_path = None;

    let settings = if opts.include_settings {
        Some(get_series_settings(db, series_id)?)
    } else {
        None
    };
    let characters = if opts.include_characters {
        list_characters(db, series_id, None)?
            .into_iter()
            .filter(|c| c.approval_status.is_trusted_for_retrieval())
            .collect()
    } else {
        Vec::new()
    };
    let glossary_entries = if opts.include_glossary {
        list_glossary_entries(db, Some(series_id), false, None, None, false)?
            .into_iter()
            .filter(|g| g.approval_status.is_trusted_for_retrieval())
            .collect()
    } else {
        Vec::new()
    };
    let translation_memory = if opts.include_translation_memory {
        search_translation_memory(db, series_id, None, None, 500)?
            .into_iter()
            .filter(|t| t.approval_status.is_trusted_for_retrieval())
            .collect()
    } else {
        Vec::new()
    };
    let chapter_summaries = if opts.include_summaries {
        list_chapter_summaries(db, series_id)?
            .into_iter()
            .filter(|s| s.approval_status.is_trusted_for_retrieval())
            .collect()
    } else {
        Vec::new()
    };
    let story_facts = if opts.include_story_facts {
        list_story_facts(db, series_id)?
            .into_iter()
            .filter(|f| f.approval_status.is_trusted_for_retrieval())
            .collect()
    } else {
        Vec::new()
    };

    Ok(SeriesMemoryExportBundle {
        schema_version: SERIES_EXPORT_SCHEMA_VERSION,
        exported_unix_ms: now_unix_ms(),
        series,
        settings,
        characters,
        glossary_entries,
        translation_memory,
        chapter_summaries,
        story_facts,
    })
}

/// Imports a `SeriesMemoryExportBundle` strictly into `target_series_id` (NEVER touches other series!).
pub fn import_series_memory(
    db: &StorageDatabase,
    target_series_id: &str,
    bundle: &SeriesMemoryExportBundle,
) -> MemoryResult<(usize, usize, usize, usize)> {
    if bundle.schema_version != SERIES_EXPORT_SCHEMA_VERSION {
        return Err(MemoryError::ImportExport {
            detail: format!(
                "unsupported series memory bundle schema_version {}",
                bundle.schema_version
            ),
        });
    }
    let _ = get_series_record(db, target_series_id)?;

    let mut chars_added = 0usize;
    let mut gloss_added = 0usize;
    let mut tm_added = 0usize;
    let mut facts_added = 0usize;

    for ch in &bundle.characters {
        let aliases: Vec<(String, crate::types::AliasKind)> = ch
            .aliases
            .iter()
            .map(|a| (a.alias_text.clone(), a.alias_kind))
            .collect();
        if create_character(
            db,
            CreateCharacterInput {
                series_id: target_series_id.to_owned(),
                original_name: ch.original_name.clone(),
                approved_turkish_name: ch.approved_turkish_name.clone(),
                aliases,
                description: ch.description.clone(),
                speaking_style: ch.speaking_style.clone(),
                preferred_forms_of_address: ch.preferred_forms_of_address.clone(),
                confirmed_gender: ch.confirmed_gender.clone(),
                first_chapter_order: ch.first_chapter_order,
                approval_status: Some(ch.approval_status),
                locked: ch.locked,
            },
        )
        .is_ok()
        {
            chars_added += 1;
        }
    }

    for g in &bundle.glossary_entries {
        if create_glossary_entry(
            db,
            CreateGlossaryInput {
                scope: GlossaryScope::Series,
                series_id: Some(target_series_id.to_owned()),
                chapter_id: None,
                source_term: g.source_term.clone(),
                source_language: g.source_language.clone(),
                approved_turkish_term: g.approved_turkish_term.clone(),
                alternative_translations: g.alternative_translations.clone(),
                category: g.category,
                notes: g.notes.clone(),
                case_sensitive: g.case_sensitive,
                locked: g.locked,
                approval_status: Some(g.approval_status),
                priority: g.priority,
                effective_from_chapter_order: g.effective_from_chapter_order,
                effective_to_chapter_order: g.effective_to_chapter_order,
            },
        )
        .is_ok()
        {
            gloss_added += 1;
        }
    }

    for tm in &bundle.translation_memory {
        if save_approved_translation(
            db,
            SaveTmInput {
                series_id: target_series_id.to_owned(),
                source_language: tm.source_language.clone(),
                source_text: tm.source_text.clone(),
                approved_translation: tm.approved_translation.clone(),
                context_signature: tm.context_signature.clone(),
                related_character_ids: Vec::new(),
                chapter_id: None,
                chapter_order: tm.chapter_order,
                page_id: None,
                region_id: None,
                editor_document_revision: None,
                provenance: Some("imported_without_local_evidence".to_owned()),
            },
        )
        .is_ok()
        {
            tm_added += 1;
        }
    }

    for f in &bundle.story_facts {
        if create_story_fact(
            db,
            CreateStoryFactInput {
                series_id: target_series_id.to_owned(),
                statement: f.statement.clone(),
                related_characters: f.related_characters.clone(),
                related_organizations: f.related_organizations.clone(),
                first_confirmed_chapter_order: f.first_confirmed_chapter_order,
                effective_to_chapter_order: f.effective_to_chapter_order,
                approval_status: Some(f.approval_status),
            },
        )
        .is_ok()
        {
            facts_added += 1;
        }
    }

    Ok((chars_added, gloss_added, tm_added, facts_added))
}

fn get_candidate(db: &StorageDatabase, candidate_id: &str) -> MemoryResult<MemoryCandidate> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT candidate_id, series_id, chapter_id, candidate_kind, source_term,
                    suggested_value, category, evidence_json, model_id, confidence, status,
                    created_unix_ms, updated_unix_ms
             FROM memory_candidates WHERE candidate_id = ?1",
            [candidate_id],
            map_candidate_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "memory_candidate".to_owned(),
        id: candidate_id.to_owned(),
    })
}

fn map_summary_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<ChapterSummaryRecord> {
    Ok(ChapterSummaryRecord {
        summary_id: r.get(0)?,
        series_id: r.get(1)?,
        chapter_id: r.get(2)?,
        chapter_order: r.get(3)?,
        summary_text: r.get(4)?,
        key_events: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
        mentioned_characters: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
        new_terminology: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
        confirmed_relationships: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
        unresolved_questions: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
        approval_status: ApprovalStatus::parse(&r.get::<_, String>(10)?),
        model_provenance: r.get(11)?,
        revision: r.get(12)?,
        created_unix_ms: r.get::<_, i64>(13)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(14)?.max(0) as u64,
    })
}

fn map_candidate_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<MemoryCandidate> {
    Ok(MemoryCandidate {
        candidate_id: r.get(0)?,
        series_id: r.get(1)?,
        chapter_id: r.get(2)?,
        candidate_kind: CandidateKind::parse(&r.get::<_, String>(3)?),
        source_term: r.get(4)?,
        suggested_value: r.get(5)?,
        category: r.get(6)?,
        evidence_regions: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
        model_id: r.get(8)?,
        confidence: r.get(9)?,
        status: r.get(10)?,
        created_unix_ms: r.get::<_, i64>(11)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(12)?.max(0) as u64,
    })
}
