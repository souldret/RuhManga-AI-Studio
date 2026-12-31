import { useEffect, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Download,
  FolderOpen,
  ImagePlus,
  Pause,
  PenTool,
  Play,
  RotateCcw,
  ShieldCheck,
  Square,
} from "lucide-react";
import { ImageComparisonViewport } from "../components/ImageComparisonViewport";
import { useEditorStore } from "../features/editor/stores/useEditorStore";
import { memoryApi } from "../features/memory/services/memoryApi";
import { useMemoryStore } from "../features/memory/stores/useMemoryStore";
import { isTauriRuntime, normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type {
  ComputeDevice,
  DesktopOutputFormat,
  ModelInstallPlan,
  OcrLanguage,
  PipelinePreset,
  TranslationProfile,
} from "../types/backend";
import type { ChapterRecord } from "../types/memory";
import {
  fileBasename,
  formatBytes,
  formatDurationMs,
  jobStatusBadgeClass,
  jobStatusLabel,
  stageLabel,
} from "../utils/format";

const ORDERED_STAGES = [
  "validate_input",
  "detect",
  "segment",
  "recognize",
  "translate",
  "clean",
  "typeset",
  "validate_output",
  "finalize",
];

export function StudioPage({ isDragActive }: { isDragActive: boolean }) {
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [studioChapters, setStudioChapters] = useState<ChapterRecord[]>([]);
  const [missingModelPlan, setMissingModelPlan] = useState<ModelInstallPlan | null>(null);
  const [installingMissing, setInstallingMissing] = useState(false);

  const seriesList = useMemoryStore((s) => s.seriesList);
  const refreshSeriesList = useMemoryStore((s) => s.refreshSeriesList);

  const importedImage = useDesktopStore((s) => s.importedImage);
  const selectedJob = useDesktopStore((s) => s.selectedJob);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const jobStarting = useDesktopStore((s) => s.jobStarting);
  const stageEvents = useDesktopStore((s) => s.stageEvents);
  const preflight = useDesktopStore((s) => s.preflight);
  const lastError = useDesktopStore((s) => s.lastError);
  const fonts = useDesktopStore((s) => s.fonts);
  const models = useDesktopStore((s) => s.models);

  const studioLanguage = useDesktopStore((s) => s.studioLanguage);
  const studioPreset = useDesktopStore((s) => s.studioPreset);
  const studioProfile = useDesktopStore((s) => s.studioProfile);
  const studioModelId = useDesktopStore((s) => s.studioModelId);
  const studioDevice = useDesktopStore((s) => s.studioDevice);
  const studioFontFamily = useDesktopStore((s) => s.studioFontFamily);
  const studioOutputFormat = useDesktopStore((s) => s.studioOutputFormat);
  const studioSeriesId = useDesktopStore((s) => s.studioSeriesId);
  const studioChapterId = useDesktopStore((s) => s.studioChapterId);

  const setStudioOption = useDesktopStore((s) => s.setStudioOption);

  useEffect(() => {
    void refreshSeriesList();
  }, [refreshSeriesList]);

  useEffect(() => {
    if (!studioSeriesId) {
      setStudioChapters([]);
      return;
    }
    void memoryApi
      .listChapters(studioSeriesId)
      .then(setStudioChapters)
      .catch(() => setStudioChapters([]));
  }, [studioSeriesId]);
  const importImagePaths = useDesktopStore((s) => s.importImagePaths);
  const runPreflight = useDesktopStore((s) => s.runPreflight);
  const startTranslation = useDesktopStore((s) => s.startTranslation);
  const pauseActiveJob = useDesktopStore((s) => s.pauseActiveJob);
  const cancelActiveJob = useDesktopStore((s) => s.cancelActiveJob);
  const resumeJob = useDesktopStore((s) => s.resumeJob);
  const retryJob = useDesktopStore((s) => s.retryJob);
  const exportJobOutput = useDesktopStore((s) => s.exportJobOutput);
  const clearError = useDesktopStore((s) => s.clearError);
  const setScreen = useDesktopStore((s) => s.setScreen);
  const pushToast = useDesktopStore((s) => s.pushToast);

  const handleStartWithModelCheck = async () => {
    if (isTauriRuntime()) {
      try {
        const plan = await tauriApi.planModelInstall({
          sourceLanguage: studioLanguage,
          scope: "current_language",
          translationModelId: studioModelId,
        });
        if (!plan.all_required_ready) {
          setMissingModelPlan(plan);
          return;
        }
      } catch {
        // Fall through to normal preflight/start
      }
    }
    await startTranslation();
  };

  const handleInstallMissingModels = async () => {
    if (!missingModelPlan) return;
    const ids = missingModelPlan.items.filter((i) => i.will_download).map((i) => i.model_id);
    if (ids.length === 0) {
      setMissingModelPlan(null);
      await startTranslation();
      return;
    }
    setInstallingMissing(true);
    try {
      await tauriApi.startModelInstallQueue(ids, true);
      setMissingModelPlan(null);
      pushToast(
        "info",
        "Eksik Modeller Kuruluyor",
        `${ids.length} model arka planda indiriliyor. Görseliniz ve ayarlarınız korunur; kurulum bitince "Türkçeye Çevir" ile devam edebilirsiniz.`
      );
    } catch (err) {
      pushToast("err", "Model Kurulumu Başlatılamadı", normalizeError(err).message);
    } finally {
      setInstallingMissing(false);
    }
  };

  const handleOpenFile = async () => {
    const paths = await tauriApi.openImageDialog();
    if (paths.length) await importImagePaths(paths);
  };

  const handleExport = async () => {
    const jobId = selectedJob?.manifest.job_id;
    if (!jobId) return;
    const base = fileBasename(selectedJob.manifest.source_input_path).replace(/\.[^.]+$/, "");
    const dest = await tauriApi.saveImageDialog(`${base}_tr.png`);
    if (dest) await exportJobOutput(jobId, dest);
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && e.key === "Enter" && importedImage && !activeJobId && !jobStarting) {
        e.preventDefault();
        void startTranslation();
      } else if (e.ctrlKey && e.key.toLowerCase() === "s" && selectedJob?.output_preview) {
        e.preventDefault();
        const jobId = selectedJob.manifest.job_id;
        const base = fileBasename(selectedJob.manifest.source_input_path).replace(/\.[^.]+$/, "");
        void tauriApi.saveImageDialog(`${base}_tr.png`).then((dest) => {
          if (dest) void exportJobOutput(jobId, dest);
        });
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [importedImage, activeJobId, jobStarting, selectedJob, startTranslation, exportJobOutput]);

  const translationModels = models.filter((m) => m.kind.toLowerCase().includes("translation"));
  const uniqueFamilies = Array.from(new Set(fonts.map((f) => f.family)));

  const originalPreview = importedImage?.preview ?? selectedJob?.source_preview ?? null;
  const translatedPreview = selectedJob?.output_preview ?? null;
  const displayName =
    importedImage?.display_name ??
    (selectedJob ? fileBasename(selectedJob.manifest.source_input_path) : undefined);

  const latestEvent = stageEvents[stageEvents.length - 1];
  const progressPct =
    activeJobId && latestEvent?.estimated_progress_ratio != null
      ? Math.round(latestEvent.estimated_progress_ratio * 100)
      : selectedJob?.state.status === "completed" ||
          selectedJob?.state.status === "completed_with_review"
        ? 100
        : 0;

  const canResume =
    !activeJobId &&
    selectedJob != null &&
    ["paused", "interrupted", "partially_completed", "failed", "cancelled"].includes(
      selectedJob.state.status
    );

  return (
    <div className="studio-layout">
      <ImageComparisonViewport
        originalPreview={originalPreview}
        translatedPreview={translatedPreview}
        displayName={displayName}
        isLongWebtoon={importedImage?.is_long_webtoon}
        isDragActive={isDragActive}
        onSelectFile={handleOpenFile}
      />

      <aside className="studio-sidebar" aria-label="Çeviri Denetimleri">
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <strong style={{ fontSize: 14 }}>Çeviri Stüdyosu</strong>
          <button type="button" className="btn btn-sm" onClick={handleOpenFile}>
            <ImagePlus size={13} /> Görsel Aç
          </button>
        </div>

        {lastError && (
          <div className="alert alert-err" role="alert">
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <strong style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <AlertCircle size={14} /> {lastError.message}
              </strong>
              <button type="button" className="btn btn-sm" onClick={clearError}>
                Kapat
              </button>
            </div>
            {lastError.suggested_action && <span>{lastError.suggested_action}</span>}
            {lastError.code === "model_not_installed" && (
              <button
                type="button"
                className="btn btn-sm"
                style={{ alignSelf: "flex-start", marginTop: 4 }}
                onClick={() => setScreen("models")}
              >
                Model Merkezini Aç
              </button>
            )}
          </div>
        )}

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label htmlFor="studio-series">Seri Hafızası (İsteğe Bağlı)</label>
              <select
                id="studio-series"
                className="select"
                value={studioSeriesId ?? ""}
                disabled={Boolean(activeJobId)}
                onChange={(e) => {
                  const next = e.target.value || null;
                  setStudioOption("studioSeriesId", next);
                  setStudioOption("studioChapterId", null);
                }}
              >
                <option value="">Bağımsız (Seri Yok)</option>
                {seriesList.map(({ series }) => (
                  <option key={series.series_id} value={series.series_id}>
                    {series.turkish_title}
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label htmlFor="studio-chapter">Bölüm (Spoiler Sınırı)</label>
              <select
                id="studio-chapter"
                className="select"
                value={studioChapterId ?? ""}
                disabled={Boolean(activeJobId) || !studioSeriesId}
                onChange={(e) => setStudioOption("studioChapterId", e.target.value || null)}
              >
                <option value="">Bölüm Seçilmedi</option>
                {studioChapters.map((c) => (
                  <option key={c.chapter_id} value={c.chapter_id}>
                    #{c.chronological_order} · {c.chapter_label}
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label htmlFor="studio-lang">Kaynak Dil</label>
              <select
                id="studio-lang"
                className="select"
                value={studioLanguage}
                disabled={Boolean(activeJobId)}
                onChange={(e) => setStudioOption("studioLanguage", e.target.value as OcrLanguage)}
              >
                <option value="auto">Otomatik Algıla</option>
                <option value="japanese">Japonca (Manga)</option>
                <option value="korean">Korece (Manhwa)</option>
                <option value="chinese_simplified">Basitleştirilmiş Çince</option>
                <option value="chinese_traditional">Geleneksel Çince</option>
                <option value="english">İngilizce</option>
              </select>
            </div>

            <div className="field">
              <label htmlFor="studio-preset">Kalite Profili</label>
              <select
                id="studio-preset"
                className="select"
                value={studioPreset}
                disabled={Boolean(activeJobId)}
                onChange={(e) => setStudioOption("studioPreset", e.target.value as PipelinePreset)}
              >
                <option value="fast">Hızlı</option>
                <option value="balanced">Dengeli</option>
                <option value="accurate">Yüksek Kalite</option>
              </select>
            </div>
          </div>

          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              fontSize: 11.5,
              color: "var(--text-secondary)",
              padding: "2px 2px",
            }}
          >
            <span>Hedef Dil</span>
            <span className="badge badge-ok">Türkçe</span>
          </div>

          <button
            type="button"
            className="btn btn-sm"
            style={{ justifyContent: "space-between" }}
            onClick={() => setShowAdvanced((v) => !v)}
          >
            <span>Gelişmiş Seçenekler</span>
            {showAdvanced ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
          </button>

          {showAdvanced && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 4 }}>
              <div className="grid-2" style={{ gap: 8 }}>
                <div className="field">
                  <label htmlFor="studio-device">İşlem Cihazı</label>
                  <select
                    id="studio-device"
                    className="select"
                    value={studioDevice}
                    disabled={Boolean(activeJobId)}
                    onChange={(e) =>
                      setStudioOption("studioDevice", e.target.value as ComputeDevice)
                    }
                  >
                    <option value="auto">Otomatik</option>
                    <option value="cpu">CPU</option>
                    <option value="cuda">NVIDIA CUDA</option>
                  </select>
                </div>

                <div className="field">
                  <label htmlFor="studio-font">Türkçe Yazı Tipi</label>
                  <select
                    id="studio-font"
                    className="select"
                    value={studioFontFamily}
                    disabled={Boolean(activeJobId)}
                    onChange={(e) => setStudioOption("studioFontFamily", e.target.value)}
                  >
                    {(uniqueFamilies.length ? uniqueFamilies : ["Balsamiq Sans"]).map((fam) => (
                      <option key={fam} value={fam}>
                        {fam}
                      </option>
                    ))}
                  </select>
                </div>
              </div>

              <div className="field">
                <label htmlFor="studio-profile">Çeviri Üslubu</label>
                <select
                  id="studio-profile"
                  className="select"
                  value={studioProfile}
                  disabled={Boolean(activeJobId)}
                  onChange={(e) =>
                    setStudioOption("studioProfile", e.target.value as TranslationProfile)
                  }
                >
                  <option value="general">Genel Doğal Türkçe</option>
                  <option value="shonen">Shonen (Dinamik)</option>
                  <option value="seinen">Seinen (Ciddi)</option>
                  <option value="romance">Romantik / Dram</option>
                  <option value="webtoon_casual">Webtoon Günlük</option>
                  <option value="action_fantasy">Aksiyon / Fantastik</option>
                  <option value="formal">Resmî</option>
                </select>
              </div>

              <div className="field">
                <label htmlFor="studio-model">Yerel Çeviri Modeli</label>
                <select
                  id="studio-model"
                  className="select"
                  value={studioModelId}
                  disabled={Boolean(activeJobId)}
                  onChange={(e) => setStudioOption("studioModelId", e.target.value)}
                >
                  {(translationModels.length
                    ? translationModels
                    : [
                        {
                          model_id: "hy-mt3-7b-q4-k-m",
                          display_name: "Hy-MT3 7B (Q4_K_M)",
                        },
                      ]
                  ).map((m) => (
                    <option key={m.model_id} value={m.model_id}>
                      {m.display_name}
                    </option>
                  ))}
                </select>
              </div>

              <div className="field">
                <label htmlFor="studio-fmt">Çıktı Formatı</label>
                <select
                  id="studio-fmt"
                  className="select"
                  value={studioOutputFormat}
                  disabled={Boolean(activeJobId)}
                  onChange={(e) =>
                    setStudioOption("studioOutputFormat", e.target.value as DesktopOutputFormat)
                  }
                >
                  <option value="png">PNG (Kayıpsız — Önerilen)</option>
                  <option value="webp_lossless">WebP (Kayıpsız)</option>
                  <option value="jpeg">JPEG</option>
                </select>
              </div>
            </div>
          )}

          <div style={{ display: "flex", gap: 6, marginTop: 4 }}>
            {!activeJobId ? (
              <>
                <button
                  type="button"
                  className="btn btn-primary"
                  style={{ flex: 1 }}
                  disabled={!importedImage || jobStarting}
                  onClick={() => void handleStartWithModelCheck()}
                >
                  <Play size={14} /> {jobStarting ? "Başlatılıyor..." : "Türkçeye Çevir"}
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={!importedImage}
                  onClick={runPreflight}
                  title="Ön Hazırlık Kontrolü"
                >
                  <ShieldCheck size={14} />
                </button>
              </>
            ) : (
              <>
                <button type="button" className="btn" style={{ flex: 1 }} onClick={pauseActiveJob}>
                  <Pause size={14} /> Duraklat
                </button>
                <button
                  type="button"
                  className="btn btn-danger"
                  style={{ flex: 1 }}
                  onClick={cancelActiveJob}
                >
                  <Square size={14} /> İptal Et
                </button>
              </>
            )}
          </div>

          {canResume && selectedJob && (
            <div style={{ display: "flex", gap: 6 }}>
              <button
                type="button"
                className="btn btn-primary"
                style={{ flex: 1 }}
                onClick={() => resumeJob(selectedJob.manifest.job_id)}
              >
                <Play size={14} /> Devam Et
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => retryJob(selectedJob.manifest.job_id)}
              >
                <RotateCcw size={14} /> Yeniden Dene
              </button>
            </div>
          )}
        </div>

        {preflight && (
          <div className={`alert ${preflight.ready_to_run ? "alert-ok" : "alert-warn"}`}>
            <strong>
              {preflight.ready_to_run ? "Ön Kontrol Başarılı" : "Ön Kontrol Eksik Buldu"}
            </strong>
            {preflight.blocking_issues.map((b, i) => (
              <span key={i}>• {b}</span>
            ))}
            {preflight.warnings.slice(0, 2).map((w, i) => (
              <span key={i}>Uyarı: {w}</span>
            ))}
          </div>
        )}

        {(activeJobId || selectedJob) && (
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <strong style={{ fontSize: 12.5 }}>İşlem İlerlemesi</strong>
              <span
                className={jobStatusBadgeClass(
                  activeJobId ? "running" : selectedJob?.state.status
                )}
              >
                {jobStatusLabel(activeJobId ? "running" : selectedJob?.state.status)}
              </span>
            </div>

            <div className="progress-track" role="progressbar" aria-valuenow={progressPct} aria-valuemin={0} aria-valuemax={100}>
              <div className="progress-fill" style={{ width: `${progressPct}%` }} />
            </div>

            <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
              {latestEvent
                ? `${stageLabel(latestEvent.stage)}: ${latestEvent.message}`
                : selectedJob?.result
                  ? `Toplam süre: ${formatDurationMs(selectedJob.result.statistics.total_wall_ms)}`
                  : "İşlem hazır."}
            </div>

            <div className="stage-list">
              {ORDERED_STAGES.map((st) => {
                const rec = selectedJob?.state.stages?.[st];
                const isLiveStage = activeJobId && latestEvent?.stage === st;
                const statusText = isLiveStage
                  ? "Çalışıyor"
                  : rec?.status === "completed" || rec?.status === "completed_with_warnings"
                    ? "Tamam"
                    : rec?.status === "failed"
                      ? "Hata"
                      : "Bekliyor";
                return (
                  <div key={st} className="stage-row">
                    <span>{stageLabel(st)}</span>
                    <span
                      style={{
                        color:
                          statusText === "Tamam"
                            ? "var(--ok)"
                            : statusText === "Çalışıyor"
                              ? "var(--info)"
                              : statusText === "Hata"
                                ? "var(--err)"
                                : "var(--text-muted)",
                        fontWeight: 500,
                      }}
                    >
                      {statusText}
                    </span>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {selectedJob?.result && (
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <strong style={{ fontSize: 12.5, display: "flex", alignItems: "center", gap: 6 }}>
              <CheckCircle2 size={14} color="var(--ok)" /> Sonuç Özeti ve Bütünlük
            </strong>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
              <span>Algılanan metin: {selectedJob.result.statistics.detected_text_regions}</span>
              <span>Çevrilen: {selectedJob.result.statistics.translated_regions}</span>
              <span>Dizilen: {selectedJob.result.statistics.rendered_regions}</span>
              <span>İnceleme: {selectedJob.result.statistics.review_required_regions}</span>
            </div>
            {selectedJob.result.validation && (
              <div style={{ fontSize: 11.5, color: selectedJob.result.validation.passed ? "var(--ok)" : "var(--err)" }}>
                Piksel bütünlüğü:{" "}
                {selectedJob.result.validation.outside_allowed_changed_pixels === 0
                  ? "Doğrulandı (maske dışı 0 piksel değişimi)"
                  : `${selectedJob.result.validation.outside_allowed_changed_pixels} piksel uyarısı`}
              </div>
            )}
            <div style={{ display: "flex", gap: 6, marginTop: 4 }}>
              <button
                type="button"
                className="btn"
                onClick={() =>
                  void useEditorStore.getState().openJobInEditor(selectedJob.manifest.job_id)
                }
              >
                <PenTool size={14} /> Editörde Aç
              </button>
              <button
                type="button"
                className="btn btn-primary"
                style={{ flex: 1 }}
                disabled={!selectedJob.output_preview}
                onClick={handleExport}
              >
                <Download size={14} /> Dışa Aktar
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => tauriApi.revealJobOutput(selectedJob.manifest.job_id)}
                title="Klasörde Göster"
              >
                <FolderOpen size={14} />
              </button>
            </div>
          </div>
        )}
      </aside>

      {missingModelPlan && (
        <div className="modal-backdrop" role="dialog" aria-modal="true">
          <div className="modal-card">
            <h3 style={{ margin: "0 0 8px", fontSize: 15 }}>Eksik Gerekli Modeller</h3>
            <p style={{ margin: "0 0 10px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              Bu çeviri için{" "}
              <strong>
                {missingModelPlan.missing_count + missingModelPlan.corrupted_count} gerekli model
              </strong>{" "}
              eksik veya bozuk.
            </p>
            <div className="grid-2" style={{ marginBottom: 12 }}>
              <div className="stat-card">
                <span className="stat-label">Toplam İndirme Boyutu</span>
                <strong>{formatBytes(missingModelPlan.total_download_bytes)}</strong>
              </div>
              <div className="stat-card">
                <span className="stat-label">Mevcut Boş Disk Alanı</span>
                <strong>
                  {missingModelPlan.available_disk_bytes != null
                    ? formatBytes(missingModelPlan.available_disk_bytes)
                    : "Bilinmiyor"}
                </strong>
              </div>
            </div>
            <ul style={{ margin: "0 0 12px", paddingLeft: 18, fontSize: 12, color: "var(--text-secondary)" }}>
              {missingModelPlan.items
                .filter((i) => i.will_download)
                .map((i) => (
                  <li key={i.model_id}>
                    <strong>{i.display_name}</strong> ({formatBytes(i.download_bytes)})
                  </li>
                ))}
            </ul>
            {!missingModelPlan.has_sufficient_disk_space && (
              <div className="alert alert-err" style={{ marginBottom: 12 }}>
                Yeterli boş disk alanı yok. Depolama Yönetimi ekranından önbellek temizleyin.
              </div>
            )}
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
