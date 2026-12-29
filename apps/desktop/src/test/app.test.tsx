import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../services/tauriApi", () => {
  return {
    isTauriRuntime: () => false,
    buildPreviewUrl: (p?: { preview_id: string } | null) =>
      p ? `http://ruhmanga-preview.localhost/${p.preview_id}` : null,
    normalizeError: (e: unknown) =>
      typeof e === "object" && e !== null && "message" in e
        ? (e as { code: string; message: string; recoverable: boolean })
        : { code: "err", message: String(e), recoverable: true },
    tauriApi: {
      getAppInfo: vi.fn().mockResolvedValue({
        name: "RuhManga AI Studio",
        version: "0.1.0",
        settings_schema_version: 1,
        os: "windows",
        arch: "x86_64",
        offline_capable: true,
        isolated_vision_worker: true,
        ui_language: "tr",
      }),
      getAppPaths: vi.fn().mockResolvedValue({
        app_data_dir: "C:\\Data\\RuhManga",
        models_dir: "C:\\Data\\models",
        jobs_dir: "C:\\Data\\jobs",
        cache_dir: "C:\\Data\\cache",
        previews_dir: "C:\\Data\\previews",
        settings_file: "C:\\Data\\settings\\desktop-settings.json",
        shared_with_cli: true,
      }),
      getStartupStatus: vi.fn().mockResolvedValue({
        ready_for_offline_translation: true,
        settings_recovered: false,
        vision_worker_available: true,
        onnx_runtime_available: true,
        llama_server_available: true,
        cuda_driver_detected: true,
        cuda_cudnn9_detected: false,
        verified_models_count: 8,
        total_registered_models: 14,
        turkish_fonts_ready_count: 7,
        interrupted_jobs_count: 1,
        checks: [
          {
            id: "vision_worker",
            category: "Çalışma Zamanı",
            title: "Yalıtılmış Vision Worker İkili Dosyası",
            status: "ok",
            detail: "Hazır",
          },
        ],
      }),
      getRuntimeStatus: vi.fn().mockResolvedValue({
        onnx_runtime_found: true,
        vision_worker_found: true,
        llama_server_found: true,
        cuda_driver_detected: true,
        cuda_runtime_detected: true,
        cuda_cudnn9_detected: false,
        onnx_loaded_in_main_process: false,
        recommended_vision_device: "CPU",
        recommended_translation_device: "CUDA",
        effective_profile: "Gpu12GbPlus",
      }),
      getSettings: vi.fn().mockResolvedValue({
        schema_version: 1,
        ui_language: "tr",
        theme: "dark",
        source_language: "auto",
        preset: "balanced",
        translation_profile: "general",
        translation_model_id: "hy-mt3-7b-q4-k-m",
        compute_device: "auto",
        hardware_profile: "auto",
        execution_mode: "isolated_worker",
        failure_policy: "preserve_and_review",
        default_font_family: "Balsamiq Sans",
        include_system_fonts: false,
        output_format: "png",
        jpeg_quality: 92,
        cache_enabled: true,
        checkpoint_enabled: true,
        debug_outputs_enabled: false,
        keep_vision_worker_warm: true,
        retain_translation_server: true,
        vram_budget_ratio: 0.78,
        ram_budget_ratio: 0.72,
        max_cpu_threads: null,
        telemetry_poll_interval_ms: 2000,
        offline_mode_strict: false,
        confirm_before_delete_job: true,
        default_export_dir: null,
        external_api_enabled: false,
      }),
      listJobs: vi.fn().mockResolvedValue([
        {
          job_id: "job-1001",
          status: "completed",
          source_input_path: "C:\\Manga\\sayfa_01.png",
          target_output_path: "C:\\Out\\sayfa_01_tr.png",
          image_width: 960,
          image_height: 1400,
          created_unix_ms: 1730000000000,
          updated_unix_ms: 1730000050000,
        },
      ]),
      listModels: vi.fn().mockResolvedValue([
        {
          model_id: "comic-text-bubble-rtdetr-v2-fp32",
          display_name: "RT-DETR v2 Detector",
          kind: "Detection",
          precision: "Fp32",
          format: "Onnx",
          revision: "4269a0e53d40",
          license: "Apache-2.0",
          total_size_bytes: 168481531,
          installed_bytes: 168481531,
          status: "verified",
          downloading: false,
          active_in_worker: false,
          file_count: 1,
          primary_filename: "detector.onnx",
          source_repo: "ogkalu/comic-text-and-bubble-detector",
          local_dir: "C:\\Data\\models\\comic-text-bubble-rtdetr-v2-fp32",
        },
      ]),
      getModelStorageUsage: vi.fn().mockResolvedValue({
        models_dir: "C:\\Data\\models",
        total_installed_bytes: 7300000000,
        verified_count: 8,
        installed_or_partial_count: 8,
        total_registered_count: 14,
      }),
      getStorageReport: vi.fn().mockResolvedValue({
        models_bytes: 7300000000,
        jobs_bytes: 17000000,
        pipeline_cache_bytes: 10485760,
        previews_bytes: 2097152,
        previews_file_count: 12,
        unreferenced_preview_files: 4,
        unreferenced_preview_bytes: 524288,
        database_bytes: 819200,
        free_disk_bytes: 40000000000,
        min_free_disk_reserve_bytes: 10737418240,
        low_disk_warning: false,
        preview_cache_max_files: 256,
        preview_cache_max_bytes: 268435456,
        pipeline_cache_max_bytes: 2147483648,
      }),
      clearUnreferencedPreviewCache: vi
        .fn()
        .mockResolvedValue({ removed_files: 4, freed_bytes: 524288 }),
      clearPipelineStageCache: vi
        .fn()
        .mockResolvedValue({ removed_entries: 6, freed_bytes: 10485760 }),
      listFonts: vi.fn().mockResolvedValue([
        {
          family: "Balsamiq Sans",
          weight: 400,
          slant: "Normal",
          source: "Bundled",
          license: "OFL-1.1",
          coverage: {
            turkish_core_complete: true,
            missing_core_chars: [],
            punctuation_complete: true,
            missing_punctuation_chars: [],
          },
        },
      ]),
      renderFontPreview: vi.fn().mockResolvedValue({
        requested_family: "Balsamiq Sans",
        resolved_family: "Balsamiq Sans",
        fallback_used: false,
        missing_chars: [],
        preview: {
          preview_id: "prv-font-1234",
          url_path: "/prv-font-1234",
          source_width: 680,
          source_height: 220,
          preview_width: 680,
          preview_height: 220,
          scale_factor: 1,
          downscaled: false,
          byte_size: 8420,
        },
      }),
      getResourceStatus: vi.fn().mockResolvedValue({
        timestamp_unix_ms: 1730000050000,
        active_worker_state: "Idle",
        requested_device: "CPU",
        memory_pressure: "Normal",
        worker_restart_count: 0,
        oom_recovery_count: 0,
        model_lifecycle: { resident_count: 0, total_loads: 0, total_evictions: 0, entries: [] },
        telemetry: {
          timestamp_unix_ms: 1730000050000,
          cpu_utilization_percent: 14.5,
          total_ram_bytes: 16 * 1024 ** 3,
          available_ram_bytes: 9 * 1024 ** 3,
          parent_process_memory: {
            pid: 1234,
            state: "measured",
            working_set_bytes: 64 * 1024 ** 2,
            private_commit_bytes: 48 * 1024 ** 2,
          },
          gpus: [
            {
              device_index: 0,
              name: "NVIDIA GeForce RTX 3060",
              total_vram_bytes: 12 * 1024 ** 3,
              used_vram_bytes: 1.5 * 1024 ** 3,
              free_vram_bytes: 10.5 * 1024 ** 3,
              gpu_utilization_percent: 4,
              temperature_celsius: 41,
              per_process_vram_state: "unavailable",
              wddm_limitation_note: "WDDM driver reports N/A",
            },
          ],
        },
      }),
      getWorkerStatus: vi.fn().mockResolvedValue({
        state: "Idle",
        active_pid: null,
        restart_count: 0,
        completed_requests: 0,
        failed_requests: 0,
      }),
      getDiagnostics: vi.fn().mockResolvedValue({
        generated_unix_ms: 1730000050000,
        total_jobs: 1,
        interrupted_jobs: 0,
        checks: [
          {
            id: "vision_worker",
            category: "Çalışma Zamanı",
            title: "Yalıtılmış Vision Worker İkili Dosyası",
            status: "ok",
            detail: "Hazır",
          },
        ],
        runtime: {
          onnx_loaded_in_main_process: false,
          cuda_cudnn9_detected: false,
          cuda_driver_detected: true,
          recommended_translation_device: "CUDA",
        },
      }),
      updateSettings: vi.fn().mockImplementation(async (s) => s),
      openImageDialog: vi.fn().mockResolvedValue([]),
      openFontDialog: vi.fn().mockResolvedValue(null),
      saveImageDialog: vi.fn().mockResolvedValue(null),
      saveDiagnosticsDialog: vi.fn().mockResolvedValue(null),
    },
  };
});

import { App } from "../App";
import { useDesktopStore } from "../stores/useDesktopStore";

describe("RuhManga AI Studio Desktop Frontend", () => {
  beforeEach(() => {
    useDesktopStore.setState({
      screen: "overview",
      activeJobId: null,
      stageEvents: [],
      lastError: null,
      shutdownPromptOpen: false,
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders Turkish navigation, overview readiness, and status bar", async () => {
    render(<App />);
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "Genel Bakış" })).toBeInTheDocument();
    });
    expect(screen.getByText("RuhManga Studio")).toBeInTheDocument();
    expect(screen.getByText(/NVIDIA GeForce RTX 3060/)).toBeInTheDocument();
    expect(screen.getByLabelText("Durum Çubuğu")).toBeInTheDocument();
  });

  it("navigates across all primary screens cleanly", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByText("Çeviri Stüdyosu")).toBeInTheDocument());

    // Collapsible sidebar toggle works cleanly
    fireEvent.click(screen.getByRole("button", { name: "Kenar Çubuğunu Daralt" }));
    expect(screen.getByRole("button", { name: "Kenar Çubuğunu Genişlet" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Kenar Çubuğunu Genişlet" }));

    fireEvent.click(screen.getByRole("button", { name: "Çeviri Stüdyosu" }));
    expect(screen.getByText("Manga veya Webtoon Görseli Yükleyin")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: /İşlem Geçmişi/ }));
    expect(await screen.findByText("sayfa_01.png")).toBeInTheDocument();

    // Settings hub hosts Genel, Model Merkezi, Donanım, Font Kütüphanesi, Sorun Giderme ve Hakkında
    fireEvent.click(screen.getByRole("button", { name: "Ayarlar" }));
    expect(await screen.findByRole("button", { name: "Ayarları Kaydet" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Model Merkezi" }));
    expect(await screen.findByText("RT-DETR v2 Detector")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Font Kütüphanesi" }));
    await waitFor(() =>
      expect(screen.getAllByText("Balsamiq Sans").length).toBeGreaterThanOrEqual(1)
    );
    expect(screen.getByText("Tam Türkçe")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Donanım" }));
    expect(await screen.findByText(/WDDM driver reports N\/A/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Sorun Giderme ve Hakkında" }));
    await waitFor(() => expect(screen.getByText("Doğrulandı (Yalıtılmış)")).toBeInTheDocument());

    // Toast deduplication prevents identical error spam
    act(() => {
      useDesktopStore.getState().pushToast("err", "Aynı Hata", "Detay");
      useDesktopStore.getState().pushToast("err", "Aynı Hata", "Detay");
    });
    expect(useDesktopStore.getState().toasts.filter((t) => t.title === "Aynı Hata")).toHaveLength(
      1
    );
  });

  it("ignores stale pipeline events from non-active jobs and renders shutdown modal when prompted", async () => {
    render(<App />);
    act(() => {
      useDesktopStore.setState({ activeJobId: "job-active" });
      useDesktopStore.getState().handlePipelineEvent({
        event_id: 1,
        job_id: "job-stale",
        timestamp_unix_ms: 100,
        stage: "detect",
        event_type: "stage_started",
        progress_is_estimate: true,
        estimated_progress_ratio: 0.5,
        message: "stale",
      });
    });
    expect(useDesktopStore.getState().stageEvents).toHaveLength(0);

    act(() => {
      useDesktopStore.getState().handlePipelineEvent({
        event_id: 2,
        job_id: "job-active",
        timestamp_unix_ms: 101,
        stage: "detect",
        event_type: "stage_started",
        progress_is_estimate: true,
        estimated_progress_ratio: 0.25,
        message: "active",
      });
    });
    expect(useDesktopStore.getState().stageEvents).toHaveLength(1);

    act(() => {
      useDesktopStore.getState().setShutdownPromptOpen(true);
    });
    await waitFor(() => {
      expect(screen.getByText("Aktif Çeviri İşlemi Devam Ediyor")).toBeInTheDocument();
    });
  });

  it("displays actionable Turkish error recovery alert when a model is missing", async () => {
    render(<App />);
    act(() => {
      useDesktopStore.setState({
        screen: "studio",
        lastError: {
          code: "model_not_installed",
          message: "Model yerel olarak kurulu değil.",
          suggested_action: "Model Merkezi üzerinden modeli indirin.",
          recoverable: true,
        },
      });
    });
    await waitFor(() => {
      expect(screen.getByRole("alert")).toBeInTheDocument();
    });
    expect(screen.getByText("Model yerel olarak kurulu değil.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Model Merkezini Aç" }));
    expect(await screen.findByRole("heading", { name: "Model Merkezi" })).toBeInTheDocument();
  });
});
