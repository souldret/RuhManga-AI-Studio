import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AppInfo,
  AppPathsInfo,
  BulkJobDeleteMode,
  BulkJobDeletePlan,
  BulkJobDeleteReport,
  CreateJobInput,
  DesktopDiagnosticsBundle,
  DesktopError,
  DesktopJobDetail,
  DesktopModelEntry,
  DesktopOutputFormat,
  DesktopSettings,
  DesktopStorageReport,
  ExportOutputReport,
  FontDescriptor,
  FontPreviewOutput,
  GpuAccelerationTestReport,
  ImportedImageInfo,
  JobFinishedEvent,
  JobListEntry,
  JobStorageSummary,
  ModelDownloadFinishedEvent,
  ModelDownloadProgressEvent,
  ModelInstallPlan,
  ModelStorageUsage,
  PerformanceDiagnosticsSnapshot,
  PipelineEvent,
  PreflightReport,
  PreviewCacheClearReport,
  PreviewDescriptor,
  RuntimeStatusSummary,
  SettingsValidationReport,
  StageCacheClearReport,
  StartupStatus,
  WorkerSupervisorSnapshot,
} from "../types/backend";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** Builds the Windows WebView2 custom-protocol URL for a validated opaque preview handle. */
export function buildPreviewUrl(preview?: PreviewDescriptor | null): string | null {
  if (!preview?.preview_id) return null;
  return `http://ruhmanga-preview.localhost/${encodeURIComponent(preview.preview_id)}`;
}

export function normalizeError(err: unknown): DesktopError {
  if (typeof err === "object" && err !== null && "message" in err && "code" in err) {
    return err as DesktopError;
  }
  if (typeof err === "string") {
    return {
      code: "ipc_error",
      message: err,
      recoverable: true,
    };
  }
  if (err instanceof Error) {
    return {
      code: "frontend_error",
      message: err.message,
      recoverable: true,
    };
  }
  return {
    code: "unknown_error",
    message: "Beklenmeyen bir hata oluştu.",
    recoverable: true,
  };
}

export interface StartupCliArgs {
  screen?: string | null;
  open_image?: string | null;
  open_job?: string | null;
  open_editor_job?: string | null;
  open_series?: string | null;
  open_batch?: string | null;
  open_batch_wizard?: boolean;
  batch_tab?: string | null;
  series_tab?: string | null;
  editor_tab?: string | null;
  editor_tool?: string | null;
  show_mask?: boolean;
  compare_mode?: "original" | "translated" | "side_by_side" | "slider" | null;
  start_job?: boolean;
}

export const tauriApi = {
  getAppInfo: () => invoke<AppInfo>("get_app_info"),
  getStartupArgs: () => invoke<StartupCliArgs>("get_startup_args"),
  getStartupStatus: () => invoke<StartupStatus>("get_startup_status"),
  testGpuAcceleration: () => invoke<GpuAccelerationTestReport>("test_gpu_acceleration"),
  getAppPaths: () => invoke<AppPathsInfo>("get_app_paths"),

  importInputImages: (paths: string[]) =>
    invoke<ImportedImageInfo[]>("import_input_images", { paths }),
  getImagePreview: (imageId: string, maxEdge?: number) =>
    invoke<PreviewDescriptor>("get_image_preview", { imageId, maxEdge }),
  saveJobOutput: (
    jobId: string,
    destination: string,
    format?: DesktopOutputFormat,
    jpegQuality?: number
  ) =>
    invoke<ExportOutputReport>("save_job_output", {
      jobId,
      destination,
      format,
      jpegQuality,
    }),
  revealJobOutput: (jobId: string) => invoke<string>("reveal_job_output", { jobId }),

  preflightJob: (input: CreateJobInput) => invoke<PreflightReport>("preflight_job", { input }),
  createAndStartJob: (input: CreateJobInput) => invoke<string>("create_and_start_job", { input }),
  getJob: (jobId: string) => invoke<DesktopJobDetail>("get_job", { jobId }),
  listJobs: () => invoke<JobListEntry[]>("list_jobs"),
  requestJobPause: (jobId: string) => invoke<void>("request_job_pause", { jobId }),
  requestJobCancel: (jobId: string) => invoke<void>("request_job_cancel", { jobId }),
  resumeJob: (jobId: string) => invoke<string>("resume_job", { jobId }),
  retryJob: (jobId: string, fromStage?: string) =>
    invoke<string>("retry_job", { jobId, fromStage }),
  removeJob: (jobId: string) => invoke<void>("remove_job", { jobId }),
  getJobsStorageSummary: (jobIds: string[]) =>
    invoke<JobStorageSummary[]>("get_jobs_storage_summary", { jobIds }),
  planBulkJobDelete: (jobIds: string[], mode: BulkJobDeleteMode) =>
    invoke<BulkJobDeletePlan>("plan_bulk_job_delete", { jobIds, mode }),
  executeBulkJobDelete: (jobIds: string[], mode: BulkJobDeleteMode) =>
    invoke<BulkJobDeleteReport>("execute_bulk_job_delete", { jobIds, mode }),

  listModels: () => invoke<DesktopModelEntry[]>("list_models"),
  downloadModel: (modelId: string, force = false) =>
    invoke<void>("download_model", { modelId, force }),
  cancelModelDownload: (modelId: string) =>
    invoke<void>("cancel_model_download", { modelId }),
  planModelInstall: (params?: {
    sourceLanguage?: string;
    scope?: "current_language" | "all_languages" | "repair";
    translationModelId?: string;
  }) =>
    invoke<ModelInstallPlan>("plan_model_install", {
      sourceLanguage: params?.sourceLanguage ?? null,
      scope: params?.scope ?? null,
      translationModelId: params?.translationModelId ?? null,
    }),
  startModelInstallQueue: (modelIds: string[], forceCorrupted = true) =>
    invoke<string[]>("start_model_install_queue", { modelIds, forceCorrupted }),
  cancelAllModelDownloads: () => invoke<number>("cancel_all_model_downloads"),
  verifyModel: (modelId: string) => invoke<unknown>("verify_model", { modelId }),
  removeModel: (modelId: string) => invoke<void>("remove_model", { modelId }),
  getModelStorageUsage: () => invoke<ModelStorageUsage>("get_model_storage_usage"),
  getStorageReport: () => invoke<DesktopStorageReport>("get_storage_report"),
  clearUnreferencedPreviewCache: () =>
    invoke<PreviewCacheClearReport>("clear_unreferenced_preview_cache"),
  clearPipelineStageCache: () =>
    invoke<StageCacheClearReport>("clear_pipeline_stage_cache"),

  listFonts: (includeSystemFonts?: boolean) =>
    invoke<FontDescriptor[]>("list_fonts", { includeSystemFonts }),
  importFont: (sourcePath: string) => invoke<FontDescriptor>("import_font", { sourcePath }),
  renderFontPreview: (family: string, sampleText?: string) =>
    invoke<FontPreviewOutput>("render_font_preview", { family, sampleText }),

  getResourceStatus: () => invoke<PerformanceDiagnosticsSnapshot>("get_resource_status"),
  getWorkerStatus: () => invoke<WorkerSupervisorSnapshot>("get_worker_status"),
  getRuntimeStatus: () => invoke<RuntimeStatusSummary>("get_runtime_status"),
  getDiagnostics: () => invoke<DesktopDiagnosticsBundle>("get_diagnostics"),
  exportDiagnosticsReport: (destination: string) =>
    invoke<string>("export_diagnostics_report", { destination }),

  getSettings: () => invoke<DesktopSettings>("get_settings"),
  validateSettings: (settings: DesktopSettings) =>
    invoke<SettingsValidationReport>("validate_settings", { settings }),
  updateSettings: (settings: DesktopSettings) =>
    invoke<DesktopSettings>("update_settings", { settings }),
  resetSettings: () => invoke<DesktopSettings>("reset_settings"),

  hasActiveJob: () => invoke<boolean>("has_active_job"),
  pauseAndShutdownApplication: () => invoke<unknown>("pause_and_shutdown_application"),
  shutdownApplication: () => invoke<unknown>("shutdown_application"),

  openImageDialog: async (): Promise<string[]> => {
    const selected = await open({
      title: "Manga veya Webtoon Görseli Seç",
      multiple: false,
      filters: [{ name: "Görseller", extensions: ["png", "jpg", "jpeg", "webp"] }],
    });
    if (!selected) return [];
    return Array.isArray(selected) ? selected : [selected];
  },

  openFontDialog: async (): Promise<string | null> => {
    const selected = await open({
      title: "Yerel Yazı Tipi Dosyası Seç (.ttf / .otf)",
      multiple: false,
      filters: [{ name: "Yazı Tipleri", extensions: ["ttf", "otf", "ttc"] }],
    });
    if (!selected) return null;
    return Array.isArray(selected) ? selected[0] ?? null : selected;
  },

  saveImageDialog: async (defaultName: string): Promise<string | null> => {
    return save({
      title: "Çevrilmiş Görseli Dışa Aktar",
      defaultPath: defaultName,
      filters: [
        { name: "PNG (Kayıpsız)", extensions: ["png"] },
        { name: "WebP (Kayıpsız)", extensions: ["webp"] },
        { name: "JPEG", extensions: ["jpg", "jpeg"] },
      ],
    });
  },

  saveDiagnosticsDialog: async (): Promise<string | null> => {
    return save({
      title: "Tanılama Raporunu Kaydet",
      defaultPath: "ruhmanga-diagnostics.json",
      filters: [{ name: "JSON Raporu", extensions: ["json"] }],
    });
  },

  listenPipelineEvent: (cb: (e: PipelineEvent) => void): Promise<UnlistenFn> =>
    listen<PipelineEvent>("pipeline://event", (ev) => cb(ev.payload)),
  listenJobFinished: (cb: (e: JobFinishedEvent) => void): Promise<UnlistenFn> =>
    listen<JobFinishedEvent>("job://finished", (ev) => cb(ev.payload)),
  listenModelProgress: (cb: (e: ModelDownloadProgressEvent) => void): Promise<UnlistenFn> =>
    listen<ModelDownloadProgressEvent>("model://download-progress", (ev) => cb(ev.payload)),
  listenModelFinished: (cb: (e: ModelDownloadFinishedEvent) => void): Promise<UnlistenFn> =>
    listen<ModelDownloadFinishedEvent>("model://download-finished", (ev) => cb(ev.payload)),
  listenTelemetry: (cb: (e: PerformanceDiagnosticsSnapshot) => void): Promise<UnlistenFn> =>
    listen<PerformanceDiagnosticsSnapshot>("telemetry://update", (ev) => cb(ev.payload)),
  listenWorkerStatus: (cb: (e: WorkerSupervisorSnapshot) => void): Promise<UnlistenFn> =>
    listen<WorkerSupervisorSnapshot>("worker://status", (ev) => cb(ev.payload)),
  listenCloseRequested: (
    cb: (e: { active_job_id?: string | null; active_batch_id?: string | null }) => void
  ): Promise<UnlistenFn> =>
    listen<{ active_job_id?: string | null; active_batch_id?: string | null }>(
      "app://close-requested",
      (ev) => cb(ev.payload)
    ),
};
