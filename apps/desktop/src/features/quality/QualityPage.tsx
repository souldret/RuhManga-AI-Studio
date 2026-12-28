import { useEffect, useMemo, useState } from "react";
import {
  AlertOctagon,
  AlertTriangle,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Download,
  ExternalLink,
  Eye,
  Filter,
  Info,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Wrench,
  XCircle,
} from "lucide-react";
import { buildPreviewUrl, tauriApi } from "../../services/tauriApi";
import { useDesktopStore } from "../../stores/useDesktopStore";
import type {
  IssueStatus,
  PublicationGateStatus,
  QualityCategory,
  QualityProfileId,
  QualitySeverity,
} from "../../types/quality";
import { useBatchStore } from "../batch/stores/useBatchStore";
import { useEditorStore } from "../editor/stores/useEditorStore";
import { useMemoryStore } from "../memory/stores/useMemoryStore";
import { qualityApi } from "./services/qualityApi";
import { useQualityStore } from "./stores/useQualityStore";

const CATEGORY_FILTERS: Array<{ id: QualityCategory | "all"; label: string }> = [
  { id: "all", label: "Tümü" },
  { id: "detection", label: "Detection" },
  { id: "segmentation", label: "Maskeleme" },
  { id: "ocr", label: "OCR" },
  { id: "translation", label: "Çeviri" },
  { id: "terminology", label: "Terim Tutarlılığı" },
  { id: "cleaner", label: "Temizleme" },
  { id: "typesetting", label: "Dizgi" },
  { id: "visual", label: "Görsel Kalite" },
  { id: "publication", label: "Yayın" },
  { id: "integrity", label: "Bütünlük" },
];

const SEVERITY_FILTERS: Array<{ id: QualitySeverity | "all"; label: string }> = [
  { id: "all", label: "Tüm Önemler" },
  { id: "critical", label: "Kritik" },
  { id: "major", label: "Büyük" },
  { id: "minor", label: "Küçük" },
  { id: "information", label: "Bilgi" },
];

const STATUS_FILTERS: Array<{ id: IssueStatus | "all"; label: string }> = [
  { id: "all", label: "Tüm Durumlar" },
  { id: "open", label: "Açık" },
  { id: "under_review", label: "İnceleme Bekliyor" },
  { id: "correction_proposed", label: "Öneri Var" },
  { id: "resolved", label: "Çözüldü" },
  { id: "false_positive", label: "Yanlış Pozitif" },
  { id: "accepted_with_warning", label: "Uyarılı Onay" },
];

function gateLabelTr(status?: PublicationGateStatus | null): string {
  switch (status) {
    case "ready":
      return "Yayına Hazır";
    case "review_required":
      return "İnceleme Gerekli";
    case "incomplete":
      return "Eksik Bölüm";
    case "blocked":
      return "Engellendi (Kritik İhlal)";
    default:
      return "Kontrol Edilmedi";
  }
}

function severityLabelTr(sev: QualitySeverity): string {
  switch (sev) {
    case "critical":
      return "Kritik";
    case "major":
      return "Büyük";
    case "minor":
      return "Küçük";
    case "information":
      return "Bilgi";
  }
}

function evidenceKindLabelTr(kind: string): string {
  switch (kind) {
    case "deterministic_violation":
      return "Kesin Teknik İhlal";
    case "measured_quality_risk":
      return "Ölçülmüş Kalite Riski";
    case "heuristic_suspicion":
      return "Sezgisel Şüphe";
    case "model_assessment":
      return "AI Model Değerlendirmesi";
    case "human_confirmed":
      return "Kullanıcı Onaylı";
    default:
      return kind;
  }
}

function statusLabelTr(st: IssueStatus): string {
  const map: Record<IssueStatus, string> = {
    open: "Açık",
    under_review: "İncelemede",
    correction_proposed: "Düzeltme Önerildi",
    correction_applied: "Düzeltme Uygulandı",
    resolved: "Çözüldü",
    false_positive: "Yanlış Pozitif",
    accepted_with_warning: "Uyarılı Onaylandı",
    stale: "Eskidi (Stale)",
  };
  return map[st] ?? st;
}

export function QualityPage() {
  const store = useQualityStore();
  const batches = useBatchStore((s) => s.batches);
  const selectedBatch = useBatchStore((s) => s.selectedBatch);
  const refreshBatches = useBatchStore((s) => s.refreshBatches);
  const selectBatch = useBatchStore((s) => s.selectBatch);
  const seriesList = useMemoryStore((s) => s.seriesList);
  const refreshSeriesList = useMemoryStore((s) => s.refreshSeriesList);
  const jobs = useDesktopStore((s) => s.jobs);
  const setScreen = useDesktopStore((s) => s.setScreen);
  const openJobInEditor = useEditorStore((s) => s.openJobInEditor);

  const [selectedBatchId, setSelectedBatchId] = useState<string>("");
  const [reviewNote, setReviewNote] = useState<string>("");
  const [exportMessage, setExportMessage] = useState<string | null>(null);
  const [editedCandidateText, setEditedCandidateText] = useState<Record<string, string>>({});

  useEffect(() => {
    void store.bootstrap();
    void refreshBatches();
    void refreshSeriesList();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const first = batches[0];
    if (!selectedBatchId && first) {
      setSelectedBatchId(first.batch_id);
      void selectBatch(first.batch_id);
    }
  }, [batches, selectedBatchId, selectBatch]);

  const chapters = useMemo(() => selectedBatch?.chapters ?? [], [selectedBatch]);
  const selectedIssue = useMemo(
    () =>
      store.paginatedIssues.items.find((i) => i.issue_id === store.selectedIssueId) ??
      store.activeReport?.issues.find((i) => i.issue_id === store.selectedIssueId) ??
      null,
    [store.paginatedIssues.items, store.activeReport, store.selectedIssueId]
  );

  const issueCandidates = useMemo(() => {
    if (!selectedIssue || !store.activeReport) return [];
    return store.activeReport.correction_candidates.filter(
      (c) => c.issue_id === selectedIssue.issue_id
    );
  }, [selectedIssue, store.activeReport]);

  const handleStartCheck = async () => {
    const targetChapter = store.selectedBatchChapterId ?? chapters[0]?.batch_chapter_id;
    if (targetChapter) {
      await store.startChapterCheck(targetChapter, store.selectedSeriesId);
      return;
    }
    const targetJob = store.selectedJobId ?? jobs[0]?.job_id;
    if (targetJob) {
      await store.startJobCheck(targetJob, store.selectedSeriesId);
    }
  };

  const handleOpenIssueInEditor = async () => {
    if (!selectedIssue?.job_id) return;
    await openJobInEditor(selectedIssue.job_id);
    if (selectedIssue.region_id) {
      useEditorStore.getState().selectRegion(selectedIssue.region_id);
    }
    setScreen("editor");
  };

  const handleExport = async (fmt: "json" | "csv" | "html") => {
    if (!store.activeReport) return;
    const defaultName = `ruhmanga-kalite-${store.activeReport.report_id}.${fmt}`;
    const dest = await tauriApi.saveImageDialog(defaultName);
    if (!dest) return;
    try {
      const res = await qualityApi.exportQualityReport(store.activeReport.report_id, dest, fmt, true);
      setExportMessage(`Rapor dışa aktarıldı (${res.bytes_written} bayt): ${res.destination_path}`);
    } catch (err) {
      setExportMessage(`Dışa aktarma hatası: ${String(err)}`);
    }
  };

  const report = store.activeReport;
  const gate = store.gateDecision ?? report?.gate ?? null;
  const totalPagesCount = Math.max(
    1,
    Math.ceil(store.paginatedIssues.total_count / store.pageLimit)
  );
  const currentPageIdx = Math.floor(store.pageOffset / store.pageLimit) + 1;

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", gap: 12, padding: 16 }}>
      {/* Top Toolbar */}
      <div
        className="card"
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          padding: "12px 14px",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <ShieldCheck size={20} style={{ color: "var(--accent)" }} />
          <div>
            <h1 style={{ margin: 0, fontSize: 16 }}>Kalite Kontrol Merkezi</h1>
            <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
              Merkezi denetim, görsel kanıt, kontrollü düzeltme adayları ve yayın kalite kapısı
            </div>
          </div>
        </div>

        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
          <select
            aria-label="Seri Seçimi"
            className="input"
            value={store.selectedSeriesId ?? ""}
            onChange={(e) => store.setSelectedTarget({ seriesId: e.target.value || null })}
          >
            <option value="">Seri (İsteğe Bağlı)</option>
            {seriesList.map((s) => (
              <option key={s.series.series_id} value={s.series.series_id}>
                {s.series.turkish_title}
              </option>
            ))}
          </select>

          <select
            aria-label="Bölüm Seçimi"
            className="input"
            value={store.selectedBatchChapterId ?? ""}
            onChange={(e) => {
              const val = e.target.value || null;
              store.setSelectedTarget({ batchChapterId: val });
              if (val) void store.loadChapterStatus(val);
            }}
          >
            <option value="">Bölüm Seçin</option>
            {chapters.map((ch) => (
              <option key={ch.batch_chapter_id} value={ch.batch_chapter_id}>
                {ch.chapter_label} ({ch.page_count} sayfa)
              </option>
            ))}
          </select>

          <select
            aria-label="Kontrol Profili"
            className="input"
            value={store.selectedProfile}
            onChange={(e) => store.setSelectedProfile(e.target.value as QualityProfileId)}
          >
            {(store.profiles.length > 0
              ? store.profiles
              : [
                  { profile_id: "fast" as QualityProfileId, display_name_tr: "Hızlı Kontrol" },
                  { profile_id: "balanced" as QualityProfileId, display_name_tr: "Dengeli Kontrol" },
                  { profile_id: "deep" as QualityProfileId, display_name_tr: "Derin Kontrol" },
                ]
            ).map((p) => (
              <option key={p.profile_id} value={p.profile_id}>
                {p.display_name_tr}
              </option>
            ))}
          </select>

          <button
            type="button"
            className="btn btn-primary"
            disabled={store.running}
            onClick={() => void handleStartCheck()}
          >
            <Play size={14} />
            <span>{store.running ? "Kontrol Ediliyor..." : "Kontrolü Başlat"}</span>
          </button>

          {report && (
            <>
              <button
                type="button"
                className="btn btn-sm"
                title="Güvenli teknik düzeltmeleri uygula"
                onClick={() => void store.applySafeCorrections()}
              >
                <Wrench size={13} />
                <span>Güvenli Düzeltme</span>
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleExport("json")}
              >
                <Download size={13} />
                <span>JSON</span>
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleExport("csv")}
              >
                <Download size={13} />
                <span>CSV</span>
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleExport("html")}
              >
                <Download size={13} />
                <span>HTML</span>
              </button>
            </>
          )}
        </div>
      </div>

      {/* Dashboard KPI Strip */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(135px, 1fr))",
          gap: 8,
        }}
      >
        <div className="card" style={{ padding: "10px 12px" }}>
          <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>Kontrol Edilen Sayfa</div>
          <div style={{ fontSize: 18, fontWeight: 700 }}>{report?.page_count ?? 0}</div>
        </div>
        <div className="card" style={{ padding: "10px 12px" }}>
          <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>Metin Bölgesi</div>
          <div style={{ fontSize: 18, fontWeight: 700 }}>{report?.region_count ?? 0}</div>
        </div>
        <div className="card" style={{ padding: "10px 12px", borderColor: "rgba(239,68,68,0.4)" }}>
          <div style={{ fontSize: 11, color: "#f87171" }}>Kritik Hata</div>
          <div style={{ fontSize: 18, fontWeight: 700, color: "#f87171" }}>
            {report?.critical_issues ?? 0}
          </div>
        </div>
        <div className="card" style={{ padding: "10px 12px" }}>
          <div style={{ fontSize: 11, color: "#fbbf24" }}>Büyük Hata</div>
          <div style={{ fontSize: 18, fontWeight: 700, color: "#fbbf24" }}>
            {report?.major_issues ?? 0}
          </div>
        </div>
        <div className="card" style={{ padding: "10px 12px" }}>
          <div style={{ fontSize: 11, color: "#93c5fd" }}>Küçük / Çözülen</div>
          <div style={{ fontSize: 18, fontWeight: 700 }}>
            {report?.minor_issues ?? 0} / {report?.resolved_issues ?? 0}
          </div>
        </div>
        <div className="card" style={{ padding: "10px 12px" }}>
          <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>Kullanılamayan Kontrol</div>
          <div style={{ fontSize: 18, fontWeight: 700 }}>{report?.checks_unavailable ?? 0}</div>
        </div>
        <div className="card" style={{ padding: "10px 12px" }}>
          <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>Yayın Kapısı</div>
          <div
            style={{
              fontSize: 13,
              fontWeight: 700,
              marginTop: 4,
              color:
                gate?.status === "ready"
                  ? "#4ade80"
                  : gate?.status === "blocked"
                    ? "#f87171"
                    : "#fbbf24",
            }}
          >
            {gateLabelTr(gate?.status)}
          </div>
        </div>
      </div>

      {store.error && (
        <div
          className="card"
          role="alert"
          style={{
            padding: "8px 12px",
            borderColor: "#ef4444",
            color: "#fca5a5",
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
          }}
        >
          <span>{store.error}</span>
          <button type="button" className="btn btn-sm" onClick={() => store.clearError()}>
            Kapat
          </button>
        </div>
      )}

      {exportMessage && (
        <div className="card" style={{ padding: "8px 12px", fontSize: 12, color: "#a7f3d0" }}>
          {exportMessage}
        </div>
      )}

      {/* Main 3-Pane Workspace: Left Chapters/Jobs | Center Issues & Filters | Right Details & Candidates */}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "230px minmax(340px, 1.2fr) minmax(320px, 1fr)",
          gap: 12,
          flex: 1,
          minHeight: 0,
        }}
      >
        {/* Left panel: Chapters & Jobs */}
        <div
          className="card"
          style={{ padding: 10, overflowY: "auto", display: "flex", flexDirection: "column", gap: 8 }}
        >
          <div style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
            Bölümler ve İşlemler
          </div>
          {chapters.length > 0 ? (
            chapters.map((ch) => (
              <button
                key={ch.batch_chapter_id}
                type="button"
                className={`btn btn-sm ${
                  store.selectedBatchChapterId === ch.batch_chapter_id ? "btn-primary" : ""
                }`}
                style={{ justifyContent: "space-between", textAlign: "left" }}
                onClick={() => void store.loadChapterStatus(ch.batch_chapter_id)}
              >
                <span>{ch.chapter_label}</span>
                <span style={{ opacity: 0.75 }}>{ch.page_count}s</span>
              </button>
            ))
          ) : (
            <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
              Toplu bölüm yok. Tek sayfa işlemleri aşağıda listelenir.
            </div>
          )}

          {jobs.length > 0 && (
            <>
              <div
                style={{
                  fontSize: 11.5,
                  fontWeight: 600,
                  color: "var(--text-secondary)",
                  marginTop: 8,
                }}
              >
                Tek Sayfa İşlemleri
              </div>
              {jobs.slice(0, 12).map((j) => (
                <button
                  key={j.job_id}
                  type="button"
                  className={`btn btn-sm ${store.selectedJobId === j.job_id ? "btn-primary" : ""}`}
                  style={{ justifyContent: "space-between", textAlign: "left" }}
                  onClick={() => void store.loadJobStatus(j.job_id)}
                >
                  <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{j.job_id}</span>
                </button>
              ))}
            </>
          )}

          {store.semanticStatus && (
            <div
              style={{
                marginTop: "auto",
                padding: 8,
                borderRadius: 8,
                background: "rgba(255,255,255,0.03)",
                fontSize: 11,
                color: "var(--text-secondary)",
              }}
            >
              <div style={{ fontWeight: 600, marginBottom: 4 }}>Anlamsal Doğrulayıcı</div>
              <div>
                {store.semanticStatus.available
                  ? `Hazır (${store.semanticStatus.model_id})`
                  : "Kullanılamıyor (Unavailable)"}
              </div>
              <div style={{ marginTop: 4, opacity: 0.8 }}>{store.semanticStatus.reason}</div>
            </div>
          )}
        </div>

        {/* Center panel: Filters + Paginated Issue List */}
        <div
          className="card"
          style={{ padding: 12, display: "flex", flexDirection: "column", gap: 10, minHeight: 0 }}
        >
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
            <Filter size={13} style={{ color: "var(--text-secondary)" }} />
            <select
              aria-label="Kategori Filtresi"
              className="input"
              value={store.categoryFilter}
              onChange={(e) =>
                void store.setFilters({
                  category: e.target.value as QualityCategory | "all",
                  offset: 0,
                })
              }
            >
              {CATEGORY_FILTERS.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.label}
                </option>
              ))}
            </select>

            <select
              aria-label="Önem Filtresi"
              className="input"
              value={store.severityFilter}
              onChange={(e) =>
                void store.setFilters({
                  severity: e.target.value as QualitySeverity | "all",
                  offset: 0,
                })
              }
            >
              {SEVERITY_FILTERS.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.label}
                </option>
              ))}
            </select>

            <select
              aria-label="Durum Filtresi"
              className="input"
              value={store.statusFilter}
              onChange={(e) =>
                void store.setFilters({
                  status: e.target.value as IssueStatus | "all",
                  offset: 0,
                })
              }
            >
              {STATUS_FILTERS.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.label}
                </option>
              ))}
            </select>

            <span style={{ marginLeft: "auto", fontSize: 11.5, color: "var(--text-secondary)" }}>
              Toplam {store.paginatedIssues.total_count} bulgu
            </span>
          </div>

          <div style={{ flex: 1, overflowY: "auto", display: "flex", flexDirection: "column", gap: 6 }}>
            {store.paginatedIssues.items.length === 0 ? (
              <div
                style={{
                  padding: 24,
                  textAlign: "center",
                  color: "var(--text-muted)",
                  fontSize: 13,
                }}
              >
                {report
                  ? "Seçili filtrelere uyan açık kalite bulgusu bulunamadı."
                  : "Bir bölüm veya sayfa seçip 'Kontrolü Başlat' ile gerçek kalite denetimini çalıştırın."}
              </div>
            ) : (
              store.paginatedIssues.items.map((iss) => {
                const active = iss.issue_id === store.selectedIssueId;
                return (
                  <button
                    key={iss.issue_id}
                    type="button"
                    onClick={() => void store.selectIssue(iss.issue_id)}
                    style={{
                      textAlign: "left",
                      padding: "9px 10px",
                      borderRadius: 8,
                      border: active
                        ? "1px solid var(--accent)"
                        : "1px solid rgba(255,255,255,0.08)",
                      background: active ? "rgba(139,92,246,0.14)" : "rgba(255,255,255,0.02)",
                      color: "inherit",
                      cursor: "pointer",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 6,
                        fontSize: 11.5,
                        marginBottom: 4,
                      }}
                    >
                      {iss.severity === "critical" ? (
                        <AlertOctagon size={13} color="#f87171" />
                      ) : iss.severity === "major" ? (
                        <AlertTriangle size={13} color="#fbbf24" />
                      ) : (
                        <Info size={13} color="#93c5fd" />
                      )}
                      <span style={{ fontWeight: 700 }}>{severityLabelTr(iss.severity)}</span>
                      <span style={{ opacity: 0.65 }}>· {iss.rule_id}</span>
                      <span style={{ marginLeft: "auto", fontSize: 11, opacity: 0.8 }}>
                        {statusLabelTr(iss.status)}
                      </span>
                    </div>
                    <div style={{ fontSize: 12.5 }}>{iss.explanation}</div>
                    <div
                      style={{
                        display: "flex",
                        gap: 8,
                        marginTop: 5,
                        fontSize: 11,
                        color: "var(--text-secondary)",
                      }}
                    >
                      <span>{evidenceKindLabelTr(iss.evidence_kind)}</span>
                      {iss.region_id && <span>Bölge: {iss.region_id}</span>}
                      {iss.deterministic_blocking && (
                        <span style={{ color: "#f87171", fontWeight: 600 }}>
                          Yayın Engeller (Bypass Edilemez)
                        </span>
                      )}
                    </div>
                  </button>
                );
              })
            )}
          </div>

          {/* Pagination */}
          {store.paginatedIssues.total_count > store.pageLimit && (
            <div
              style={{
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                fontSize: 12,
              }}
            >
              <button
                type="button"
                className="btn btn-sm"
                disabled={store.pageOffset === 0}
                onClick={() =>
                  void store.setFilters({
                    offset: Math.max(0, store.pageOffset - store.pageLimit),
                  })
                }
              >
                <ChevronLeft size={13} />
                <span>Önceki</span>
              </button>
              <span>
                Sayfa {currentPageIdx} / {totalPagesCount}
              </span>
              <button
                type="button"
                className="btn btn-sm"
                disabled={store.pageOffset + store.pageLimit >= store.paginatedIssues.total_count}
                onClick={() =>
                  void store.setFilters({
                    offset: store.pageOffset + store.pageLimit,
                  })
                }
              >
                <span>Sonraki</span>
                <ChevronRight size={13} />
              </button>
            </div>
          )}
        </div>

        {/* Right panel: Issue Details, Visual Evidence & Correction Candidates */}
        <div
          className="card"
          style={{
            padding: 12,
            overflowY: "auto",
            display: "flex",
            flexDirection: "column",
            gap: 10,
          }}
        >
          {selectedIssue ? (
            <>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <strong style={{ fontSize: 13.5 }}>{selectedIssue.rule_id}</strong>
                <span style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                  {selectedIssue.issue_id}
                </span>
              </div>

              <div style={{ fontSize: 12.5 }}>{selectedIssue.explanation}</div>
              <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                <strong>Kanıt Türü:</strong> {evidenceKindLabelTr(selectedIssue.evidence_kind)} ·{" "}
                <strong>Yöntem:</strong> {selectedIssue.detection_method}
              </div>
              {selectedIssue.suggested_action && (
                <div
                  style={{
                    padding: 8,
                    borderRadius: 6,
                    background: "rgba(139,92,246,0.1)",
                    fontSize: 12,
                  }}
                >
                  <strong>Önerilen Aksiyon:</strong> {selectedIssue.suggested_action}
                </div>
              )}

              {/* Visual Evidence */}
              {store.selectedEvidence.length > 0 && (
                <div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 6,
                      fontSize: 12,
                      fontWeight: 600,
                      marginBottom: 6,
                    }}
                  >
                    <Eye size={13} />
                    <span>Görsel Kanıtlar (Revizyon Doğrulamalı)</span>
                  </div>
                  {store.selectedEvidence.map((item) => (
                    <div key={item.evidence.evidence_id} style={{ marginBottom: 8 }}>
                      <div style={{ fontSize: 11.5, marginBottom: 4 }}>{item.evidence.label}</div>
                      {item.preview && (
                        <img
                          src={buildPreviewUrl(item.preview) ?? undefined}
                          alt={item.evidence.label}
                          style={{
                            maxWidth: "100%",
                            borderRadius: 6,
                            border: "1px solid rgba(255,255,255,0.12)",
                          }}
                        />
                      )}
                    </div>
                  ))}
                </div>
              )}

              {/* Structured Technical Evidence */}
              <div>
                <div style={{ fontSize: 11.5, fontWeight: 600, marginBottom: 4 }}>Teknik Kanıt</div>
                <pre
                  style={{
                    margin: 0,
                    padding: 8,
                    borderRadius: 6,
                    background: "rgba(0,0,0,0.35)",
                    fontSize: 11,
                    overflowX: "auto",
                    maxHeight: 140,
                  }}
                >
                  {JSON.stringify(selectedIssue.technical_evidence, null, 2)}
                </pre>
              </div>

              {/* Correction Candidates */}
              {issueCandidates.length > 0 && (
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <div style={{ fontSize: 12, fontWeight: 600, display: "flex", gap: 6 }}>
                    <Sparkles size={13} />
                    <span>Düzeltme Adayları ({issueCandidates.length})</span>
                  </div>
                  {issueCandidates.map((cand) => (
                    <div
                      key={cand.candidate_id}
                      style={{
                        padding: 8,
                        borderRadius: 6,
                        border: "1px solid rgba(255,255,255,0.1)",
                        fontSize: 12,
                      }}
                    >
                      <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                        Tür: {cand.correction_kind} · Durum: {cand.status}
                        {cand.stale ? " (ESKİ REVİZYON)" : ""}
                      </div>
                      <div style={{ marginTop: 4 }}>
                        <strong>Önceki:</strong> {cand.original_value || "-"}
                      </div>
                      <textarea
                        className="input"
                        rows={2}
                        style={{ width: "100%", marginTop: 4 }}
                        value={editedCandidateText[cand.candidate_id] ?? cand.suggested_value}
                        onChange={(e) =>
                          setEditedCandidateText((prev) => ({
                            ...prev,
                            [cand.candidate_id]: e.target.value,
                          }))
                        }
                      />
                      <div style={{ display: "flex", gap: 6, marginTop: 6 }}>
                        <button
                          type="button"
                          className="btn btn-primary btn-sm"
                          disabled={cand.stale || cand.status !== "proposed"}
                          onClick={() =>
                            void store.acceptCandidate(
                              cand.candidate_id,
                              editedCandidateText[cand.candidate_id] ?? cand.suggested_value
                            )
                          }
                        >
                          <CheckCircle2 size={12} />
                          <span>Öneriyi Kabul Et</span>
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={cand.status !== "proposed"}
                          onClick={() => void store.rejectCandidate(cand.candidate_id, reviewNote)}
                        >
                          <XCircle size={12} />
                          <span>Öneriyi Reddet</span>
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}

              {/* Actions */}
              <div style={{ display: "flex", flexDirection: "column", gap: 6, marginTop: "auto" }}>
                <input
                  type="text"
                  className="input"
                  placeholder="İnceleme notu (isteğe bağlı)..."
                  value={reviewNote}
                  onChange={(e) => setReviewNote(e.target.value)}
                />
                <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                  {selectedIssue.job_id && (
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      onClick={() => void handleOpenIssueInEditor()}
                    >
                      <ExternalLink size={12} />
                      <span>Editörde Aç</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void store.recheckIssue(selectedIssue.issue_id)}
                  >
                    <RefreshCw size={12} />
                    <span>Yeniden Kontrol Et</span>
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={selectedIssue.deterministic_blocking}
                    title={
                      selectedIssue.deterministic_blocking
                        ? "Kesin kritik teknik ihlaller uyarılı onayla kapatılamaz."
                        : "Uyarılı onay olarak işaretle"
                    }
                    onClick={() =>
                      void store.markReviewed(selectedIssue.issue_id, true, reviewNote)
                    }
                  >
                    <span>Uyarılı Onayla</span>
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={selectedIssue.deterministic_blocking}
                    title={
                      selectedIssue.deterministic_blocking
                        ? "Kesin kritik teknik ihlaller yanlış pozitif olarak kapatılamaz."
                        : "Yanlış pozitif olarak işaretle"
                    }
                    onClick={() =>
                      void store.markFalsePositive(selectedIssue.issue_id, reviewNote)
                    }
                  >
                    <span>Yanlış Pozitif</span>
                  </button>
                </div>
              </div>
            </>
          ) : (
            <div style={{ color: "var(--text-muted)", fontSize: 12.5 }}>
              Ayrıntı, görsel kanıt ve düzeltme adaylarını görmek için soldan bir kalite bulgusu
              seçin.
            </div>
          )}
        </div>
      </div>

      {/* Bottom Coverage, Quality Index Disclaimer & Publication Gate Bar */}
      <div
        className="card"
        style={{
          padding: "10px 14px",
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          fontSize: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          {gate?.status === "blocked" ? (
            <ShieldAlert size={16} color="#f87171" />
          ) : (
            <ShieldCheck size={16} color="#4ade80" />
          )}
          <span>
            <strong>Yayın Hazırlık Kapısı:</strong> {gate?.summary_tr ?? "Henüz çalıştırılmadı."}
          </span>
        </div>

        <div style={{ display: "flex", gap: 14, color: "var(--text-secondary)", fontSize: 11.5 }}>
          <span>
            Kapsam: Geçti {report?.checks_passed ?? 0} · Bulgu {report?.checks_issue_found ?? 0} ·
            Kullanılamayan {report?.checks_unavailable ?? 0} · Atlanan {report?.checks_skipped ?? 0}
          </span>
          {report?.quality_index?.overall_index_0_to_100 != null && (
            <span title={report.quality_index.disclaimer}>
              Kalite İndeksi (Doğruluk % Değildir):{" "}
              <strong>{report.quality_index.overall_index_0_to_100.toFixed(1)}/100</strong>
            </span>
          )}
          {store.lastProgressMessage && <span>{store.lastProgressMessage}</span>}
        </div>
      </div>
    </div>
  );
}
