# Quality Assurance Schema & SQLite Persistence (Migration 0007)

## Versioned Report Schema (`QUALITY_REPORT_SCHEMA_VERSION = 1`)

Each `QualityReport` records:
- Scope & identity (`report_id`, `run_id`, `scope_kind`, `series_id`, `chapter_id`, `batch_chapter_id`, `page_id`, `job_id`, `publication_id`, `document_id`, `document_revision`)
- Input artifact fingerprints (`source_sha256`, `masters`, `publication`)
- Active profile (`fast`, `balanced`, `deep`), rule versions map, and actual models used
- Explicit check coverage (`checks_passed`, `checks_issue_found`, `checks_not_applicable`, `checks_skipped`, `checks_unavailable`, `checks_failed`)
- Severity distribution (`critical_issues`, `major_issues`, `minor_issues`, `info_issues`)
- Stable-ID issues (`qi-<16-hex>`), root-cause links (`root_cause_issue_id`), evidence artifacts, review decisions, correction candidates, correction attempts
- Optional explainable `QualityIndexSummary` and mandatory `PublicationQualityGateDecision`
- Staleness tracking (`stale`, `stale_reason`)

## SQLite Tables (`0007_quality_assurance.sql`, `LATEST_SCHEMA_VERSION = 7`)

1. `quality_runs` — execution lifecycle, scope, profile, cancel/pause flags, duration
2. `quality_reports` — revision-anchored reports with gate status and stale flags
3. `quality_issues` — deduplicated stable-ID issues (`ON CONFLICT(issue_id) DO UPDATE`) preserving prior review state across rechecks
4. `quality_issue_evidence` — visual crop/heatmap PNGs and structured evidence metadata pinned to `document_revision`
5. `quality_review_decisions` — append-only human review audit trail (`Open`, `UnderReview`, `CorrectionProposed`, `CorrectionApplied`, `Resolved`, `FalsePositive`, `AcceptedWithWarning`, `Stale`)
6. `quality_correction_candidates` — revision-checked (`base_revision`) correction proposals with `input_fingerprint` deduplication and stale flags
7. `quality_correction_attempts` — loop-safety audit log tracking attempt count, rollback status, and whether a new critical issue was introduced
8. `quality_rule_versions` — synchronized rule catalog
9. `quality_check_cache` — keyed by `SHA-256(rule_id | rule_version | artifact_fingerprint | document_revision | config_fingerprint | model_revision | context_snapshot_id)`

## Export Security (JSON, CSV, HTML)

- CSV cells neutralize spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`) with a leading `'`.
- HTML exports escape `&`, `<`, `>`, `"`, `'` on all untrusted strings.
- API tokens (`sk-`, `Bearer `, `hf_`, `ghp_`, `AIza`) and local user profile paths (`C:\Users\<name>\`) are scrubbed.
- Raw user dialogues are omitted by default in diagnostic exports (`include_dialogue_snippets = false`).
