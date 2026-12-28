import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  CorrectionApplyResult,
  CorrectionCandidate,
  CorrectionPolicy,
  DesktopQualityEvidenceItem,
  IssueStatus,
  PaginatedIssues,
  PublicationQualityGateDecision,
  QualityCategory,
  QualityEvent,
  QualityFinishedEvent,
  QualityIssue,
  QualityProfile,
  QualityProfileId,
  QualityReport,
  QualitySeverity,
  ReviewDecision,
  SemanticEvaluatorAvailability,
} from "../../../types/quality";

export interface StartQualityCheckPayload {
  scope_kind: "region" | "page" | "editor_document" | "chapter" | "batch" | "publication" | "recheck";
  series_id?: string | null;
  chapter_id?: string | null;
  batch_chapter_id?: string | null;
  page_id?: string | null;
  job_id?: string | null;
  document_id?: string | null;
  publication_id?: string | null;
  region_id?: string | null;
  config: {
    profile: QualityProfileId;
    correction_policy: CorrectionPolicy;
    max_auto_correction_attempts: number;
    use_cache: boolean;
    compute_quality_index: boolean;
    generate_visual_evidence: boolean;
  };
  changed_scopes?: string[];
}

export interface IssueFilterPayload {
  report_id?: string | null;
  batch_chapter_id?: string | null;
  chapter_id?: string | null;
  job_id?: string | null;
  publication_id?: string | null;
  page_id?: string | null;
  region_id?: string | null;
  category?: QualityCategory | null;
  severity?: QualitySeverity | null;
  status?: IssueStatus | null;
  limit?: number;
  offset?: number;
}

export interface CreateCandidatePayload {
  issue_id: string;
  document_id?: string | null;
  base_revision?: number | null;
  region_id?: string | null;
  layer_id?: string | null;
  correction_kind: string;
  safe_auto_eligible: boolean;
  original_value: string;
  suggested_value: string;
  explanation: string;
  model_id?: string | null;
  context_snapshot_id?: string | null;
  estimated_impact: string;
}

export const qualityApi = {
  getProfiles: () => invoke<QualityProfile[]>("get_quality_profiles"),
  getSemanticEvaluatorStatus: (preferredModelId?: string | null) =>
    invoke<SemanticEvaluatorAvailability>("get_semantic_evaluator_status", {
      preferredModelId: preferredModelId ?? null,
    }),
  startQualityCheck: (request: StartQualityCheckPayload) =>
    invoke<QualityReport>("start_quality_check", { request }),
  cancelQualityCheck: (runId: string) => invoke<void>("cancel_quality_check", { runId }),
  pauseQualityCheck: (runId: string) => invoke<void>("pause_quality_check", { runId }),
  resumeQualityCheck: (runId: string) => invoke<void>("resume_quality_check", { runId }),
  getQualityReport: (reportId: string) => invoke<QualityReport>("get_quality_report", { reportId }),
  listQualityIssues: (filter: IssueFilterPayload) =>
    invoke<PaginatedIssues>("list_quality_issues", { filter }),
  getQualityIssue: (issueId: string) => invoke<QualityIssue>("get_quality_issue", { issueId }),
  getQualityEvidence: (issueId: string) =>
    invoke<DesktopQualityEvidenceItem[]>("get_quality_evidence", { issueId }),
  createCorrectionCandidate: (input: CreateCandidatePayload) =>
    invoke<CorrectionCandidate>("create_correction_candidate", { input }),
  acceptCorrectionCandidate: (
    candidateId: string,
    editedValue?: string | null,
    policy?: CorrectionPolicy,
    explicitHumanApproval?: boolean
  ) =>
    invoke<CorrectionApplyResult>("accept_correction_candidate", {
      candidateId,
      editedValue: editedValue ?? null,
      policy: policy ?? "explicitly_approved_corrections",
      explicitHumanApproval: explicitHumanApproval ?? true,
    }),
  rejectCorrectionCandidate: (candidateId: string, reason?: string) =>
    invoke<CorrectionCandidate>("reject_correction_candidate", {
      candidateId,
      reason: reason ?? "",
    }),
  applySafeCorrections: (reportId: string) =>
    invoke<CorrectionApplyResult[]>("apply_safe_corrections", { reportId }),
  markIssueReviewed: (issueId: string, acceptedWithWarning: boolean, note?: string) =>
    invoke<[QualityIssue, ReviewDecision]>("mark_issue_reviewed", {
      issueId,
      acceptedWithWarning,
      note: note ?? "",
    }),
  markIssueFalsePositive: (issueId: string, note?: string) =>
    invoke<[QualityIssue, ReviewDecision]>("mark_issue_false_positive", {
      issueId,
      note: note ?? "",
    }),
  recheckQualityIssue: (issueId: string) =>
    invoke<QualityIssue>("recheck_quality_issue", { issueId }),
  getPageQualityStatus: (jobId: string) =>
    invoke<QualityReport | null>("get_page_quality_status", { jobId }),
  getChapterQualityStatus: (batchChapterId: string) =>
    invoke<QualityReport | null>("get_chapter_quality_status", { batchChapterId }),
  getPublicationQualityGate: (batchChapterId: string) =>
    invoke<PublicationQualityGateDecision>("get_publication_quality_gate", { batchChapterId }),
  exportQualityReport: (
    reportId: string,
    destinationPath: string,
    format: "json" | "csv" | "html",
    overwrite = true
  ) =>
    invoke<{ report_id: string; destination_path: string; format: string; bytes_written: number }>(
      "export_quality_report",
      { reportId, destinationPath, format, overwrite }
    ),
  listenQualityEvent: (cb: (evt: QualityEvent) => void): Promise<UnlistenFn> =>
    listen<QualityEvent>("quality://event", (e) => cb(e.payload)),
  listenQualityFinished: (cb: (evt: QualityFinishedEvent) => void): Promise<UnlistenFn> =>
    listen<QualityFinishedEvent>("quality://finished", (e) => cb(e.payload)),
};
