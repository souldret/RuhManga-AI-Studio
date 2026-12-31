import { useCallback, useEffect, useMemo, useState } from "react";
import {
  CheckSquare,
  Download,
  Eraser,
  FolderOpen,
  PenTool,
  Play,
  RefreshCw,
  RotateCcw,
  Search,
  Square,
  Trash2,
} from "lucide-react";
import { useEditorStore } from "../features/editor/stores/useEditorStore";
import { isTauriRuntime, normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type {
  BulkJobDeleteMode,
  BulkJobDeletePlan,
  JobStorageSummary,
} from "../types/backend";
import {
  fileBasename,
  formatBytes,
  formatDateTime,
  jobStatusBadgeClass,
  jobStatusLabel,
} from "../utils/format";

export function HistoryPage() {
  const jobs = useDesktopStore((s) => s.jobs);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const refreshJobs = useDesktopStore((s) => s.refreshJobs);
  const openJobInStudio = useDesktopStore((s) => s.openJobInStudio);
  const resumeJob = useDesktopStore((s) => s.resumeJob);
  const retryJob = useDesktopStore((s) => s.retryJob);
  const deleteJob = useDesktopStore((s) => s.deleteJob);
  const exportJobOutput = useDesktopStore((s) => s.exportJobOutput);
  const pushToast = useDesktopStore((s) => s.pushToast);

  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<string>("all");
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [lastClickedId, setLastClickedId] = useState<string | null>(null);
  const [storageByJob, setStorageByJob] = useState<Record<string, JobStorageSummary>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const [bulkModalPlan, setBulkModalPlan] = useState<BulkJobDeletePlan | null>(null);
  const [bulkBusy, setBulkBusy] = useState(false);

  const filtered = useMemo(() => {
    return jobs.filter((j) => {
      if (statusFilter === "older_completed") {
        const sevenDaysMs = 7 * 24 * 60 * 60 * 1000;
        const isCompleted = j.status === "completed" || j.status === "completed_with_review";
        if (!isCompleted || Date.now() - j.updated_unix_ms < sevenDaysMs) return false;
      } else if (statusFilter !== "all" && j.status !== statusFilter) {
        return false;
      }
      if (!query.trim()) return true;
      const q = query.trim().toLowerCase();
      return (
        j.job_id.toLowerCase().includes(q) ||
        j.source_input_path.toLowerCase().includes(q)
      );
    });
  }, [jobs, query, statusFilter]);

  // Keep selection valid as jobs refresh
  useEffect(() => {
    const valid = new Set(jobs.map((j) => j.job_id));
    setSelectedIds((prev) => prev.filter((id) => valid.has(id)));
  }, [jobs]);

  // Load lightweight storage metadata without touching full-res images
  useEffect(() => {
    if (!isTauriRuntime() || jobs.length === 0) return;
    let cancelled = false;
    const ids = jobs.map((j) => j.job_id);
    void tauriApi
      .getJobsStorageSummary(ids)
      .then((rows) => {
        if (cancelled) return;
        const map: Record<string, JobStorageSummary> = {};
        for (const r of rows) map[r.job_id] = r;
        setStorageByJob(map);
      })
      .catch(() => {
        // Non-fatal
      });
    return () => {
      cancelled = true;
    };
  }, [jobs]);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);

  const selectedEstimatedBytes = useMemo(() => {
    return selectedIds.reduce((sum, id) => sum + (storageByJob[id]?.workspace_bytes ?? 0), 0);
  }, [selectedIds, storageByJob]);

  const toggleSelect = useCallback(
    (jobId: string, event?: { shiftKey?: boolean; ctrlKey?: boolean; metaKey?: boolean }) => {
      if (event?.shiftKey && lastClickedId) {
        const list = filtered.map((j) => j.job_id);
        const start = list.indexOf(lastClickedId);
        const end = list.indexOf(jobId);
        if (start >= 0 && end >= 0) {
          const [lo, hi] = start < end ? [start, end] : [end, start];
          const range = list.slice(lo, hi + 1);
          setSelectedIds((prev) => Array.from(new Set([...prev, ...range])));
          setLastClickedId(jobId);
          return;
        }
      }
      setSelectedIds((prev) =>
        prev.includes(jobId) ? prev.filter((x) => x !== jobId) : [...prev, jobId]
      );
      setLastClickedId(jobId);
    },
    [filtered, lastClickedId]
  );

  const selectAllFiltered = () => {
    setSelectedIds(filtered.map((j) => j.job_id));
  };

  const selectFailed = () => {
    setSelectedIds(
      jobs
        .filter((j) => j.status === "failed" || j.status === "cancelled" || j.status === "interrupted")
        .map((j) => j.job_id)
    );
  };

  const clearSelection = () => {
    setSelectedIds([]);
    setLastClickedId(null);
  };

  const openBulkDeletePlan = async (mode: BulkJobDeleteMode) => {
    if (selectedIds.length === 0) return;
    setBulkBusy(true);
    try {
      const plan = await tauriApi.planBulkJobDelete(selectedIds, mode);
      setBulkModalPlan(plan);
    } catch (err) {
      pushToast("err", "Silme Planı Hazırlanamadı", normalizeError(err).message);
    } finally {
      setBulkBusy(false);
    }
  };

  const confirmBulkDelete = async () => {
    if (!bulkModalPlan) return;
    setBulkBusy(true);
    try {
      const report = await tauriApi.executeBulkJobDelete(selectedIds, bulkModalPlan.mode);
      setBulkModalPlan(null);
      setSelectedIds([]);
      await refreshJobs();
      const label =
        report.mode === "clear_cache_only"
          ? "Önbellek Temizlendi"
          : "Seçili İşlemler Silindi";
      pushToast(
        report.failed_count > 0 ? "warn" : "ok",
        label,
        `${report.deleted_count} işlem işlendi, ${report.skipped_count} atlandı, ${report.failed_count} hata. Boşaltılan alan: ${formatBytes(report.actual_freed_bytes)} (tahmini: ${formatBytes(report.estimated_reclaimable_bytes)}).`
      );
    } catch (err) {
      pushToast("err", "Toplu Silme Başarısız", normalizeError(err).message);
    } finally {
      setBulkBusy(false);
    }
  };

  const handleExport = async (jobId: string, sourcePath: string) => {
    const base = fileBasename(sourcePath).replace(/\.[^.]+$/, "");
    const dest = await tauriApi.saveImageDialog(`${base}_tr.png`);
    if (dest) await exportJobOutput(jobId, dest);
  };

  const allFilteredSelected =
    filtered.length > 0 && filtered.every((j) => selectedSet.has(j.job_id));

  return (
    <div className="page-scroll" data-testid="history-page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">İşlem Geçmişi</h1>
          <p className="page-desc">
            Diskte kayıtlı tüm çeviri işlemleri ve kontrol noktaları. Toplu silme yalnızca yerel
            çalışma dosyalarını kaldırır; orijinal manga görselleri, dışa aktarılan dosyalar, seri
            hafızası ve modeller asla silinmez.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" onClick={refreshJobs}>
            <RefreshCw size={14} /> Yenile
          </button>
        </div>
      </div>

      <div className="card" style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
        <div style={{ position: "relative", flex: 1, minWidth: 220 }}>
          <Search
            size={14}
            style={{ position: "absolute", left: 10, top: 9, color: "var(--text-muted)" }}
          />
          <input
            className="input"
            style={{ paddingLeft: 30 }}
            placeholder="İşlem kimliği veya dosya adı ile ara..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <select
          className="select"
          style={{ width: 210 }}
          value={statusFilter}
          onChange={(e) => setStatusFilter(e.target.value)}
          aria-label="Durum filtresi"
        >
          <option value="all">Tüm Durumlar ({jobs.length})</option>
          <option value="completed">Tamamlandı</option>
          <option value="completed_with_review">İnceleme Önerilir</option>
          <option value="older_completed">7 Günden Eski Tamamlananlar</option>
          <option value="paused">Duraklatıldı</option>
          <option value="interrupted">Kesintiye Uğradı</option>
          <option value="failed">Başarısız</option>
          <option value="cancelled">İptal Edildi</option>
        </select>
        <button type="button" className="btn btn-sm" onClick={selectAllFiltered}>
          Filtrelenenleri Seç ({filtered.length})
        </button>
        <button type="button" className="btn btn-sm" onClick={selectFailed}>
          Başarısızları Seç
        </button>
        {selectedIds.length > 0 && (
          <button type="button" className="btn btn-sm btn-ghost" onClick={clearSelection}>
            Seçimi Kaldır
          </button>
        )}
      </div>

      {selectedIds.length > 0 && (
        <div
          className="card"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
            borderColor: "rgba(148, 102, 232, 0.45)",
            background: "rgba(148, 102, 232, 0.08)",
          }}
        >
          <div style={{ fontSize: 12.5 }}>
            <strong>{selectedIds.length} işlem seçildi</strong>
            <span style={{ color: "var(--text-secondary)", marginLeft: 10 }}>
              Tahmini boşaltılabilir alan: <strong>{formatBytes(selectedEstimatedBytes)}</strong>
            </span>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="btn btn-sm"
              disabled={bulkBusy}
              onClick={() => void openBulkDeletePlan("clear_cache_only")}
            >
              <Eraser size={13} /> İşlem Önbelleğini Temizle
            </button>
            <button
              type="button"
              className="btn btn-sm btn-danger"
              disabled={bulkBusy}
              onClick={() => void openBulkDeletePlan("delete_workspace")}
            >
              <Trash2 size={13} /> Seçilenleri Sil ({selectedIds.length})
            </button>
          </div>
        </div>
      )}

      <div className="card" style={{ padding: 0 }}>
        {filtered.length === 0 ? (
          <div style={{ padding: 32, textAlign: "center", color: "var(--text-muted)" }}>
            Eşleşen işlem bulunamadı.
          </div>
        ) : (
          <div className="table-scroll-x">
            <table className="table">
              <thead>
                <tr>
                  <th style={{ width: 34 }}>
                    <button
                      type="button"
                      className="btn btn-sm btn-ghost"
                      style={{ padding: 2, height: 22 }}
                      onClick={allFilteredSelected ? clearSelection : selectAllFiltered}
                      aria-label={allFilteredSelected ? "Seçimi kaldır" : "Filtrelenenleri seç"}
                    >
                      {allFilteredSelected ? <CheckSquare size={15} /> : <Square size={15} />}
                    </button>
                  </th>
                  <th>İşlem / Kaynak Görsel</th>
                  <th>Boyut / Depolama</th>
                  <th>Durum</th>
                  <th>Güncelleme</th>
                  <th style={{ textAlign: "right" }}>Eylemler</th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((j) => {
                  const isRunning = activeJobId === j.job_id;
                  const isSelected = selectedSet.has(j.job_id);
                  const storage = storageByJob[j.job_id];
                  const resumable = [
                    "paused",
                    "interrupted",
                    "partially_completed",
                    "failed",
                    "cancelled",
                  ].includes(j.status);
                  const exportable =
                    j.status === "completed" || j.status === "completed_with_review";
                  return (
                    <tr
                      key={j.job_id}
                      style={isSelected ? { background: "rgba(148, 102, 232, 0.08)" } : undefined}
                      onClick={(e) => {
                        if ((e.target as HTMLElement).closest("button")) return;
                        toggleSelect(j.job_id, e);
                      }}
                    >
                      <td>
                        <input
                          type="checkbox"
                          checked={isSelected}
                          aria-label={`${fileBasename(j.source_input_path)} seç`}
                          onChange={() => toggleSelect(j.job_id)}
                        />
                      </td>
                      <td>
                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                          <span style={{ fontWeight: 500 }}>{fileBasename(j.source_input_path)}</span>
                          {storage?.has_editor_document && (
                            <span className="badge badge-info">Editör Kaydı</span>
                          )}
                        </div>
                        <div className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                          {j.job_id}
                        </div>
                      </td>
                      <td className="mono">
                        <div>
                          {j.image_width}×{j.image_height}
                        </div>
                        {storage && (
                          <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                            {formatBytes(storage.workspace_bytes)}
                          </div>
                        )}
                      </td>
                      <td>
                        <span className={jobStatusBadgeClass(j.status)}>
                          {jobStatusLabel(j.status)}
                        </span>
                      </td>
                      <td style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                        {formatDateTime(j.updated_unix_ms)}
                      </td>
                      <td>
                        <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => openJobInStudio(j.job_id)}
                          >
                            Aç
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => void useEditorStore.getState().openJobInEditor(j.job_id)}
                            title="Görsel Editörde Aç"
                          >
                            <PenTool size={12} /> Editör
                          </button>
                          {resumable && !activeJobId && (
                            <button
                              type="button"
                              className="btn btn-sm btn-primary"
                              onClick={() => resumeJob(j.job_id)}
                            >
                              <Play size={12} /> Devam Et
                            </button>
                          )}
                          {j.status === "failed" && !activeJobId && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => retryJob(j.job_id)}
                            >
                              <RotateCcw size={12} /> Yeniden
                            </button>
                          )}
                          {exportable && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => handleExport(j.job_id, j.source_input_path)}
                              title="Dışa Aktar"
                            >
                              <Download size={12} />
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => tauriApi.revealJobOutput(j.job_id)}
                            title="Klasörde Göster"
                          >
                            <FolderOpen size={12} />
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm btn-danger"
                            disabled={isRunning}
                            onClick={() => setConfirmDeleteId(j.job_id)}
                            title="İşlem Çıktılarını Sil"
                          >
                            <Trash2 size={12} />
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {bulkModalPlan && (
        <div className="modal-backdrop" role="dialog" aria-modal="true">
          <div className="modal-card">
            <h3 style={{ margin: "0 0 8px", fontSize: 15 }}>
              {bulkModalPlan.mode === "clear_cache_only"
                ? "Seçili İşlem Önbelleklerini Temizle"
                : "Seçili İşlemleri ve Çalışma Dosyalarını Sil"}
            </h3>
            <p style={{ margin: "0 0 12px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              <strong>{bulkModalPlan.eligible_count}</strong> işlem için işlem uygulanacak.
              Tahmini boşaltılabilir alan:{" "}
              <strong>{formatBytes(bulkModalPlan.estimated_reclaimable_bytes)}</strong>.
            </p>
            {bulkModalPlan.skipped_active_count > 0 && (
              <div className="alert alert-warn" style={{ marginBottom: 10 }}>
                {bulkModalPlan.skipped_active_count} aktif çalışan işlem otomatik olarak korunup
                atlanacak.
              </div>
            )}
            {bulkModalPlan.affected_editor_docs_count > 0 && (
              <div className="alert alert-warn" style={{ marginBottom: 10 }}>
                Seçili kayıtların {bulkModalPlan.affected_editor_docs_count} tanesinde manuel editör
                düzenlemesi bulunuyor. Yalnızca önbellek temizlemek isterseniz "İşlem Önbelleğini
                Temizle" seçeneğini kullanın.
              </div>
            )}
            <p style={{ margin: "0 0 14px", color: "var(--text-muted)", fontSize: 11.5 }}>
              Korunanlar: Orijinal manga dosyaları, dışa aktarılan görseller, yayın ZIP paketleri,
              onaylanmış seri hafızası ve AI modelleri.
            </p>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button
                type="button"
                className="btn"
                disabled={bulkBusy}
                onClick={() => setBulkModalPlan(null)}
              >
                Vazgeç
              </button>
              <button
                type="button"
                className={
                  bulkModalPlan.mode === "clear_cache_only" ? "btn btn-primary" : "btn btn-danger"
                }
                disabled={bulkBusy || bulkModalPlan.eligible_count === 0}
                onClick={() => void confirmBulkDelete()}
              >
                {bulkBusy ? "Uygulanıyor..." : "Onayla ve Uygula"}
              </button>
            </div>
          </div>
        </div>
      )}

      {confirmDeleteId && (
        <div className="modal-backdrop" role="dialog" aria-modal="true">
          <div className="modal-card">
            <h3 style={{ margin: "0 0 8px", fontSize: 15 }}>İşlem Kaydını Sil</h3>
            <p style={{ margin: "0 0 14px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              <strong>{confirmDeleteId}</strong> işlemine ait kontrol noktaları ve ara çıktılar
              silinecek. Orijinal kaynak görsel dosyasına dokunulmayacaktır.
            </p>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button type="button" className="btn" onClick={() => setConfirmDeleteId(null)}>
                Vazgeç
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={async () => {
                  const id = confirmDeleteId;
                  setConfirmDeleteId(null);
                  await deleteJob(id);
                }}
              >
                Silmeyi Onayla
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
