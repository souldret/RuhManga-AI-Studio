-- Migration 0005: Persistent batch processing, import/export manifests, queue, attempts,
-- checkpoints, context snapshots, and bounded event log (Task 015).
-- Reuses existing `series`, `chapters`, `pages`, and `context_snapshots` tables; no duplicate
-- project/chapter/page tables are created.

CREATE TABLE IF NOT EXISTS import_manifests (
    import_id TEXT PRIMARY KEY,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'validated', 'committed', 'cancelled', 'failed')),
    display_name TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_root TEXT NOT NULL DEFAULT '',
    series_id TEXT REFERENCES series(series_id) ON DELETE SET NULL,
    plan_revision INTEGER NOT NULL DEFAULT 1,
    plan_fingerprint TEXT NOT NULL,
    plan_json TEXT NOT NULL,
    result_batch_id TEXT,
    error TEXT,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS batch_jobs (
    batch_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    series_id TEXT REFERENCES series(series_id) ON DELETE SET NULL,
    source_import_id TEXT REFERENCES import_manifests(import_id) ON DELETE SET NULL,
    status TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN (
            'draft', 'ready', 'queued', 'running', 'pause_requested', 'paused',
            'cancel_requested', 'cancelled', 'interrupted', 'completed',
            'completed_with_review', 'partially_completed', 'failed', 'blocked'
        )),
    pipeline_config_json TEXT NOT NULL,
    batch_config_json TEXT NOT NULL,
    hardware_profile TEXT NOT NULL DEFAULT 'auto',
    quality_preset TEXT NOT NULL DEFAULT 'balanced',
    context_policy_json TEXT NOT NULL DEFAULT '{}',
    memory_snapshot_ref TEXT,
    memory_snapshot_ids_json TEXT NOT NULL DEFAULT '[]',
    priority INTEGER NOT NULL DEFAULT 0,
    explicit_order INTEGER NOT NULL DEFAULT 0,
    pause_requested INTEGER NOT NULL DEFAULT 0,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    current_chapter_id TEXT,
    current_page_id TEXT,
    current_stage TEXT,
    claim_owner TEXT,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    started_unix_ms INTEGER,
    completed_unix_ms INTEGER,
    last_error TEXT
);

CREATE TABLE IF NOT EXISTS batch_chapters (
    batch_chapter_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES batch_jobs(batch_id) ON DELETE CASCADE,
    chapter_id TEXT REFERENCES chapters(chapter_id) ON DELETE SET NULL,
    chapter_label TEXT NOT NULL,
    group_label TEXT NOT NULL DEFAULT '',
    grouping_source TEXT NOT NULL DEFAULT 'auto',
    grouping_ambiguous INTEGER NOT NULL DEFAULT 0,
    chronological_order INTEGER NOT NULL,
    explicit_order INTEGER NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN (
            'pending', 'queued', 'running', 'paused', 'interrupted', 'completed',
            'completed_with_review', 'partially_completed', 'failed', 'cancelled', 'blocked'
        )),
    page_count INTEGER NOT NULL DEFAULT 0,
    completed_pages INTEGER NOT NULL DEFAULT 0,
    review_pages INTEGER NOT NULL DEFAULT 0,
    failed_pages INTEGER NOT NULL DEFAULT 0,
    cancelled_pages INTEGER NOT NULL DEFAULT 0,
    paused INTEGER NOT NULL DEFAULT 0,
    current_stage TEXT,
    started_unix_ms INTEGER,
    completed_unix_ms INTEGER,
    readiness TEXT NOT NULL DEFAULT 'incomplete',
    export_status TEXT NOT NULL DEFAULT 'not_exported',
    last_error TEXT,
    UNIQUE(batch_id, explicit_order)
);

CREATE TABLE IF NOT EXISTS batch_page_tasks (
    task_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES batch_jobs(batch_id) ON DELETE CASCADE,
    batch_chapter_id TEXT NOT NULL REFERENCES batch_chapters(batch_chapter_id) ON DELETE CASCADE,
    chapter_id TEXT REFERENCES chapters(chapter_id) ON DELETE SET NULL,
    page_id TEXT REFERENCES pages(page_id) ON DELETE SET NULL,
    page_order INTEGER NOT NULL,
    explicit_order INTEGER NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    source_kind TEXT NOT NULL,
    source_origin TEXT NOT NULL,
    source_staged_path TEXT NOT NULL,
    source_file_name TEXT NOT NULL,
    source_sha256 TEXT NOT NULL,
    source_size_bytes INTEGER NOT NULL,
    image_width INTEGER NOT NULL,
    image_height INTEGER NOT NULL,
    image_format TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued'
        CHECK (status IN (
            'queued', 'running', 'paused', 'completed', 'completed_with_review',
            'failed', 'cancelled', 'interrupted', 'blocked'
        )),
    stage TEXT,
    claim_owner TEXT,
    claim_token TEXT,
    claim_expires_unix_ms INTEGER,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 2,
    active_attempt_id TEXT,
    pipeline_job_id TEXT,
    retry_from_stage TEXT,
    last_checkpoint_ref TEXT,
    context_snapshot_id TEXT,
    output_path TEXT,
    output_sha256 TEXT,
    output_revision INTEGER NOT NULL DEFAULT 0,
    editor_document_id TEXT,
    editor_revision INTEGER,
    review_required INTEGER NOT NULL DEFAULT 0,
    review_acknowledged INTEGER NOT NULL DEFAULT 0,
    review_reasons_json TEXT NOT NULL DEFAULT '[]',
    last_error TEXT,
    last_error_code TEXT,
    elapsed_ms REAL NOT NULL DEFAULT 0,
    processed_regions INTEGER NOT NULL DEFAULT 0,
    stage_cache_hits INTEGER NOT NULL DEFAULT 0,
    stage_executions INTEGER NOT NULL DEFAULT 0,
    model_load_ms REAL NOT NULL DEFAULT 0,
    model_load_count INTEGER NOT NULL DEFAULT 0,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    started_unix_ms INTEGER,
    completed_unix_ms INTEGER,
    UNIQUE(batch_chapter_id, page_order)
);

CREATE TABLE IF NOT EXISTS batch_task_attempts (
    attempt_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES batch_page_tasks(task_id) ON DELETE CASCADE,
    attempt_number INTEGER NOT NULL,
    claim_owner TEXT NOT NULL,
    status TEXT NOT NULL,
    pipeline_job_id TEXT,
    started_unix_ms INTEGER NOT NULL,
    completed_unix_ms INTEGER,
    error_code TEXT,
    error_message TEXT,
    stages_json TEXT NOT NULL DEFAULT '{}',
    UNIQUE(task_id, attempt_number)
);

CREATE TABLE IF NOT EXISTS batch_checkpoints (
    checkpoint_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES batch_jobs(batch_id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES batch_page_tasks(task_id) ON DELETE CASCADE,
    stage TEXT NOT NULL,
    pipeline_job_id TEXT,
    config_hash TEXT,
    source_sha256 TEXT NOT NULL,
    output_sha256 TEXT,
    artifact_ref TEXT NOT NULL,
    created_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS batch_context_snapshots (
    id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES batch_jobs(batch_id) ON DELETE CASCADE,
    chapter_id TEXT,
    task_id TEXT,
    page_id TEXT,
    policy TEXT NOT NULL,
    memory_snapshot_db TEXT,
    series_memory_revision INTEGER,
    glossary_revision INTEGER,
    context_snapshot_id TEXT,
    dependency_fingerprint TEXT,
    frozen INTEGER NOT NULL DEFAULT 1,
    created_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS batch_events (
    event_seq INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id TEXT,
    chapter_id TEXT,
    page_id TEXT,
    pipeline_job_id TEXT,
    task_attempt_id TEXT,
    event_kind TEXT NOT NULL,
    message TEXT NOT NULL DEFAULT '',
    payload_json TEXT NOT NULL DEFAULT '{}',
    timestamp_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS export_manifests (
    export_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES batch_jobs(batch_id) ON DELETE CASCADE,
    chapter_id TEXT,
    format TEXT NOT NULL,
    status TEXT NOT NULL,
    policy TEXT NOT NULL,
    output_path TEXT,
    manifest_path TEXT,
    archive_sha256 TEXT,
    manifest_json TEXT NOT NULL,
    expected_pages INTEGER NOT NULL DEFAULT 0,
    exported_pages INTEGER NOT NULL DEFAULT 0,
    translated_pages INTEGER NOT NULL DEFAULT 0,
    fallback_pages INTEGER NOT NULL DEFAULT 0,
    publication_ready INTEGER NOT NULL DEFAULT 0,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_import_manifests_status ON import_manifests(status, updated_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_batch_jobs_status ON batch_jobs(status, explicit_order ASC, created_unix_ms ASC);
CREATE INDEX IF NOT EXISTS idx_batch_chapters_batch ON batch_chapters(batch_id, explicit_order ASC);
CREATE INDEX IF NOT EXISTS idx_batch_chapters_chapter ON batch_chapters(chapter_id);
CREATE INDEX IF NOT EXISTS idx_batch_tasks_batch_status ON batch_page_tasks(batch_id, status, priority DESC, explicit_order ASC);
CREATE INDEX IF NOT EXISTS idx_batch_tasks_chapter_order ON batch_page_tasks(batch_chapter_id, page_order ASC);
CREATE INDEX IF NOT EXISTS idx_batch_tasks_page ON batch_page_tasks(page_id);
CREATE INDEX IF NOT EXISTS idx_batch_tasks_pipeline_job ON batch_page_tasks(pipeline_job_id);
CREATE INDEX IF NOT EXISTS idx_batch_tasks_claim ON batch_page_tasks(batch_id, status, claim_owner, claim_expires_unix_ms);
CREATE INDEX IF NOT EXISTS idx_batch_attempts_task ON batch_task_attempts(task_id, attempt_number ASC);
CREATE INDEX IF NOT EXISTS idx_batch_checkpoints_task ON batch_checkpoints(task_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_batch_context_batch ON batch_context_snapshots(batch_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_batch_events_batch_seq ON batch_events(batch_id, event_seq ASC);
CREATE INDEX IF NOT EXISTS idx_export_manifests_batch ON export_manifests(batch_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_export_manifests_chapter ON export_manifests(chapter_id, created_unix_ms DESC);
