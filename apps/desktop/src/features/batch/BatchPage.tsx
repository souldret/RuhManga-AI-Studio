import { useEffect } from "react";
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Download,
  FolderPlus,
  Pause,
  PenTool,
  Play,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  Square,
  Star,
} from "lucide-react";
import { buildPreviewUrl } from "../../services/tauriApi";
import { useDesktopStore } from "../../stores/useDesktopStore";
import type { BatchStatus, ChapterReadiness, QueueStatus } from "../../types/batch";
import { formatBytes, formatDateTime, formatDurationMs } from "../../utils/format";
import { useMemoryStore } from "../memory/stores/useMemoryStore";
import { BatchConfigPanel } from "./panels/BatchConfigPanel";
import { ExportModal } from "./panels/ExportModal";
import { ImportWizardModal } from "./panels/ImportWizardModal";
import { QuickBatchCard } from "./panels/QuickBatchCard";
import { useBatchStore } from "./stores/useBatchStore";

const PAGES_PER_SLICE = 12;

function statusLabelTr(status: string): string {
  switch (status) {
    case "draft":
      return "Taslak";
    case "ready":
      return "Hazır";
    case "queued":
    case "pending":
      return "Sırada";
    case "running":
      return "Çalışıyor";
    case "pause_requested":
      return "Duraklatma İstendi";
    case "paused":
      return "Duraklatıldı";
    case "cancel_requested":
      return "İptal İstendi";
    case "cancelled":
      return "İptal Edildi";
    case "interrupted":
      return "Kesintiye Uğradı";
    case "completed":
      return "Tamamlandı";
    case "completed_with_review":
      return "İnceleme Gerekli";
    case "partially_completed":
      return "Kısmen Tamamlandı";
    case "failed":
      return "Başarısız";
    case "blocked":
      return "Engellendi";
    default:
      return status;
  }
}

function statusBadgeClass(status: BatchStatus | QueueStatus | string): string {
  if (status === "completed" || status === "ready") return "badge badge-ok";
  if (status === "running") return "badge badge-accent";
  if (
    status === "completed_with_review" ||
    status === "partially_completed" ||
    status === "paused" ||
    status === "interrupted" ||
    status === "review_required"
  ) {
    return "badge badge-warn";
  }
  if (status === "failed" || status === "blocked" || status === "cancelled") {
    return "badge badge-err";
  }
  return "badge";
}

function readinessLabelTr(r: ChapterReadiness): string {
  switch (r) {
    case "ready":
      return "Yayına Hazır";
    case "review_required":
      return "İnceleme Gerekli";
    case "incomplete":
      return "Eksik";
    case "blocked":
      return "Engelli";
    default:
      return String(r);
  }
}

export function BatchPage() {
  const batches = useBatchStore((s) => s.batches);
  const interruptedBatches = useBatchStore((s) => s.interruptedBatches);
  const selectedBatchId = useBatchStore((s) => s.selectedBatchId);
  const selectedBatch = useBatchStore((s) => s.selectedBatch);
  const activeTab = useBatchStore((s) => s.activeTab);
  const seriesFilterId = useBatchStore((s) => s.seriesFilterId);
  const expandedChapters = useBatchStore((s) => s.expandedChapters);
  const chapterPages = useBatchStore((s) => s.chapterPages);
  const chapterPageSlice = useBatchStore((s) => s.chapterPageSlice);
  const pageThumbnails = useBatchStore((s) => s.pageThumbnails);
  const reviewItems = useBatchStore((s) => s.reviewItems);
  const chapterValidations = useBatchStore((s) => s.chapterValidations);
  const exportResults = useBatchStore((s) => s.exportResults);
  const liveEvents = useBatchStore((s) => s.liveEvents);
  const runningBatchId = useBatchStore((s) => s.runningBatchId);

  const setActiveTab = useBatchStore((s) => s.setActiveTab);
  const setSeriesFilterId = useBatchStore((s) => s.setSeriesFilterId);
  const openWizard = useBatchStore((s) => s.openWizard);
  const openExportModal = useBatchStore((s) => s.openExportModal);
  const refreshBatches = useBatchStore((s) => s.refreshBatches);
  const selectBatch = useBatchStore((s) => s.selectBatch);
  const toggleChapterExpanded = useBatchStore((s) => s.toggleChapterExpanded);
  const setChapterPageNumber = useBatchStore((s) => s.setChapterPageNumber);
  const startBatch = useBatchStore((s) => s.startBatch);
  const pauseBatch = useBatchStore((s) => s.pauseBatch);
  const resumeBatch = useBatchStore((s) => s.resumeBatch);
  const cancelBatch = useBatchStore((s) => s.cancelBatch);
  const saveBatchConfig = useBatchStore((s) => s.saveBatchConfig);
  const reorderChapter = useBatchStore((s) => s.reorderChapter);
  const setChapterPriority = useBatchStore((s) => s.setChapterPriority);
  const pauseChapter = useBatchStore((s) => s.pauseChapter);
  const resumeChapter = useBatchStore((s) => s.resumeChapter);
  const cancelChapter = useBatchStore((s) => s.cancelChapter);
  const retryChapter = useBatchStore((s) => s.retryChapter);
  const retryFailedPages = useBatchStore((s) => s.retryFailedPages);
  const retryPage = useBatchStore((s) => s.retryPage);
  const cancelPage = useBatchStore((s) => s.cancelPage);
  const acknowledgeReview = useBatchStore((s) => s.acknowledgeReview);
  const validateChapter = useBatchStore((s) => s.validateChapter);
  const openBatchPageInEditor = useBatchStore((s) => s.openBatchPageInEditor);

  const seriesList = useMemoryStore((s) => s.seriesList);
  const refreshSeriesList = useMemoryStore((s) => s.refreshSeriesList);
  const telemetry = useDesktopStore((s) => s.telemetry);
  const worker = useDesktopStore((s) => s.worker);

  useEffect(() => {
    void refreshBatches();
    void refreshSeriesList();
  }, [refreshBatches, refreshSeriesList]);

  const filteredBatches = seriesFilterId
    ? batches.filter((b) => b.series_id === seriesFilterId)
    : batches;

  const seriesTitle = (sid: string | null) =>
    sid ? seriesList.find((s) => s.series.series_id === sid)?.series.turkish_title ?? sid : "Bağımsız";

  const isRunning = selectedBatch?.batch.status === "running";
  const canStart =
    selectedBatch &&
    ["queued", "ready", "draft"].includes(selectedBatch.batch.status) &&
    !runningBatchId;
  const canResume =
    selectedBatch &&
    ["paused", "interrupted", "partially_completed", "failed"].includes(
      selectedBatch.batch.status
    ) &&
    !runningBatchId;

  return (
    <div
      className="page-scroll"
      data-testid="batch-page-scroll"
      style={{ gap: 12, padding: "14px 18px 28px" }}
    >
      <QuickBatchCard />

      {/* Top Toolbar */}
      <div
        className="panel"
        style={{
          padding: "8px 12px",
          display: "flex",
          alignItems: "center",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <div style={{ fontWeight: 700, fontSize: 14, marginRight: 6 }}>Toplu İşlemler</div>
        <button type="button" className="btn" onClick={() => openWizard(seriesFilterId)}>
          <FolderPlus size={14} /> İçe Aktar / Kuyruğa Ekle (Gelişmiş)
        </button>
        {canStart && (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void startBatch(selectedBatch.batch.batch_id)}
          >
            <Play size={14} /> Başlat
          </button>
        )}
        {canResume && (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void resumeBatch(selectedBatch.batch.batch_id)}
          >
            <Play size={14} /> Devam Et
          </button>
        )}
        {isRunning && selectedBatch && (
          <button
            type="button"
            className="btn"
            onClick={() => void pauseBatch(selectedBatch.batch.batch_id)}
          >
            <Pause size={14} /> Duraklat
          </button>
        )}
        {selectedBatch &&
          ["running", "queued", "paused", "interrupted"].includes(selectedBatch.batch.status) && (
            <button
              type="button"
              className="btn btn-danger"
              onClick={() => void cancelBatch(selectedBatch.batch.batch_id)}
            >
              <Square size={13} /> İptal Et
            </button>
          )}
        {selectedBatch && selectedBatch.progress.failed_pages > 0 && !isRunning && (
          <button
            type="button"
            className="btn"
            onClick={() => void retryFailedPages(selectedBatch.batch.batch_id)}
          >
            <RotateCcw size={13} /> Hatalı Sayfaları Dene ({selectedBatch.progress.failed_pages})
          </button>
        )}
        {selectedBatch && (
          <button type="button" className="btn" onClick={() => openExportModal(null)}>
            <Download size={14} /> Dışa Aktar
          </button>
        )}
        <button
          type="button"
          className="btn"
          style={{ marginLeft: "auto" }}
          onClick={() => void refreshBatches()}
        >
          <RefreshCw size={13} /> Yenile
        </button>
      </div>

      {/* Interrupted recovery banner */}
      {interruptedBatches.length > 0 && (
        <div
          className="panel"
          style={{
            padding: "8px 12px",
            borderColor: "var(--warn)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12.5 }}>
            <AlertTriangle size={15} color="var(--warn)" />
            <span>
              <strong>Yarım kalan işlemler bulundu:</strong> {interruptedBatches.length} toplu işlem
              doğrulanmış kontrol noktalarından devam ettirilebilir.
            </span>
          </div>
          <button
            type="button"
            className="btn"
            style={{ fontSize: 11.5 }}
            onClick={() => {
              const first = interruptedBatches[0];
              if (first) void selectBatch(first.batch_id);
            }}
          >
            İlk Yarım Kalanı Aç
          </button>
        </div>
      )}

      {/* Main 3-column workspace */}
      <div
        style={{
          flex: 1,
          minHeight: 0,
          display: "grid",
          gridTemplateColumns: "230px 1fr 290px",
          gap: 10,
        }}
      >
        {/* Left: Series filter + Batch list */}
        <div
          className="panel"
          style={{ padding: 10, display: "flex", flexDirection: "column", gap: 8, overflow: "hidden" }}
        >
          <select
            className="input"
            value={seriesFilterId ?? ""}
            onChange={(e) => setSeriesFilterId(e.target.value || null)}
          >
            <option value="">Tüm Seriler ({batches.length})</option>
            {seriesList.map((s) => (
              <option key={s.series.series_id} value={s.series.series_id}>
                {s.series.turkish_title}
              </option>
            ))}
          </select>

          <div style={{ flex: 1, overflowY: "auto", display: "flex", flexDirection: "column", gap: 6 }}>
            {filteredBatches.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--text-muted)", padding: 8 }}>
                Henüz kayıtlı toplu işlem yok. Üstteki "İçe Aktar" butonuyla klasör, görsel veya
                ZIP/CBZ arşivi ekleyin.
              </div>
            ) : (
              filteredBatches.map((b) => {
                const active = b.batch_id === selectedBatchId;
                return (
                  <button
                    key={b.batch_id}
                    type="button"
                    onClick={() => void selectBatch(b.batch_id)}
                    style={{
                      textAlign: "left",
                      padding: "8px 9px",
                      borderRadius: 8,
                      border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                      background: active ? "rgba(139, 92, 246, 0.14)" : "var(--bg-elevated)",
                      color: "var(--text-primary)",
                      cursor: "pointer",
                    }}
                  >
                    <div
                      style={{
                        fontSize: 12.5,
                        fontWeight: 600,
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                      }}
                    >
                      {b.name}
                    </div>
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        marginTop: 4,
                        fontSize: 11,
                        color: "var(--text-muted)",
                      }}
                    >
                      <span>{seriesTitle(b.series_id)}</span>
                      <span className={statusBadgeClass(b.status)}>{statusLabelTr(b.status)}</span>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </div>

        {/* Center: Queue / Review / Export tabs */}
        <div
          className="panel"
          style={{ padding: 10, display: "flex", flexDirection: "column", gap: 8, overflow: "hidden" }}
        >
          {!selectedBatch ? (
            <div
              style={{
                flex: 1,
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                gap: 10,
                color: "var(--text-muted)",
              }}
            >
              <FolderPlus size={36} opacity={0.5} />
              <div style={{ fontSize: 13.5, color: "var(--text-secondary)" }}>
                Çoklu Bölüm ve Arşiv Çeviri Kuyruğu Hazır
              </div>
              <button type="button" className="btn btn-primary" onClick={() => openWizard(null)}>
                İlk Bölümü İçe Aktar
              </button>
            </div>
          ) : (
            <>
              {/* Batch Progress Summary Header */}
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  gap: 10,
                  flexWrap: "wrap",
                  paddingBottom: 8,
                  borderBottom: "1px solid var(--border)",
                }}
              >
                <div>
                  <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                    <strong style={{ fontSize: 14 }}>{selectedBatch.batch.name}</strong>
                    <span className={statusBadgeClass(selectedBatch.batch.status)}>
                      {statusLabelTr(selectedBatch.batch.status)}
                    </span>
                  </div>
                  <div style={{ fontSize: 11.5, color: "var(--text-muted)", marginTop: 2 }}>
                    Seri: {seriesTitle(selectedBatch.batch.series_id)} ·{" "}
                    {selectedBatch.progress.completed_chapters}/
                    {selectedBatch.progress.total_chapters} bölüm ·{" "}
                    {selectedBatch.progress.completed_pages}/{selectedBatch.progress.total_pages}{" "}
                    sayfa · {selectedBatch.progress.processed_text_regions} metin bölgesi
                    {selectedBatch.progress.review_required_pages > 0 &&
                      ` · ${selectedBatch.progress.review_required_pages} inceleme`}
                    {selectedBatch.progress.failed_pages > 0 &&
                      ` · ${selectedBatch.progress.failed_pages} hatalı`}
                  </div>
                </div>
                <div style={{ display: "flex", gap: 6 }}>
                  <button
                    type="button"
                    className={activeTab === "queue" ? "btn btn-primary" : "btn"}
                    style={{ fontSize: 11.5, padding: "4px 9px" }}
                    onClick={() => setActiveTab("queue")}
                  >
                    Bölüm Kuyruğu ({selectedBatch.chapters.length})
                  </button>
                  <button
                    type="button"
                    className={activeTab === "review" ? "btn btn-primary" : "btn"}
                    style={{ fontSize: 11.5, padding: "4px 9px" }}
                    onClick={() => setActiveTab("review")}
                  >
                    İnceleme ({reviewItems.length})
                  </button>
                  <button
                    type="button"
                    className={activeTab === "export" ? "btn btn-primary" : "btn"}
                    style={{ fontSize: 11.5, padding: "4px 9px" }}
                    onClick={() => setActiveTab("export")}
                  >
                    Dışa Aktarmalar ({exportResults.length})
                  </button>
                </div>
              </div>

              {/* Progress bar (explicitly page-count based — never faked!) */}
              {(() => {
                const pct =
                  selectedBatch.progress.total_pages > 0
                    ? (selectedBatch.progress.completed_pages /
                        selectedBatch.progress.total_pages) *
                      100
                    : 0;
                return (
                  <div>
                    <div
                      style={{
                        height: 6,
                        borderRadius: 99,
                        background: "var(--bg-elevated)",
                        overflow: "hidden",
                      }}
                    >
                      <div
                        style={{
                          width: `${Math.min(100, pct)}%`,
                          height: "100%",
                          background: "var(--accent)",
                          transition: "width 0.25s ease",
                        }}
                      />
                    </div>
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        fontSize: 11,
                        color: "var(--text-muted)",
                        marginTop: 3,
                      }}
                    >
                      <span>
                        Sayfa İlerlemesi: %{pct.toFixed(1)}{" "}
                        {selectedBatch.progress.current_stage
                          ? `(Aktif aşama: ${selectedBatch.progress.current_stage})`
                          : ""}
                      </span>
                      <span>
                        {selectedBatch.statistics.pages_per_minute != null
                          ? `${selectedBatch.statistics.pages_per_minute.toFixed(2)} sayfa/dk`
                          : "Hız ölçümü bekleniyor"}
                      </span>
                    </div>
                  </div>
                );
              })()}

              {/* Tab Content */}
              <div style={{ flex: 1, overflowY: "auto", display: "flex", flexDirection: "column", gap: 8 }}>
                {activeTab === "queue" &&
                  selectedBatch.chapters.map((ch, idx) => {
                    const expanded = !!expandedChapters[ch.batch_chapter_id];
                    const pages = chapterPages[ch.batch_chapter_id] ?? [];
                    const sliceIdx = chapterPageSlice[ch.batch_chapter_id] ?? 0;
                    const totalSlices = Math.max(1, Math.ceil(pages.length / PAGES_PER_SLICE));
                    const visiblePages = pages.slice(
                      sliceIdx * PAGES_PER_SLICE,
                      (sliceIdx + 1) * PAGES_PER_SLICE
                    );
                    const chVal = chapterValidations[ch.batch_chapter_id];

                    return (
                      <div
                        key={ch.batch_chapter_id}
                        style={{
                          border: "1px solid var(--border)",
                          borderRadius: 8,
                          background: "var(--bg-elevated)",
                          overflow: "hidden",
                        }}
                      >
                        <div
                          style={{
                            padding: "8px 10px",
                            display: "flex",
                            alignItems: "center",
                            gap: 8,
                            flexWrap: "wrap",
                          }}
                        >
                          <button
                            type="button"
                            className="btn"
                            style={{ padding: "2px 5px" }}
                            onClick={() => void toggleChapterExpanded(ch.batch_chapter_id)}
                          >
                            {expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                          </button>
                          <strong style={{ fontSize: 13 }}>{ch.chapter_label}</strong>
                          <span className={statusBadgeClass(ch.status)}>
                            {statusLabelTr(ch.status)}
                          </span>
                          <span className={statusBadgeClass(ch.readiness)}>
                            {readinessLabelTr(ch.readiness)}
                          </span>
                          {ch.priority === "high" && (
                            <span className="badge badge-accent">Yüksek Öncelik</span>
                          )}
                          <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                            {ch.completed_pages}/{ch.page_count} sayfa
                            {ch.review_pages > 0 && ` · ${ch.review_pages} inceleme`}
                            {ch.failed_pages > 0 && ` · ${ch.failed_pages} hata`}
                          </span>

                          <div style={{ marginLeft: "auto", display: "flex", gap: 4 }}>
                            <button
                              type="button"
                              className="btn"
                              style={{ padding: "2px 6px", fontSize: 11 }}
                              title="Öncelik değiştir"
                              onClick={() =>
                                void setChapterPriority(
                                  ch.batch_chapter_id,
                                  ch.priority === "high" ? "normal" : "high"
                                )
                              }
                            >
                              <Star size={11} />
                            </button>
                            <button
                              type="button"
                              className="btn"
                              style={{ padding: "2px 6px" }}
                              disabled={idx === 0}
                              onClick={() => void reorderChapter(ch.batch_chapter_id, "move_up")}
                            >
                              <ArrowUp size={11} />
                            </button>
                            <button
                              type="button"
                              className="btn"
                              style={{ padding: "2px 6px" }}
                              disabled={idx === selectedBatch.chapters.length - 1}
                              onClick={() => void reorderChapter(ch.batch_chapter_id, "move_down")}
                            >
                              <ArrowDown size={11} />
                            </button>
                            <button
                              type="button"
                              className="btn"
                              style={{ padding: "2px 6px", fontSize: 11 }}
                              onClick={() =>
                                void (ch.paused
                                  ? resumeChapter(ch.batch_chapter_id)
                                  : pauseChapter(ch.batch_chapter_id))
                              }
                            >
                              {ch.paused ? "Sürdür" : "Duraklat"}
                            </button>
                            {ch.failed_pages > 0 && (
                              <button
                                type="button"
                                className="btn"
                                style={{ padding: "2px 6px", fontSize: 11 }}
                                onClick={() => void retryChapter(ch.batch_chapter_id, true)}
                              >
                                Dene
                              </button>
                            )}
                            <button
                              type="button"
                              className="btn"
                              style={{ padding: "2px 6px", fontSize: 11 }}
                              title="Bütünlük doğrula"
                              onClick={() => void validateChapter(ch.batch_chapter_id)}
                            >
                              <ShieldCheck size={11} />
                            </button>
                            <button
                              type="button"
                              className="btn"
                              style={{ padding: "2px 6px", fontSize: 11 }}
                              title="Bölümü dışa aktar"
                              onClick={() => openExportModal(ch.batch_chapter_id)}
                            >
                              <Download size={11} />
                            </button>
                            {ch.status !== "cancelled" && ch.status !== "completed" && (
                              <button
                                type="button"
                                className="btn btn-danger"
                                style={{ padding: "2px 6px", fontSize: 11 }}
                                onClick={() => void cancelChapter(ch.batch_chapter_id)}
                              >
                                İptal
                              </button>
                            )}
                          </div>
                        </div>

                        {chVal && (
                          <div
                            style={{
                              padding: "6px 12px",
                              borderTop: "1px solid var(--border)",
                              fontSize: 11.5,
                              background: "rgba(0,0,0,0.18)",
                            }}
                          >
                            Doğrulama: <strong>{readinessLabelTr(chVal.readiness)}</strong> ·{" "}
                            {chVal.eligible_pages}/{chVal.expected_pages} uygun ·{" "}
                            {chVal.review_required_pages} inceleme · {chVal.failed_pages} hatalı ·{" "}
                            {chVal.missing_pages} eksik
                          </div>
                        )}

                        {expanded && (
                          <div style={{ padding: "6px 10px 10px", borderTop: "1px solid var(--border)" }}>
                            <table className="data-table" style={{ width: "100%", fontSize: 11.5 }}>
                              <thead>
                                <tr>
                                  <th>Önizleme</th>
                                  <th>Sıra</th>
                                  <th>Dosya</th>
                                  <th>Durum / Aşama</th>
                                  <th>Süre</th>
                                  <th>İşlem</th>
                                </tr>
                              </thead>
                              <tbody>
                                {visiblePages.map((pg) => {
                                  const thumbUrl = buildPreviewUrl(pageThumbnails[pg.task_id]);
                                  return (
                                    <tr key={pg.task_id}>
                                      <td>
                                        {thumbUrl ? (
                                          <img
                                            src={thumbUrl}
                                            alt={pg.source_file_name}
                                            style={{
                                              width: 34,
                                              height: 44,
                                              objectFit: "cover",
                                              borderRadius: 4,
                                              border: "1px solid var(--border)",
                                            }}
                                          />
                                        ) : (
                                          <div
                                            style={{
                                              width: 34,
                                              height: 44,
                                              borderRadius: 4,
                                              background: "var(--bg-surface)",
                                              border: "1px solid var(--border)",
                                            }}
                                          />
                                        )}
                                      </td>
                                      <td>#{pg.page_order}</td>
                                      <td>
                                        <div>{pg.source_file_name}</div>
                                        <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                                          {pg.image_width}×{pg.image_height}
                                          {pg.editor_revision != null && ` · Editör rev #${pg.editor_revision}`}
                                        </div>
                                      </td>
                                      <td>
                                        <span className={statusBadgeClass(pg.status)}>
                                          {statusLabelTr(pg.status)}
                                        </span>
                                        {pg.stage && (
                                          <span style={{ marginLeft: 5, color: "var(--text-muted)" }}>
                                            {pg.stage}
                                          </span>
                                        )}
                                        {pg.last_error && (
                                          <div style={{ fontSize: 10.5, color: "var(--err)", marginTop: 2 }}>
                                            {pg.last_error}
                                          </div>
                                        )}
                                      </td>
                                      <td>{pg.elapsed_ms > 0 ? formatDurationMs(pg.elapsed_ms) : "—"}</td>
                                      <td>
                                        <div style={{ display: "flex", gap: 4 }}>
                                          <button
                                            type="button"
                                            className="btn"
                                            style={{ padding: "2px 6px", fontSize: 11 }}
                                            disabled={pg.status === "running"}
                                            onClick={() => void openBatchPageInEditor(pg.task_id)}
                                          >
                                            <PenTool size={11} /> Editör
                                          </button>
                                          {["failed", "blocked", "cancelled", "completed_with_review"].includes(
                                            pg.status
                                          ) && (
                                            <button
                                              type="button"
                                              className="btn"
                                              style={{ padding: "2px 6px", fontSize: 11 }}
                                              onClick={() => void retryPage(pg.task_id)}
                                            >
                                              <RotateCcw size={11} />
                                            </button>
                                          )}
                                          {["queued", "pending", "paused"].includes(pg.status) && (
                                            <button
                                              type="button"
                                              className="btn"
                                              style={{ padding: "2px 6px", fontSize: 11 }}
                                              onClick={() => void cancelPage(pg.task_id)}
                                            >
                                              İptal
                                            </button>
                                          )}
                                        </div>
                                      </td>
                                    </tr>
                                  );
                                })}
                              </tbody>
                            </table>

                            {totalSlices > 1 && (
                              <div
                                style={{
                                  display: "flex",
                                  justifyContent: "space-between",
                                  alignItems: "center",
                                  marginTop: 6,
                                  fontSize: 11.5,
                                }}
                              >
                                <span style={{ color: "var(--text-muted)" }}>
                                  Sayfa grubu {sliceIdx + 1} / {totalSlices} (Toplam {pages.length} sayfa —
                                  yalnızca görünür grup için küçük önizleme yüklenir)
                                </span>
                                <div style={{ display: "flex", gap: 6 }}>
                                  <button
                                    type="button"
                                    className="btn"
                                    style={{ padding: "2px 8px", fontSize: 11 }}
                                    disabled={sliceIdx === 0}
                                    onClick={() =>
                                      setChapterPageNumber(ch.batch_chapter_id, sliceIdx - 1)
                                    }
                                  >
                                    Önceki
                                  </button>
                                  <button
                                    type="button"
                                    className="btn"
                                    style={{ padding: "2px 8px", fontSize: 11 }}
                                    disabled={sliceIdx >= totalSlices - 1}
                                    onClick={() =>
                                      setChapterPageNumber(ch.batch_chapter_id, sliceIdx + 1)
                                    }
                                  >
                                    Sonraki
                                  </button>
                                </div>
                              </div>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}

                {activeTab === "review" && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                    {reviewItems.length === 0 ? (
                      <div style={{ fontSize: 12.5, color: "var(--text-muted)", padding: 12 }}>
                        İnceleme gerektiren sayfa bulunmuyor.
                      </div>
                    ) : (
                      reviewItems.map((item) => (
                        <div
                          key={item.task_id}
                          style={{
                            padding: 10,
                            border: "1px solid var(--border)",
                            borderRadius: 8,
                            background: "var(--bg-elevated)",
                            display: "flex",
                            justifyContent: "space-between",
                            gap: 10,
                            alignItems: "center",
                          }}
                        >
                          <div>
                            <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                              <strong style={{ fontSize: 12.5 }}>
                                {item.chapter_label} · Sayfa #{item.page_order}
                              </strong>
                              <span
                                className={
                                  item.technical_valid ? "badge badge-warn" : "badge badge-err"
                                }
                              >
                                {item.error_category}
                              </span>
                              {item.human_acknowledged && (
                                <span className="badge badge-ok">İncelendi</span>
                              )}
                            </div>
                            <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 3 }}>
                              {item.reason || item.suggested_action}
                            </div>
                          </div>
                          <div style={{ display: "flex", gap: 6 }}>
                            <button
                              type="button"
                              className="btn btn-primary"
                              style={{ fontSize: 11.5 }}
                              onClick={() => void openBatchPageInEditor(item.task_id)}
                            >
                              <PenTool size={12} /> Editörde Aç
                            </button>
                            <button
                              type="button"
                              className="btn"
                              style={{ fontSize: 11.5 }}
                              onClick={() =>
                                void acknowledgeReview(item.task_id, !item.human_acknowledged)
                              }
                            >
                              <CheckCircle2 size={12} />{" "}
                              {item.human_acknowledged ? "Onayı Kaldır" : "İncelendi"}
                            </button>
                          </div>
                        </div>
                      ))
                    )}
                  </div>
                )}

                {activeTab === "export" && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                    {exportResults.length === 0 ? (
                      <div style={{ fontSize: 12.5, color: "var(--text-muted)", padding: 12 }}>
                        Bu toplu işlem için henüz dışa aktarma kaydı yok.
                      </div>
                    ) : (
                      exportResults.map((r) => (
                        <div
                          key={r.export_id}
                          style={{
                            padding: 10,
                            border: "1px solid var(--border)",
                            borderRadius: 8,
                            background: "var(--bg-elevated)",
                            fontSize: 12,
                          }}
                        >
                          <div style={{ display: "flex", justifyContent: "space-between", gap: 8 }}>
                            <strong>
                              {r.format.toUpperCase()} · {r.exported_pages}/{r.expected_pages} sayfa
                            </strong>
                            <span className={r.publication_ready ? "badge badge-ok" : "badge badge-warn"}>
                              {r.publication_ready ? "Yayına Hazır" : "Kısmi / İnceleme"}
                            </span>
                          </div>
                          <div style={{ fontSize: 11, color: "var(--text-secondary)", marginTop: 3 }}>
                            Çıktı: <code>{r.output_path ?? "-"}</code>
                          </div>
                          {r.archive_sha256 && (
                            <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                              SHA-256: <code>{r.archive_sha256.slice(0, 24)}…</code> ·{" "}
                              {formatDateTime(r.created_unix_ms)}
                            </div>
                          )}
                        </div>
                      ))
                    )}
                  </div>
                )}
              </div>
            </>
          )}
        </div>

        {/* Right: Config + Statistics & Model Reuse */}
        <div style={{ display: "flex", flexDirection: "column", gap: 10, overflowY: "auto" }}>
          {selectedBatch && (
            <>
              <div className="panel" style={{ padding: 10, fontSize: 12 }}>
                <div style={{ fontWeight: 700, marginBottom: 6 }}>İstatistikler & Model Tekrar Kullanımı</div>
                <div style={{ display: "grid", gridTemplateColumns: "1fr auto", gap: "4px 8px" }}>
                  <span style={{ color: "var(--text-muted)" }}>Toplam Süre</span>
                  <span>{formatDurationMs(selectedBatch.statistics.total_wall_ms)}</span>
                  <span style={{ color: "var(--text-muted)" }}>Ortalama Sayfa</span>
                  <span>
                    {selectedBatch.statistics.average_page_ms != null
                      ? formatDurationMs(selectedBatch.statistics.average_page_ms)
                      : "—"}
                  </span>
                  <span style={{ color: "var(--text-muted)" }}>Hız (sayfa/dk)</span>
                  <span>
                    {selectedBatch.statistics.pages_per_minute != null
                      ? selectedBatch.statistics.pages_per_minute.toFixed(2)
                      : "—"}
                  </span>
                  <span style={{ color: "var(--text-muted)" }}>Model Yükleme Sayısı</span>
                  <span>{selectedBatch.statistics.model_load_count}</span>
                  <span style={{ color: "var(--text-muted)" }}>Önbellek İsabeti</span>
                  <span>{selectedBatch.statistics.stage_cache_hits}</span>
                  <span style={{ color: "var(--text-muted)" }}>Çıktı Boyutu</span>
                  <span>{formatBytes(selectedBatch.statistics.output_bytes)}</span>
                  <span style={{ color: "var(--text-muted)" }}>Hafıza Anlık Görüntüsü</span>
                  <span>{selectedBatch.batch.memory_snapshot_ref ? "Donduruldu" : "Bağımsız"}</span>
                </div>
              </div>

              <BatchConfigPanel
                batchId={selectedBatch.batch.batch_id}
                config={selectedBatch.batch.config}
                disabled={isRunning}
                onSave={saveBatchConfig}
              />
            </>
          )}
        </div>
      </div>

      {/* Bottom: Live Resource Telemetry + Bounded Batch Events */}
      <div
        className="panel"
        style={{
          padding: "7px 12px",
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          gap: 12,
          fontSize: 11.5,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", gap: 14, flexWrap: "wrap" }}>
          <span>
            <strong>Worker:</strong> {worker?.state ?? "—"} (yeniden başlatma:{" "}
            {worker?.restart_count ?? 0})
          </span>
          <span>
            <strong>Cihaz:</strong> {telemetry?.actual_device ?? telemetry?.requested_device ?? "—"}
          </span>
          <span>
            <strong>VRAM:</strong>{" "}
            {telemetry?.telemetry.gpus[0]?.free_vram_bytes != null
              ? `${formatBytes(telemetry.telemetry.gpus[0].free_vram_bytes)} boş`
              : "Bilinmiyor"}
          </span>
          <span>
            <strong>RAM:</strong>{" "}
            {telemetry?.telemetry.available_ram_bytes != null
              ? `${formatBytes(telemetry.telemetry.available_ram_bytes)} boş`
              : "—"}
          </span>
          <span>
            <strong>Yüklü Modeller:</strong> {telemetry?.model_lifecycle.resident_count ?? 0} (tekrar:{" "}
            {telemetry?.model_lifecycle.total_reuses ?? 0})
          </span>
          <span>
            <strong>OOM Kurtarma:</strong> {telemetry?.oom_recovery_count ?? 0}
          </span>
        </div>
        <div
          style={{
            color: "var(--text-muted)",
            maxWidth: 420,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {(() => {
            const last = liveEvents[liveEvents.length - 1];
            return last ? `Son olay: ${last.message}` : "Kuyruk olayı bekleniyor";
          })()}
        </div>
      </div>

      <ImportWizardModal />
      <ExportModal />
    </div>
  );
}
