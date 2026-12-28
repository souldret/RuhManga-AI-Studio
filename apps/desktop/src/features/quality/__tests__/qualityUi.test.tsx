import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { QualityPage } from "../QualityPage";
import { qualityApi } from "../services/qualityApi";
import { useQualityStore } from "../stores/useQualityStore";
import type { PaginatedIssues, QualityProfile, QualityReport } from "../../../types/quality";

vi.mock("../services/qualityApi", () => ({
  qualityApi: {
    getProfiles: vi.fn(),
    getSemanticEvaluatorStatus: vi.fn(),
    startQualityCheck: vi.fn(),
    listQualityIssues: vi.fn(),
    getQualityEvidence: vi.fn(),
    markIssueReviewed: vi.fn(),
    markIssueFalsePositive: vi.fn(),
    recheckQualityIssue: vi.fn(),
    acceptCorrectionCandidate: vi.fn(),
    rejectCorrectionCandidate: vi.fn(),
    applySafeCorrections: vi.fn(),
    getChapterQualityStatus: vi.fn(),
    getPageQualityStatus: vi.fn(),
    getPublicationQualityGate: vi.fn(),
    exportQualityReport: vi.fn(),
  },
}));

const MOCK_PROFILES: QualityProfile[] = [
  {
    profile_id: "fast",
    display_name_tr: "Hızlı Kontrol",
    description_tr: "Zorunlu kontroller",
    enable_detection_heuristics: false,
    enable_missed_text_candidates: false,
    enable_segmentation_heuristics: false,
    enable_ocr_heuristics: false,
    enable_secondary_ocr: false,
    enable_semantic_verification: false,
    enable_cleaner_heuristics: false,
    enable_residual_text_check: false,
    enable_contrast_check: false,
    enable_publication_quality: true,
    enable_detailed_publication_compare: false,
    enable_candidate_generation: false,
    max_semantic_regions_per_page: 0,
    max_secondary_ocr_regions_per_page: 0,
  },
  {
    profile_id: "balanced",
    display_name_tr: "Dengeli Kontrol",
    description_tr: "Dengeli denetim",
    enable_detection_heuristics: true,
    enable_missed_text_candidates: false,
    enable_segmentation_heuristics: true,
    enable_ocr_heuristics: true,
    enable_secondary_ocr: false,
    enable_semantic_verification: true,
    enable_cleaner_heuristics: true,
    enable_residual_text_check: true,
    enable_contrast_check: true,
    enable_publication_quality: true,
    enable_detailed_publication_compare: false,
    enable_candidate_generation: true,
    max_semantic_regions_per_page: 8,
    max_secondary_ocr_regions_per_page: 0,
  },
];

const MOCK_REPORT: QualityReport = {
  schema_version: 1,
  engine_version: "0.17.0",
  report_id: "qrep-001",
  run_id: "qrun-001",
  scope_kind: "chapter",
  series_id: "ser-1",
  chapter_id: "ch-1",
  batch_chapter_id: "bch-1",
  page_id: null,
  job_id: "job-1",
  publication_id: null,
  document_id: "doc-1",
  document_revision: 3,
  profile: "balanced",
  page_count: 2,
  region_count: 6,
  enabled_checks: ["translation.number_preservation", "translation.semantic_verification"],
  checks: [],
  checks_passed: 5,
  checks_issue_found: 1,
  checks_not_applicable: 0,
  checks_skipped: 0,
  checks_unavailable: 1,
  checks_failed: 0,
  models_used: [],
  critical_issues: 1,
  major_issues: 0,
  minor_issues: 0,
  info_issues: 0,
  open_issues: 1,
  resolved_issues: 0,
  issues: [
    {
      issue_id: "qi-num-01",
      rule_id: "translation.number_preservation",
      rule_version: "1.0.0",
      category: "translation",
      severity: "critical",
      evidence_kind: "deterministic_violation",
      status: "open",
      series_id: "ser-1",
      chapter_id: "ch-1",
      batch_chapter_id: "bch-1",
      page_id: "p-1",
      job_id: "job-1",
      publication_id: null,
      region_id: "reg-01",
      layer_id: null,
      document_id: "doc-1",
      document_revision: 3,
      source_fingerprint: "sha-1",
      root_cause_issue_id: null,
      affected_rect: null,
      explanation: "Bölge `reg-01` sayısal değeri korunmamış: +25 yerine +52 yazılmış.",
      technical_evidence: { expected: "+25", actual: "+52" },
      detection_method: "translation_rule_verifier",
      confidence: null,
      confidence_note: null,
      suggested_action: "Sayısal değeri +25 olarak düzeltin.",
      correction_eligibility: "human_approval_required",
      deterministic_blocking: true,
      evidence_items: [],
      created_unix_ms: 1000,
      updated_unix_ms: 1000,
    },
  ],
  pages: [],
  review_decisions: [],
  correction_candidates: [],
  quality_index: {
    overall_index_0_to_100: 72.5,
    categories: [],
    formula_description: "test",
    disclaimer: "Kalite indeksi doğruluk % değildir.",
    blocked_by_critical: true,
  },
  gate: {
    status: "blocked",
    local_export_allowed: false,
    auto_live_upload_authorized: false,
    mandatory_blockers: ["[translation.number_preservation] +25 -> +52"],
    review_items: [],
    unavailable_optional_checks: ["translation.semantic_verification: unavailable"],
    summary_tr: "Yayın kapısı 1 adet kesin kritik teknik ihlal nedeniyle kilitlendi.",
  },
  stale: false,
  stale_reason: null,
  duration_ms: 12.4,
  cache_hits: 0,
  created_unix_ms: 1000,
};

describe("QualityPage — Kalite Kontrol Merkezi UI", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useQualityStore.setState({
      profiles: [],
      semanticStatus: null,
      selectedProfile: "balanced",
      selectedBatchChapterId: "bch-1",
      activeReport: null,
      paginatedIssues: { total_count: 0, offset: 0, limit: 25, items: [] },
      selectedIssueId: null,
      selectedEvidence: [],
      gateDecision: null,
      running: false,
      error: null,
      bootstrapped: false,
    });
    vi.mocked(qualityApi.getProfiles).mockResolvedValue(MOCK_PROFILES);
    vi.mocked(qualityApi.getSemanticEvaluatorStatus).mockResolvedValue({
      available: false,
      model_id: null,
      reason: "Bağımsız yerel genel amaçlı değerlendirici LLM kurulu değil.",
    });
    vi.mocked(qualityApi.startQualityCheck).mockResolvedValue(MOCK_REPORT);
    vi.mocked(qualityApi.listQualityIssues).mockResolvedValue({
      total_count: 1,
      offset: 0,
      limit: 25,
      items: MOCK_REPORT.issues,
    } as PaginatedIssues);
    vi.mocked(qualityApi.getQualityEvidence).mockResolvedValue([]);
  });

  it("renders Turkish Quality Control Center with honest semantic unavailability notice", async () => {
    render(<QualityPage />);
    expect(screen.getByText("Kalite Kontrol Merkezi")).toBeTruthy();
    await waitFor(() => {
      expect(screen.getByText("Kullanılamıyor (Unavailable)")).toBeTruthy();
    });
  });

  it("runs chapter quality check, shows blocked publication gate, and disables bypass on deterministic critical issues", async () => {
    render(<QualityPage />);
    await waitFor(() => {
      expect(qualityApi.getProfiles).toHaveBeenCalled();
    });

    fireEvent.click(screen.getByText("Kontrolü Başlat"));

    await waitFor(() => {
      expect(qualityApi.startQualityCheck).toHaveBeenCalled();
      expect(screen.getByText("Engellendi (Kritik İhlal)")).toBeTruthy();
      expect(screen.getByText("Yayın Engeller (Bypass Edilemez)")).toBeTruthy();
    });

    const fpBtn = screen.getByRole("button", { name: "Yanlış Pozitif" }) as HTMLButtonElement;
    const warnBtn = screen.getByRole("button", { name: "Uyarılı Onayla" }) as HTMLButtonElement;
    expect(fpBtn.disabled).toBe(true);
    expect(warnBtn.disabled).toBe(true);
  });

  it("displays explicit Quality Index disclaimer clarifying it is not accuracy %", async () => {
    useQualityStore.setState({
      activeReport: MOCK_REPORT,
      gateDecision: MOCK_REPORT.gate,
      paginatedIssues: { total_count: 1, offset: 0, limit: 25, items: MOCK_REPORT.issues },
      selectedIssueId: "qi-num-01",
      bootstrapped: true,
    });
    render(<QualityPage />);
    expect(screen.getByText(/Kalite İndeksi \(Doğruluk % Değildir\)/)).toBeTruthy();
    expect(screen.getByText("72.5/100")).toBeTruthy();
  });

  it("triggers category and severity filters cleanly through backend pagination API", async () => {
    useQualityStore.setState({
      activeReport: MOCK_REPORT,
      gateDecision: MOCK_REPORT.gate,
      paginatedIssues: { total_count: 1, offset: 0, limit: 25, items: MOCK_REPORT.issues },
      selectedIssueId: "qi-num-01",
      bootstrapped: true,
    });
    render(<QualityPage />);
    fireEvent.change(screen.getByLabelText("Kategori Filtresi"), {
      target: { value: "translation" },
    });
    await waitFor(() => {
      expect(qualityApi.listQualityIssues).toHaveBeenCalledWith(
        expect.objectContaining({ report_id: "qrep-001", category: "translation" })
      );
    });
  });
});
