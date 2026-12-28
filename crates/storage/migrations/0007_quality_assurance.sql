-- Migration 0007: Centralized Quality Assurance Engine (Task 017).
-- Persistent quality runs, revision-aware reports, stable-ID issues, visual evidence,
-- human review decisions, revision-checked correction candidates, loop-safe correction attempts,
-- versioned rule catalog, and incremental check cache.

CREATE TABLE IF NOT EXISTS quality_runs (
    run_id TEXT PRIMARY KEY,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN (
        'region', 'page', 'editor_document', 'chapter', 'batch', 'publication', 'recheck'
    )),
    series_id TEXT,
    chapter_id TEXT,
    batch_chapter_id TEXT,
    page_id TEXT,
    job_id TEXT,
    publication_id TEXT,
    profile_id TEXT NOT NULL CHECK (profile_id IN ('fast', 'balanced', 'deep')),
    status TEXT NOT NULL CHECK (status IN (
        'queued', 'running', 'paused', 'completed', 'cancelled', 'failed'
    )),
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    pause_requested INTEGER NOT NULL DEFAULT 0,
    config_json TEXT NOT NULL DEFAULT '{}',
    total_rules INTEGER NOT NULL DEFAULT 0,
    completed_rules INTEGER NOT NULL DEFAULT 0,
    unavailable_rules INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    error_message TEXT,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    completed_unix_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_quality_runs_chapter ON quality_runs(batch_chapter_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_quality_runs_job ON quality_runs(job_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_quality_runs_pub ON quality_runs(publication_id, created_unix_ms DESC);

CREATE TABLE IF NOT EXISTS quality_reports (
    report_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES quality_runs(run_id) ON DELETE CASCADE,
    scope_kind TEXT NOT NULL,
    series_id TEXT,
    chapter_id TEXT,
    batch_chapter_id TEXT,
    page_id TEXT,
    job_id TEXT,
    publication_id TEXT,
    document_id TEXT,
    document_revision INTEGER,
    masters_fingerprint TEXT,
    publication_fingerprint TEXT,
    profile_id TEXT NOT NULL,
    gate_status TEXT NOT NULL CHECK (gate_status IN (
        'ready', 'review_required', 'incomplete', 'blocked'
    )),
    critical_count INTEGER NOT NULL DEFAULT 0,
    major_count INTEGER NOT NULL DEFAULT 0,
    minor_count INTEGER NOT NULL DEFAULT 0,
    info_count INTEGER NOT NULL DEFAULT 0,
    checks_passed INTEGER NOT NULL DEFAULT 0,
    checks_issue_found INTEGER NOT NULL DEFAULT 0,
    checks_unavailable INTEGER NOT NULL DEFAULT 0,
    checks_skipped INTEGER NOT NULL DEFAULT 0,
    checks_failed INTEGER NOT NULL DEFAULT 0,
    stale INTEGER NOT NULL DEFAULT 0,
    stale_reason TEXT,
    report_json TEXT NOT NULL,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_reports_chapter ON quality_reports(batch_chapter_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_quality_reports_job ON quality_reports(job_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_quality_reports_pub ON quality_reports(publication_id, created_unix_ms DESC);
CREATE INDEX IF NOT EXISTS idx_quality_reports_doc ON quality_reports(document_id, document_revision);

CREATE TABLE IF NOT EXISTS quality_issues (
    issue_id TEXT PRIMARY KEY,
    report_id TEXT NOT NULL REFERENCES quality_reports(report_id) ON DELETE CASCADE,
    run_id TEXT NOT NULL REFERENCES quality_runs(run_id) ON DELETE CASCADE,
    rule_id TEXT NOT NULL,
    rule_version TEXT NOT NULL,
    category TEXT NOT NULL CHECK (category IN (
        'detection', 'segmentation', 'ocr', 'translation', 'terminology',
        'cleaner', 'typesetting', 'visual', 'publication', 'integrity'
    )),
    severity TEXT NOT NULL CHECK (severity IN (
        'critical', 'major', 'minor', 'information'
    )),
    evidence_kind TEXT NOT NULL CHECK (evidence_kind IN (
        'deterministic_violation', 'measured_quality_risk', 'heuristic_suspicion',
        'model_assessment', 'human_confirmed'
    )),
    status TEXT NOT NULL CHECK (status IN (
        'open', 'under_review', 'correction_proposed', 'correction_applied',
        'resolved', 'false_positive', 'accepted_with_warning', 'stale'
    )),
    series_id TEXT,
    chapter_id TEXT,
    batch_chapter_id TEXT,
    page_id TEXT,
    job_id TEXT,
    publication_id TEXT,
    region_id TEXT,
    layer_id TEXT,
    document_id TEXT,
    document_revision INTEGER,
    source_fingerprint TEXT NOT NULL DEFAULT '',
    root_cause_issue_id TEXT,
    bbox_json TEXT,
    explanation TEXT NOT NULL,
    technical_evidence_json TEXT NOT NULL DEFAULT '{}',
    detection_method TEXT NOT NULL,
    confidence REAL,
    confidence_note TEXT,
    suggested_action TEXT NOT NULL DEFAULT '',
    correction_eligibility TEXT NOT NULL DEFAULT 'human_approval_required',
    deterministic_blocking INTEGER NOT NULL DEFAULT 0,
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_issues_report ON quality_issues(report_id, severity, status);
CREATE INDEX IF NOT EXISTS idx_quality_issues_chapter ON quality_issues(batch_chapter_id, category, severity);
CREATE INDEX IF NOT EXISTS idx_quality_issues_region ON quality_issues(region_id, status);
CREATE INDEX IF NOT EXISTS idx_quality_issues_status ON quality_issues(status, severity);

CREATE TABLE IF NOT EXISTS quality_issue_evidence (
    evidence_id TEXT PRIMARY KEY,
    issue_id TEXT NOT NULL REFERENCES quality_issues(issue_id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    asset_path TEXT,
    mime_type TEXT,
    document_revision INTEGER,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_evidence_issue ON quality_issue_evidence(issue_id);

CREATE TABLE IF NOT EXISTS quality_review_decisions (
    decision_id TEXT PRIMARY KEY,
    issue_id TEXT NOT NULL REFERENCES quality_issues(issue_id) ON DELETE CASCADE,
    previous_status TEXT NOT NULL,
    new_status TEXT NOT NULL,
    decision_kind TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    document_revision INTEGER,
    reviewer TEXT NOT NULL DEFAULT 'local_user',
    created_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_reviews_issue ON quality_review_decisions(issue_id, created_unix_ms DESC);

CREATE TABLE IF NOT EXISTS quality_correction_candidates (
    candidate_id TEXT PRIMARY KEY,
    issue_id TEXT NOT NULL REFERENCES quality_issues(issue_id) ON DELETE CASCADE,
    document_id TEXT,
    base_revision INTEGER,
    region_id TEXT,
    layer_id TEXT,
    correction_kind TEXT NOT NULL,
    safe_auto_eligible INTEGER NOT NULL DEFAULT 0,
    original_value TEXT NOT NULL DEFAULT '',
    suggested_value TEXT NOT NULL DEFAULT '',
    explanation TEXT NOT NULL DEFAULT '',
    model_id TEXT,
    context_snapshot_id TEXT,
    estimated_impact TEXT NOT NULL DEFAULT '',
    validation_passed INTEGER NOT NULL DEFAULT 0,
    validation_notes_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL CHECK (status IN (
        'proposed', 'accepted', 'applied', 'rejected', 'rolled_back', 'stale'
    )),
    stale INTEGER NOT NULL DEFAULT 0,
    stale_reason TEXT,
    input_fingerprint TEXT NOT NULL DEFAULT '',
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_candidates_issue ON quality_correction_candidates(issue_id, created_unix_ms DESC);

CREATE TABLE IF NOT EXISTS quality_correction_attempts (
    attempt_id TEXT PRIMARY KEY,
    issue_id TEXT NOT NULL REFERENCES quality_issues(issue_id) ON DELETE CASCADE,
    candidate_id TEXT REFERENCES quality_correction_candidates(candidate_id) ON DELETE SET NULL,
    attempt_number INTEGER NOT NULL,
    policy_used TEXT NOT NULL,
    outcome TEXT NOT NULL,
    rolled_back INTEGER NOT NULL DEFAULT 0,
    new_critical_introduced INTEGER NOT NULL DEFAULT 0,
    before_revision INTEGER,
    after_revision INTEGER,
    notes TEXT NOT NULL DEFAULT '',
    created_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_attempts_issue ON quality_correction_attempts(issue_id, attempt_number);

CREATE TABLE IF NOT EXISTS quality_rule_versions (
    rule_id TEXT PRIMARY KEY,
    rule_version TEXT NOT NULL,
    category TEXT NOT NULL,
    mandatory INTEGER NOT NULL DEFAULT 0,
    deterministic INTEGER NOT NULL DEFAULT 0,
    description TEXT NOT NULL,
    dependencies_json TEXT NOT NULL DEFAULT '[]',
    updated_unix_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS quality_check_cache (
    cache_key TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL,
    rule_version TEXT NOT NULL,
    artifact_fingerprint TEXT NOT NULL,
    document_revision INTEGER,
    result_json TEXT NOT NULL,
    created_unix_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_quality_cache_rule ON quality_check_cache(rule_id, artifact_fingerprint);
