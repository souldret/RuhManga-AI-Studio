import { create } from "zustand";
import type {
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
  SemanticEvaluatorAvailability,
} from "../../../types/quality";
import { qualityApi } from "../services/qualityApi";

interface QualityStoreState {
  profiles: QualityProfile[];
  semanticStatus: SemanticEvaluatorAvailability | null;
  selectedProfile: QualityProfileId;
  selectedSeriesId: string | null;
  selectedBatchChapterId: string | null;
  selectedJobId: string | null;
  activeReport: QualityReport | null;
  paginatedIssues: PaginatedIssues;
  selectedIssueId: string | null;
  selectedEvidence: DesktopQualityEvidenceItem[];
  gateDecision: PublicationQualityGateDecision | null;
  categoryFilter: QualityCategory | "all";
  severityFilter: QualitySeverity | "all";
  statusFilter: IssueStatus | "all";
  pageOffset: number;
  pageLimit: number;
  running: boolean;
  lastProgressMessage: string | null;
  error: string | null;
  bootstrapped: boolean;

  bootstrap: () => Promise<void>;
  setSelectedProfile: (profile: QualityProfileId) => void;
  setSelectedTarget: (opts: {
    seriesId?: string | null;
    batchChapterId?: string | null;
    jobId?: string | null;
  }) => void;
  setFilters: (opts: {
    category?: QualityCategory | "all";
    severity?: QualitySeverity | "all";
    status?: IssueStatus | "all";
    offset?: number;
  }) => Promise<void>;
  loadChapterStatus: (batchChapterId: string) => Promise<void>;
  loadJobStatus: (jobId: string) => Promise<void>;
  startChapterCheck: (batchChapterId: string, seriesId?: string | null) => Promise<void>;
  startJobCheck: (jobId: string, seriesId?: string | null) => Promise<void>;
  selectIssue: (issueId: string | null) => Promise<void>;
  markReviewed: (issueId: string, acceptedWithWarning: boolean, note?: string) => Promise<void>;
  markFalsePositive: (issueId: string, note?: string) => Promise<void>;
  recheckIssue: (issueId: string) => Promise<void>;
  acceptCandidate: (candidateId: string, editedValue?: string) => Promise<void>;
  rejectCandidate: (candidateId: string, reason?: string) => Promise<void>;
  applySafeCorrections: () => Promise<void>;
  handleQualityEvent: (evt: QualityEvent) => void;
  handleQualityFinished: (evt: QualityFinishedEvent) => void;
  clearError: () => void;
}

const EMPTY_PAGE: PaginatedIssues = {
  total_count: 0,
  offset: 0,
  limit: 25,
  items: [],
};

export const useQualityStore = create<QualityStoreState>((set, get) => ({
  profiles: [],
  semanticStatus: null,
  selectedProfile: "balanced",
  selectedSeriesId: null,
  selectedBatchChapterId: null,
  selectedJobId: null,
  activeReport: null,
  paginatedIssues: EMPTY_PAGE,
  selectedIssueId: null,
  selectedEvidence: [],
  gateDecision: null,
  categoryFilter: "all",
  severityFilter: "all",
  statusFilter: "all",
  pageOffset: 0,
  pageLimit: 25,
  running: false,
  lastProgressMessage: null,
  error: null,
  bootstrapped: false,

  bootstrap: async () => {
    if (get().bootstrapped) return;
    try {
      const [profiles, semanticStatus] = await Promise.all([
        qualityApi.getProfiles(),
        qualityApi.getSemanticEvaluatorStatus(null),
      ]);
      set({ profiles, semanticStatus, bootstrapped: true, error: null });
    } catch (err) {
      set({
        error:
          typeof err === "object" && err && "message" in err
            ? String((err as { message: unknown }).message)
            : String(err),
      });
    }
  },

  setSelectedProfile: (profile) => set({ selectedProfile: profile }),

  setSelectedTarget: ({ seriesId, batchChapterId, jobId }) =>
    set((s) => ({
      selectedSeriesId: seriesId !== undefined ? seriesId : s.selectedSeriesId,
      selectedBatchChapterId:
        batchChapterId !== undefined ? batchChapterId : s.selectedBatchChapterId,
      selectedJobId: jobId !== undefined ? jobId : s.selectedJobId,
    })),

  setFilters: async ({ category, severity, status, offset }) => {
    const nextCat = category ?? get().categoryFilter;
    const nextSev = severity ?? get().severityFilter;
    const nextStatus = status ?? get().statusFilter;
    const nextOffset = offset ?? 0;
    set({
      categoryFilter: nextCat,
      severityFilter: nextSev,
      statusFilter: nextStatus,
      pageOffset: nextOffset,
    });
    const rep = get().activeReport;
    if (!rep) return;
    try {
      const paginatedIssues = await qualityApi.listQualityIssues({
        report_id: rep.report_id,
        category: nextCat === "all" ? null : nextCat,
        severity: nextSev === "all" ? null : nextSev,
        status: nextStatus === "all" ? null : nextStatus,
        limit: get().pageLimit,
        offset: nextOffset,
      });
      set({ paginatedIssues, error: null });
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  loadChapterStatus: async (batchChapterId) => {
    set({ selectedBatchChapterId: batchChapterId, error: null });
    try {
      const [report, gateDecision] = await Promise.all([
        qualityApi.getChapterQualityStatus(batchChapterId),
        qualityApi.getPublicationQualityGate(batchChapterId),
      ]);
      set({ activeReport: report, gateDecision });
      if (report) {
        const paginatedIssues = await qualityApi.listQualityIssues({
          report_id: report.report_id,
          limit: get().pageLimit,
          offset: 0,
        });
        set({
          paginatedIssues,
          pageOffset: 0,
          selectedIssueId: paginatedIssues.items[0]?.issue_id ?? null,
        });
      } else {
        set({ paginatedIssues: EMPTY_PAGE, selectedIssueId: null, selectedEvidence: [] });
      }
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  loadJobStatus: async (jobId) => {
    set({ selectedJobId: jobId, error: null });
    try {
      const report = await qualityApi.getPageQualityStatus(jobId);
      set({ activeReport: report, gateDecision: report?.gate ?? null });
      if (report) {
        const paginatedIssues = await qualityApi.listQualityIssues({
          report_id: report.report_id,
          limit: get().pageLimit,
          offset: 0,
        });
        set({
          paginatedIssues,
          pageOffset: 0,
          selectedIssueId: paginatedIssues.items[0]?.issue_id ?? null,
        });
      } else {
        set({ paginatedIssues: EMPTY_PAGE, selectedIssueId: null, selectedEvidence: [] });
      }
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  startChapterCheck: async (batchChapterId, seriesId) => {
    set({ running: true, error: null, lastProgressMessage: "Bölüm kalite kontrolü başlatılıyor..." });
    try {
      const report = await qualityApi.startQualityCheck({
        scope_kind: "chapter",
        series_id: seriesId ?? get().selectedSeriesId,
        batch_chapter_id: batchChapterId,
        chapter_id: batchChapterId,
        config: {
          profile: get().selectedProfile,
          correction_policy: "suggest_only",
          max_auto_correction_attempts: 2,
          use_cache: true,
          compute_quality_index: true,
          generate_visual_evidence: true,
        },
      });
      const paginatedIssues = await qualityApi.listQualityIssues({
        report_id: report.report_id,
        limit: get().pageLimit,
        offset: 0,
      });
      set({
        activeReport: report,
        gateDecision: report.gate,
        paginatedIssues,
        selectedIssueId: paginatedIssues.items[0]?.issue_id ?? null,
        running: false,
        lastProgressMessage: "Bölüm kalite kontrolü tamamlandı.",
      });
    } catch (err) {
      set({ running: false, error: formatErr(err) });
    }
  },

  startJobCheck: async (jobId, seriesId) => {
    set({ running: true, error: null, lastProgressMessage: "Sayfa kalite kontrolü başlatılıyor..." });
    try {
      const report = await qualityApi.startQualityCheck({
        scope_kind: "page",
        series_id: seriesId ?? get().selectedSeriesId,
        job_id: jobId,
        config: {
          profile: get().selectedProfile,
          correction_policy: "suggest_only",
          max_auto_correction_attempts: 2,
          use_cache: true,
          compute_quality_index: true,
          generate_visual_evidence: true,
        },
      });
      const paginatedIssues = await qualityApi.listQualityIssues({
        report_id: report.report_id,
        limit: get().pageLimit,
        offset: 0,
      });
      set({
        activeReport: report,
        gateDecision: report.gate,
        paginatedIssues,
        selectedIssueId: paginatedIssues.items[0]?.issue_id ?? null,
        running: false,
        lastProgressMessage: "Sayfa kalite kontrolü tamamlandı.",
      });
    } catch (err) {
      set({ running: false, error: formatErr(err) });
    }
  },

  selectIssue: async (issueId) => {
    set({ selectedIssueId: issueId, selectedEvidence: [] });
    if (!issueId) return;
    try {
      const selectedEvidence = await qualityApi.getQualityEvidence(issueId);
      set({ selectedEvidence });
    } catch {
      // Evidence previews are optional
    }
  },

  markReviewed: async (issueId, acceptedWithWarning, note) => {
    try {
      const [updated] = await qualityApi.markIssueReviewed(issueId, acceptedWithWarning, note);
      patchIssueInStore(set, get, updated);
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  markFalsePositive: async (issueId, note) => {
    try {
      const [updated] = await qualityApi.markIssueFalsePositive(issueId, note);
      patchIssueInStore(set, get, updated);
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  recheckIssue: async (issueId) => {
    try {
      const updated = await qualityApi.recheckQualityIssue(issueId);
      patchIssueInStore(set, get, updated);
      const rep = get().activeReport;
      if (rep) {
        const refreshed = await qualityApi.getQualityReport(rep.report_id);
        set({ activeReport: refreshed, gateDecision: refreshed.gate });
      }
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  acceptCandidate: async (candidateId, editedValue) => {
    try {
      await qualityApi.acceptCorrectionCandidate(
        candidateId,
        editedValue,
        "explicitly_approved_corrections",
        true
      );
      const rep = get().activeReport;
      if (rep) {
        const refreshed = await qualityApi.getQualityReport(rep.report_id);
        set({ activeReport: refreshed, gateDecision: refreshed.gate, error: null });
        await get().setFilters({ offset: get().pageOffset });
      }
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  rejectCandidate: async (candidateId, reason) => {
    try {
      await qualityApi.rejectCorrectionCandidate(candidateId, reason);
      const rep = get().activeReport;
      if (rep) {
        const refreshed = await qualityApi.getQualityReport(rep.report_id);
        set({ activeReport: refreshed, error: null });
      }
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  applySafeCorrections: async () => {
    const rep = get().activeReport;
    if (!rep) return;
    try {
      await qualityApi.applySafeCorrections(rep.report_id);
      const refreshed = await qualityApi.getQualityReport(rep.report_id);
      set({ activeReport: refreshed, gateDecision: refreshed.gate, error: null });
      await get().setFilters({ offset: get().pageOffset });
    } catch (err) {
      set({ error: formatErr(err) });
    }
  },

  handleQualityEvent: (evt) => {
    // Only update progress string — NEVER force-rerender full issue list on every event!
    set({ lastProgressMessage: evt.message });
  },

  handleQualityFinished: (evt) => {
    if (evt.report) {
      set({
        activeReport: evt.report,
        gateDecision: evt.report.gate,
        running: false,
      });
    } else if (evt.error) {
      set({ running: false, error: evt.error.message });
    } else {
      set({ running: false });
    }
  },

  clearError: () => set({ error: null }),
}));

function patchIssueInStore(
  set: (fn: (s: QualityStoreState) => Partial<QualityStoreState>) => void,
  _get: () => QualityStoreState,
  updated: QualityIssue
) {
  set((s) => ({
    error: null,
    paginatedIssues: {
      ...s.paginatedIssues,
      items: s.paginatedIssues.items.map((i) => (i.issue_id === updated.issue_id ? updated : i)),
    },
    activeReport: s.activeReport
      ? {
          ...s.activeReport,
          issues: s.activeReport.issues.map((i) =>
            i.issue_id === updated.issue_id ? updated : i
          ),
        }
      : null,
  }));
}

function formatErr(err: unknown): string {
  if (typeof err === "object" && err && "message" in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}
