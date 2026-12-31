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
  PanelLeftClose,
  PanelLeftOpen,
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
import { isTauriRuntime, tauriApi } from "./services/tauriApi";
import { useDesktopStore } from "./stores/useDesktopStore";
import type { ScreenId } from "./types/backend";
import type { BatchViewTab } from "./types/batch";
import type { EditorToolId, InspectorTabId } from "./types/editor";
import type { SeriesTabId } from "./types/memory";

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

type NavGroupId = "studio_group" | "series" | "batch" | "publication" | "settings_group";

const STUDIO_GROUP_SCREENS: ScreenId[] = ["studio", "editor", "quality", "history", "overview"];
const SETTINGS_GROUP_SCREENS: ScreenId[] = [
  "settings",
  "models",
  "performance",
  "fonts",
  "diagnostics",
];

function groupForScreen(screen: ScreenId): NavGroupId {
  if (STUDIO_GROUP_SCREENS.includes(screen)) return "studio_group";
  if (SETTINGS_GROUP_SCREENS.includes(screen)) return "settings_group";
  if (screen === "series") return "series";
  if (screen === "batch") return "batch";
  return "publication";
}

const PRIMARY_NAV: Array<{
  group: NavGroupId;
  target: ScreenId;
  label: string;
  icon: typeof ImageIcon;
}> = [
  { group: "studio_group", target: "studio", label: "Çeviri Stüdyosu", icon: ImageIcon },
  { group: "series", target: "series", label: "Serilerim", icon: BookMarked },
  { group: "batch", target: "batch", label: "Toplu İşlemler", icon: FolderKanban },
  { group: "publication", target: "publication", label: "Yayın Merkezi", icon: Send },
];

const STUDIO_SUBTABS: Array<{ id: ScreenId; label: string; icon: typeof ImageIcon }> = [
  { id: "studio", label: "Stüdyo", icon: ImageIcon },
  { id: "editor", label: "Görsel Editör", icon: PenTool },
  { id: "quality", label: "Kalite Kontrol", icon: ShieldCheck },
  { id: "history", label: "İşlem Geçmişi", icon: History },
  { id: "overview", label: "Genel Bakış", icon: LayoutDashboard },
];

const SETTINGS_SUBTABS: Array<{ id: ScreenId; label: string; icon: typeof Settings }> = [
  { id: "settings", label: "Genel ve Depolama", icon: Settings },
  { id: "models", label: "Model Merkezi", icon: Layers },
  { id: "performance", label: "Donanım", icon: Activity },
  { id: "fonts", label: "Font Kütüphanesi", icon: Type },
  { id: "diagnostics", label: "Sorun Giderme ve Hakkında", icon: ShieldAlert },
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
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const activeGroup = groupForScreen(screen);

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
              const first = (event.payload.paths[0] ?? "").toLowerCase();
              const isArchiveOrMulti =
                event.payload.paths.length > 1 ||
                first.endsWith(".zip") ||
                first.endsWith(".cbz");
              if (!isArchiveOrMulti && useDesktopStore.getState().screen !== "batch") {
                useDesktopStore.getState().setScreen("studio");
                void useDesktopStore.getState().importImagePaths(event.payload.paths);
              } else {
                useDesktopStore.getState().setScreen("batch");
                useBatchStore.getState().addQuickPendingPaths(event.payload.paths);
              }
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
        if (paths.length) {
          useDesktopStore.getState().setScreen("studio");
          await importImagePaths(paths);
        }
      } else if (e.key === "Escape") {
        useDesktopStore.getState().setShutdownPromptOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [importImagePaths]);

  return (
    <div className={`app-shell ${sidebarCollapsed ? "sidebar-collapsed" : ""}`}>
      <nav className="sidebar" aria-label="Ana Menü">
        <div className="brand-header">
          <div className="brand-mark" aria-hidden="true">
            RM
          </div>
          {!sidebarCollapsed && (
            <div style={{ minWidth: 0 }}>
              <div className="brand-title">RuhManga Studio</div>
              <div className="brand-subtitle">v{appInfo?.version ?? "1.0.0-rc.10"} · Yerel AI</div>
            </div>
          )}
        </div>

        <div className="nav-list">
          {PRIMARY_NAV.map(({ group, target, label, icon: Icon }) => {
            const isActive = activeGroup === group;
            return (
              <button
                key={group}
                type="button"
                title={sidebarCollapsed ? label : undefined}
                aria-label={label}
                className={`nav-item ${isActive ? "active" : ""}`}
                aria-current={isActive ? "page" : undefined}
                onClick={() => setScreen(target)}
              >
                <Icon size={17} />
                {!sidebarCollapsed && <span>{label}</span>}
                {!sidebarCollapsed && group === "studio_group" && jobsCount > 0 && (
                  <span className="nav-badge">{jobsCount}</span>
                )}
              </button>
            );
          })}
        </div>

        <div className="sidebar-footer">
          <button
            type="button"
            title={sidebarCollapsed ? "Ayarlar" : undefined}
            aria-label="Ayarlar"
            className={`nav-item ${activeGroup === "settings_group" ? "active" : ""}`}
            aria-current={activeGroup === "settings_group" ? "page" : undefined}
            onClick={() => setScreen("settings")}
          >
            <Settings size={17} />
            {!sidebarCollapsed && <span>Ayarlar</span>}
          </button>

          <button
            type="button"
            className="nav-item"
            title={sidebarCollapsed ? "Kenar Çubuğunu Genişlet" : "Kenar Çubuğunu Daralt"}
            aria-label={sidebarCollapsed ? "Kenar Çubuğunu Genişlet" : "Kenar Çubuğunu Daralt"}
            onClick={() => setSidebarCollapsed((c) => !c)}
          >
            {sidebarCollapsed ? <PanelLeftOpen size={16} /> : <PanelLeftClose size={16} />}
            {!sidebarCollapsed && <span style={{ fontSize: 12 }}>Daralt</span>}
          </button>
        </div>
      </nav>

      <main className="main-content">
        {activeGroup === "studio_group" && (
          <div className="workspace-subnav" role="tablist" aria-label="Çalışma Alanı Sekmeleri">
            {STUDIO_SUBTABS.map(({ id, label, icon: Icon }) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={screen === id}
                className={`subnav-tab ${screen === id ? "active" : ""}`}
                onClick={() => setScreen(id)}
              >
                <Icon size={14} />
                <span>{label}</span>
                {id === "history" && jobsCount > 0 && (
                  <span className="nav-badge" style={{ marginLeft: 2 }}>
                    {jobsCount}
                  </span>
                )}
              </button>
            ))}
          </div>
        )}

        {activeGroup === "settings_group" && (
          <div className="workspace-subnav" role="tablist" aria-label="Ayar Kategorileri">
            {SETTINGS_SUBTABS.map(({ id, label, icon: Icon }) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={screen === id}
                className={`subnav-tab ${screen === id ? "active" : ""}`}
                onClick={() => setScreen(id)}
              >
                <Icon size={14} />
                <span>{label}</span>
              </button>
            ))}
          </div>
        )}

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
