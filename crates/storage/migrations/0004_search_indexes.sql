-- Migration 0004: FTS5 Multilingual Full-Text Search Virtual Tables & Sync Triggers.

CREATE VIRTUAL TABLE IF NOT EXISTS glossary_fts USING fts5(
    entry_id UNINDEXED,
    series_id UNINDEXED,
    source_term,
    approved_turkish_term,
    notes,
    tokenize='unicode61 remove_diacritics 0'
);

CREATE VIRTUAL TABLE IF NOT EXISTS tm_fts USING fts5(
    tm_id UNINDEXED,
    series_id UNINDEXED,
    source_language UNINDEXED,
    source_text,
    approved_translation,
    tokenize='unicode61 remove_diacritics 0'
);

CREATE VIRTUAL TABLE IF NOT EXISTS character_alias_fts USING fts5(
    alias_id UNINDEXED,
    series_id UNINDEXED,
    character_id UNINDEXED,
    alias_text,
    tokenize='unicode61 remove_diacritics 0'
);

CREATE TRIGGER IF NOT EXISTS trg_glossary_ai AFTER INSERT ON glossary_entries BEGIN
    INSERT INTO glossary_fts(entry_id, series_id, source_term, approved_turkish_term, notes)
    VALUES (new.entry_id, COALESCE(new.series_id, '__global__'), new.source_term, new.approved_turkish_term, new.notes);
END;

CREATE TRIGGER IF NOT EXISTS trg_glossary_ad AFTER DELETE ON glossary_entries BEGIN
    DELETE FROM glossary_fts WHERE entry_id = old.entry_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_glossary_au AFTER UPDATE ON glossary_entries BEGIN
    DELETE FROM glossary_fts WHERE entry_id = old.entry_id;
    INSERT INTO glossary_fts(entry_id, series_id, source_term, approved_turkish_term, notes)
    VALUES (new.entry_id, COALESCE(new.series_id, '__global__'), new.source_term, new.approved_turkish_term, new.notes);
END;

CREATE TRIGGER IF NOT EXISTS trg_tm_ai AFTER INSERT ON translation_memory BEGIN
    INSERT INTO tm_fts(tm_id, series_id, source_language, source_text, approved_translation)
    VALUES (new.tm_id, new.series_id, new.source_language, new.source_text, new.approved_translation);
END;

CREATE TRIGGER IF NOT EXISTS trg_tm_ad AFTER DELETE ON translation_memory BEGIN
    DELETE FROM tm_fts WHERE tm_id = old.tm_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_tm_au AFTER UPDATE ON translation_memory BEGIN
    DELETE FROM tm_fts WHERE tm_id = old.tm_id;
    INSERT INTO tm_fts(tm_id, series_id, source_language, source_text, approved_translation)
    VALUES (new.tm_id, new.series_id, new.source_language, new.source_text, new.approved_translation);
END;

CREATE TRIGGER IF NOT EXISTS trg_alias_ai AFTER INSERT ON character_aliases BEGIN
    INSERT INTO character_alias_fts(alias_id, series_id, character_id, alias_text)
    VALUES (new.alias_id, new.series_id, new.character_id, new.alias_text);
END;

CREATE TRIGGER IF NOT EXISTS trg_alias_ad AFTER DELETE ON character_aliases BEGIN
    DELETE FROM character_alias_fts WHERE alias_id = old.alias_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_alias_au AFTER UPDATE ON character_aliases BEGIN
    DELETE FROM character_alias_fts WHERE alias_id = old.alias_id;
    INSERT INTO character_alias_fts(alias_id, series_id, character_id, alias_text)
    VALUES (new.alias_id, new.series_id, new.character_id, new.alias_text);
END;
