import { create } from "zustand";
import { normalizeError, tauriApi } from "../services/tauriApi";
import type {
  AppInfo,
  AppPathsInfo,
  ComputeDevice,
  DesktopError,
  DesktopJobDetail,
  DesktopModelEntry,
  DesktopOutputFormat,
  DesktopSettings,
  FontDescriptor,
  ImportedImageInfo,
  JobFinishedEvent,
  JobListEntry,
  ModelDownloadProgressEvent,
  ModelStorageUsage,
  OcrLanguage,
  PerformanceDiagnosticsSnapshot,
  PipelineEvent,
  PipelinePreset,
  PreflightReport,
  RuntimeStatusSummary,
  ScreenId,
  StartupStatus,
  TranslationProfile,
  WorkerSupervisorSnapshot,
} from "../types/backend";

export interface TelemetryPoint {
  ts: number;
  cpuPct: number;
  ramUsedGiB: number;
  vramUsedGiB: number | null;
}

export interface ToastItem {
  id: string;
  kind: "ok" | "warn" | "err" | "info";
  title: string;
  detail?: string;
}

const MAX_TELEMETRY_SAMPLES = 60;
const MAX_EVENT_LOG = 80;

interface DesktopStoreState {
  screen: ScreenId;
  initialized: boolean;
  appInfo: AppInfo | null;
  paths: AppPathsInfo | null;
  startup: StartupStatus | null;
  runtime: RuntimeStatusSummary | null;
  settings: DesktopSettings | null;
  jobs: JobListEntry[];
  models: DesktopModelEntry[];
  modelStorage: ModelStorageUsage | null;
  fonts: FontDescriptor[];
  telemetry: PerformanceDiagnosticsSnapshot | null;
  telemetryHistory: TelemetryPoint[];
  worker: WorkerSupervisorSnapshot | null;

  // Studio workspace
  importedImage: ImportedImageInfo | null;
  activeJobId: string | null;
  selectedJob: DesktopJobDetail | null;
  preflight: PreflightReport | null;
  stageEvents: PipelineEvent[];
  lastError: DesktopError | null;
  jobStarting: boolean;

  // Studio per-job overrides
  studioLanguage: OcrLanguage;
  studioPreset: PipelinePreset;
  studioProfile: TranslationProfile;
  studioModelId: string;
  studioDevice: ComputeDevice;
  studioFontFamily: string;
  studioOutputFormat: DesktopOutputFormat;
  studioSeriesId: string | null;
  studioChapterId: string | null;

  // Model download live progress keyed by model_id
  downloadProgress: Record<string, ModelDownloadProgressEvent>;

  // Modals & toasts
  shutdownPromptOpen: boolean;
  toasts: ToastItem[];

  // Actions
  setScreen: (screen: ScreenId) => void;
  setStudioOption: <K extends keyof Pick<
    DesktopStoreState,
    | "studioLanguage"
    | "studioPreset"
    | "studioProfile"
    | "studioModelId"
    | "studioDevice"
    | "studioFontFamily"
    | "studioOutputFormat"
    | "studioSeriesId"
    | "studioChapterId"
  >>(
    key: K,
    value: DesktopStoreState[K]
  ) => void;
  pushToast: (kind: ToastItem["kind"], title: string, detail?: string) => void;
  dismissToast: (id: string) => void;
  setShutdownPromptOpen: (open: boolean) => void;
  clearError: () => void;

  bootstrap: () => Promise<void>;
  refreshJobs: () => Promise<void>;
  refreshModels: () => Promise<void>;
  refreshFonts: () => Promise<void>;
  refreshTelemetry: () => Promise<void>;
  importImagePaths: (paths: string[]) => Promise<void>;
  openJobInStudio: (jobId: string) => Promise<void>;
  runPreflight: () => Promise<PreflightReport | null>;
  startTranslation: () => Promise<void>;
  pauseActiveJob: () => Promise<void>;
  cancelActiveJob: () => Promise<void>;
  resumeJob: (jobId: string) => Promise<void>;
  retryJob: (jobId: string, fromStage?: string) => Promise<void>;
  deleteJob: (jobId: string) => Promise<void>;
  exportJobOutput: (jobId: string, destination: string) => Promise<void>;
  saveSettings: (next: DesktopSettings) => Promise<boolean>;
  resetSettings: () => Promise<void>;

  // Event receivers
  handlePipelineEvent: (evt: PipelineEvent) => void;
  handleJobFinished: (evt: JobFinishedEvent) => void;
  handleModelProgress: (evt: ModelDownloadProgressEvent) => void;
  handleModelFinished: (modelId: string, success: boolean, cancelled: boolean, err?: DesktopError | null) => void;
  handleTelemetryUpdate: (snap: PerformanceDiagnosticsSnapshot) => void;
  handleWorkerStatus: (ws: WorkerSupervisorSnapshot) => void;
}

function getInitialScreen(): ScreenId {
  if (typeof window !== "undefined") {
    const w = window as unknown as { __RUHMANGA_INITIAL_SCREEN__?: string };
    const candidate = w.__RUHMANGA_INITIAL_SCREEN__;
    const valid: ScreenId[] = [
      "overview",
      "studio",
      "editor",
      "series",
      "history",
      "models",
      "fonts",
      "performance",
      "settings",
      "diagnostics",
    ];
    if (candidate && valid.includes(candidate as ScreenId)) {
      return candidate as ScreenId;
    }
  }
  return "overview";
}

export const useDesktopStore = create<DesktopStoreState>((set, get) => ({
  screen: getInitialScreen(),
  initialized: false,
  appInfo: null,
  paths: null,
  startup: null,
  runtime: null,
  settings: null,
  jobs: [],
  models: [],
  modelStorage: null,
  fonts: [],
  telemetry: null,
  telemetryHistory: [],
  worker: null,

  importedImage: null,
  activeJobId: null,
  selectedJob: null,
  preflight: null,
  stageEvents: [],
  lastError: null,
  jobStarting: false,

  studioLanguage: "auto",
  studioPreset: "balanced",
  studioProfile: "general",
  studioModelId: "hy-mt3-7b-q4-k-m",
  studioDevice: "auto",
  studioFontFamily: "Balsamiq Sans",
  studioOutputFormat: "png",
  studioSeriesId: null,
  studioChapterId: null,

  downloadProgress: {},
  shutdownPromptOpen: false,
  toasts: [],

  setScreen: (screen) => set({ screen }),
  setStudioOption: (key, value) => set({ [key]: value } as Partial<DesktopStoreState>),
  setShutdownPromptOpen: (open) => set({ shutdownPromptOpen: open }),
  clearError: () => set({ lastError: null }),

  pushToast: (kind, title, detail) => {
    const existing = get().toasts.find(
      (t) => t.kind === kind && t.title === title && t.detail === detail
    );
    if (existing) return;
    const id = `t-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    set((s) => ({ toasts: [...s.toasts.slice(-4), { id, kind, title, detail }] }));
    setTimeout(() => {
      get().dismissToast(id);
    }, 5000);
  },

  dismissToast: (id) =>
    set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),

  bootstrap: async () => {
    try {
      const [appInfo, paths, startup, runtime, settings, jobs, models, modelStorage, fonts, telemetry, worker] =
        await Promise.all([
          tauriApi.getAppInfo(),
          tauriApi.getAppPaths(),
          tauriApi.getStartupStatus(),
          tauriApi.getRuntimeStatus(),
          tauriApi.getSettings(),
          tauriApi.listJobs(),
          tauriApi.listModels(),
          tauriApi.getModelStorageUsage(),
          tauriApi.listFonts(),
          tauriApi.getResourceStatus(),
          tauriApi.getWorkerStatus(),
        ]);

      set({
        initialized: true,
        appInfo,
        paths,
        startup,
        runtime,
        settings,
        jobs,
        models,
        modelStorage,
        fonts,
        telemetry,
        worker,
        studioLanguage: settings.source_language,
        studioPreset: settings.preset,
        studioProfile: settings.translation_profile,
        studioModelId: settings.translation_model_id,
        studioDevice: settings.compute_device,
        studioFontFamily: settings.default_font_family,
        studioOutputFormat: settings.output_format,
      });

      get().handleTelemetryUpdate(telemetry);
      if (startup.settings_recovered && startup.settings_recovery_warning) {
        get().pushToast("warn", "Ayarlar Kurtarıldı", startup.settings_recovery_warning);
      }
    } catch (err) {
      const e = normalizeError(err);
      set({ initialized: true, lastError: e });
      get().pushToast("err", "Başlatma Hatası", e.message);
    }
  },

  refreshJobs: async () => {
    try {
      const jobs = await tauriApi.listJobs();
      set({ jobs });
    } catch (err) {
      get().pushToast("err", "İşlem listesi yenilenemedi", normalizeError(err).message);
    }
  },

  refreshModels: async () => {
    try {
      const [models, modelStorage, startup] = await Promise.all([
        tauriApi.listModels(),
        tauriApi.getModelStorageUsage(),
        tauriApi.getStartupStatus(),
      ]);
      set({ models, modelStorage, startup });
    } catch (err) {
      get().pushToast("err", "Model listesi yenilenemedi", normalizeError(err).message);
    }
  },

  refreshFonts: async () => {
    try {
      const fonts = await tauriApi.listFonts();
      set({ fonts });
    } catch (err) {
      get().pushToast("err", "Font listesi yenilenemedi", normalizeError(err).message);
    }
  },

  refreshTelemetry: async () => {
    try {
      const [telemetry, worker] = await Promise.all([
        tauriApi.getResourceStatus(),
        tauriApi.getWorkerStatus(),
      ]);
      get().handleTelemetryUpdate(telemetry);
      set({ worker });
    } catch {
      // Non-fatal periodic refresh error
    }
  },

  importImagePaths: async (paths) => {
    if (!paths.length) return;
    try {
      const imported = await tauriApi.importInputImages(paths);
      const first = imported[0];
      if (first) {
        set({
          importedImage: first,
          selectedJob: null,
          preflight: null,
          lastError: null,
          stageEvents: [],
          screen: "studio",
        });
        get().pushToast(
          "ok",
          "Görsel Yüklendi",
          `${first.display_name} (${first.width}×${first.height})`
        );
      }
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      get().pushToast("err", "Görsel İçe Aktarılamadı", e.message);
    }
  },

  openJobInStudio: async (jobId) => {
    try {
      const detail = await tauriApi.getJob(jobId);
      set({
        selectedJob: detail,
        importedImage: null,
        lastError: null,
        screen: "studio",
      });
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      get().pushToast("err", "İşlem Açılamadı", e.message);
    }
  },

  runPreflight: async () => {
    const s = get();
    if (!s.importedImage) return null;
    try {
      const rep = await tauriApi.preflightJob({
        image_id: s.importedImage.image_id,
        source_language: s.studioLanguage,
        preset: s.studioPreset,
        translation_profile: s.studioProfile,
        translation_model_id: s.studioModelId,
        compute_device: s.studioDevice,
        font_family: s.studioFontFamily,
        output_format: s.studioOutputFormat,
        series_id: s.studioSeriesId,
        chapter_id: s.studioChapterId,
      });
      set({ preflight: rep });
      return rep;
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      return null;
    }
  },

  startTranslation: async () => {
    const s = get();
    if (!s.importedImage || s.jobStarting || s.activeJobId) return;
    set({ jobStarting: true, lastError: null, stageEvents: [] });
    try {
      const jobId = await tauriApi.createAndStartJob({
        image_id: s.importedImage.image_id,
        source_language: s.studioLanguage,
        preset: s.studioPreset,
        translation_profile: s.studioProfile,
        translation_model_id: s.studioModelId,
        compute_device: s.studioDevice,
        font_family: s.studioFontFamily,
        output_format: s.studioOutputFormat,
        series_id: s.studioSeriesId,
        chapter_id: s.studioChapterId,
      });
      set({ activeJobId: jobId, jobStarting: false });
      get().pushToast("info", "Çeviri Başlatıldı", `İşlem: ${jobId}`);
      await get().refreshJobs();
      const detail = await tauriApi.getJob(jobId);
      set({ selectedJob: detail });
    } catch (err) {
      const e = normalizeError(err);
      set({ jobStarting: false, lastError: e });
      get().pushToast("err", "Çeviri Başlatılamadı", e.message);
    }
  },

  pauseActiveJob: async () => {
    const jobId = get().activeJobId;
    if (!jobId) return;
    try {
      await tauriApi.requestJobPause(jobId);
      get().pushToast("info", "Duraklatma İstendi", "Mevcut aşama kontrol noktasında duraklatılacak.");
    } catch (err) {
      get().pushToast("err", "Duraklatma Hatası", normalizeError(err).message);
    }
  },

  cancelActiveJob: async () => {
    const jobId = get().activeJobId;
    if (!jobId) return;
    try {
      await tauriApi.requestJobCancel(jobId);
      get().pushToast("warn", "İptal İstendi", "İşlem güvenli şekilde iptal ediliyor.");
    } catch (err) {
      get().pushToast("err", "İptal Hatası", normalizeError(err).message);
    }
  },

  resumeJob: async (jobId) => {
    try {
      set({ lastError: null, stageEvents: [] });
      await tauriApi.resumeJob(jobId);
      set({ activeJobId: jobId, screen: "studio" });
      get().pushToast("info", "İşlem Devam Ettiriliyor", `Kontrol noktasından devam: ${jobId}`);
      const detail = await tauriApi.getJob(jobId);
      set({ selectedJob: detail });
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      get().pushToast("err", "Devam Ettirilemedi", e.message);
    }
  },

  retryJob: async (jobId, fromStage) => {
    try {
      set({ lastError: null, stageEvents: [] });
      await tauriApi.retryJob(jobId, fromStage);
      set({ activeJobId: jobId, screen: "studio" });
      get().pushToast("info", "Yeniden Deneniyor", jobId);
      const detail = await tauriApi.getJob(jobId);
      set({ selectedJob: detail });
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      get().pushToast("err", "Yeniden Deneme Başlatılamadı", e.message);
    }
  },

  deleteJob: async (jobId) => {
    try {
      await tauriApi.removeJob(jobId);
      if (get().selectedJob?.manifest.job_id === jobId) {
        set({ selectedJob: null });
      }
      await get().refreshJobs();
      get().pushToast("ok", "İşlem Silindi", "Yalnızca işlem çıktıları silindi; orijinal görsel korundu.");
    } catch (err) {
      get().pushToast("err", "İşlem Silinemedi", normalizeError(err).message);
    }
  },

  exportJobOutput: async (jobId, destination) => {
    try {
      const rep = await tauriApi.saveJobOutput(jobId, destination);
      get().pushToast("ok", "Görsel Dışa Aktarıldı", `${rep.destination_path} (${rep.format})`);
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      get().pushToast("err", "Dışa Aktarma Hatası", e.message);
    }
  },

  saveSettings: async (next) => {
    try {
      const saved = await tauriApi.updateSettings(next);
      set({
        settings: saved,
        studioLanguage: saved.source_language,
        studioPreset: saved.preset,
        studioProfile: saved.translation_profile,
        studioModelId: saved.translation_model_id,
        studioDevice: saved.compute_device,
        studioFontFamily: saved.default_font_family,
        studioOutputFormat: saved.output_format,
      });
      get().pushToast("ok", "Ayarlar Kaydedildi", "Değişiklikler atomik olarak diske yazıldı.");
      return true;
    } catch (err) {
      const e = normalizeError(err);
      set({ lastError: e });
      get().pushToast("err", "Ayarlar Kaydedilemedi", e.message);
      return false;
    }
  },

  resetSettings: async () => {
    try {
      const saved = await tauriApi.resetSettings();
      set({
        settings: saved,
        studioLanguage: saved.source_language,
        studioPreset: saved.preset,
        studioProfile: saved.translation_profile,
        studioModelId: saved.translation_model_id,
        studioDevice: saved.compute_device,
        studioFontFamily: saved.default_font_family,
        studioOutputFormat: saved.output_format,
      });
      get().pushToast("info", "Varsayılan Ayarlar Yüklendi");
    } catch (err) {
      get().pushToast("err", "Ayarlar Sıfırlanamadı", normalizeError(err).message);
    }
  },

  handlePipelineEvent: (evt) => {
    const active = get().activeJobId;
    // Ignore stale events from previous jobs!
    if (active && evt.job_id !== active) return;
    set((s) => ({
      stageEvents: [...s.stageEvents.slice(-(MAX_EVENT_LOG - 1)), evt],
    }));
  },

  handleJobFinished: (evt) => {
    const wasActive = get().activeJobId === evt.job_id;
    set((s) => ({
      activeJobId: wasActive ? null : s.activeJobId,
      lastError: evt.error ?? null,
    }));
    void get().refreshJobs();
    void tauriApi.getJob(evt.job_id).then((detail) => {
      set({ selectedJob: detail });
    }).catch(() => {});

    if (evt.error) {
      get().pushToast("err", "İşlem Tamamlanamadı", evt.error.message);
    } else if (evt.status === "completed" || evt.status === "completed_with_review") {
      get().pushToast("ok", "Çeviri Tamamlandı", `İşlem ${evt.job_id} başarıyla bitti.`);
    } else if (evt.status === "paused") {
      get().pushToast("info", "İşlem Duraklatıldı", "Kaldığınız yerden devam edebilirsiniz.");
    } else if (evt.status === "cancelled") {
      get().pushToast("warn", "İşlem İptal Edildi", evt.job_id);
    }
  },

  handleModelProgress: (evt) => {
    set((s) => ({
      downloadProgress: { ...s.downloadProgress, [evt.model_id]: evt },
    }));
  },

  handleModelFinished: (modelId, success, cancelled, err) => {
    set((s) => {
      const next = { ...s.downloadProgress };
      delete next[modelId];
      return { downloadProgress: next };
    });
    void get().refreshModels();
    if (success) {
      get().pushToast("ok", "Model Doğrulandı", `${modelId} indirildi ve SHA-256 ile doğrulandı.`);
    } else if (cancelled) {
      get().pushToast("info", "İndirme İptal Edildi", modelId);
    } else {
      get().pushToast("err", "Model İndirme Hatası", err?.message ?? modelId);
    }
  },

  handleTelemetryUpdate: (snap) => {
    const gpu0 = snap.telemetry.gpus[0];
    const totalRam = snap.telemetry.total_ram_bytes ?? 0;
    const availRam = snap.telemetry.available_ram_bytes ?? 0;
    const usedRam = Math.max(0, totalRam - availRam);
    const point: TelemetryPoint = {
      ts: snap.timestamp_unix_ms,
      cpuPct: snap.telemetry.cpu_utilization_percent ?? 0,
      ramUsedGiB: usedRam / 1024 ** 3,
      vramUsedGiB:
        gpu0?.used_vram_bytes != null ? gpu0.used_vram_bytes / 1024 ** 3 : null,
    };
    set((s) => ({
      telemetry: snap,
      telemetryHistory: [...s.telemetryHistory.slice(-(MAX_TELEMETRY_SAMPLES - 1)), point],
    }));
  },

  handleWorkerStatus: (ws) => set({ worker: ws }),
}));
