import { AlertTriangle } from "lucide-react";
import { useBatchStore } from "../features/batch/stores/useBatchStore";
import { tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";

export function ShutdownModal() {
  const open = useDesktopStore((s) => s.shutdownPromptOpen);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const runningBatchId = useBatchStore((s) => s.runningBatchId);
  const setOpen = useDesktopStore((s) => s.setShutdownPromptOpen);

  if (!open) return null;

  const handlePauseAndShutdown = async () => {
    setOpen(false);
    await tauriApi.pauseAndShutdownApplication();
  };

  const handleCancelAndShutdown = async () => {
    setOpen(false);
    await tauriApi.shutdownApplication();
  };

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="shutdown-title">
      <div className="modal-card">
        <div style={{ display: "flex", alignItems: "center", gap: 10, marginBottom: 10 }}>
          <AlertTriangle size={20} color="var(--warn)" />
          <h3 id="shutdown-title" style={{ margin: 0, fontSize: 15 }}>
            Aktif Çeviri İşlemi Devam Ediyor
          </h3>
        </div>
        <p style={{ margin: "0 0 14px", color: "var(--text-secondary)", fontSize: 12.5 }}>
          Şu anda çalışan bir işlem var ({runningBatchId ?? activeJobId ?? "aktif işlem"}).
          Kuyruğu duraklatarak kapatırsanız tüm SQLite kuyruk durumu ve tamamlanmış sayfa kontrol
          noktaları korunur ve uygulama yeniden açıldığında kaldığı yerden devam ettirilebilir.
        </p>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, flexWrap: "wrap" }}>
          <button type="button" className="btn" onClick={() => setOpen(false)}>
            Uygulamaya Dön
          </button>
          <button type="button" className="btn btn-primary" onClick={handlePauseAndShutdown}>
            Kuyruğu Duraklat ve Kapat
          </button>
          <button type="button" className="btn btn-danger" onClick={handleCancelAndShutdown}>
            İşlemleri İptal Et ve Kapat
          </button>
        </div>
      </div>
    </div>
  );
}
