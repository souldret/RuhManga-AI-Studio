import { useEffect, useState } from "react";
import { Download, RefreshCw, ShieldAlert } from "lucide-react";
import { normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type { DesktopDiagnosticsBundle, ScreenId } from "../types/backend";

export function DiagnosticsPage() {
  const setScreen = useDesktopStore((s) => s.setScreen);
  const pushToast = useDesktopStore((s) => s.pushToast);
  const appInfo = useDesktopStore((s) => s.appInfo);

  const [bundle, setBundle] = useState<DesktopDiagnosticsBundle | null>(null);
  const [loading, setLoading] = useState(false);

  const loadDiagnostics = async () => {
    setLoading(true);
    try {
      const data = await tauriApi.getDiagnostics();
      setBundle(data);
    } catch (err) {
      pushToast("err", "Tanılama Yüklenemedi", normalizeError(err).message);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadDiagnostics();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleExport = async () => {
    const dest = await tauriApi.saveDiagnosticsDialog();
    if (!dest) return;
    try {
      await tauriApi.exportDiagnosticsReport(dest);
      pushToast("ok", "Tanılama Raporu Kaydedildi", "Gizli anahtarlar temizlenerek dışa aktarıldı.");
    } catch (err) {
      pushToast("err", "Rapor Kaydedilemedi", normalizeError(err).message);
    }
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Sorun Giderme ve Tanılama</h1>
          <p className="page-desc">
            Uygulama, ONNX Runtime, yalıtılmış vision worker, llama.cpp, modeller, Türkçe fontlar ve
            kurtarılabilir işlemlerin canlı doğrulaması.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" disabled={loading} onClick={loadDiagnostics}>
            <RefreshCw size={14} /> {loading ? "Denetleniyor..." : "Yeniden Denetle"}
          </button>
          <button type="button" className="btn btn-primary" onClick={handleExport}>
            <Download size={14} /> Raporu Dışa Aktar (JSON)
          </button>
        </div>
      </div>

      {bundle && (
        <>
          <div className="grid-3">
            <div className="card">
              <div className="stat-label">Ana Süreç ONNX Yalıtımı</div>
              <div className="stat-value" style={{ fontSize: 16 }}>
                {bundle.runtime.onnx_loaded_in_main_process
                  ? "Uyarı: Ana Süreçte Yüklü"
                  : "Doğrulandı (Yalıtılmış)"}
              </div>
              <div className="stat-sub">
                Vision çökmesi masaüstü penceresini etkilemez.
              </div>
            </div>
            <div className="card">
              <div className="stat-label">CUDA / cuDNN 9 Durumu</div>
              <div className="stat-value" style={{ fontSize: 16 }}>
                {bundle.runtime.cuda_cudnn9_detected
                  ? "CUDA + cuDNN 9 Hazır"
                  : bundle.runtime.cuda_driver_detected
                    ? "Sürücü Var / cuDNN 9 Eksik"
                    : "Yalnızca CPU"}
              </div>
              <div className="stat-sub">
                Çeviri LLM cihazı: {bundle.runtime.recommended_translation_device}
              </div>
            </div>
            <div className="card">
              <div className="stat-label">Kurtarılabilir İşlemler</div>
              <div className="stat-value">{bundle.interrupted_jobs}</div>
              <div className="stat-sub">Toplam kayıtlı işlem: {bundle.total_jobs}</div>
            </div>
          </div>

          <div className="card">
            <h2 className="card-title">
              <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <ShieldAlert size={15} color="var(--accent)" /> Sistem Denetim Listesi
              </span>
            </h2>
            <table className="table">
              <thead>
                <tr>
                  <th>Kategori</th>
                  <th>Kontrol</th>
                  <th>Durum</th>
                  <th>Ayrıntı</th>
                  <th style={{ textAlign: "right" }}>Çözüm</th>
                </tr>
              </thead>
              <tbody>
                {bundle.checks.map((c) => (
                  <tr key={c.id}>
                    <td style={{ color: "var(--text-secondary)" }}>{c.category}</td>
                    <td style={{ fontWeight: 500 }}>{c.title}</td>
                    <td>
                      <span
                        className={
                          c.status === "ok"
                            ? "badge badge-ok"
                            : c.status === "warning"
                              ? "badge badge-warn"
                              : "badge badge-err"
                        }
                      >
                        {c.status === "ok" ? "Sağlıklı" : c.status === "warning" ? "Uyarı" : "Hata"}
                      </span>
                    </td>
                    <td style={{ fontSize: 12, color: "var(--text-secondary)" }}>{c.detail}</td>
                    <td style={{ textAlign: "right" }}>
                      {c.action_label && c.action_target && (
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => setScreen(c.action_target as ScreenId)}
                        >
                          {c.action_label}
                        </button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          <div className="card">
            <h2 className="card-title">Hakkında — {appInfo?.name ?? "RuhManga AI Studio"}</h2>
            <div className="grid-3" style={{ fontSize: 12.5 }}>
              <div>
                <div className="stat-label">Sürüm ve Kanal</div>
                <div style={{ fontWeight: 600 }}>
                  v{appInfo?.version ?? "1.0.0-rc.1"} ({appInfo?.release_channel ?? "release_candidate"})
                </div>
                <div style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                  Derleme revizyonu: {appInfo?.git_commit ?? "yerel"}
                </div>
              </div>
              <div>
                <div className="stat-label">Altyapı Sürümleri</div>
                <div style={{ fontWeight: 600 }}>
                  SQLite Şema v{appInfo?.database_schema_version ?? 7} · Worker Protokolü v
                  {appInfo?.worker_protocol_version ?? 1}
                </div>
                <div style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                  Hedef: {appInfo?.os ?? "windows"} / {appInfo?.arch ?? "x86_64"} ·{" "}
                  {appInfo?.portable_mode ? "Taşınabilir (Portable)" : "Kurulu (Standard)"}
                </div>
              </div>
              <div>
                <div className="stat-label">Çalışma Modu ve Web Sitesi</div>
                <div style={{ fontWeight: 600 }}>
                  {appInfo?.operation_mode ?? "Yerel / Çevrimdışı"}
                </div>
                <div style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                  Web sitesi: {appInfo?.website ?? "https://ruhmanga.net"}
                </div>
              </div>
            </div>
          </div>
        </>
      )}
    </div>
  );
}
