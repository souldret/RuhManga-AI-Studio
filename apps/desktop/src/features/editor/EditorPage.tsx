import { useCallback, useEffect, useRef } from "react";
import {
  ArrowLeft,
  ChevronLeft,
  ChevronRight,
  Download,
  FolderOpen,
  Keyboard,
  Maximize2,
  PanelRightClose,
  PanelRightOpen,
  Redo2,
  Save,
  ShieldCheck,
  Undo2,
} from "lucide-react";
import { tauriApi } from "../../services/tauriApi";
import { useDesktopStore } from "../../stores/useDesktopStore";
import type { InspectorTabId } from "../../types/editor";
import { fileBasename, jobStatusBadgeClass, jobStatusLabel } from "../../utils/format";
import { useBatchStore } from "../batch/stores/useBatchStore";
import { useQualityStore } from "../quality/stores/useQualityStore";
import { EditorCanvas } from "./canvas/EditorCanvas";
import { EditorToolbar } from "./panels/EditorToolbar";
import { LayerPanel } from "./panels/LayerPanel";
import { MaskCleanerPanel } from "./panels/MaskCleanerPanel";
import { OcrTranslationPanel } from "./panels/OcrTranslationPanel";
import { RegionPanel } from "./panels/RegionPanel";
import { ReviewPanel } from "./panels/ReviewPanel";
import { ShortcutsModal } from "./panels/ShortcutsModal";
import { TextStylePanel } from "./panels/TextStylePanel";
import { useEditorStore } from "./stores/useEditorStore";
import { isEditableInputElement } from "./utils/coordinates";
import "./editor.css";

const INSPECTOR_TABS: Array<{ id: InspectorTabId; label: string }> = [
  { id: "region", label: "Bölge" },
  { id: "translation", label: "Çeviri" },
  { id: "text", label: "Metin" },
  { id: "mask", label: "Maske" },
  { id: "layers", label: "Katman" },
  { id: "review", label: "İnceleme" },
];

export function EditorPage() {
  const fitFnRef = useRef<((mode: "fit" | "fit_width" | "actual") => void) | null>(null);

  const jobs = useDesktopStore((s) => s.jobs);
  const setScreen = useDesktopStore((s) => s.setScreen);
  const importImagePaths = useDesktopStore((s) => s.importImagePaths);

  const documentId = useEditorStore((s) => s.documentId);
  const snapshot = useEditorStore((s) => s.snapshot);
  const validation = useEditorStore((s) => s.validation);
  const activeTool = useEditorStore((s) => s.activeTool);
  const inspectorTab = useEditorStore((s) => s.inspectorTab);
  const inspectorCollapsed = useEditorStore((s) => s.inspectorCollapsed);
  const viewport = useEditorStore((s) => s.viewport);
  const cursorImagePos = useEditorStore((s) => s.cursorImagePos);
  const loading = useEditorStore((s) => s.loading);
  const composing = useEditorStore((s) => s.composing);
  const saving = useEditorStore((s) => s.saving);
  const editorError = useEditorStore((s) => s.editorError);
  const shortcutsOpen = useEditorStore((s) => s.shortcutsOpen);
  const activeAiRequests = useEditorStore((s) => s.activeAiRequests);
  const visibleTileCount = useEditorStore((s) => s.visibleTileCount);
  const visibleNodeCount = useEditorStore((s) => s.visibleNodeCount);
  const selectedLayerId = useEditorStore((s) => s.selectedLayerId);

  const setActiveTool = useEditorStore((s) => s.setActiveTool);
  const setInspectorTab = useEditorStore((s) => s.setInspectorTab);
  const setInspectorCollapsed = useEditorStore((s) => s.setInspectorCollapsed);
  const setShortcutsOpen = useEditorStore((s) => s.setShortcutsOpen);
  const clearEditorError = useEditorStore((s) => s.clearEditorError);
  const openJobInEditor = useEditorStore((s) => s.openJobInEditor);
  const openImageInEditor = useEditorStore((s) => s.openImageInEditor);
  const applyCommand = useEditorStore((s) => s.applyCommand);
  const undo = useEditorStore((s) => s.undo);
  const redo = useEditorStore((s) => s.redo);
  const saveNow = useEditorStore((s) => s.saveNow);
  const validateNow = useEditorStore((s) => s.validateNow);
  const exportEditedImage = useEditorStore((s) => s.exportEditedImage);

  const editorNav = useBatchStore((s) => s.editorNavigation);
  const openBatchPageInEditor = useBatchStore((s) => s.openBatchPageInEditor);
  const releaseActiveEditorPageLock = useBatchStore((s) => s.releaseActiveEditorPageLock);

  const qualityReport = useQualityStore((s) => s.activeReport);
  const qualitySelectedIssueId = useQualityStore((s) => s.selectedIssueId);
  const selectQualityIssue = useQualityStore((s) => s.selectIssue);
  const recheckQualityIssue = useQualityStore((s) => s.recheckIssue);
  const startJobQualityCheck = useQualityStore((s) => s.startJobCheck);

  const exposeFitFn = useCallback((fn: (mode: "fit" | "fit_width" | "actual") => void) => {
    fitFnRef.current = fn;
  }, []);

  const handleOpenStandaloneImage = async () => {
    const paths = await tauriApi.openImageDialog();
    if (!paths.length) return;
    await importImagePaths(paths);
    const img = useDesktopStore.getState().importedImage;
    if (img) await openImageInEditor(img.image_id);
  };

  const handleExport = async () => {
    if (!snapshot) return;
    const base = fileBasename(snapshot.document.source_image_path).replace(/\.[^.]+$/, "");
    const dest = await tauriApi.saveImageDialog(`${base}_edited.png`);
    if (dest) {
      await exportEditedImage(dest, "png", true);
    }
  };

  // Full keyboard shortcut handler (automatically suppressed while typing inside inputs/textareas!)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (isEditableInputElement(e.target)) return;
      const lower = e.key.toLowerCase();

      if (e.ctrlKey && !e.shiftKey && lower === "z") {
        e.preventDefault();
        void undo();
        return;
      }
      if ((e.ctrlKey && e.shiftKey && lower === "z") || (e.ctrlKey && lower === "y")) {
        e.preventDefault();
        void redo();
        return;
      }
      if (e.ctrlKey && lower === "s") {
        e.preventDefault();
        void saveNow(false);
        return;
      }
      if (e.ctrlKey && e.key === "0") {
        e.preventDefault();
        fitFnRef.current?.("fit");
        return;
      }
      if (e.ctrlKey && e.key === "1") {
        e.preventDefault();
        fitFnRef.current?.("actual");
        return;
      }
      if (e.key === "Delete" && selectedLayerId) {
        e.preventDefault();
        void applyCommand({ type: "delete_layer", layer_id: selectedLayerId });
        return;
      }
      if (e.key === "?") {
        setShortcutsOpen(!shortcutsOpen);
        return;
      }
      if (e.ctrlKey || e.metaKey || e.altKey) return;

      const toolMap: Record<string, typeof activeTool> = {
        v: "select",
        h: "pan",
        t: "text",
        b: "brush",
        e: "eraser",
        p: "protect",
        m: "rect_select",
        l: "polygon_select",
        s: "clone",
        r: "add_region",
      };
      const mapped = toolMap[lower];
      if (mapped) {
        setActiveTool(mapped);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [undo, redo, saveNow, selectedLayerId, applyCommand, setActiveTool, setShortcutsOpen, shortcutsOpen]);

  // Empty state: choose an existing job or standalone image
  if (!documentId || !snapshot) {
    return (
      <div className="page-scroll">
        <div className="page-header">
          <div>
            <h1 className="page-title">Etkileşimli Manga Editörü</h1>
            <p className="page-desc">
              Tahribatsız katman, piksel maskesi, klonlama, Türkçe dizgi ve bölgesel yapay zekâ
              yeniden işleme editörü. Düzenlemek için bir çeviri işi veya görsel açın.
            </p>
          </div>
          <div className="header-actions">
            <button type="button" className="btn btn-primary" onClick={() => void handleOpenStandaloneImage()}>
              <FolderOpen size={14} /> Görsel Seç ve Editörde Aç
            </button>
          </div>
        </div>

        {loading && (
          <div className="card">Belge hazırlanıyor ve Rust kompozisyon doğrulaması çalışıyor...</div>
        )}

        <div className="card">
          <div className="section-title">Kayıtlı Çeviri İşlerinden Aç ({jobs.length})</div>
          {jobs.length === 0 ? (
            <div style={{ color: "var(--text-muted)", fontSize: 12.5 }}>
              Henüz tamamlanmış işlem yok. Çeviri Stüdyosu üzerinden bir sayfa çevirin veya yukarıdan
              doğrudan bir görsel açın.
            </div>
          ) : (
            <table className="table">
              <thead>
                <tr>
                  <th>Kaynak Görsel</th>
                  <th>Boyut</th>
                  <th>Durum</th>
                  <th style={{ textAlign: "right" }}>Editör</th>
                </tr>
              </thead>
              <tbody>
                {jobs.map((j) => (
                  <tr key={j.job_id}>
                    <td>
                      <div style={{ fontWeight: 500 }}>{fileBasename(j.source_input_path)}</div>
                      <div className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                        {j.job_id}
                      </div>
                    </td>
                    <td className="mono">
                      {j.image_width}×{j.image_height}
                    </td>
                    <td>
                      <span className={jobStatusBadgeClass(j.status)}>
                        {jobStatusLabel(j.status)}
                      </span>
                    </td>
                    <td style={{ textAlign: "right" }}>
                      <button
                        type="button"
                        className="btn btn-sm btn-primary"
                        onClick={() => void openJobInEditor(j.job_id)}
                      >
                        Editörde Aç
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    );
  }

  const doc = snapshot.document;
  const pendingAiCount = Object.keys(activeAiRequests).length;
  const docIssues = (qualityReport?.issues ?? []).filter(
    (i) => i.job_id === doc.job_id && i.status !== "resolved" && i.status !== "false_positive"
  );
  const currentIssueIdx = Math.max(
    0,
    docIssues.findIndex((i) => i.issue_id === qualitySelectedIssueId)
  );
  const activeDocIssue = docIssues[currentIssueIdx] ?? null;

  const jumpToDocIssue = (nextIdx: number) => {
    const target = docIssues[nextIdx];
    if (!target) return;
    void selectQualityIssue(target.issue_id);
    if (target.region_id) {
      useEditorStore.getState().selectRegion(target.region_id);
    }
  };

  return (
    <div className="editor-workspace">
      {/* Quality Control Integration Bar (Task 017 — Phase AM) */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: 8,
          padding: "5px 10px",
          background: "rgba(139, 92, 246, 0.12)",
          borderBottom: "1px solid rgba(139, 92, 246, 0.25)",
          fontSize: 12,
        }}
      >
        <ShieldCheck size={14} style={{ color: "var(--accent)" }} />
        <span style={{ fontWeight: 600 }}>Kalite Kontrol:</span>
        {activeDocIssue ? (
          <>
            <span style={{ color: "var(--text-secondary)" }}>
              ({currentIssueIdx + 1}/{docIssues.length}) [{activeDocIssue.rule_id}]{" "}
              {activeDocIssue.explanation}
            </span>
            <button
              type="button"
              className="btn btn-sm"
              disabled={docIssues.length <= 1}
              onClick={() =>
                jumpToDocIssue((currentIssueIdx - 1 + docIssues.length) % docIssues.length)
              }
            >
              Önceki Sorun
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={docIssues.length <= 1}
              onClick={() => jumpToDocIssue((currentIssueIdx + 1) % docIssues.length)}
            >
              Sonraki Sorun
            </button>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => void recheckQualityIssue(activeDocIssue.issue_id)}
            >
              Yeniden Kontrol Et
            </button>
          </>
        ) : (
          <span style={{ color: "var(--text-secondary)" }}>
            Bu sayfa için açık kalite bulgusu yok.
          </span>
        )}
        <button
          type="button"
          className="btn btn-sm"
          style={{ marginLeft: "auto" }}
          disabled={!doc.job_id}
          onClick={() => {
            if (doc.job_id) void startJobQualityCheck(doc.job_id);
          }}
        >
          Sayfayı Denetle
        </button>
      </div>

      {/* Chapter Batch Page Navigation Bar (Task 015) */}
      {editorNav && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 6,
            padding: "5px 10px",
            background: "rgba(139, 92, 246, 0.12)",
            borderBottom: "1px solid var(--border)",
            fontSize: 11.5,
            flexWrap: "wrap",
          }}
        >
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              void releaseActiveEditorPageLock();
              setScreen("batch");
            }}
          >
            <ArrowLeft size={12} /> Bölüme Dön ({editorNav.chapter_label})
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!editorNav.previous_task_id}
            onClick={() =>
              editorNav.previous_task_id && void openBatchPageInEditor(editorNav.previous_task_id)
            }
          >
            <ChevronLeft size={12} /> Önceki Sayfa
          </button>
          <select
            className="input"
            style={{ fontSize: 11.5, padding: "2px 6px", height: 26 }}
            value={editorNav.current_task_id}
            onChange={(e) => void openBatchPageInEditor(e.target.value)}
          >
            {editorNav.pages.map((p) => (
              <option key={p.task_id} value={p.task_id}>
                Sayfa #{p.page_order} — {p.file_name}
                {p.review_required ? " [İnceleme]" : ""}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!editorNav.next_task_id}
            onClick={() =>
              editorNav.next_task_id && void openBatchPageInEditor(editorNav.next_task_id)
            }
          >
            Sonraki Sayfa <ChevronRight size={12} />
          </button>
          <span style={{ marginLeft: "auto", display: "flex", gap: 6 }}>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!editorNav.previous_review_task_id}
              onClick={() =>
                editorNav.previous_review_task_id &&
                void openBatchPageInEditor(editorNav.previous_review_task_id)
              }
            >
              Önceki İnceleme
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!editorNav.next_review_task_id}
              onClick={() =>
                editorNav.next_review_task_id &&
                void openBatchPageInEditor(editorNav.next_review_task_id)
              }
            >
              Sonraki İnceleme
            </button>
          </span>
        </div>
      )}

      {/* Compact Top Editor Bar */}
      <header className="editor-topbar">
        <div className="editor-topbar-group">
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => setScreen("studio")}
            title="Çeviri Stüdyosuna Dön"
          >
            <ArrowLeft size={13} /> Stüdyo
          </button>
          <span className="editor-doc-title">{fileBasename(doc.source_image_path)}</span>
          <span className="badge badge-neutral mono">rev #{doc.revision}</span>
          {doc.dirty ? (
            <span className="badge badge-warn">Kaydedilmedi</span>
          ) : (
            <span className="badge badge-ok">{saving ? "Kaydediliyor..." : "Kaydedildi"}</span>
          )}
          {pendingAiCount > 0 && (
            <span className="badge badge-info">AI Çalışıyor ({pendingAiCount})</span>
          )}
        </div>

        <div className="editor-topbar-group">
          <button
            type="button"
            className="btn btn-sm"
            disabled={!snapshot.can_undo}
            title="Geri Al (Ctrl+Z)"
            aria-label="Geri Al"
            onClick={() => void undo()}
          >
            <Undo2 size={13} /> ({snapshot.undo_count})
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!snapshot.can_redo}
            title="Yinele (Ctrl+Shift+Z)"
            aria-label="Yinele"
            onClick={() => void redo()}
          >
            <Redo2 size={13} /> ({snapshot.redo_count})
          </button>

          <button
            type="button"
            className="btn btn-sm"
            onClick={() => fitFnRef.current?.("fit")}
            title="Sayfayı Sığdır (Ctrl+0)"
          >
            <Maximize2 size={12} /> Sığdır
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => fitFnRef.current?.("fit_width")}
          >
            Genişlik
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => fitFnRef.current?.("actual")}
          >
            %100
          </button>

          <button
            type="button"
            className="btn btn-sm"
            disabled={saving}
            onClick={() => void saveNow(false)}
          >
            <Save size={13} /> Kaydet
          </button>
          <button type="button" className="btn btn-sm" onClick={() => void validateNow()}>
            <ShieldCheck size={13} /> Doğrula
          </button>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => void handleExport()}
          >
            <Download size={13} /> Dışa Aktar
          </button>
          <button
            type="button"
            className="btn btn-sm"
            title="Klavye Kısayolları (?)"
            aria-label="Kısayollar"
            onClick={() => setShortcutsOpen(true)}
          >
            <Keyboard size={13} />
          </button>
          <button
            type="button"
            className="btn btn-sm"
            title={inspectorCollapsed ? "Sağ Paneli Aç" : "Sağ Paneli Gizle"}
            aria-label="Sağ paneli aç kapat"
            onClick={() => setInspectorCollapsed(!inspectorCollapsed)}
          >
            {inspectorCollapsed ? <PanelRightOpen size={13} /> : <PanelRightClose size={13} />}
          </button>
        </div>
      </header>

      {editorError && (
        <div className="editor-error-banner" role="alert">
          <span>
            <strong>{editorError.message}</strong>{" "}
            {editorError.suggested_action ? `— ${editorError.suggested_action}` : ""}
          </span>
          <button type="button" className="btn btn-sm" onClick={clearEditorError}>
            Kapat
          </button>
        </div>
      )}

      {/* Main 3-Column Interactive Editor Area */}
      <div className="editor-body">
        <EditorToolbar />
        <EditorCanvas onExposeFitFn={exposeFitFn} />

        {!inspectorCollapsed && (
          <aside className="editor-inspector" aria-label="Editör Özellik Paneli">
            <div className="editor-tab-strip" role="tablist">
              {INSPECTOR_TABS.map((t) => (
                <button
                  key={t.id}
                  type="button"
                  role="tab"
                  aria-selected={inspectorTab === t.id}
                  className={`editor-tab-btn ${inspectorTab === t.id ? "active" : ""}`}
                  onClick={() => setInspectorTab(t.id)}
                >
                  {t.label}
                </button>
              ))}
            </div>

            <div className="editor-inspector-scroll">
              {inspectorTab === "region" && <RegionPanel />}
              {inspectorTab === "translation" && <OcrTranslationPanel />}
              {inspectorTab === "text" && <TextStylePanel />}
              {inspectorTab === "mask" && <MaskCleanerPanel />}
              {inspectorTab === "layers" && <LayerPanel />}
              {inspectorTab === "review" && <ReviewPanel />}
            </div>
          </aside>
        )}
      </div>

      {/* Bottom Mini Editor Status Telemetry Bar */}
      <footer className="editor-mini-status">
        <span>
          Araç: <strong>{activeTool}</strong>
        </span>
        <span className="mono">
          Görsel: {doc.image_width}×{doc.image_height}
        </span>
        <span className="mono">Yakınlaştırma: %{Math.round(viewport.scale * 100)}</span>
        <span className="mono">
          Konum: {cursorImagePos ? `${cursorImagePos.x}, ${cursorImagePos.y}` : "—"}
        </span>
        <span className="mono">
          Düğüm: {visibleNodeCount}
          {visibleTileCount > 0 ? ` · Karo: ${visibleTileCount}` : ""}
        </span>
        <span style={{ marginLeft: "auto" }}>
          {composing
            ? "Rust kompozisyon güncelleniyor..."
            : validation?.passed
              ? "Bütünlük: 0 dış piksel · Orijinal korundu"
              : "Bütünlük uyarısı (İnceleme sekmesine bakın)"}
        </span>
      </footer>

      <ShortcutsModal open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </div>
  );
}
