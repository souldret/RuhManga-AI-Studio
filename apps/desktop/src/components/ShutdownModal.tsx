import { AlertTriangle } from "lucide-react";
import { tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";

export function ShutdownModal() {
  const open = useDesktopStore((s) => s.shutdownPromptOpen);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const setOpen = useDesktopStore((s) => s.setShutdownPromptOpen);

  if (!open) return null;

  const handleSafeShutdown = async () => {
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
          Şu anda çalışan bir çeviri işlemi var ({activeJobId ?? "aktif işlem"}). Uygulamayı
          kapatırsanız işlem güvenli şekilde iptal edilecek ve tüm yapay zekâ worker süreçleri
          temizlenerek sonlandırılacaktır. Tamamlanan kontrol noktaları korunur.
        </p>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <button type="button" className="btn" onClick={() => setOpen(false)}>
            Çalışmaya Devam Et
          </button>
          <button type="button" className="btn btn-danger" onClick={handleSafeShutdown}>
            İşlemi Durdur ve Güvenli Kapat
          </button>
        </div>
      </div>
    </div>
  );
}
