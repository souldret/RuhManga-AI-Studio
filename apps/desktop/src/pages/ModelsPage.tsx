import { useMemo, useState } from "react";
import { CheckCircle2, Download, RefreshCw, ShieldCheck, Trash2, X } from "lucide-react";
import { normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import { formatBytes, modelStatusLabel } from "../utils/format";

export function ModelsPage() {
  const models = useDesktopStore((s) => s.models);
  const modelStorage = useDesktopStore((s) => s.modelStorage);
  const downloadProgress = useDesktopStore((s) => s.downloadProgress);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const refreshModels = useDesktopStore((s) => s.refreshModels);
  const pushToast = useDesktopStore((s) => s.pushToast);

  const [filterKind, setFilterKind] = useState("all");
  const [verifyingId, setVerifyingId] = useState<string | null>(null);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);

  const kinds = useMemo(
    () => Array.from(new Set(models.map((m) => m.kind))),
    [models]
  );

  const filtered = useMemo(
    () => (filterKind === "all" ? models : models.filter((m) => m.kind === filterKind)),
    [models, filterKind]
  );

  const handleDownload = async (modelId: string) => {
    try {
      await tauriApi.downloadModel(modelId, false);
      pushToast("info", "İndirme Başladı", `${modelId} doğrulanarak indiriliyor...`);
    } catch (err) {
      pushToast("err", "İndirme Başlatılamadı", normalizeError(err).message);
    }
  };

  const handleCancel = async (modelId: string) => {
    try {
      await tauriApi.cancelModelDownload(modelId);
    } catch (err) {
      pushToast("err", "İptal Hatası", normalizeError(err).message);
    }
  };

  const handleVerify = async (modelId: string) => {
    setVerifyingId(modelId);
    try {
      await tauriApi.verifyModel(modelId);
      await refreshModels();
      pushToast("ok", "SHA-256 Doğrulandı", `${modelId} bütünlük kontrolünden geçti.`);
    } catch (err) {
      pushToast("err", "Doğrulama Başarısız", normalizeError(err).message);
    } finally {
      setVerifyingId(null);
    }
  };

  const handleRemove = async (modelId: string) => {
    try {
      await tauriApi.removeModel(modelId);
      await refreshModels();
      pushToast("ok", "Model Kaldırıldı", modelId);
    } catch (err) {
      pushToast("err", "Model Kaldırılamadı", normalizeError(err).message);
    }
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Model Merkezi</h1>
          <p className="page-desc">
            Sabitlenmiş sürüm ve SHA-256 doğrulamalı yerel yapay zekâ modelleri. CLI ile ortak
            depolama dizini kullanılır.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" onClick={refreshModels}>
            <RefreshCw size={14} /> Durumu Yenile
          </button>
        </div>
      </div>

      <div className="grid-3">
        <div className="card">
          <div className="stat-label">Doğrulanmış Modeller</div>
          <div className="stat-value">
            {modelStorage?.verified_count ?? 0} / {modelStorage?.total_registered_count ?? 0}
          </div>
        </div>
        <div className="card">
          <div className="stat-label">Toplam Model Disk Kullanımı</div>
          <div className="stat-value">{formatBytes(modelStorage?.total_installed_bytes ?? 0)}</div>
        </div>
        <div className="card">
          <div className="stat-label">Ortak Depolama Konumu</div>
          <div className="mono" style={{ marginTop: 6, wordBreak: "break-all", fontSize: 11 }}>
            {modelStorage?.models_dir ?? "—"}
          </div>
        </div>
      </div>

      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
        <button
          type="button"
          className={`btn btn-sm ${filterKind === "all" ? "btn-primary" : ""}`}
          onClick={() => setFilterKind("all")}
        >
          Tümü ({models.length})
        </button>
        {kinds.map((k) => (
          <button
            key={k}
            type="button"
            className={`btn btn-sm ${filterKind === k ? "btn-primary" : ""}`}
            onClick={() => setFilterKind(k)}
          >
            {k}
          </button>
        ))}
      </div>

      <div className="card" style={{ padding: 0, overflow: "hidden" }}>
        <table className="table">
          <thead>
            <tr>
              <th>Model</th>
              <th>Tür / Format</th>
              <th>Lisans</th>
              <th>Boyut</th>
              <th>Durum</th>
              <th style={{ textAlign: "right" }}>İşlemler</th>
            </tr>
          </thead>
          <tbody>
            {filtered.map((m) => {
              const prog = downloadProgress[m.model_id];
              const isDownloading = Boolean(prog) || m.downloading;
              const isVerified = m.status === "verified";
              const isInstalled = m.installed_bytes > 0;
              return (
                <tr key={m.model_id}>
                  <td>
                    <div style={{ fontWeight: 500 }}>{m.display_name}</div>
                    <div className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                      {m.model_id} · rev {m.revision.slice(0, 8)}
                    </div>
                    {prog && (
                      <div style={{ marginTop: 6 }}>
                        <div className="progress-track">
                          <div className="progress-fill" style={{ width: `${prog.percent}%` }} />
                        </div>
                        <div style={{ fontSize: 10.5, color: "var(--text-secondary)", marginTop: 2 }}>
                          {prog.filename}: {formatBytes(prog.downloaded_bytes)} /{" "}
                          {formatBytes(prog.total_bytes)} ({prog.percent.toFixed(1)}%)
                        </div>
                      </div>
                    )}
                  </td>
                  <td>
                    <div>{m.kind}</div>
                    <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {m.format} · {m.precision}
                    </div>
                  </td>
                  <td style={{ fontSize: 11.5 }}>{m.license}</td>
                  <td className="mono">{formatBytes(m.total_size_bytes)}</td>
                  <td>
                    <span
                      className={
                        isVerified
                          ? "badge badge-ok"
                          : isDownloading
                            ? "badge badge-info"
                            : m.status === "corrupted"
                              ? "badge badge-err"
                              : "badge badge-neutral"
                      }
                    >
                      {isVerified && <CheckCircle2 size={11} />}
                      {isDownloading ? "İndiriliyor" : modelStatusLabel(m.status)}
                    </span>
                  </td>
                  <td>
                    <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
                      {isDownloading ? (
                        <button
                          type="button"
                          className="btn btn-sm btn-danger"
                          onClick={() => handleCancel(m.model_id)}
                        >
                          <X size={12} /> İptal
                        </button>
                      ) : !isVerified ? (
                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          onClick={() => handleDownload(m.model_id)}
                        >
                          <Download size={12} /> İndir
                        </button>
                      ) : null}

                      {isInstalled && !isDownloading && (
                        <>
                          <button
                            type="button"
                            className="btn btn-sm"
                            disabled={verifyingId === m.model_id}
                            onClick={() => handleVerify(m.model_id)}
                            title="SHA-256 Doğrula"
                          >
                            <ShieldCheck size={12} />
                            {verifyingId === m.model_id ? "..." : "Doğrula"}
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm btn-danger"
                            disabled={Boolean(activeJobId) || m.active_in_worker}
                            onClick={() => setConfirmRemoveId(m.model_id)}
                            title={
                              activeJobId
                                ? "Aktif işlem çalışırken model silinemez"
                                : "Modeli Kaldır"
                            }
                          >
                            <Trash2 size={12} />
                          </button>
                        </>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {confirmRemoveId && (
        <div className="modal-backdrop" role="dialog" aria-modal="true">
          <div className="modal-card">
            <h3 style={{ margin: "0 0 8px", fontSize: 15 }}>Modeli Kaldır</h3>
            <p style={{ margin: "0 0 14px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              <strong>{confirmRemoveId}</strong> dosyaları yerel diskten kaldırılacak. İsterseniz
              daha sonra yeniden indirebilirsiniz.
            </p>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button type="button" className="btn" onClick={() => setConfirmRemoveId(null)}>
                Vazgeç
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={async () => {
                  const id = confirmRemoveId;
                  setConfirmRemoveId(null);
                  await handleRemove(id);
                }}
              >
                Kaldırmayı Onayla
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
