import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Cpu,
  FolderOpen,
  History,
  ImagePlus,
  Layers,
  ShieldCheck,
} from "lucide-react";
import { tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import {
  fileBasename,
  formatBytes,
  formatDateTime,
  jobStatusBadgeClass,
  jobStatusLabel,
} from "../utils/format";

export function OverviewPage() {
  const startup = useDesktopStore((s) => s.startup);
  const runtime = useDesktopStore((s) => s.runtime);
  const telemetry = useDesktopStore((s) => s.telemetry);
  const jobs = useDesktopStore((s) => s.jobs);
  const modelStorage = useDesktopStore((s) => s.modelStorage);
  const setScreen = useDesktopStore((s) => s.setScreen);
  const importImagePaths = useDesktopStore((s) => s.importImagePaths);
  const openJobInStudio = useDesktopStore((s) => s.openJobInStudio);

  const handleImport = async () => {
    const paths = await tauriApi.openImageDialog();
    if (paths.length) await importImagePaths(paths);
  };

  const gpu0 = telemetry?.telemetry.gpus[0];
  const recentJobs = jobs.slice(0, 5);

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Genel Bakış</h1>
          <p className="page-desc">
            RuhManga AI Studio yerel çeviri motoru, donanım hazırlığı ve son işlemleriniz.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" onClick={() => setScreen("models")}>
            <Layers size={15} /> Model Merkezi
          </button>
          <button type="button" className="btn btn-primary" onClick={handleImport}>
            <ImagePlus size={15} /> Yeni Görsel Çevir
          </button>
        </div>
      </div>

      {startup && !startup.ready_for_offline_translation && (
        <div className="alert alert-warn">
          <strong>Çevrimdışı çeviri için eksik bileşenler tespit edildi.</strong>
          <span>
            Model Merkezi veya Sorun Giderme ekranından eksik modelleri ya da çalışma zamanı
            bileşenlerini tamamlayabilirsiniz.
          </span>
        </div>
      )}

      <div className="grid-4">
        <div className="card">
          <div className="stat-label">Sistem Hazırlığı</div>
          <div className="stat-value" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            {startup?.ready_for_offline_translation ? (
              <>
                <CheckCircle2 size={18} color="var(--ok)" /> Hazır
              </>
            ) : (
              <>
                <AlertTriangle size={18} color="var(--warn)" /> Eksik Var
              </>
            )}
          </div>
          <div className="stat-sub">
            Yalıtılmış Vision Worker: {startup?.vision_worker_available ? "Aktif" : "Eksik"}
          </div>
        </div>

        <div className="card">
          <div className="stat-label">Doğrulanmış Modeller</div>
          <div className="stat-value">
            {modelStorage?.verified_count ?? 0} / {modelStorage?.total_registered_count ?? 0}
          </div>
          <div className="stat-sub">
            Disk kullanımı: {formatBytes(modelStorage?.total_installed_bytes ?? 0)}
          </div>
        </div>

        <div className="card">
          <div className="stat-label">Donanım Profili</div>
          <div className="stat-value" style={{ fontSize: 16 }}>
            {gpu0 ? gpu0.name : "CPU Modu"}
          </div>
          <div className="stat-sub">
            Vision: {runtime?.recommended_vision_device ?? "—"} · Çeviri:{" "}
            {runtime?.recommended_translation_device ?? "—"}
          </div>
        </div>

        <div className="card">
          <div className="stat-label">Kayıtlı İşlemler</div>
          <div className="stat-value">{jobs.length}</div>
          <div className="stat-sub">
            Yarım kalan: {startup?.interrupted_jobs_count ?? 0} · Türkçe font:{" "}
            {startup?.turkish_fonts_ready_count ?? 0}
          </div>
        </div>
      </div>

      <div className="grid-2">
        <div className="card">
          <h2 className="card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <ShieldCheck size={16} color="var(--accent)" /> Başlangıç Sağlık Kontrolleri
            </span>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => setScreen("diagnostics")}
            >
              Tümünü Gör
            </button>
          </h2>
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {(startup?.checks ?? []).map((chk) => (
              <div
                key={chk.id}
                style={{
                  display: "flex",
                  alignItems: "flex-start",
                  justifyContent: "space-between",
                  gap: 10,
                  padding: "8px 10px",
                  borderRadius: 6,
                  background: "var(--bg-input)",
                  border: "1px solid var(--border-subtle)",
                }}
              >
                <div>
                  <div style={{ fontWeight: 500, fontSize: 12.5 }}>{chk.title}</div>
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2 }}>
                    {chk.detail}
                  </div>
                </div>
                <span
                  className={
                    chk.status === "ok"
                      ? "badge badge-ok"
                      : chk.status === "warning"
                        ? "badge badge-warn"
                        : "badge badge-err"
                  }
                >
                  {chk.status === "ok" ? "Hazır" : chk.status === "warning" ? "Uyarı" : "Hata"}
                </span>
              </div>
            ))}
          </div>
        </div>

        <div className="card">
          <h2 className="card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <History size={16} color="var(--accent)" /> Son İşlemler
            </span>
            <button type="button" className="btn btn-sm" onClick={() => setScreen("history")}>
              Geçmişi Aç
            </button>
          </h2>

          {recentJobs.length === 0 ? (
            <div style={{ padding: "24px 10px", textAlign: "center", color: "var(--text-muted)" }}>
              Henüz kayıtlı çeviri işlemi yok. Çeviri Stüdyosu üzerinden ilk görselinizi
              yükleyebilirsiniz.
            </div>
          ) : (
            <table className="table">
              <thead>
                <tr>
                  <th>Görsel</th>
                  <th>Durum</th>
                  <th>Tarih</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {recentJobs.map((j) => (
                  <tr key={j.job_id}>
                    <td>
                      <div style={{ fontWeight: 500 }}>{fileBasename(j.source_input_path)}</div>
                      <div className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                        {j.image_width}×{j.image_height}
                      </div>
                    </td>
                    <td>
                      <span className={jobStatusBadgeClass(j.status)}>
                        {jobStatusLabel(j.status)}
                      </span>
                    </td>
                    <td style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                      {formatDateTime(j.updated_unix_ms)}
                    </td>
                    <td style={{ textAlign: "right" }}>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => openJobInStudio(j.job_id)}
                      >
                        <FolderOpen size={13} /> Aç
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>

      <div className="card" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <Cpu size={18} color="var(--accent)" />
          <div>
            <div style={{ fontWeight: 500 }}>Gerçek Zamanlı Kaynak ve Worker İzleme</div>
            <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
              ONNX Runtime ana masaüstü sürecine yüklenmez; vision modelleri yalıtılmış worker
              sürecinde çalıştırılır.
            </div>
          </div>
        </div>
        <button type="button" className="btn" onClick={() => setScreen("performance")}>
          <Activity size={14} /> Performans Ekranı
        </button>
      </div>
    </div>
  );
}
