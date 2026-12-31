import { useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronUp,
  Download,
  FileArchive,
  FolderOpen,
  ImagePlus,
  Play,
  Trash2,
  Zap,
} from "lucide-react";
import { isTauriRuntime, normalizeError, tauriApi } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type {
  ComputeDevice,
  ModelInstallPlan,
  OcrLanguage,
  PipelinePreset,
} from "../../../types/backend";
import type { BatchFailurePolicy } from "../../../types/batch";
import { fileBasename, formatBytes } from "../../../utils/format";
import { useMemoryStore } from "../../memory/stores/useMemoryStore";
import { batchApi } from "../services/batchApi";
import { useBatchStore } from "../stores/useBatchStore";

function naturalCompare(a: string, b: string): number {
  return a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" });
}

export function QuickBatchCard() {
  const settings = useDesktopStore((s) => s.settings);
  const pushToast = useDesktopStore((s) => s.pushToast);
  const seriesList = useMemoryStore((s) => s.seriesList);

  const quickPendingPaths = useBatchStore((s) => s.quickPendingPaths);
  const quickAutoExportDir = useBatchStore((s) => s.quickAutoExportDir);
  const quickStarting = useBatchStore((s) => s.quickStarting);
  const runningBatchId = useBatchStore((s) => s.runningBatchId);

  const addQuickPendingPaths = useBatchStore((s) => s.addQuickPendingPaths);
  const removeQuickPendingPath = useBatchStore((s) => s.removeQuickPendingPath);
  const clearQuickPendingPaths = useBatchStore((s) => s.clearQuickPendingPaths);
  const setQuickAutoExportDir = useBatchStore((s) => s.setQuickAutoExportDir);
  const startQuickBatch = useBatchStore((s) => s.startQuickBatch);

  const [sourceLanguage, setSourceLanguage] = useState<OcrLanguage>(
    settings?.source_language ?? "english"
  );
  const [preset, setPreset] = useState<PipelinePreset>(settings?.preset ?? "balanced");
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [seriesId, setSeriesId] = useState<string>("");
  const [computeDevice, setComputeDevice] = useState<ComputeDevice>(
    settings?.compute_device ?? "auto"
  );
  const [failurePolicy, setFailurePolicy] = useState<BatchFailurePolicy>("continue_with_review");
  const [missingModelPlan, setMissingModelPlan] = useState<ModelInstallPlan | null>(null);
  const [installingMissing, setInstallingMissing] = useState(false);

  const sortedPaths = useMemo(
    () => [...quickPendingPaths].sort((a, b) => naturalCompare(fileBasename(a), fileBasename(b))),
    [quickPendingPaths]
  );

  const pickImages = async () => {
    const paths = await batchApi.pickImagesDialog();
    if (paths.length > 0) addQuickPendingPaths(paths);
  };

  const pickFolders = async () => {
    const paths = await batchApi.pickFoldersDialog();
    if (paths.length > 0) addQuickPendingPaths(paths);
  };

  const pickArchives = async () => {
    const paths = await batchApi.pickArchivesDialog();
    if (paths.length > 0) addQuickPendingPaths(paths);
  };

  const pickExportFolder = async () => {
    const dir = await batchApi.pickExportFolderDialog();
    if (dir) setQuickAutoExportDir(dir);
  };

  const handleStartAll = async () => {
    if (sortedPaths.length === 0) return;
    if (isTauriRuntime()) {
      try {
        const plan = await tauriApi.planModelInstall({
          sourceLanguage,
          scope: "current_language",
          translationModelId: settings?.translation_model_id,
        });
        if (!plan.all_required_ready) {
          setMissingModelPlan(plan);
          return;
        }
      } catch {
        // Proceed to backend validation
      }
    }
    await startQuickBatch({
      inputPaths: sortedPaths,
      sourceLanguage,
      preset,
      computeDevice,
      seriesId: seriesId || null,
      failurePolicy,
      autoExportDir: quickAutoExportDir,
    });
  };

  const handleInstallMissingModels = async () => {
    if (!missingModelPlan) return;
    const ids = missingModelPlan.items.filter((i) => i.will_download).map((i) => i.model_id);
    if (ids.length === 0) {
      setMissingModelPlan(null);
      return;
    }
    setInstallingMissing(true);
    try {
      await tauriApi.startModelInstallQueue(ids, true);
      setMissingModelPlan(null);
      pushToast(
        "info",
        "Eksik Modeller İndiriliyor",
        `${ids.length} model kuruluyor. Seçtiğiniz ${sortedPaths.length} kaynak ve ayarlarınız korunur; kurulum bitince "Tümünü Çevir" ile hemen başlayabilirsiniz.`
      );
    } catch (err) {
      pushToast("err", "Model Kurulumu Başlatılamadı", normalizeError(err).message);
    } finally {
      setInstallingMissing(false);
    }
  };

  return (
    <div
      className="card"
      data-testid="quick-batch-card"
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 12,
        borderColor: "rgba(148, 102, 232, 0.35)",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          flexWrap: "wrap",
        }}
      >
        <div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600, fontSize: 13.5 }}>
            <Zap size={15} style={{ color: "var(--accent)" }} />
            Hızlı Toplu Çeviri
          </div>
          <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2 }}>
            Görselleri, klasörü veya ZIP/CBZ arşivini bırakın — seri oluşturmadan tek tıkla çevirin.
          </div>
        </div>
        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          <button type="button" className="btn btn-sm" onClick={() => void pickImages()}>
            <ImagePlus size={13} /> Dosya Seç
          </button>
          <button type="button" className="btn btn-sm" onClick={() => void pickFolders()}>
            <FolderOpen size={13} /> Klasör Seç
          </button>
          <button type="button" className="btn btn-sm" onClick={() => void pickArchives()}>
            <FileArchive size={13} /> ZIP / CBZ
          </button>
        </div>
      </div>

      {sortedPaths.length > 0 ? (
        <div
          style={{
            background: "var(--bg-input)",
            border: "1px solid var(--border-subtle)",
            borderRadius: "var(--radius-sm)",
            padding: "8px 10px",
            display: "flex",
            flexDirection: "column",
            gap: 6,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              fontSize: 12,
            }}
          >
            <span>
              <strong>{sortedPaths.length}</strong> kaynak seçildi (doğal sırayla işlenecek)
            </span>
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              onClick={clearQuickPendingPaths}
            >
              <Trash2 size={12} /> Listeyi Temizle
            </button>
          </div>
          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              gap: 6,
              maxHeight: 92,
              overflowY: "auto",
            }}
          >
            {sortedPaths.slice(0, 40).map((p, idx) => (
              <span
                key={p}
                className="badge badge-neutral"
                style={{ gap: 6, paddingRight: 4 }}
                title={p}
              >
                <span className="mono" style={{ opacity: 0.7 }}>
                  {idx + 1}.
                </span>
                {fileBasename(p)}
                <button
                  type="button"
                  onClick={() => removeQuickPendingPath(p)}
                  aria-label={`${fileBasename(p)} kaldır`}
                  style={{
                    border: "none",
                    background: "transparent",
                    color: "var(--text-muted)",
                    cursor: "pointer",
                    padding: "0 2px",
                  }}
                >
                  ×
                </button>
              </span>
            ))}
            {sortedPaths.length > 40 && (
              <span className="badge badge-info">+{sortedPaths.length - 40} daha</span>
            )}
          </div>
        </div>
      ) : (
        <div
          className="empty-state"
          style={{ padding: "14px 16px", flexDirection: "row", justifyContent: "space-between" }}
        >
          <span>
            PNG, JPG, WebP görselleri, bölüm klasörünü veya ZIP/CBZ arşivini pencereye sürükleyip
            bırakabilirsiniz.
          </span>
        </div>
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(165px, 1fr))",
          gap: 10,
          alignItems: "end",
        }}
      >
        <div className="field">
          <label htmlFor="quick-batch-lang">Kaynak Dil</label>
          <select
            id="quick-batch-lang"
            className="select"
            value={sourceLanguage}
            onChange={(e) => setSourceLanguage(e.target.value as OcrLanguage)}
          >
            <option value="english">İngilizce</option>
            <option value="japanese">Japonca</option>
            <option value="korean">Korece</option>
            <option value="chinese_simplified">Çince (Basitleştirilmiş)</option>
            <option value="chinese_traditional">Çince (Geleneksel)</option>
            <option value="auto">Otomatik Algıla</option>
          </select>
        </div>

        <div className="field">
          <label>Hedef Dil</label>
          <div
            className="input"
            style={{ color: "var(--text-secondary)", background: "var(--bg-elevated)" }}
          >
            Türkçe (Varsayılan)
          </div>
        </div>

        <div className="field">
          <label htmlFor="quick-batch-preset">Kalite Profili</label>
          <select
            id="quick-batch-preset"
            className="select"
            value={preset}
            onChange={(e) => setPreset(e.target.value as PipelinePreset)}
          >
            <option value="fast">Hızlı</option>
            <option value="balanced">Dengeli (Önerilen)</option>
            <option value="high_quality">Yüksek Kalite</option>
          </select>
        </div>

        <div className="field">
          <label>Otomatik Çıktı Klasörü (İsteğe Bağlı)</label>
          <div style={{ display: "flex", gap: 6 }}>
            <button
              type="button"
              className="btn"
              style={{ flex: 1, justifyContent: "flex-start", overflow: "hidden" }}
              onClick={() => void pickExportFolder()}
              title={quickAutoExportDir ?? "Seçilmedi"}
            >
              <FolderOpen size={13} />
              <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                {quickAutoExportDir ? fileBasename(quickAutoExportDir) : "Klasör Seç..."}
              </span>
            </button>
            {quickAutoExportDir && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => setQuickAutoExportDir(null)}
                title="Çıktı klasörünü temizle"
              >
                ×
              </button>
            )}
          </div>
        </div>

        <button
          type="button"
          className="btn btn-primary"
          style={{ height: 34 }}
          disabled={sortedPaths.length === 0 || quickStarting || Boolean(runningBatchId)}
          onClick={() => void handleStartAll()}
        >
          <Play size={14} />
          {quickStarting
            ? "Hazırlanıyor..."
            : runningBatchId
              ? "Aktif Toplu İşlem Var"
              : `Tümünü Çevir (${sortedPaths.length})`}
        </button>
      </div>

      <div>
        <button
          type="button"
          className="btn btn-sm btn-ghost"
          onClick={() => setShowAdvanced((v) => !v)}
        >
          {showAdvanced ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
          Gelişmiş Seçenekler (Seri Hafızası, GPU, Hata Politikası)
        </button>

        {showAdvanced && (
          <div
            style={{
              marginTop: 8,
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(180px, 1fr))",
              gap: 10,
              padding: 10,
              borderRadius: "var(--radius-sm)",
              background: "var(--bg-input)",
              border: "1px solid var(--border-subtle)",
            }}
          >
            <div className="field">
              <label htmlFor="quick-batch-series">Seri Hafızası (İsteğe Bağlı)</label>
              <select
                id="quick-batch-series"
                className="select"
                value={seriesId}
                onChange={(e) => setSeriesId(e.target.value)}
              >
                <option value="">Bağımsız (Seri oluşturmadan)</option>
                {seriesList.map((s) => (
                  <option key={s.series.series_id} value={s.series.series_id}>
                    {s.series.turkish_title}
                  </option>
                ))}
              </select>
            </div>

            <div className="field">
              <label htmlFor="quick-batch-device">İşlem Cihazı</label>
              <select
                id="quick-batch-device"
                className="select"
                value={computeDevice}
                onChange={(e) => setComputeDevice(e.target.value as ComputeDevice)}
              >
                <option value="auto">Otomatik (CUDA / CPU)</option>
                <option value="cuda">NVIDIA CUDA (GPU)</option>
                <option value="cpu">CPU</option>
              </select>
            </div>

            <div className="field">
              <label htmlFor="quick-batch-fail">Hata Politikası</label>
              <select
                id="quick-batch-fail"
                className="select"
                value={failurePolicy}
                onChange={(e) => setFailurePolicy(e.target.value as BatchFailurePolicy)}
              >
                <option value="continue_with_review">Hatalı sayfayı incelemeye alıp devam et</option>
                <option value="stop_current_chapter">Bölüm hatasında bölümü durdur</option>
                <option value="stop_entire_batch">İlk hatada tüm kuyruğu durdur</option>
              </select>
            </div>
          </div>
        )}
      </div>

      {missingModelPlan && (
        <div className="modal-backdrop" role="dialog" aria-modal="true">
          <div className="modal-card">
            <h3 style={{ margin: "0 0 8px", fontSize: 15 }}>Toplu Çeviri İçin Eksik Modeller</h3>
            <p style={{ margin: "0 0 10px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              Bu toplu çeviri için{" "}
              <strong>
                {missingModelPlan.missing_count + missingModelPlan.corrupted_count} gerekli model
              </strong>{" "}
              eksik.
            </p>
            <div className="grid-2" style={{ marginBottom: 12 }}>
              <div className="stat-card">
                <span className="stat-label">Toplam İndirme Boyutu</span>
                <strong>{formatBytes(missingModelPlan.total_download_bytes)}</strong>
              </div>
              <div className="stat-card">
                <span className="stat-label">Mevcut Boş Disk</span>
                <strong>
                  {missingModelPlan.available_disk_bytes != null
                    ? formatBytes(missingModelPlan.available_disk_bytes)
                    : "Bilinmiyor"}
                </strong>
              </div>
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button
                type="button"
                className="btn"
                onClick={() => setMissingModelPlan(null)}
              >
                Vazgeç
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={installingMissing || !missingModelPlan.has_sufficient_disk_space}
                onClick={() => void handleInstallMissingModels()}
              >
                <Download size={14} />{" "}
                {installingMissing ? "Başlatılıyor..." : "Eksik Modelleri Yükle"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
