import { Suspense, lazy, useEffect, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  Activity,
  BookMarked,
  FolderKanban,
  History,
  Image as ImageIcon,
  Layers,
  LayoutDashboard,
  PenTool,
  Send,
  Settings,
  ShieldAlert,
  ShieldCheck,
  Type,
  X,
} from "lucide-react";
import { ShutdownModal } from "./components/ShutdownModal";
import { StatusBar } from "./components/StatusBar";
import { batchApi } from "./features/batch/services/batchApi";
import { useBatchStore } from "./features/batch/stores/useBatchStore";
import { editorApi } from "./features/editor/services/editorApi";
import { useEditorStore } from "./features/editor/stores/useEditorStore";
import { useMemoryStore } from "./features/memory/stores/useMemoryStore";
import { publicationApi } from "./features/publication/services/publicationApi";
import { usePublicationStore } from "./features/publication/stores/usePublicationStore";
import { qualityApi } from "./features/quality/services/qualityApi";
import { useQualityStore } from "./features/quality/stores/useQualityStore";
import { OverviewPage } from "./pages/OverviewPage";
import { StudioPage } from "./pages/StudioPage";

const BatchPage = lazy(() =>
  import("./features/batch/BatchPage").then((m) => ({ default: m.BatchPage }))
);
const EditorPage = lazy(() =>
  import("./features/editor/EditorPage").then((m) => ({ default: m.EditorPage }))
);
const SeriesPage = lazy(() =>
  import("./features/memory/SeriesPage").then((m) => ({ default: m.SeriesPage }))
);
const PublicationPage = lazy(() =>
  import("./features/publication/PublicationPage").then((m) => ({ default: m.PublicationPage }))
);
const QualityPage = lazy(() =>
  import("./features/quality/QualityPage").then((m) => ({ default: m.QualityPage }))
);
const DiagnosticsPage = lazy(() =>
  import("./pages/DiagnosticsPage").then((m) => ({ default: m.DiagnosticsPage }))
);
const FontsPage = lazy(() =>
  import("./pages/FontsPage").then((m) => ({ default: m.FontsPage }))
);
const HistoryPage = lazy(() =>
  import("./pages/HistoryPage").then((m) => ({ default: m.HistoryPage }))
);
const ModelsPage = lazy(() =>
  import("./pages/ModelsPage").then((m) => ({ default: m.ModelsPage }))
);
const PerformancePage = lazy(() =>
  import("./pages/PerformancePage").then((m) => ({ default: m.PerformancePage }))
);
const SettingsPage = lazy(() =>
  import("./pages/SettingsPage").then((m) => ({ default: m.SettingsPage }))
);
import { isTauriRuntime, tauriApi } from "./services/tauriApi";
import { useDesktopStore } from "./stores/useDesktopStore";
import type { ScreenId } from "./types/backend";
import type { BatchViewTab } from "./types/batch";
import type { EditorToolId, InspectorTabId } from "./types/editor";
import type { SeriesTabId } from "./types/memory";

const NAV_ITEMS: Array<{ id: ScreenId; label: string; icon: typeof LayoutDashboard }> = [
  { id: "overview", label: "Genel Bakış", icon: LayoutDashboard },
  { id: "studio", label: "Çeviri Stüdyosu", icon: ImageIcon },
  { id: "editor", label: "Görsel Editör", icon: PenTool },
  { id: "batch", label: "Toplu İşlemler", icon: FolderKanban },
  { id: "publication", label: "Yayın Merkezi", icon: Send },
  { id: "quality", label: "Kalite Kontrol", icon: ShieldCheck },
  { id: "series", label: "Seri Kütüphanesi", icon: BookMarked },
  { id: "history", label: "İşlem Geçmişi", icon: History },
  { id: "models", label: "Model Merkezi", icon: Layers },
  { id: "fonts", label: "Font Kütüphanesi", icon: Type },
  { id: "performance", label: "Performans", icon: Activity },
  { id: "settings", label: "Ayarlar", icon: Settings },
  { id: "diagnostics", label: "Sorun Giderme", icon: ShieldAlert },
];

export function App() {
  const screen = useDesktopStore((s) => s.screen);
  const setScreen = useDesktopStore((s) => s.setScreen);
  const appInfo = useDesktopStore((s) => s.appInfo);
  const jobsCount = useDesktopStore((s) => s.jobs.length);
  const toasts = useDesktopStore((s) => s.toasts);
  const dismissToast = useDesktopStore((s) => s.dismissToast);
  const bootstrap = useDesktopStore((s) => s.bootstrap);
  const importImagePaths = useDesktopStore((s) => s.importImagePaths);

  const [isDragActive, setIsDragActive] = useState(false);

  useEffect(() => {
    void (async () => {
      await bootstrap();
      if (!isTauriRuntime()) return;
      try {
        const cfg = await tauriApi.getStartupArgs();
        if (cfg.compare_mode) {
          (window as unknown as { __RUHMANGA_COMPARE_MODE__?: string }).__RUHMANGA_COMPARE_MODE__ =
            cfg.compare_mode;
        }
        if (cfg.screen) useDesktopStore.getState().setScreen(cfg.screen as ScreenId);
        if (cfg.open_batch) {
          useDesktopStore.getState().setScreen("batch");
          await useBatchStore.getState().refreshBatches();
          await useBatchStore.getState().selectBatch(cfg.open_batch);
          if (cfg.batch_tab) {
            useBatchStore.getState().setActiveTab(cfg.batch_tab as BatchViewTab);
          }
        } else if (cfg.open_batch_wizard) {
          useDesktopStore.getState().setScreen("batch");
          useBatchStore.getState().openWizard(null);
        } else if (cfg.open_series) {
          useDesktopStore.getState().setScreen("series");
          await useMemoryStore
            .getState()
            .openSeries(cfg.open_series, (cfg.series_tab as SeriesTabId | undefined) ?? "overview");
        } else if (cfg.open_editor_job) {
          await useEditorStore.getState().openJobInEditor(cfg.open_editor_job);
          if (cfg.editor_tab) {
            useEditorStore.getState().setInspectorTab(cfg.editor_tab as InspectorTabId);
          }
          if (cfg.editor_tool) {
            useEditorStore.getState().setActiveTool(cfg.editor_tool as EditorToolId);
          }
          if (cfg.show_mask) {
            useEditorStore.getState().setOverlayFlag("showMaskOverlay", true);
          }
        } else if (cfg.open_job) {
          await useDesktopStore.getState().openJobInStudio(cfg.open_job);
        } else if (cfg.open_image) {
          useDesktopStore.getState().setScreen("studio");
          await useDesktopStore.getState().importImagePaths([cfg.open_image]);
          if (cfg.start_job && useDesktopStore.getState().importedImage) {
            await useDesktopStore.getState().startTranslation();
          }
        }
      } catch {
        // Ignore if startup args unavailable
      }
    })();
  }, [bootstrap]);

  // StrictMode-safe Tauri backend event subscriptions + native OS drag-and-drop
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const subscribe = async () => {
      const store = useDesktopStore.getState();
      const subs = await Promise.all([
        tauriApi.listenPipelineEvent((e) => store.handlePipelineEvent(e)),
        tauriApi.listenJobFinished((e) => store.handleJobFinished(e)),
        tauriApi.listenModelProgress((e) => store.handleModelProgress(e)),
        tauriApi.listenModelFinished((e) =>
          store.handleModelFinished(e.model_id, e.success, e.cancelled, e.error)
        ),
        tauriApi.listenTelemetry((snap) => store.handleTelemetryUpdate(snap)),
        tauriApi.listenWorkerStatus((ws) => store.handleWorkerStatus(ws)),
        tauriApi.listenCloseRequested(() => store.setShutdownPromptOpen(true)),
        editorApi.listenAiCandidate((evt) => useEditorStore.getState().handleAiEvent(evt)),
        batchApi.listenBatchEvent((evt) => useBatchStore.getState().handleBatchEvent(evt)),
        batchApi.listenBatchFinished((evt) => useBatchStore.getState().handleBatchFinished(evt)),
        publicationApi.listenPublicationEvent((evt) =>
          usePublicationStore.getState().handlePublicationEvent(evt)
        ),
        publicationApi.listenPublicationFinished((evt) =>
          usePublicationStore.getState().handlePublicationFinished(evt)
        ),
        qualityApi.listenQualityEvent((evt) =>
          useQualityStore.getState().handleQualityEvent(evt)
        ),
        qualityApi.listenQualityFinished((evt) =>
          useQualityStore.getState().handleQualityFinished(evt)
        ),
        getCurrentWebview().onDragDropEvent((event) => {
          if (event.payload.type === "enter" || event.payload.type === "over") {
            setIsDragActive(true);
          } else if (event.payload.type === "leave") {
            setIsDragActive(false);
          } else if (event.payload.type === "drop") {
            setIsDragActive(false);
            if (event.payload.paths.length > 0) {
              void useDesktopStore.getState().importImagePaths(event.payload.paths);
            }
          }
        }),
      ]);

      if (disposed) {
        subs.forEach((u) => u());
      } else {
        unlisteners.push(...subs);
      }
    };

    void subscribe();
    return () => {
      disposed = true;
      unlisteners.forEach((u) => u());
    };
  }, []);

  // Global keyboard shortcuts (Ctrl+O open image, Esc close modal)
  useEffect(() => {
    const onKey = async (e: KeyboardEvent) => {
      if (e.ctrlKey && e.key.toLowerCase() === "o") {
        e.preventDefault();
        const paths = await tauriApi.openImageDialog();
        if (paths.length) await importImagePaths(paths);
      } else if (e.key === "Escape") {
        useDesktopStore.getState().setShutdownPromptOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [importImagePaths]);

  return (
    <div className="app-shell">
      <nav className="sidebar" aria-label="Ana Menü">
        <div className="brand-header">
          <div className="brand-mark" aria-hidden="true">
            RM
          </div>
          <div>
            <div className="brand-title">RuhManga Studio</div>
            <div className="brand-subtitle">v{appInfo?.version ?? "0.1.0"} · Yerel AI</div>
          </div>
        </div>

        <div className="nav-list">
          {NAV_ITEMS.map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              type="button"
              className={`nav-item ${screen === id ? "active" : ""}`}
              aria-current={screen === id ? "page" : undefined}
              onClick={() => setScreen(id)}
            >
              <Icon size={16} />
              <span>{label}</span>
              {id === "history" && jobsCount > 0 && <span className="nav-badge">{jobsCount}</span>}
            </button>
          ))}
        </div>

        <div style={{ padding: "8px 8px 2px", fontSize: 11, color: "var(--text-muted)" }}>
          %100 Yerel · Çevrimdışı
        </div>
      </nav>

      <main className="main-content">
        <Suspense
          fallback={
            <div style={{ padding: 24, fontSize: 13, color: "var(--text-secondary)" }}>
              Ekran yükleniyor...
            </div>
          }
        >
          {screen === "overview" && <OverviewPage />}
          {screen === "studio" && <StudioPage isDragActive={isDragActive} />}
          {screen === "editor" && <EditorPage />}
          {screen === "batch" && <BatchPage />}
          {screen === "publication" && <PublicationPage />}
          {screen === "quality" && <QualityPage />}
          {screen === "series" && <SeriesPage />}
          {screen === "history" && <HistoryPage />}
          {screen === "models" && <ModelsPage />}
          {screen === "fonts" && <FontsPage />}
          {screen === "performance" && <PerformancePage />}
          {screen === "settings" && <SettingsPage />}
          {screen === "diagnostics" && <DiagnosticsPage />}
        </Suspense>
      </main>

      <StatusBar />
      <ShutdownModal />

      {toasts.length > 0 && (
        <div className="toast-stack" aria-live="polite">
          {toasts.map((t) => (
            <div key={t.id} className="toast">
              <div>
                <div style={{ fontWeight: 600, fontSize: 12.5 }}>{t.title}</div>
                {t.detail && (
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2 }}>
                    {t.detail}
                  </div>
                )}
              </div>
              <button
                type="button"
                className="btn btn-sm"
                style={{ padding: "0 5px", height: 22 }}
                aria-label="Bildirimi kapat"
                onClick={() => dismissToast(t.id)}
              >
                <X size={12} />
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
