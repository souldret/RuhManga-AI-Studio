-- Migration 0003: Characters, Aliases, Relationships, Glossary, Translation Memory,
-- Chapter Summaries, Story Facts, Context Snapshots, Candidates, Conflicts, Revisions & Evidence.

CREATE TABLE IF NOT EXISTS characters (
    character_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    original_name TEXT NOT NULL,
    approved_turkish_name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    speaking_style TEXT NOT NULL DEFAULT '',
    preferred_forms_of_address TEXT NOT NULL DEFAULT '',
    confirmed_gender TEXT,
    first_chapter_order INTEGER,
    last_chapter_order INTEGER,
    approval_status TEXT NOT NULL DEFAULT 'approved'
        CHECK (approval_status IN ('pending_review', 'approved', 'rejected', 'locked', 'superseded', 'conflict', 'stale')),
    locked INTEGER NOT NULL DEFAULT 0,
    provenance TEXT NOT NULL DEFAULT 'user_created',
    revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS character_aliases (
    alias_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    character_id TEXT NOT NULL REFERENCES characters(character_id) ON DELETE CASCADE,
    alias_text TEXT NOT NULL,
    normalized_key TEXT NOT NULL,
    alias_kind TEXT NOT NULL DEFAULT 'original_script'
        CHECK (alias_kind IN ('original_script', 'romanized', 'turkish', 'nickname', 'title', 'honorific', 'former_name', 'context_specific')),
    source_language TEXT,
    case_sensitive INTEGER NOT NULL DEFAULT 0,
    notes TEXT NOT NULL DEFAULT '',
    created_unix_ms INTEGER NOT NULL,
    UNIQUE(character_id, normalized_key, alias_kind)
);

CREATE TABLE IF NOT EXISTS character_relationships (
    relationship_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    source_character_id TEXT NOT NULL REFERENCES characters(character_id) ON DELETE CASCADE,
    target_character_id TEXT NOT NULL REFERENCES characters(character_id) ON DELETE CASCADE,
    relationship_type TEXT NOT NULL
        CHECK (relationship_type IN ('family', 'master', 'disciple', 'friend', 'rival', 'enemy', 'ally', 'superior', 'subordinate', 'custom')),
    custom_label TEXT,
    direction TEXT NOT NULL DEFAULT 'directed' CHECK (direction IN ('directed', 'mutual')),
    first_chapter_order INTEGER,
    last_confirmed_chapter_order INTEGER,
    approval_status TEXT NOT NULL DEFAULT 'approved'
        CHECK (approval_status IN ('pending_review', 'approved', 'rejected', 'locked', 'superseded', 'conflict', 'stale')),
    notes TEXT NOT NULL DEFAULT '',
    revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    CHECK (source_character_id != target_character_id)
);

CREATE TABLE IF NOT EXISTS glossary_entries (
    entry_id TEXT PRIMARY KEY,
    scope TEXT NOT NULL CHECK (scope IN ('global', 'series', 'chapter', 'context_specific')),
    series_id TEXT REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT REFERENCES chapters(chapter_id) ON DELETE CASCADE,
    source_term TEXT NOT NULL,
    normalized_source_key TEXT NOT NULL,
    source_language TEXT NOT NULL DEFAULT 'auto',
    approved_turkish_term TEXT NOT NULL,
    alternative_translations_json TEXT NOT NULL DEFAULT '[]',
    category TEXT NOT NULL DEFAULT 'custom'
        CHECK (category IN ('character', 'title', 'organization', 'sect', 'location', 'skill', 'item', 'weapon', 'rank', 'cultivation_realm', 'system_term', 'monster', 'race', 'honorific', 'custom')),
    notes TEXT NOT NULL DEFAULT '',
    case_sensitive INTEGER NOT NULL DEFAULT 0,
    locked INTEGER NOT NULL DEFAULT 0,
    approval_status TEXT NOT NULL DEFAULT 'approved'
        CHECK (approval_status IN ('pending_review', 'approved', 'rejected', 'locked', 'superseded', 'conflict', 'stale')),
    priority INTEGER NOT NULL DEFAULT 0,
    effective_from_chapter_order INTEGER,
    effective_to_chapter_order INTEGER,
    provenance TEXT NOT NULL DEFAULT 'user_created',
    revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    CHECK ((scope = 'global' AND series_id IS NULL) OR (scope != 'global' AND series_id IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS glossary_revisions (
    revision_id TEXT PRIMARY KEY,
    entry_id TEXT NOT NULL REFERENCES glossary_entries(entry_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    previous_turkish_term TEXT NOT NULL,
    new_turkish_term TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    changed_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS translation_memory (
    tm_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    source_language TEXT NOT NULL,
    target_language TEXT NOT NULL DEFAULT 'turkish',
    source_text TEXT NOT NULL,
    normalized_source_text TEXT NOT NULL,
    approved_translation TEXT NOT NULL,
    context_signature TEXT NOT NULL DEFAULT '',
    related_character_ids_json TEXT NOT NULL DEFAULT '[]',
    glossary_revision INTEGER NOT NULL DEFAULT 1,
    chapter_id TEXT REFERENCES chapters(chapter_id) ON DELETE SET NULL,
    chapter_order INTEGER,
    page_id TEXT REFERENCES pages(page_id) ON DELETE SET NULL,
    region_id TEXT,
    editor_document_revision INTEGER,
    approval_status TEXT NOT NULL DEFAULT 'approved'
        CHECK (approval_status IN ('pending_review', 'approved', 'rejected', 'locked', 'superseded', 'conflict', 'stale')),
    provenance TEXT NOT NULL DEFAULT 'user_approved',
    revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS translation_memory_revisions (
    revision_id TEXT PRIMARY KEY,
    tm_id TEXT NOT NULL REFERENCES translation_memory(tm_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    previous_translation TEXT NOT NULL,
    new_translation TEXT NOT NULL,
    changed_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS chapter_summaries (
    summary_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT NOT NULL REFERENCES chapters(chapter_id) ON DELETE CASCADE,
    chapter_order INTEGER NOT NULL,
    summary_text TEXT NOT NULL,
    key_events_json TEXT NOT NULL DEFAULT '[]',
    mentioned_characters_json TEXT NOT NULL DEFAULT '[]',
    new_terminology_json TEXT NOT NULL DEFAULT '[]',
    confirmed_relationships_json TEXT NOT NULL DEFAULT '[]',
    unresolved_questions_json TEXT NOT NULL DEFAULT '[]',
    approval_status TEXT NOT NULL DEFAULT 'pending_review'
        CHECK (approval_status IN ('pending_review', 'approved', 'rejected', 'locked', 'superseded', 'conflict', 'stale')),
    model_provenance TEXT,
    source_doc_revisions_json TEXT NOT NULL DEFAULT '[]',
    revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    UNIQUE(chapter_id)
);

CREATE TABLE IF NOT EXISTS story_facts (
    fact_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    statement TEXT NOT NULL,
    related_characters_json TEXT NOT NULL DEFAULT '[]',
    related_organizations_json TEXT NOT NULL DEFAULT '[]',
    first_confirmed_chapter_order INTEGER NOT NULL,
    effective_to_chapter_order INTEGER,
    approval_status TEXT NOT NULL DEFAULT 'approved'
        CHECK (approval_status IN ('pending_review', 'approved', 'rejected', 'locked', 'superseded', 'conflict', 'stale')),
    provenance TEXT NOT NULL DEFAULT 'user_created',
    revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS context_snapshots (
    snapshot_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT REFERENCES chapters(chapter_id) ON DELETE SET NULL,
    chapter_order INTEGER,
    page_id TEXT REFERENCES pages(page_id) ON DELETE SET NULL,
    glossary_revision INTEGER NOT NULL,
    character_memory_revision INTEGER NOT NULL,
    story_memory_revision INTEGER NOT NULL,
    translation_memory_revision INTEGER NOT NULL,
    retrieved_entries_json TEXT NOT NULL,
    context_payload_json TEXT NOT NULL,
    context_payload_hash TEXT NOT NULL,
    dependency_fingerprint TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    token_budget INTEGER NOT NULL,
    estimated_tokens_used INTEGER NOT NULL,
    stale INTEGER NOT NULL DEFAULT 0,
    stale_reason TEXT,
    created_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS memory_candidates (
    candidate_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT REFERENCES chapters(chapter_id) ON DELETE SET NULL,
    candidate_kind TEXT NOT NULL CHECK (candidate_kind IN ('glossary', 'character', 'summary', 'story_fact')),
    dedupe_key TEXT NOT NULL,
    source_term TEXT NOT NULL,
    suggested_value TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'custom',
    evidence_json TEXT NOT NULL DEFAULT '[]',
    evidence_hash TEXT NOT NULL,
    model_id TEXT,
    confidence REAL,
    status TEXT NOT NULL DEFAULT 'pending_review'
        CHECK (status IN ('pending_review', 'approved', 'rejected', 'conflict')),
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS memory_conflicts (
    conflict_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    entity_kind TEXT NOT NULL CHECK (entity_kind IN ('glossary', 'character', 'story_fact', 'translation_memory')),
    existing_entity_id TEXT NOT NULL,
    conflicting_source TEXT NOT NULL,
    existing_value TEXT NOT NULL,
    proposed_value TEXT NOT NULL,
    reason TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved_keep_existing', 'resolved_accept_proposed', 'resolved_custom')),
    resolution_note TEXT,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS memory_revisions (
    event_id TEXT PRIMARY KEY,
    series_id TEXT REFERENCES series(series_id) ON DELETE CASCADE,
    entity_kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    action TEXT NOT NULL,
    revision INTEGER NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    created_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS memory_evidence (
    evidence_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    entity_kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    chapter_id TEXT,
    page_id TEXT,
    region_id TEXT,
    source_excerpt TEXT NOT NULL DEFAULT '',
    translated_excerpt TEXT NOT NULL DEFAULT '',
    source_available INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS consistency_exceptions (
    exception_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT,
    region_id TEXT NOT NULL,
    reason_code TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_unix_ms INTEGER NOT NULL,
    UNIQUE(series_id, region_id, reason_code)
);

-- Covering B-Tree Indexes for fast isolated lookups (verified with EXPLAIN QUERY PLAN)
CREATE INDEX IF NOT EXISTS idx_characters_series_status ON characters(series_id, approval_status);
CREATE INDEX IF NOT EXISTS idx_char_aliases_series_norm ON character_aliases(series_id, normalized_key);
CREATE INDEX IF NOT EXISTS idx_char_rel_series ON character_relationships(series_id, source_character_id, target_character_id);
CREATE INDEX IF NOT EXISTS idx_glossary_series_scope ON glossary_entries(series_id, scope, approval_status, normalized_source_key);
CREATE INDEX IF NOT EXISTS idx_glossary_global_norm ON glossary_entries(scope, approval_status, normalized_source_key);
CREATE INDEX IF NOT EXISTS idx_tm_series_lang_norm ON translation_memory(series_id, source_language, approval_status, normalized_source_text);
CREATE INDEX IF NOT EXISTS idx_tm_series_chapter ON translation_memory(series_id, chapter_order, approval_status);
CREATE INDEX IF NOT EXISTS idx_summaries_series_order ON chapter_summaries(series_id, approval_status, chapter_order);
CREATE INDEX IF NOT EXISTS idx_facts_series_order ON story_facts(series_id, approval_status, first_confirmed_chapter_order);
CREATE INDEX IF NOT EXISTS idx_snapshots_series ON context_snapshots(series_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_candidates_series_dedupe ON memory_candidates(series_id, dedupe_key, evidence_hash);
CREATE INDEX IF NOT EXISTS idx_conflicts_series_status ON memory_conflicts(series_id, status);
CREATE INDEX IF NOT EXISTS idx_evidence_entity ON memory_evidence(series_id, entity_kind, entity_id);
