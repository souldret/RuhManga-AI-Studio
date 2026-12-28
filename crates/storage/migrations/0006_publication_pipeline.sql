-- Migration 0006: Professional publication pipeline storage (Task 016).
-- Persistent publication profiles, seasonal templates, series-specific overrides,
-- branding asset registry with revisions, publication plans, publication records,
-- append-only history events, page checkpoints, asset references, and upload attempt metadata.
-- Secrets and authentication tokens are intentionally NOT stored in any of these tables.

CREATE TABLE IF NOT EXISTS publication_profiles (
    profile_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    is_builtin INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 1,
    config_json TEXT NOT NULL,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS publication_templates (
    template_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'normal',
    description TEXT NOT NULL DEFAULT '',
    is_builtin INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 1,
    config_json TEXT NOT NULL,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS publication_series_settings (
    series_id TEXT PRIMARY KEY REFERENCES series(series_id) ON DELETE CASCADE,
    profile_id TEXT NOT NULL,
    template_id TEXT,
    overrides_json TEXT NOT NULL DEFAULT '{}',
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS branding_assets (
    asset_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    display_name TEXT NOT NULL,
    asset_type TEXT NOT NULL CHECK (asset_type IN (
        'watermark', 'chapter_end', 'chapter_start', 'logo', 'credit_page',
        'seasonal_asset', 'translator_credits', 'editor_credits', 'announcement'
    )),
    original_format TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    has_alpha INTEGER NOT NULL DEFAULT 0,
    sha256 TEXT NOT NULL,
    storage_ref TEXT NOT NULL,
    license_info TEXT,
    preview_ref TEXT,
    created_unix_ms INTEGER NOT NULL,
    is_current INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (asset_id, revision)
);

CREATE INDEX IF NOT EXISTS idx_branding_assets_sha ON branding_assets(sha256);
CREATE INDEX IF NOT EXISTS idx_branding_assets_type ON branding_assets(asset_type, is_current);

CREATE TABLE IF NOT EXISTS publication_plans (
    plan_id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL DEFAULT 1,
    batch_id TEXT,
    batch_chapter_id TEXT NOT NULL,
    series_id TEXT,
    chapter_id TEXT,
    profile_id TEXT NOT NULL,
    readiness TEXT NOT NULL DEFAULT 'incomplete',
    review_status TEXT NOT NULL DEFAULT 'not_required',
    plan_fingerprint TEXT NOT NULL,
    masters_fingerprint TEXT NOT NULL,
    reusable_publication_id TEXT,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    plan_json TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_publication_plans_chapter ON publication_plans(batch_chapter_id);

CREATE TABLE IF NOT EXISTS publication_records (
    publication_id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL,
    plan_revision INTEGER NOT NULL DEFAULT 1,
    batch_id TEXT,
    series_id TEXT,
    chapter_id TEXT,
    batch_chapter_id TEXT NOT NULL,
    chapter_label TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL DEFAULT 1,
    plan_fingerprint TEXT NOT NULL,
    masters_fingerprint TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN (
        'draft', 'preparing', 'prepared', 'exported_locally', 'upload_pending',
        'uploading', 'uploaded_as_draft', 'published', 'failed', 'interrupted',
        'stale', 'cancelled', 'blocked'
    )),
    readiness TEXT NOT NULL DEFAULT 'incomplete',
    review_status TEXT NOT NULL DEFAULT 'not_required',
    format TEXT NOT NULL,
    source_page_count INTEGER NOT NULL DEFAULT 0,
    output_image_count INTEGER NOT NULL DEFAULT 0,
    branding_image_count INTEGER NOT NULL DEFAULT 0,
    master_total_bytes INTEGER NOT NULL DEFAULT 0,
    final_total_bytes INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0,
    output_dir TEXT,
    output_zip TEXT,
    output_archive_sha256 TEXT,
    output_checksum TEXT NOT NULL DEFAULT '',
    manifest_path TEXT,
    generation_dir TEXT,
    staging_dir TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    plan_json TEXT NOT NULL DEFAULT '{}',
    manifest_json TEXT,
    warnings_json TEXT NOT NULL DEFAULT '[]',
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    completed_unix_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_publication_records_chapter ON publication_records(batch_chapter_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_publication_records_fingerprint ON publication_records(plan_fingerprint);
CREATE INDEX IF NOT EXISTS idx_publication_records_status ON publication_records(status);

CREATE TABLE IF NOT EXISTS publication_history_events (
    event_id INTEGER PRIMARY KEY AUTOINCREMENT,
    publication_id TEXT NOT NULL REFERENCES publication_records(publication_id) ON DELETE CASCADE,
    event_kind TEXT NOT NULL,
    stage TEXT NOT NULL DEFAULT '',
    page_id TEXT,
    message TEXT NOT NULL DEFAULT '',
    payload_json TEXT NOT NULL DEFAULT '{}',
    timestamp_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_publication_history_events_pub ON publication_history_events(publication_id, event_id);

CREATE TABLE IF NOT EXISTS publication_checkpoints (
    publication_id TEXT NOT NULL REFERENCES publication_records(publication_id) ON DELETE CASCADE,
    output_filename TEXT NOT NULL,
    output_order INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_unix_ms INTEGER NOT NULL,
    PRIMARY KEY (publication_id, output_filename)
);

CREATE TABLE IF NOT EXISTS publication_asset_refs (
    publication_id TEXT NOT NULL REFERENCES publication_records(publication_id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    asset_type TEXT NOT NULL,
    PRIMARY KEY (publication_id, asset_id, revision)
);

CREATE TABLE IF NOT EXISTS publication_upload_attempts (
    attempt_id TEXT PRIMARY KEY,
    publication_id TEXT NOT NULL REFERENCES publication_records(publication_id) ON DELETE CASCADE,
    target_series_identity TEXT NOT NULL DEFAULT '',
    target_chapter_identity TEXT NOT NULL DEFAULT '',
    package_checksum TEXT NOT NULL,
    request_identity TEXT NOT NULL,
    idempotency_key TEXT,
    remote_draft_identity TEXT,
    upload_status TEXT NOT NULL DEFAULT 'pending',
    last_confirmed_remote_state TEXT,
    error_code TEXT,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_publication_upload_attempts_pub ON publication_upload_attempts(publication_id, created_unix_ms DESC);
