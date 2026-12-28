import type { DesktopError, PreviewDescriptor } from "./backend";

export type QualityProfileId = "fast" | "balanced" | "deep";

export type QualityCategory =
  | "detection"
  | "segmentation"
  | "ocr"
  | "translation"
  | "terminology"
  | "cleaner"
  | "typesetting"
  | "visual"
  | "publication"
  | "integrity";

export type QualitySeverity = "critical" | "major" | "minor" | "information";

export type EvidenceKind =
  | "deterministic_violation"
  | "measured_quality_risk"
  | "heuristic_suspicion"
  | "model_assessment"
  | "human_confirmed";

export type CheckExecutionStatus =
  | "passed"
  | "issue_found"
  | "not_applicable"
  | "skipped"
  | "unavailable"
  | "failed";

export type IssueStatus =
  | "open"
  | "under_review"
  | "correction_proposed"
  | "correction_applied"
  | "resolved"
  | "false_positive"
  | "accepted_with_warning"
  | "stale";

export type PublicationGateStatus = "ready" | "review_required" | "incomplete" | "blocked";

export type CorrectionPolicy =
  | "disabled"
  | "suggest_only"
  | "safe_technical_corrections"
  | "explicitly_approved_corrections";

export interface QualityProfile {
  profile_id: QualityProfileId;
  display_name_tr: string;
  description_tr: string;
  enable_detection_heuristics: boolean;
  enable_missed_text_candidates: boolean;
  enable_segmentation_heuristics: boolean;
  enable_ocr_heuristics: boolean;
  enable_secondary_ocr: boolean;
  enable_semantic_verification: boolean;
  enable_cleaner_heuristics: boolean;
  enable_residual_text_check: boolean;
  enable_contrast_check: boolean;
  enable_publication_quality: boolean;
  enable_detailed_publication_compare: boolean;
  enable_candidate_generation: boolean;
  max_semantic_regions_per_page: number;
  max_secondary_ocr_regions_per_page: number;
}

export interface SemanticEvaluatorAvailability {
  available: boolean;
  model_id: string | null;
  reason: string;
}

export interface QualityEvidence {
  evidence_id: string;
  issue_id: string;
  kind: string;
  label: string;
  asset_path: string | null;
  mime_type: string | null;
  document_revision: number | null;
  metadata: Record<string, unknown>;
  created_unix_ms: number;
}

export interface DesktopQualityEvidenceItem {
  evidence: QualityEvidence;
  preview: PreviewDescriptor | null;
}

export interface QualityIssue {
  issue_id: string;
  rule_id: string;
  rule_version: string;
  category: QualityCategory;
  severity: QualitySeverity;
  evidence_kind: EvidenceKind;
  status: IssueStatus;
  series_id: string | null;
  chapter_id: string | null;
  batch_chapter_id: string | null;
  page_id: string | null;
  job_id: string | null;
  publication_id: string | null;
  region_id: string | null;
  layer_id: string | null;
  document_id: string | null;
  document_revision: number | null;
  source_fingerprint: string;
  root_cause_issue_id: string | null;
  affected_rect: { x0: number; y0: number; x1: number; y1: number } | null;
  explanation: string;
  technical_evidence: Record<string, unknown>;
  detection_method: string;
  confidence: number | null;
  confidence_note: string | null;
  suggested_action: string;
  correction_eligibility: string;
  deterministic_blocking: boolean;
  evidence_items: QualityEvidence[];
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface PaginatedIssues {
  total_count: number;
  offset: number;
  limit: number;
  items: QualityIssue[];
}

export interface QualityCheckResult {
  rule_id: string;
  rule_version: string;
  category: QualityCategory;
  status: CheckExecutionStatus;
  mandatory: boolean;
  deterministic: boolean;
  cache_hit: boolean;
  duration_ms: number;
  model_used: string | null;
  reason: string | null;
  issue_count: number;
}

export interface CategoryQualityIndex {
  category: string;
  index_0_to_100: number | null;
  weight: number;
  checks_executed: number;
  checks_unavailable: number;
  critical_issues: number;
  major_issues: number;
  minor_issues: number;
  note: string;
}

export interface QualityIndexSummary {
  overall_index_0_to_100: number | null;
  categories: CategoryQualityIndex[];
  formula_description: string;
  disclaimer: string;
  blocked_by_critical: boolean;
}

export interface CorrectionCandidate {
  candidate_id: string;
  issue_id: string;
  document_id: string | null;
  base_revision: number | null;
  region_id: string | null;
  layer_id: string | null;
  correction_kind: string;
  safe_auto_eligible: boolean;
  original_value: string;
  suggested_value: string;
  explanation: string;
  model_id: string | null;
  context_snapshot_id: string | null;
  estimated_impact: string;
  validation_passed: boolean;
  validation_notes: string[];
  status: "proposed" | "accepted" | "applied" | "rejected" | "rolled_back" | "stale";
  stale: boolean;
  stale_reason: string | null;
  input_fingerprint: string;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface CorrectionApplyResult {
  candidate: CorrectionCandidate;
  applied: boolean;
  rolled_back: boolean;
  new_document_revision: number | null;
  issue_resolved: boolean;
}

export interface ReviewDecision {
  decision_id: string;
  issue_id: string;
  previous_status: IssueStatus;
  new_status: IssueStatus;
  decision_kind: string;
  note: string;
  document_revision: number | null;
  reviewer: string;
  created_unix_ms: number;
}

export interface PublicationQualityGateDecision {
  status: PublicationGateStatus;
  local_export_allowed: boolean;
  auto_live_upload_authorized: boolean;
  mandatory_blockers: string[];
  review_items: string[];
  unavailable_optional_checks: string[];
  summary_tr: string;
}

export interface PageQualityReport {
  page_id: string | null;
  job_id: string | null;
  document_id: string | null;
  document_revision: number | null;
  source_fingerprint: string;
  region_count: number;
  critical_issues: number;
  major_issues: number;
  minor_issues: number;
  info_issues: number;
  review_required: boolean;
}

export interface QualityReport {
  schema_version: number;
  engine_version: string;
  report_id: string;
  run_id: string;
  scope_kind: string;
  series_id: string | null;
  chapter_id: string | null;
  batch_chapter_id: string | null;
  page_id: string | null;
  job_id: string | null;
  publication_id: string | null;
  document_id: string | null;
  document_revision: number | null;
  profile: QualityProfileId;
  page_count: number;
  region_count: number;
  enabled_checks: string[];
  checks: QualityCheckResult[];
  checks_passed: number;
  checks_issue_found: number;
  checks_not_applicable: number;
  checks_skipped: number;
  checks_unavailable: number;
  checks_failed: number;
  models_used: string[];
  critical_issues: number;
  major_issues: number;
  minor_issues: number;
  info_issues: number;
  open_issues: number;
  resolved_issues: number;
  issues: QualityIssue[];
  pages: PageQualityReport[];
  review_decisions: ReviewDecision[];
  correction_candidates: CorrectionCandidate[];
  quality_index: QualityIndexSummary | null;
  gate: PublicationQualityGateDecision;
  stale: boolean;
  stale_reason: string | null;
  duration_ms: number;
  cache_hits: number;
  created_unix_ms: number;
}

export interface QualityEvent {
  event_seq: number;
  kind: string;
  run_id: string;
  job_id: string | null;
  chapter_id: string | null;
  page_id: string | null;
  region_id: string | null;
  document_revision: number | null;
  completed_units: number | null;
  total_units: number | null;
  indeterminate: boolean;
  message: string;
  timestamp_unix_ms: number;
}

export interface QualityFinishedEvent {
  run_id: string | null;
  success: boolean;
  cancelled: boolean;
  report: QualityReport | null;
  error: DesktopError | null;
}
