//! Spoiler-aware Context Retrieval Engine, Priority Token Budgeting,
//! Immutable Context Snapshots, Granular Cache Invalidation, and
//! Turkish Memory Consistency Validation.

use std::collections::HashSet;

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms, sha256_str_hex};
use ruhmanga_translation::{
    CharacterNote, SeriesContextFile, estimate_token_count_conservative, turkish_term_present,
};

use crate::characters::match_characters_in_texts;
use crate::error::{MemoryError, MemoryResult};
use crate::glossary::{resolve_effective_glossary, to_translation_glossary};
use crate::normalize::{next_entity_id, text_matches_term};
use crate::series::{get_chapter, get_series_record, get_series_settings};
use crate::story::{list_chapter_summaries, list_story_facts};
use crate::translation_memory::match_translation_memory;
use crate::types::{
    ConsistencyIssue, ConsistencyReason, ContextSnapshotRecord, PersistentGlossaryEntry,
    RETRIEVAL_ALGORITHM_VERSION, RetrieveContextInput, RetrievedEntryInfo,
    TranslationMemoryContextBundle, parse_translation_profile,
};

/// Executes full explainable, spoiler-aware, token-budgeted context retrieval for a series/chapter,
/// persists an immutable `ContextSnapshotRecord`, and returns a ready-to-use `TranslationMemoryContextBundle`!
pub fn retrieve_context_and_create_snapshot(
    db: &StorageDatabase,
    input: &RetrieveContextInput,
) -> MemoryResult<TranslationMemoryContextBundle> {
    let series = get_series_record(db, &input.series_id)?;
    let settings = get_series_settings(db, &input.series_id)?;

    // Resolve explicit chronological order (NEVER float-derived!)
    let effective_chapter_order = match input.chapter_order {
        Some(ord) => Some(ord),
        None => match input.chapter_id.as_deref() {
            Some(cid) => {
                let ch = get_chapter(db, cid)?;
                if ch.series_id != input.series_id {
                    return Err(MemoryError::SeriesIsolationViolation {
                        detail: format!(
                            "chapter `{cid}` belongs to series `{}`, not `{}`",
                            ch.series_id, input.series_id
                        ),
                    });
                }
                Some(ch.chronological_order)
            }
            None => None,
        },
    };

    let allow_future = input
        .allow_future_override
        .unwrap_or(settings.allow_future_chapter_context);
    let max_allowed_order = if allow_future {
        None
    } else {
        effective_chapter_order
    };

    let inc_glossary = input
        .include_glossary_override
        .unwrap_or(settings.include_glossary);
    let inc_characters = input
        .include_characters_override
        .unwrap_or(settings.include_characters);
    let inc_tm = input
        .include_tm_override
        .unwrap_or(settings.include_translation_memory);
    let inc_summaries = input
        .include_summaries_override
        .unwrap_or(settings.include_chapter_summaries);
    let inc_facts = input
        .include_facts_override
        .unwrap_or(settings.include_story_facts);

    let budget_tokens = usize::try_from(settings.context_token_budget).unwrap_or(1536);
    let mut used_tokens = 0usize;
    let mut retrieved: Vec<RetrievedEntryInfo> = Vec::new();
    let mut matched_glossary: Vec<PersistentGlossaryEntry> = Vec::new();
    let mut matched_characters = Vec::new();
    let mut matched_tm = Vec::new();
    let mut excluded_future_chapters = 0usize;

    // Priority 1: Applicable approved/locked glossary entries appearing directly in OCR source texts!
    if inc_glossary {
        let all_effective = resolve_effective_glossary(
            db,
            &input.series_id,
            input.chapter_id.as_deref(),
            effective_chapter_order,
            Some(&input.source_language),
        )?;
        for entry in all_effective {
            let hit = input
                .source_texts
                .iter()
                .any(|txt| text_matches_term(txt, &entry.source_term, entry.case_sensitive));
            if !hit {
                continue;
            }
            let tok = estimate_token_count_conservative(&format!(
                "{} -> {} ({})",
                entry.source_term, entry.approved_turkish_term, entry.notes
            ));
            if used_tokens + tok > budget_tokens {
                if entry.locked && settings.enforce_locked_terminology {
                    return Err(MemoryError::TokenBudgetExceeded {
                        detail: format!(
                            "locked glossary term `{}` exceeds context token budget ({budget_tokens})",
                            entry.source_term
                        ),
                    });
                }
                continue;
            }
            used_tokens += tok;
            retrieved.push(RetrievedEntryInfo {
                entity_kind: "glossary".to_owned(),
                entity_id: entry.entry_id.clone(),
                revision: entry.revision,
                label: entry.source_term.clone(),
                value: entry.approved_turkish_term.clone(),
                locked: entry.locked,
                reason: if entry.locked {
                    "Kilitli onaylı terim kaynak OCR metninde doğrudan geçti.".to_owned()
                } else {
                    "Onaylı sözlük terimi kaynak OCR metninde doğrudan geçti.".to_owned()
                },
                estimated_tokens: tok,
            });
            matched_glossary.push(entry);
        }
    }

    // Priority 2: Approved characters whose aliases match source texts (spoiler-filtered!).
    let mut character_notes: Vec<CharacterNote> = Vec::new();
    if inc_characters {
        let (char_hits, _ambig) = match_characters_in_texts(
            db,
            &input.series_id,
            &input.source_texts,
            max_allowed_order,
        )?;
        for (ch, matched_alias) in char_hits {
            let rel_summary: Vec<String> = ch
                .relationships
                .iter()
                .filter(|r| {
                    r.approval_status.is_trusted_for_retrieval()
                        && max_allowed_order
                            .is_none_or(|m| r.first_chapter_order.is_none_or(|f| f <= m))
                })
                .map(|r| {
                    format!(
                        "{}: {}",
                        r.custom_label
                            .as_deref()
                            .unwrap_or(r.relationship_type.as_str()),
                        r.notes
                    )
                })
                .collect();
            let note_str = if rel_summary.is_empty() {
                ch.description.clone()
            } else if ch.description.is_empty() {
                rel_summary.join("; ")
            } else {
                format!("{} | {}", ch.description, rel_summary.join("; "))
            };
            let tok = estimate_token_count_conservative(&format!(
                "{} ({}) {} {}",
                ch.approved_turkish_name, matched_alias, ch.speaking_style, note_str
            ));
            if used_tokens + tok > budget_tokens {
                continue;
            }
            used_tokens += tok;
            character_notes.push(CharacterNote {
                name: ch.approved_turkish_name.clone(),
                speech_style: if ch.speaking_style.is_empty() {
                    None
                } else {
                    Some(ch.speaking_style.clone())
                },
                notes: if note_str.is_empty() {
                    None
                } else {
                    Some(note_str)
                },
            });
            retrieved.push(RetrievedEntryInfo {
                entity_kind: "character".to_owned(),
                entity_id: ch.character_id.clone(),
                revision: ch.revision,
                label: matched_alias.clone(),
                value: ch.approved_turkish_name.clone(),
                locked: ch.locked,
                reason: format!(
                    "Onaylı karakter takma adı (`{matched_alias}`) kaynak diyalogda eşleşti."
                ),
                estimated_tokens: tok,
            });
            matched_characters.push(ch);
        }
    }

    // Priority 3: Approved Translation Memory examples (exact or conservative fuzzy, spoiler-filtered!).
    let mut previous_page_dialogues: Vec<String> = Vec::new();
    if inc_tm {
        let mut seen_tm: HashSet<String> = HashSet::new();
        for src in &input.source_texts {
            let hits = match_translation_memory(
                db,
                &input.series_id,
                &input.source_language,
                src,
                &input.context_signature,
                max_allowed_order,
                2,
            )?;
            for hit in hits {
                if !seen_tm.insert(hit.entry.tm_id.clone()) {
                    continue;
                }
                let line = format!(
                    "[Onaylı Çeviri Örneği] {} => {}",
                    hit.entry.source_text, hit.entry.approved_translation
                );
                let tok = estimate_token_count_conservative(&line);
                if used_tokens + tok > budget_tokens {
                    continue;
                }
                used_tokens += tok;
                previous_page_dialogues.push(line);
                retrieved.push(RetrievedEntryInfo {
                    entity_kind: "translation_memory".to_owned(),
                    entity_id: hit.entry.tm_id.clone(),
                    revision: hit.entry.revision,
                    label: hit.entry.source_text.clone(),
                    value: hit.entry.approved_translation.clone(),
                    locked: false,
                    reason: hit.reason.clone(),
                    estimated_tokens: tok,
                });
                matched_tm.push(hit);
            }
        }
    }

    // Priority 4: Approved earlier chapter summaries (STRICT spoiler-aware cutoff!).
    let mut summary_parts: Vec<String> = Vec::new();
    if inc_summaries {
        let summaries = list_chapter_summaries(db, &input.series_id)?;
        for s in summaries.into_iter().rev() {
            if !s.approval_status.is_trusted_for_retrieval() {
                continue;
            }
            if let Some(max_ord) = max_allowed_order
                && s.chapter_order > max_ord
            {
                excluded_future_chapters += 1;
                continue;
            }
            // Prefer strictly earlier chapters (or current if explicitly matching)
            let tok = estimate_token_count_conservative(&s.summary_text);
            if used_tokens + tok > budget_tokens || summary_parts.len() >= 2 {
                continue;
            }
            used_tokens += tok;
            summary_parts.push(s.summary_text.clone());
            retrieved.push(RetrievedEntryInfo {
                entity_kind: "chapter_summary".to_owned(),
                entity_id: s.summary_id.clone(),
                revision: s.revision,
                label: format!("Bölüm Sırası #{}", s.chapter_order),
                value: s.summary_text,
                locked: false,
                reason: "Önceki onaylı bölüm özeti kronolojik sıraya göre seçildi.".to_owned(),
                estimated_tokens: tok,
            });
        }
    }

    // Priority 5: Approved story facts valid at or before current chapter order!
    let mut fact_notes: Vec<String> = Vec::new();
    if inc_facts {
        let facts = list_story_facts(db, &input.series_id)?;
        for f in facts {
            if !f.approval_status.is_trusted_for_retrieval() {
                continue;
            }
            if let Some(max_ord) = max_allowed_order {
                if f.first_confirmed_chapter_order > max_ord {
                    excluded_future_chapters += 1;
                    continue;
                }
                if let Some(end_ord) = f.effective_to_chapter_order
                    && max_ord > end_ord
                {
                    continue;
                }
            }
            let tok = estimate_token_count_conservative(&f.statement);
            if used_tokens + tok > budget_tokens || fact_notes.len() >= 4 {
                continue;
            }
            used_tokens += tok;
            fact_notes.push(f.statement.clone());
            retrieved.push(RetrievedEntryInfo {
                entity_kind: "story_fact".to_owned(),
                entity_id: f.fact_id.clone(),
                revision: f.revision,
                label: format!("Hikâye Gerçeği (Bölüm {})", f.first_confirmed_chapter_order),
                value: f.statement,
                locked: false,
                reason: "Onaylı hikâye gerçeği mevcut kronolojik aralıkta geçerli.".to_owned(),
                estimated_tokens: tok,
            });
        }
    }

    // Priority 6: Optional user-defined series notes if budget remains.
    let mut series_notes_str = String::new();
    if !settings.series_notes.trim().is_empty() {
        let tok = estimate_token_count_conservative(&settings.series_notes);
        if used_tokens + tok <= budget_tokens {
            used_tokens += tok;
            series_notes_str.push_str(settings.series_notes.trim());
        }
    }
    if !fact_notes.is_empty() {
        if !series_notes_str.is_empty() {
            series_notes_str.push('\n');
        }
        series_notes_str.push_str(&fact_notes.join("\n"));
    }

    let glossary = to_translation_glossary(&input.series_id, &matched_glossary);
    let series_context = SeriesContextFile {
        series_title: Some(series.turkish_title.clone()),
        chapter_summary: if summary_parts.is_empty() {
            None
        } else {
            Some(summary_parts.join("\n"))
        },
        series_notes: if series_notes_str.is_empty() {
            None
        } else {
            Some(series_notes_str)
        },
        character_notes,
        previous_page_dialogues,
    };

    // Deterministic dependency fingerprint covering ONLY the entries & policy actually used!
    let retrieved_json = serde_json::to_string(&retrieved)?;
    let payload_json = serde_json::to_string(&serde_json::json!({
        "glossary": &glossary,
        "series_context": &series_context,
    }))?;
    let context_payload_hash = sha256_str_hex(&payload_json);
    let dependency_fingerprint = sha256_str_hex(&format!(
        "v{RETRIEVAL_ALGORITHM_VERSION}|{}|{:?}|{}|{retrieved_json}",
        input.series_id, max_allowed_order, allow_future
    ));

    let snapshot_id = next_entity_id("snap");
    let now = now_unix_ms();
    let prompt_ver = if input.prompt_version.trim().is_empty() {
        "v1".to_owned()
    } else {
        input.prompt_version.clone()
    };

    let snapshot = ContextSnapshotRecord {
        snapshot_id: snapshot_id.clone(),
        series_id: input.series_id.clone(),
        chapter_id: input.chapter_id.clone(),
        chapter_order: effective_chapter_order,
        page_id: input.page_id.clone(),
        glossary_revision: series.memory_revision,
        character_memory_revision: series.memory_revision,
        story_memory_revision: series.memory_revision,
        translation_memory_revision: series.memory_revision,
        retrieved_entries: retrieved,
        context_payload_hash: context_payload_hash.clone(),
        dependency_fingerprint: dependency_fingerprint.clone(),
        prompt_version: prompt_ver.clone(),
        token_budget: settings.context_token_budget,
        estimated_tokens_used: used_tokens as u32,
        stale: false,
        stale_reason: None,
        created_unix_ms: now,
    };

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO context_snapshots
             (snapshot_id, series_id, chapter_id, chapter_order, page_id,
              glossary_revision, character_memory_revision, story_memory_revision,
              translation_memory_revision, retrieved_entries_json, context_payload_json,
              context_payload_hash, dependency_fingerprint, prompt_version,
              token_budget, estimated_tokens_used, stale, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 0, ?17)",
            params![
                snapshot.snapshot_id,
                snapshot.series_id,
                snapshot.chapter_id,
                snapshot.chapter_order,
                snapshot.page_id,
                snapshot.glossary_revision,
                snapshot.character_memory_revision,
                snapshot.story_memory_revision,
                snapshot.translation_memory_revision,
                retrieved_json,
                payload_json,
                context_payload_hash,
                dependency_fingerprint,
                prompt_ver,
                i64::from(snapshot.token_budget),
                i64::from(snapshot.estimated_tokens_used),
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;

    Ok(TranslationMemoryContextBundle {
        snapshot,
        glossary,
        series_context,
        translation_profile: parse_translation_profile(&series.translation_profile),
        matched_glossary,
        matched_characters,
        matched_tm,
        excluded_future_chapters,
    })
}

pub fn get_context_snapshot(
    db: &StorageDatabase,
    snapshot_id: &str,
) -> MemoryResult<ContextSnapshotRecord> {
    let opt = db.with_conn(|conn| {
        conn.query_row(
            "SELECT snapshot_id, series_id, chapter_id, chapter_order, page_id,
                    glossary_revision, character_memory_revision, story_memory_revision,
                    translation_memory_revision, retrieved_entries_json, context_payload_hash,
                    dependency_fingerprint, prompt_version, token_budget, estimated_tokens_used,
                    stale, stale_reason, created_unix_ms
             FROM context_snapshots WHERE snapshot_id = ?1",
            [snapshot_id],
            map_snapshot_row,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    opt.ok_or_else(|| MemoryError::NotFound {
        entity: "context_snapshot".to_owned(),
        id: snapshot_id.to_owned(),
    })
}

pub fn list_context_snapshots(
    db: &StorageDatabase,
    series_id: &str,
    limit: usize,
) -> MemoryResult<Vec<ContextSnapshotRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT snapshot_id, series_id, chapter_id, chapter_order, page_id,
                        glossary_revision, character_memory_revision, story_memory_revision,
                        translation_memory_revision, retrieved_entries_json, context_payload_hash,
                        dependency_fingerprint, prompt_version, token_budget, estimated_tokens_used,
                        stale, stale_reason, created_unix_ms
                 FROM context_snapshots
                 WHERE series_id = ?1
                 ORDER BY created_unix_ms DESC
                 LIMIT ?2",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map(
                params![series_id, limit.clamp(1, 200) as i64],
                map_snapshot_row,
            )
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })
    .map_err(MemoryError::from)
}

/// Granular dependency invalidation: marks ONLY snapshots in `series_id` that actually
/// referenced `(entity_kind, entity_id)` as `stale = 1`! Unrelated updates touch 0 snapshots!
pub fn invalidate_snapshots_referencing_entity(
    db: &StorageDatabase,
    series_id: &str,
    entity_kind: &str,
    entity_id: &str,
    reason: &str,
) -> MemoryResult<usize> {
    let snapshots = list_context_snapshots(db, series_id, 200)?;
    let affected_ids: Vec<String> = snapshots
        .into_iter()
        .filter(|s| {
            s.retrieved_entries
                .iter()
                .any(|e| e.entity_kind == entity_kind && e.entity_id == entity_id)
        })
        .map(|s| s.snapshot_id)
        .collect();

    if affected_ids.is_empty() {
        return Ok(0);
    }

    db.with_transaction(|tx| {
        for sid in &affected_ids {
            tx.execute(
                "UPDATE context_snapshots SET stale = 1, stale_reason = ?2 WHERE snapshot_id = ?1",
                params![sid, reason],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        Ok(())
    })?;
    Ok(affected_ids.len())
}

/// Validates translated regions against approved series glossary & characters (Turkish suffix-aware!),
/// respecting any user-approved `consistency_exceptions`.
pub fn validate_translation_consistency(
    db: &StorageDatabase,
    series_id: &str,
    chapter_id: Option<&str>,
    chapter_order: Option<i64>,
    regions: &[(String, String, String)], // (region_id, source_text, translated_text)
    snapshot_id: Option<&str>,
) -> MemoryResult<Vec<ConsistencyIssue>> {
    let glossary = resolve_effective_glossary(db, series_id, chapter_id, chapter_order, None)?;
    let (characters, ambiguous_aliases) = match_characters_in_texts(
        db,
        series_id,
        &regions.iter().map(|r| r.1.clone()).collect::<Vec<_>>(),
        chapter_order,
    )?;

    let exceptions: HashSet<(String, String)> = db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT region_id, reason_code FROM consistency_exceptions WHERE series_id = ?1",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([series_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut set = HashSet::new();
        for item in rows {
            set.insert(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(set)
    })?;

    let mut issues = Vec::new();

    if let Some(snap_id) = snapshot_id {
        let snap = get_context_snapshot(db, snap_id)?;
        if snap.series_id != series_id {
            issues.push(ConsistencyIssue {
                region_id: "*".to_owned(),
                reason: ConsistencyReason::CrossSeriesMemoryViolation,
                source_term: snap.series_id,
                expected_term: series_id.to_owned(),
                detail: "Bağlam anlık görüntüsü farklı bir seriye ait!".to_owned(),
                locked: true,
            });
        } else if snap.stale {
            issues.push(ConsistencyIssue {
                region_id: "*".to_owned(),
                reason: ConsistencyReason::StaleMemorySnapshot,
                source_term: snap.snapshot_id,
                expected_term: String::new(),
                detail: snap.stale_reason.unwrap_or_else(|| {
                    "Hafıza güncellendi; bağlam anlık görüntüsü bayat.".to_owned()
                }),
                locked: false,
            });
        }
    }

    for (region_id, src, tr) in regions {
        for g in &glossary {
            if !text_matches_term(src, &g.source_term, g.case_sensitive) {
                continue;
            }
            if !turkish_term_present(tr, &g.approved_turkish_term) {
                let reason = if g.locked {
                    ConsistencyReason::LockedTerminologyMismatch
                } else {
                    ConsistencyReason::GlossaryConflict
                };
                if exceptions.contains(&(region_id.clone(), reason.as_str().to_owned())) {
                    continue;
                }
                issues.push(ConsistencyIssue {
                    region_id: region_id.clone(),
                    reason,
                    source_term: g.source_term.clone(),
                    expected_term: g.approved_turkish_term.clone(),
                    detail: format!(
                        "Kaynakta `{}` geçti ancak onaylı Türkçe karşılığı `{}` çeviride bulunamadı.",
                        g.source_term, g.approved_turkish_term
                    ),
                    locked: g.locked,
                });
            }
        }

        for (ch, matched_alias) in &characters {
            if text_matches_term(src, matched_alias, false)
                && !turkish_term_present(tr, &ch.approved_turkish_name)
                && !exceptions.contains(&(
                    region_id.clone(),
                    ConsistencyReason::CharacterNameMismatch.as_str().to_owned(),
                ))
            {
                issues.push(ConsistencyIssue {
                    region_id: region_id.clone(),
                    reason: ConsistencyReason::CharacterNameMismatch,
                    source_term: matched_alias.clone(),
                    expected_term: ch.approved_turkish_name.clone(),
                    detail: format!(
                        "Karakter takma adı `{matched_alias}` için onaylı ad `{}` çeviride bulunamadı.",
                        ch.approved_turkish_name
                    ),
                    locked: ch.locked,
                });
            }
        }
    }

    for (alias, char_ids) in ambiguous_aliases {
        issues.push(ConsistencyIssue {
            region_id: "*".to_owned(),
            reason: ConsistencyReason::AmbiguousCharacter,
            source_term: alias,
            expected_term: char_ids.join(", "),
            detail: "Aynı takma ad birden fazla karakterle eşleşiyor; inceleme önerilir."
                .to_owned(),
            locked: false,
        });
    }

    Ok(issues)
}

pub fn save_consistency_exception(
    db: &StorageDatabase,
    series_id: &str,
    chapter_id: Option<&str>,
    region_id: &str,
    reason: ConsistencyReason,
    note: &str,
) -> MemoryResult<()> {
    let eid = next_entity_id("exc");
    let now = now_unix_ms();
    db.with_transaction(|tx| {
        tx.execute(
            "INSERT OR REPLACE INTO consistency_exceptions
             (exception_id, series_id, chapter_id, region_id, reason_code, note, created_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                eid,
                series_id,
                chapter_id,
                region_id,
                reason.as_str(),
                note.trim(),
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(())
    })?;
    Ok(())
}

fn map_snapshot_row(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<ContextSnapshotRecord> {
    let entries_raw: String = r.get(9)?;
    let retrieved_entries: Vec<RetrievedEntryInfo> =
        serde_json::from_str(&entries_raw).unwrap_or_default();
    Ok(ContextSnapshotRecord {
        snapshot_id: r.get(0)?,
        series_id: r.get(1)?,
        chapter_id: r.get(2)?,
        chapter_order: r.get(3)?,
        page_id: r.get(4)?,
        glossary_revision: r.get(5)?,
        character_memory_revision: r.get(6)?,
        story_memory_revision: r.get(7)?,
        translation_memory_revision: r.get(8)?,
        retrieved_entries,
        context_payload_hash: r.get(10)?,
        dependency_fingerprint: r.get(11)?,
        prompt_version: r.get(12)?,
        token_budget: r.get::<_, i64>(13)?.max(0) as u32,
        estimated_tokens_used: r.get::<_, i64>(14)?.max(0) as u32,
        stale: r.get::<_, i64>(15)? != 0,
        stale_reason: r.get(16)?,
        created_unix_ms: r.get::<_, i64>(17)?.max(0) as u64,
    })
}
