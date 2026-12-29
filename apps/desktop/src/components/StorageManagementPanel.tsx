import { useCallback, useEffect, useState } from "react";
import { AlertTriangle, HardDrive, RefreshCw, Trash2 } from "lucide-react";
import { normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type { DesktopStorageReport } from "../types/backend";
import { formatBytes } from "../utils/format";

export function StorageManagementPanel() {
  const pushToast = useDesktopStore((s) => s.pushToast);
  const [report, setReport] = useState<DesktopStorageReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [confirmClearStageCache, setConfirmClearStageCache] = useState(false);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const data = await tauriApi.getStorageReport();
      setReport(data);
    } catch (err) {
      pushToast("err", "Depolama Raporu Alınamadı", normalizeError(err).message);
    } finally {
      setLoading(false);
    }
  }, [pushToast]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleClearPreviewCache = async () => {
    setBusyAction("preview");
    try {
      const result = await tauriApi.clearUnreferencedPreviewCache();
      pushToast(
        "ok",
        "Önizleme Önbelleği Temizlendi",
        `${result.removed_files} dosya silindi, ${formatBytes(result.freed_bytes)} alan kazanıldı.`
      );
      await refresh();
    } catch (err) {
      pushToast("err", "Temizlik Hatası", normalizeError(err).message);
    } finally {
      setBusyAction(null);
    }
  };

  const handleClearStageCache = async () => {
    setBusyAction("stage");
    try {
      const result = await tauriApi.clearPipelineStageCache();
      pushToast(
        "ok",
        "Aşama Önbelleği Temizlendi",
        `${result.removed_entries} önbellek kaydı silindi, ${formatBytes(result.freed_bytes)} alan kazanıldı.`
      );
      setConfirmClearStageCache(false);
      await refresh();
    } catch (err) {
      pushToast("err", "Temizlik Hatası", normalizeError(err).message);
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <h2 className="card-title" style={{ marginBottom: 0, display: "flex", alignItems: "center", gap: 6 }}>
          <HardDrive size={15} /> Depolama Yönetimi
        </h2>
        <button type="button" className="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
          <RefreshCw size={12} /> {loading ? "Ölçülüyor..." : "Yenile"}
        </button>
      </div>

      {report?.low_disk_warning && (
        <div className="alert alert-warn">
          <strong style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <AlertTriangle size={13} /> Düşük Disk Alanı Uyarısı
          </strong>
          <span style={{ fontSize: 11.5 }}>
            Boş disk alanı {formatBytes(report.free_disk_bytes)} — önerilen en az boş alan{" "}
            {formatBytes(report.min_free_disk_reserve_bytes)}. Yeni ağır işlemlerden önce yeniden
            üretilebilir önbellekleri temizleyin.
          </span>
        </div>
      )}

      {report && (
        <>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))",
              gap: 8,
              fontSize: 12,
            }}
          >
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Modeller</span>
              <strong>{formatBytes(report.models_bytes)}</strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">İşler ve Çıktılar</span>
              <strong>{formatBytes(report.jobs_bytes)}</strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Aşama Önbelleği</span>
              <strong>{formatBytes(report.pipeline_cache_bytes)}</strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Önizleme Önbelleği</span>
              <strong>
                {formatBytes(report.previews_bytes)} ({report.previews_file_count} dosya)
              </strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Veritabanı</span>
              <strong>{formatBytes(report.database_bytes)}</strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Boş Disk Alanı</span>
              <strong>{formatBytes(report.free_disk_bytes)}</strong>
            </div>
          </div>

          <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.5 }}>
            <strong>Korunan veriler:</strong> orijinal kaynak görseller, işler, çevrilmiş
            çıktılar, modeller, veritabanı ve yedekleri hiçbir temizleme işlemiyle silinmez.
            <br />
            <strong>Yeniden üretilebilir önbellekler:</strong> önizleme PNG (üst sınır{" "}
            {report.preview_cache_max_files} dosya / {formatBytes(report.preview_cache_max_bytes)}) ve
            aşama önbelleği (üst sınır {formatBytes(report.pipeline_cache_max_bytes)}).
          </div>

          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
            <button
              type="button"
              className="btn btn-sm"
              disabled={busyAction !== null || report.unreferenced_preview_files === 0}
              onClick={() => void handleClearPreviewCache()}
            >
              <Trash2 size={12} /> Oturum Dışı Önizlemeleri Temizle (
              {report.unreferenced_preview_files} dosya · {formatBytes(report.unreferenced_preview_bytes)})
            </button>

            {!confirmClearStageCache ? (
              <button
                type="button"
                className="btn btn-sm"
                disabled={busyAction !== null || report.pipeline_cache_bytes === 0}
                onClick={() => setConfirmClearStageCache(true)}
              >
                <Trash2 size={12} /> Aşama Önbelleğini Temizle ({formatBytes(report.pipeline_cache_bytes)})
              </button>
            ) : (
              <span style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 12 }}>
                Yalnızca yeniden üretilebilir aşama önbelleği silinecek. Emin misiniz?
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  disabled={busyAction !== null}
                  onClick={() => void handleClearStageCache()}
                >
                  {busyAction === "stage" ? "Temizleniyor..." : "Onayla ve Temizle"}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={busyAction !== null}
                  onClick={() => setConfirmClearStageCache(false)}
                >
                  Vazgeç
                </button>
              </span>
            )}
          </div>
        </>
      )}
    </div>
  );
}
