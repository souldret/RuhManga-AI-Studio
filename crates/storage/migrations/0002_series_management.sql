-- Migration 0002: Series, Chapter, Page, Pipeline Job, and Editor Document link tables.

CREATE TABLE IF NOT EXISTS series (
    series_id TEXT PRIMARY KEY,
    turkish_title TEXT NOT NULL,
    original_title TEXT NOT NULL DEFAULT '',
    alternative_titles_json TEXT NOT NULL DEFAULT '[]',
    source_language TEXT NOT NULL DEFAULT 'auto',
    target_language TEXT NOT NULL DEFAULT 'turkish',
    genre TEXT NOT NULL DEFAULT '',
    translation_profile TEXT NOT NULL DEFAULT 'general',
    description TEXT NOT NULL DEFAULT '',
    cover_image_path TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived')),
    memory_revision INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS series_settings (
    series_id TEXT PRIMARY KEY REFERENCES series(series_id) ON DELETE CASCADE,
    default_translation_model TEXT,
    default_ocr_language TEXT,
    default_font_family TEXT,
    default_style_preset TEXT,
    context_token_budget INTEGER NOT NULL DEFAULT 1536 CHECK (context_token_budget >= 256 AND context_token_budget <= 16384),
    include_glossary INTEGER NOT NULL DEFAULT 1,
    include_characters INTEGER NOT NULL DEFAULT 1,
    include_translation_memory INTEGER NOT NULL DEFAULT 1,
    include_chapter_summaries INTEGER NOT NULL DEFAULT 1,
    include_story_facts INTEGER NOT NULL DEFAULT 1,
    allow_future_chapter_context INTEGER NOT NULL DEFAULT 0,
    enforce_locked_terminology INTEGER NOT NULL DEFAULT 1,
    series_notes TEXT NOT NULL DEFAULT '',
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS chapters (
    chapter_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_label TEXT NOT NULL,
    chapter_title TEXT NOT NULL DEFAULT '',
    chronological_order INTEGER NOT NULL,
    source_language TEXT,
    translation_status TEXT NOT NULL DEFAULT 'pending'
        CHECK (translation_status IN ('pending', 'in_progress', 'completed', 'review_required')),
    review_status TEXT NOT NULL DEFAULT 'unreviewed'
        CHECK (review_status IN ('unreviewed', 'needs_review', 'approved')),
    summary_status TEXT NOT NULL DEFAULT 'none'
        CHECK (summary_status IN ('none', 'candidate', 'approved')),
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    UNIQUE(series_id, chapter_label),
    UNIQUE(series_id, chronological_order)
);

CREATE TABLE IF NOT EXISTS pages (
    page_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT NOT NULL REFERENCES chapters(chapter_id) ON DELETE CASCADE,
    page_order INTEGER NOT NULL CHECK (page_order >= 0),
    source_fingerprint TEXT NOT NULL,
    source_image_path TEXT NOT NULL,
    translation_status TEXT NOT NULL DEFAULT 'pending'
        CHECK (translation_status IN ('pending', 'in_progress', 'completed', 'review_required')),
    review_status TEXT NOT NULL DEFAULT 'unreviewed'
        CHECK (review_status IN ('unreviewed', 'needs_review', 'approved')),
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    UNIQUE(chapter_id, page_order)
);

CREATE TABLE IF NOT EXISTS project_job_links (
    job_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT NOT NULL REFERENCES chapters(chapter_id) ON DELETE CASCADE,
    page_id TEXT NOT NULL REFERENCES pages(page_id) ON DELETE CASCADE,
    source_fingerprint TEXT NOT NULL,
    job_workspace_rel TEXT NOT NULL DEFAULT '',
    linked_unix_ms INTEGER NOT NULL,
    UNIQUE(page_id, job_id)
);

CREATE TABLE IF NOT EXISTS editor_document_links (
    document_id TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(series_id) ON DELETE CASCADE,
    chapter_id TEXT NOT NULL REFERENCES chapters(chapter_id) ON DELETE CASCADE,
    page_id TEXT NOT NULL REFERENCES pages(page_id) ON DELETE CASCADE,
    job_id TEXT,
    editor_workspace_rel TEXT NOT NULL DEFAULT '',
    last_known_revision INTEGER NOT NULL DEFAULT 1,
    linked_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_series_status ON series(status, updated_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_chapters_series_order ON chapters(series_id, chronological_order ASC);
CREATE INDEX IF NOT EXISTS idx_pages_chapter_order ON pages(chapter_id, page_order ASC);
CREATE INDEX IF NOT EXISTS idx_pages_series_fp ON pages(series_id, source_fingerprint);
CREATE INDEX IF NOT EXISTS idx_job_links_series ON project_job_links(series_id, chapter_id);
CREATE INDEX IF NOT EXISTS idx_editor_links_series ON editor_document_links(series_id, chapter_id);
