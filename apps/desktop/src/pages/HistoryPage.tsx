import { useMemo, useState } from "react";
import { Download, FolderOpen, PenTool, Play, RefreshCw, RotateCcw, Search, Trash2 } from "lucide-react";
import { useEditorStore } from "../features/editor/stores/useEditorStore";
import { tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import {
  fileBasename,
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

  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<string>("all");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const filtered = useMemo(() => {
    return jobs.filter((j) => {
      if (statusFilter !== "all" && j.status !== statusFilter) return false;
      if (!query.trim()) return true;
      const q = query.trim().toLowerCase();
      return (
        j.job_id.toLowerCase().includes(q) ||
        j.source_input_path.toLowerCase().includes(q)
      );
    });
  }, [jobs, query, statusFilter]);

  const handleExport = async (jobId: string, sourcePath: string) => {
    const base = fileBasename(sourcePath).replace(/\.[^.]+$/, "");
    const dest = await tauriApi.saveImageDialog(`${base}_tr.png`);
    if (dest) await exportJobOutput(jobId, dest);
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">İşlem Geçmişi</h1>
          <p className="page-desc">
            Diskte kayıtlı tüm çeviri işlemleri, kontrol noktaları ve kurtarılabilir görevler.
            İşlem silmek orijinal görseli asla silmez.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" onClick={refreshJobs}>
            <RefreshCw size={14} /> Yenile
          </button>
        </div>
      </div>

      <div className="card" style={{ display: "flex", gap: 10, alignItems: "center" }}>
        <div style={{ position: "relative", flex: 1 }}>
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
          <option value="all">Tüm Durumlar</option>
          <option value="completed">Tamamlandı</option>
          <option value="completed_with_review">İnceleme Önerilir</option>
          <option value="paused">Duraklatıldı</option>
          <option value="interrupted">Kesintiye Uğradı</option>
          <option value="failed">Başarısız</option>
          <option value="cancelled">İptal Edildi</option>
        </select>
      </div>

      <div className="card" style={{ padding: 0, overflow: "hidden" }}>
        {filtered.length === 0 ? (
          <div style={{ padding: 32, textAlign: "center", color: "var(--text-muted)" }}>
            Eşleşen işlem bulunamadı.
          </div>
        ) : (
          <table className="table">
            <thead>
              <tr>
                <th>İşlem / Kaynak Görsel</th>
                <th>Boyut</th>
                <th>Durum</th>
                <th>Güncelleme</th>
                <th style={{ textAlign: "right" }}>Eylemler</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((j) => {
                const isRunning = activeJobId === j.job_id;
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
                  <tr key={j.job_id}>
                    <td>
                      <div style={{ fontWeight: 500 }}>{fileBasename(j.source_input_path)}</div>
                      <div className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                        {j.job_id}
                      </div>
                    </td>
                    <td className="mono">
                      {j.image_width}×{j.image_height}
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
        )}
      </div>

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
