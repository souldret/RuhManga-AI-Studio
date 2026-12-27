//! Series-isolated character database, multilingual alias matching, ambiguity detection,
//! chapter-scoped relationships, speaking styles, locked-character protection, and safe merge.

use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};

use crate::error::{MemoryError, MemoryResult};
use crate::normalize::{next_entity_id, normalize_search_key, text_matches_term};
use crate::series::{bump_series_memory_revision, get_series_record};
use crate::types::{
    AliasKind, ApprovalStatus, CharacterAlias, CharacterRecord, CharacterRelationship,
    CreateCharacterInput, CreateRelationshipInput, RelationshipType, UpdateCharacterInput,
};

pub fn create_character(
    db: &StorageDatabase,
    input: CreateCharacterInput,
) -> MemoryResult<CharacterRecord> {
    let _ = get_series_record(db, &input.series_id)?;
    if input.original_name.trim().is_empty() || input.approved_turkish_name.trim().is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "character original_name and approved_turkish_name cannot be empty".to_owned(),
        });
    }
    let char_id = next_entity_id("chr");
    let now = now_unix_ms();
    let status = if input.locked {
        ApprovalStatus::Locked
    } else {
        input.approval_status.unwrap_or(ApprovalStatus::Approved)
    };

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO characters
             (character_id, series_id, original_name, approved_turkish_name, description,
              speaking_style, preferred_forms_of_address, confirmed_gender, first_chapter_order,
              approval_status, locked, provenance, revision, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'user_created', 1, ?12, ?12)",
            params![
                char_id,
                input.series_id,
                input.original_name.trim(),
                input.approved_turkish_name.trim(),
                input.description.trim(),
                input.speaking_style.trim(),
                input.preferred_forms_of_address.trim(),
                input.confirmed_gender,
                input.first_chapter_order,
                status.as_str(),
                i64::from(input.locked),
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;

        // Always index original_name and approved_turkish_name as searchable aliases!
        insert_alias_tx(
            tx,
            &input.series_id,
            &char_id,
            input.original_name.trim(),
            AliasKind::OriginalScript,
            None,
            false,
            "",
            now,
        )?;
        insert_alias_tx(
            tx,
            &input.series_id,
            &char_id,
            input.approved_turkish_name.trim(),
            AliasKind::Turkish,
            Some("turkish"),
            false,
            "",
            now,
        )?;
        for (alias_text, kind) in &input.aliases {
            if !alias_text.trim().is_empty() {
                insert_alias_tx(
                    tx,
                    &input.series_id,
                    &char_id,
                    alias_text.trim(),
                    *kind,
                    None,
                    false,
                    "",
                    now,
                )?;
            }
        }
        bump_series_memory_revision(tx, &input.series_id)?;
        Ok(())
    })?;

    get_character(db, &char_id)
}

pub fn update_character(
    db: &StorageDatabase,
    character_id: &str,
    input: UpdateCharacterInput,
) -> MemoryResult<CharacterRecord> {
    let mut cur = get_character(db, character_id)?;
    let name_changed = input
        .approved_turkish_name
        .as_deref()
        .is_some_and(|n| n.trim() != cur.approved_turkish_name);

    if cur.locked && !input.allow_locked_override && (name_changed || input.original_name.is_some())
    {
        return Err(MemoryError::LockedEntryProtected {
            id: character_id.to_owned(),
        });
    }

    if let Some(o) = input.original_name {
        cur.original_name = o.trim().to_owned();
    }
    if let Some(a) = input.approved_turkish_name {
        if a.trim().is_empty() {
            return Err(MemoryError::InvalidInput {
                detail: "approved_turkish_name cannot be empty".to_owned(),
            });
        }
        cur.approved_turkish_name = a.trim().to_owned();
    }
    if let Some(d) = input.description {
        cur.description = d.trim().to_owned();
    }
    if let Some(s) = input.speaking_style {
        cur.speaking_style = s.trim().to_owned();
    }
    if let Some(f) = input.preferred_forms_of_address {
        cur.preferred_forms_of_address = f.trim().to_owned();
    }
    if let Some(g) = input.confirmed_gender {
        cur.confirmed_gender = g;
    }
    if let Some(l) = input.locked {
        cur.locked = l;
    }
    if let Some(st) = input.approval_status {
        cur.approval_status = st;
    } else if cur.locked {
        cur.approval_status = ApprovalStatus::Locked;
    }

    let now = now_unix_ms();
    let next_rev = cur.revision + 1;
    db.with_transaction(|tx| {
        tx.execute(
            "UPDATE characters SET
               original_name = ?2, approved_turkish_name = ?3, description = ?4,
               speaking_style = ?5, preferred_forms_of_address = ?6, confirmed_gender = ?7,
               approval_status = ?8, locked = ?9, revision = ?10, updated_unix_ms = ?11
             WHERE character_id = ?1",
            params![
                character_id,
                cur.original_name,
                cur.approved_turkish_name,
                cur.description,
                cur.speaking_style,
                cur.preferred_forms_of_address,
                cur.confirmed_gender,
                cur.approval_status.as_str(),
                i64::from(cur.locked),
                next_rev,
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        bump_series_memory_revision(tx, &cur.series_id)?;
        Ok(())
    })?;

    // Granular invalidation: ONLY invalidate snapshots that actually used this character if its name/style changed!
    if name_changed {
        crate::retrieval::invalidate_snapshots_referencing_entity(
            db,
            &cur.series_id,
            "character",
            character_id,
            "Karakter adı güncellendi; ilgili bağlam anlık görüntüsü bayatladı.",
        )?;
    }
    get_character(db, character_id)
}

#[allow(clippy::too_many_arguments)]
pub fn add_character_alias(
    db: &StorageDatabase,
    series_id: &str,
    character_id: &str,
    alias_text: &str,
    alias_kind: AliasKind,
    source_language: Option<&str>,
    case_sensitive: bool,
    notes: &str,
) -> MemoryResult<(CharacterAlias, Vec<String>)> {
    let ch = get_character(db, character_id)?;
    if ch.series_id != series_id {
        return Err(MemoryError::SeriesIsolationViolation {
            detail: format!(
                "character `{character_id}` belongs to series `{}`, not `{series_id}`",
                ch.series_id
            ),
        });
    }
    let clean = alias_text.trim();
    if clean.is_empty() {
        return Err(MemoryError::InvalidInput {
            detail: "alias text cannot be empty".to_owned(),
        });
    }
    let norm = normalize_search_key(clean, case_sensitive);
    let now = now_unix_ms();

    // Detect duplicate/ambiguous alias shared with ANOTHER character in this series!
    // Never auto-merge characters on alias collision!
    let conflicting_chars: Vec<String> = db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT character_id FROM character_aliases
                 WHERE series_id = ?1 AND normalized_key = ?2 AND character_id != ?3",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map(params![series_id, norm, character_id], |r| {
                r.get::<_, String>(0)
            })
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;

    let alias_id = db.with_transaction(|tx| {
        let aid = insert_alias_tx(
            tx,
            series_id,
            character_id,
            clean,
            alias_kind,
            source_language,
            case_sensitive,
            notes,
            now,
        )?;
        if !conflicting_chars.is_empty() {
            let cid = next_entity_id("cfl");
            tx.execute(
                "INSERT INTO memory_conflicts
                 (conflict_id, series_id, entity_kind, existing_entity_id, conflicting_source,
                  existing_value, proposed_value, reason, status, created_unix_ms, updated_unix_ms)
                 VALUES (?1, ?2, 'character', ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
                params![
                    cid,
                    series_id,
                    conflicting_chars[0],
                    clean,
                    conflicting_chars.join(", "),
                    character_id,
                    "Aynı takma ad birden fazla karaktere atanmış (otomatik birleştirme yapılmadı).",
                    now as i64,
                ],
            )
            .map_err(StorageError::from_rusqlite)?;
        }
        bump_series_memory_revision(tx, series_id)?;
        Ok(aid)
    })?;

    let alias = CharacterAlias {
        alias_id,
        series_id: series_id.to_owned(),
        character_id: character_id.to_owned(),
        alias_text: clean.to_owned(),
        normalized_key: norm,
        alias_kind,
        source_language: source_language.map(ToOwned::to_owned),
        case_sensitive,
        notes: notes.trim().to_owned(),
        created_unix_ms: now,
    };
    Ok((alias, conflicting_chars))
}

pub fn add_character_relationship(
    db: &StorageDatabase,
    input: CreateRelationshipInput,
) -> MemoryResult<CharacterRelationship> {
    if input.source_character_id == input.target_character_id {
        return Err(MemoryError::InvalidInput {
            detail: "a character cannot have a relationship with themselves".to_owned(),
        });
    }
    let src = get_character(db, &input.source_character_id)?;
    let tgt = get_character(db, &input.target_character_id)?;
    if src.series_id != input.series_id || tgt.series_id != input.series_id {
        return Err(MemoryError::SeriesIsolationViolation {
            detail: "both characters in a relationship must belong to the same series".to_owned(),
        });
    }

    let rel_id = next_entity_id("rel");
    let now = now_unix_ms();
    let dir = if input.direction == "mutual" {
        "mutual"
    } else {
        "directed"
    };

    db.with_transaction(|tx| {
        tx.execute(
            "INSERT INTO character_relationships
             (relationship_id, series_id, source_character_id, target_character_id,
              relationship_type, custom_label, direction, first_chapter_order,
              last_confirmed_chapter_order, approval_status, notes, revision,
              created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'approved', ?10, 1, ?11, ?11)",
            params![
                rel_id,
                input.series_id,
                input.source_character_id,
                input.target_character_id,
                input.relationship_type.as_str(),
                input.custom_label,
                dir,
                input.first_chapter_order,
                input.last_confirmed_chapter_order,
                input.notes.trim(),
                now as i64,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        bump_series_memory_revision(tx, &input.series_id)?;
        Ok(())
    })?;

    Ok(CharacterRelationship {
        relationship_id: rel_id,
        series_id: input.series_id,
        source_character_id: input.source_character_id,
        target_character_id: input.target_character_id,
        relationship_type: input.relationship_type,
        custom_label: input.custom_label,
        direction: dir.to_owned(),
        first_chapter_order: input.first_chapter_order,
        last_confirmed_chapter_order: input.last_confirmed_chapter_order,
        approval_status: ApprovalStatus::Approved,
        notes: input.notes.trim().to_owned(),
        revision: 1,
        created_unix_ms: now,
        updated_unix_ms: now,
    })
}

pub fn get_character(db: &StorageDatabase, character_id: &str) -> MemoryResult<CharacterRecord> {
    let base = db.with_conn(|conn| {
        conn.query_row(
            "SELECT character_id, series_id, original_name, approved_turkish_name, description,
                    speaking_style, preferred_forms_of_address, confirmed_gender,
                    first_chapter_order, last_chapter_order, approval_status, locked,
                    provenance, revision, created_unix_ms, updated_unix_ms
             FROM characters WHERE character_id = ?1",
            [character_id],
            map_character_base,
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })?;
    let mut rec = base.ok_or_else(|| MemoryError::NotFound {
        entity: "character".to_owned(),
        id: character_id.to_owned(),
    })?;
    rec.aliases = load_character_aliases(db, character_id)?;
    rec.relationships = load_character_relationships(db, character_id)?;
    Ok(rec)
}

pub fn list_characters(
    db: &StorageDatabase,
    series_id: &str,
    query: Option<&str>,
) -> MemoryResult<Vec<CharacterRecord>> {
    let rows = db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT character_id, series_id, original_name, approved_turkish_name, description,
                        speaking_style, preferred_forms_of_address, confirmed_gender,
                        first_chapter_order, last_chapter_order, approval_status, locked,
                        provenance, revision, created_unix_ms, updated_unix_ms
                 FROM characters
                 WHERE series_id = ?1
                 ORDER BY locked DESC, approved_turkish_name ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let mapped = stmt
            .query_map([series_id], map_character_base)
            .map_err(StorageError::from_rusqlite)?;
        let mut out = Vec::new();
        for item in mapped {
            out.push(item.map_err(StorageError::from_rusqlite)?);
        }
        Ok(out)
    })?;

    let q_norm = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| normalize_search_key(s, false));

    let mut out = Vec::with_capacity(rows.len());
    for mut rec in rows {
        rec.aliases = load_character_aliases(db, &rec.character_id)?;
        rec.relationships = load_character_relationships(db, &rec.character_id)?;
        if let Some(ref q) = q_norm {
            let hit = normalize_search_key(&rec.approved_turkish_name, false).contains(q)
                || normalize_search_key(&rec.original_name, false).contains(q)
                || rec.aliases.iter().any(|a| a.normalized_key.contains(q));
            if !hit {
                continue;
            }
        }
        out.push(rec);
    }
    Ok(out)
}

pub type MatchedCharactersResult = (Vec<(CharacterRecord, String)>, Vec<(String, Vec<String>)>);

/// Finds all approved characters whose aliases match any of the given source texts,
/// plus flags any ambiguous alias matched by multiple distinct characters!
pub fn match_characters_in_texts(
    db: &StorageDatabase,
    series_id: &str,
    texts: &[String],
    max_chapter_order: Option<i64>,
) -> MemoryResult<MatchedCharactersResult> {
    let all = list_characters(db, series_id, None)?;
    let mut matched: Vec<(CharacterRecord, String)> = Vec::new();
    let mut alias_hits: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    for ch in all {
        if !ch.approval_status.is_trusted_for_retrieval() {
            continue;
        }
        // Spoiler-aware filter: skip characters first appearing in a FUTURE chapter!
        if let (Some(max_ord), Some(first_ord)) = (max_chapter_order, ch.first_chapter_order)
            && first_ord > max_ord
        {
            continue;
        }
        let mut hit_alias: Option<String> = None;
        for alias in &ch.aliases {
            if texts
                .iter()
                .any(|t| text_matches_term(t, &alias.alias_text, alias.case_sensitive))
            {
                alias_hits
                    .entry(alias.normalized_key.clone())
                    .or_default()
                    .push(ch.character_id.clone());
                if hit_alias.is_none() {
                    hit_alias = Some(alias.alias_text.clone());
                }
            }
        }
        if let Some(al) = hit_alias {
            matched.push((ch, al));
        }
    }

    let ambiguous: Vec<(String, Vec<String>)> = alias_hits
        .into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .collect();
    Ok((matched, ambiguous))
}

#[allow(clippy::too_many_arguments)]
fn insert_alias_tx(
    tx: &ruhmanga_storage::rusqlite::Transaction<'_>,
    series_id: &str,
    character_id: &str,
    alias_text: &str,
    kind: AliasKind,
    source_language: Option<&str>,
    case_sensitive: bool,
    notes: &str,
    now_ms: u64,
) -> Result<String, StorageError> {
    let norm = normalize_search_key(alias_text, case_sensitive);
    let aid = next_entity_id("als");
    tx.execute(
        "INSERT OR IGNORE INTO character_aliases
         (alias_id, series_id, character_id, alias_text, normalized_key, alias_kind,
          source_language, case_sensitive, notes, created_unix_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            aid,
            series_id,
            character_id,
            alias_text,
            norm,
            kind.as_str(),
            source_language,
            i64::from(case_sensitive),
            notes.trim(),
            now_ms as i64,
        ],
    )
    .map_err(StorageError::from_rusqlite)?;
    Ok(aid)
}

fn load_character_aliases(
    db: &StorageDatabase,
    character_id: &str,
) -> MemoryResult<Vec<CharacterAlias>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT alias_id, series_id, character_id, alias_text, normalized_key, alias_kind,
                        source_language, case_sensitive, notes, created_unix_ms
                 FROM character_aliases WHERE character_id = ?1 ORDER BY created_unix_ms ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([character_id], |r| {
                Ok(CharacterAlias {
                    alias_id: r.get(0)?,
                    series_id: r.get(1)?,
                    character_id: r.get(2)?,
                    alias_text: r.get(3)?,
                    normalized_key: r.get(4)?,
                    alias_kind: AliasKind::parse(&r.get::<_, String>(5)?),
                    source_language: r.get(6)?,
                    case_sensitive: r.get::<_, i64>(7)? != 0,
                    notes: r.get(8)?,
                    created_unix_ms: r.get::<_, i64>(9)?.max(0) as u64,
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

fn load_character_relationships(
    db: &StorageDatabase,
    character_id: &str,
) -> MemoryResult<Vec<CharacterRelationship>> {
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT relationship_id, series_id, source_character_id, target_character_id,
                        relationship_type, custom_label, direction, first_chapter_order,
                        last_confirmed_chapter_order, approval_status, notes, revision,
                        created_unix_ms, updated_unix_ms
                 FROM character_relationships
                 WHERE source_character_id = ?1 OR (target_character_id = ?1 AND direction = 'mutual')
                 ORDER BY created_unix_ms ASC",
            )
            .map_err(StorageError::from_rusqlite)?;
        let rows = stmt
            .query_map([character_id], |r| {
                Ok(CharacterRelationship {
                    relationship_id: r.get(0)?,
                    series_id: r.get(1)?,
                    source_character_id: r.get(2)?,
                    target_character_id: r.get(3)?,
                    relationship_type: RelationshipType::parse(&r.get::<_, String>(4)?),
                    custom_label: r.get(5)?,
                    direction: r.get(6)?,
                    first_chapter_order: r.get(7)?,
                    last_confirmed_chapter_order: r.get(8)?,
                    approval_status: ApprovalStatus::parse(&r.get::<_, String>(9)?),
                    notes: r.get(10)?,
                    revision: r.get(11)?,
                    created_unix_ms: r.get::<_, i64>(12)?.max(0) as u64,
                    updated_unix_ms: r.get::<_, i64>(13)?.max(0) as u64,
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

fn map_character_base(
    r: &ruhmanga_storage::rusqlite::Row<'_>,
) -> ruhmanga_storage::rusqlite::Result<CharacterRecord> {
    Ok(CharacterRecord {
        character_id: r.get(0)?,
        series_id: r.get(1)?,
        original_name: r.get(2)?,
        approved_turkish_name: r.get(3)?,
        description: r.get(4)?,
        speaking_style: r.get(5)?,
        preferred_forms_of_address: r.get(6)?,
        confirmed_gender: r.get(7)?,
        first_chapter_order: r.get(8)?,
        last_chapter_order: r.get(9)?,
        approval_status: ApprovalStatus::parse(&r.get::<_, String>(10)?),
        locked: r.get::<_, i64>(11)? != 0,
        provenance: r.get(12)?,
        revision: r.get(13)?,
        aliases: Vec::new(),
        relationships: Vec::new(),
        created_unix_ms: r.get::<_, i64>(14)?.max(0) as u64,
        updated_unix_ms: r.get::<_, i64>(15)?.max(0) as u64,
    })
}
