import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  HardDrive,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  Wrench,
  X,
} from "lucide-react";
import { isTauriRuntime, normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type { ModelInstallPlan } from "../types/backend";
import { formatBytes, modelStatusLabel } from "../utils/format";

export function ModelsPage() {
  const models = useDesktopStore((s) => s.models);
  const modelStorage = useDesktopStore((s) => s.modelStorage);
  const downloadProgress = useDesktopStore((s) => s.downloadProgress);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const settings = useDesktopStore((s) => s.settings);
  const refreshModels = useDesktopStore((s) => s.refreshModels);
  const pushToast = useDesktopStore((s) => s.pushToast);

  const [filterKind, setFilterKind] = useState("all");
  const [showOptional, setShowOptional] = useState(true);
  const [verifyingId, setVerifyingId] = useState<string | null>(null);
  const [verifyingAll, setVerifyingAll] = useState(false);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);

  const [installPlan, setInstallPlan] = useState<ModelInstallPlan | null>(null);
  const [planModalOpen, setPlanModalOpen] = useState(false);
  const [planLoading, setPlanLoading] = useState(false);
  const [queueStarting, setQueueStarting] = useState(false);

  const activeDownloadIds = useMemo(() => {
    const ids = new Set<string>(Object.keys(downloadProgress));
    for (const m of models) {
      if (m.downloading) ids.add(m.model_id);
    }
    return Array.from(ids);
  }, [downloadProgress, models]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    void tauriApi
      .planModelInstall({
        sourceLanguage: settings?.source_language,
        scope: "current_language",
        translationModelId: settings?.translation_model_id,
      })
      .then((plan) => {
        if (!cancelled) setInstallPlan(plan);
      })
      .catch(() => {
        // Non-fatal on initial mount
      });
    return () => {
      cancelled = true;
    };
  }, [models, settings?.source_language, settings?.translation_model_id]);

  const requiredModelIds = useMemo(
    () => new Set((installPlan?.items ?? []).map((i) => i.model_id)),
    [installPlan]
  );

  const kinds = useMemo(() => Array.from(new Set(models.map((m) => m.kind))), [models]);

  const filtered = useMemo(() => {
    return models.filter((m) => {
      if (filterKind !== "all" && m.kind !== filterKind) return false;
      if (!showOptional && requiredModelIds.size > 0 && !requiredModelIds.has(m.model_id)) {
        return false;
      }
      return true;
    });
  }, [models, filterKind, showOptional, requiredModelIds]);

  const openInstallPlanModal = async (scope: "current_language" | "all_languages" | "repair") => {
    setPlanLoading(true);
    try {
      const plan = await tauriApi.planModelInstall({
        sourceLanguage: settings?.source_language,
        scope,
        translationModelId: settings?.translation_model_id,
      });
      setInstallPlan(plan);
      setPlanModalOpen(true);
    } catch (err) {
      pushToast("err", "Kurulum Planı Hazırlanamadı", normalizeError(err).message);
    } finally {
      setPlanLoading(false);
    }
  };

  const handleConfirmInstallQueue = async () => {
    if (!installPlan) return;
    const toDownload = installPlan.items.filter((i) => i.will_download).map((i) => i.model_id);
    if (toDownload.length === 0) {
      setPlanModalOpen(false);
      pushToast("ok", "Tüm Modeller Hazır", "İndirilecek eksik veya bozuk model bulunmuyor.");
      return;
    }
    setQueueStarting(true);
    try {
      const queued = await tauriApi.startModelInstallQueue(toDownload, true);
      setPlanModalOpen(false);
      if (queued.length === 0) {
        pushToast("ok", "Tüm Modeller Hazır", "Seçili modeller zaten doğrulanmış durumda.");
      } else {
        pushToast(
          "info",
          "Otomatik Kurulum Başladı",
          `${queued.length} model sırayla indirilip SHA-256 ile doğrulanacak.`
        );
      }
    } catch (err) {
      pushToast("err", "Kurulum Başlatılamadı", normalizeError(err).message);
    } finally {
      setQueueStarting(false);
    }
  };

  const handleCancelAllDownloads = async () => {
    try {
      const count = await tauriApi.cancelAllModelDownloads();
      pushToast("info", "İndirmeler İptal Edildi", `${count} aktif indirme durduruldu.`);
    } catch (err) {
      pushToast("err", "İptal Hatası", normalizeError(err).message);
    }
  };

  const handleVerifyAllInstalled = async () => {
    const installed = models.filter((m) => m.installed_bytes > 0 && !m.downloading);
    if (installed.length === 0) {
      pushToast("info", "Doğrulanacak Model Yok", "Henüz yerel olarak kurulmuş model bulunmuyor.");
      return;
    }
    setVerifyingAll(true);
    let okCount = 0;
    let failCount = 0;
    for (const m of installed) {
      try {
        await tauriApi.verifyModel(m.model_id);
        okCount += 1;
      } catch {
        failCount += 1;
      }
    }
    await refreshModels();
    setVerifyingAll(false);
    if (failCount === 0) {
      pushToast("ok", "Toplu Doğrulama Tamamlandı", `${okCount} kurulu model SHA-256 kontrolünden geçti.`);
    } else {
      pushToast(
        "warn",
        "Doğrulamada Sorun Bulundu",
        `${okCount} sağlıklı, ${failCount} bozuk/eksik model tespit edildi. "Eksik Modelleri Onar" kullanabilirsiniz.`
      );
    }
  };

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

  const missingOrCorruptedCount =
    (installPlan?.missing_count ?? 0) + (installPlan?.corrupted_count ?? 0);

  return (
    <div className="page-scroll" data-testid="models-page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Model Merkezi</h1>
          <p className="page-desc">
            Sabitlenmiş sürüm ve SHA-256 doğrulamalı yerel yapay zekâ modelleri. Mevcut sağlıklı
            modeller korunur ve yeniden indirilmez.
          </p>
        </div>
        <div className="header-actions">
          <button
            type="button"
            className="btn btn-primary"
            disabled={planLoading || activeDownloadIds.length > 0}
            onClick={() => void openInstallPlanModal("current_language")}
          >
            <Sparkles size={14} />
            {missingOrCorruptedCount > 0
              ? `Gerekli Eksik Modelleri Yükle (${missingOrCorruptedCount})`
              : "Gerekli Eksik Modelleri Yükle"}
          </button>
          <button
            type="button"
            className="btn"
            disabled={planLoading || activeDownloadIds.length > 0}
            onClick={() => void openInstallPlanModal("all_languages")}
          >
            <Download size={14} /> Tüm Diller İçin Yükle
          </button>
          {activeDownloadIds.length > 0 && (
            <button
              type="button"
              className="btn btn-danger"
              onClick={() => void handleCancelAllDownloads()}
            >
              <X size={14} /> Kuyruğu İptal Et ({activeDownloadIds.length})
            </button>
          )}
          <button
            type="button"
            className="btn"
            disabled={verifyingAll}
            onClick={() => void handleVerifyAllInstalled()}
          >
            <ShieldCheck size={14} /> {verifyingAll ? "Doğrulanıyor..." : "Mevcutları Doğrula"}
          </button>
          <button type="button" className="btn" onClick={refreshModels}>
            <RefreshCw size={14} /> Yenile
          </button>
        </div>
      </div>

      {installPlan && (
        <div
          className={`alert ${
            installPlan.all_required_ready ? "alert-ok" : "alert-warn"
          }`}
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: 10,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            {installPlan.all_required_ready ? (
              <CheckCircle2 size={16} />
            ) : (
              <AlertTriangle size={16} />
            )}
            <span>
              {installPlan.all_required_ready
                ? `Seçili profil (${installPlan.source_language}) için gerekli tüm ${installPlan.ready_count} model hazır ve doğrulanmış.`
                : `Seçili profil (${installPlan.source_language}) için ${installPlan.missing_count} eksik, ${installPlan.corrupted_count} bozuk model tespit edildi (${formatBytes(installPlan.total_download_bytes)}).`}
            </span>
          </div>
          {!installPlan.all_required_ready && (
            <div style={{ display: "flex", gap: 6 }}>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={() => void openInstallPlanModal("current_language")}
              >
                <Download size={12} /> Eksikleri Kur
              </button>
              {installPlan.corrupted_count > 0 && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void openInstallPlanModal("repair")}
                >
                  <Wrench size={12} /> Bozukları Onar
                </button>
              )}
            </div>
          )}
        </div>
      )}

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
          {installPlan?.available_disk_bytes != null && (
            <div className="stat-sub">
              Boş disk alanı: {formatBytes(installPlan.available_disk_bytes)}
            </div>
          )}
        </div>
        <div className="card">
          <div className="stat-label">Ortak Depolama Konumu</div>
          <div className="mono" style={{ marginTop: 6, wordBreak: "break-all", fontSize: 11 }}>
            {modelStorage?.models_dir ?? "—"}
          </div>
        </div>
      </div>

      <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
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
        <label
          style={{
            marginLeft: "auto",
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            fontSize: 12,
            color: "var(--text-secondary)",
            cursor: "pointer",
          }}
        >
          <input
            type="checkbox"
            checked={showOptional}
            onChange={(e) => setShowOptional(e.target.checked)}
          />
          İsteğe bağlı alternatif modelleri göster
        </label>
      </div>

      <div className="card" style={{ padding: 0 }}>
        <div className="table-scroll-x">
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
                const isRequired = requiredModelIds.has(m.model_id);
                return (
                  <tr key={m.model_id}>
                    <td>
                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <span style={{ fontWeight: 500 }}>{m.display_name}</span>
                        {isRequired ? (
                          <span className="badge badge-info">Gerekli</span>
                        ) : (
                          <span className="badge badge-neutral">İsteğe bağlı</span>
                        )}
                      </div>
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
                            {prog.speed_bytes_per_sec
                              ? ` · ${formatBytes(prog.speed_bytes_per_sec)}/sn`
                              : ""}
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
      </div>

      {planModalOpen && installPlan && (
        <div className="modal-backdrop" role="dialog" aria-modal="true">
          <div className="modal-card modal-card-lg">
            <h3 style={{ margin: "0 0 6px", fontSize: 15 }}>Tek Tıkla Model Kurulum Planı</h3>
            <p style={{ margin: "0 0 12px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              Zaten doğrulanmış modeller atlanır. Yalnızca eksik veya bozuk modeller indirilip
              SHA-256 ile doğrulanır.
            </p>

            <div className="grid-3" style={{ marginBottom: 12 }}>
              <div className="stat-card">
                <span className="stat-label">İndirilecek Boyut</span>
                <strong>{formatBytes(installPlan.total_download_bytes)}</strong>
              </div>
              <div className="stat-card">
                <span className="stat-label">Geçici Disk Maliyeti</span>
                <strong>{formatBytes(installPlan.estimated_temp_bytes)}</strong>
              </div>
              <div className="stat-card">
                <span className="stat-label">
                  <HardDrive size={11} style={{ marginRight: 4 }} />
                  Mevcut Boş Disk
                </span>
                <strong>
                  {installPlan.available_disk_bytes != null
                    ? formatBytes(installPlan.available_disk_bytes)
                    : "Bilinmiyor"}
                </strong>
              </div>
            </div>

            {!installPlan.has_sufficient_disk_space && (
              <div className="alert alert-err" style={{ marginBottom: 12 }}>
                Yeterli boş disk alanı yok. Depolama Yönetimi ekranından önbellek temizleyin.
              </div>
            )}

            <div className="table-scroll-x" style={{ marginBottom: 14 }}>
              <table className="table">
                <thead>
                  <tr>
                    <th>Kategori</th>
                    <th>Model</th>
                    <th>Durum</th>
                    <th style={{ textAlign: "right" }}>İndirme</th>
                  </tr>
                </thead>
                <tbody>
                  {installPlan.items.map((item) => (
                    <tr key={item.model_id}>
                      <td>{item.category}</td>
                      <td>
                        <div style={{ fontWeight: 500 }}>{item.display_name}</div>
                        <div style={{ fontSize: 11, color: "var(--text-muted)" }}>{item.reason}</div>
                      </td>
                      <td>
                        <span
                          className={
                            item.status === "ready"
                              ? "badge badge-ok"
                              : item.status === "corrupted"
                                ? "badge badge-err"
                                : "badge badge-warn"
                          }
                        >
                          {item.status === "ready"
                            ? "Hazır (Atlanacak)"
                            : item.status === "corrupted"
                              ? "Bozuk (Onarılacak)"
                              : "Eksik (İndirilecek)"}
                        </span>
                      </td>
                      <td className="mono" style={{ textAlign: "right" }}>
                        {item.will_download ? formatBytes(item.download_bytes) : "0 B"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button type="button" className="btn" onClick={() => setPlanModalOpen(false)}>
                Kapat
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={
                  queueStarting ||
                  !installPlan.has_sufficient_disk_space ||
                  installPlan.all_required_ready
                }
                onClick={() => void handleConfirmInstallQueue()}
              >
                <Download size={14} />
                {installPlan.all_required_ready
                  ? "Tüm Gerekli Modeller Hazır"
                  : queueStarting
                    ? "Başlatılıyor..."
                    : `Kurulumu Başlat (${formatBytes(installPlan.total_download_bytes)})`}
              </button>
            </div>
          </div>
        </div>
      )}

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
