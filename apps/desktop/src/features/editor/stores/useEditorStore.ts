import { create } from "zustand";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type {
  DesktopError,
  DesktopOutputFormat,
  OcrLanguage,
  PreviewDescriptor,
  TranslationProfile,
} from "../../../types/backend";
import type {
  BrushShape,
  CloneSourcePolicy,
  DesktopEditorAiEvent,
  DesktopEditorAiRequestAck,
  DesktopEditorHistoryResponse,
  DesktopEditorMaskOverlayResponse,
  DesktopEditorTileResponse,
  EditorCommand,
  EditorExportReport,
  EditorSessionSnapshot,
  EditorToolId,
  EditorValidationReport,
  ImageRect,
  InspectorTabId,
  MaskSelectionOperation,
  Point2D,
  RegionCleanMethod,
  RetranslateAction,
} from "../../../types/editor";
import { editorApi } from "../services/editorApi";
import type { EditorViewport } from "../utils/coordinates";

export type CanvasViewMode = "composite" | "original";

interface EditorStoreState {
  // Authoritative Rust session snapshot
  documentId: string | null;
  snapshot: EditorSessionSnapshot | null;
  sourcePreview: PreviewDescriptor | null;
  compositePreview: PreviewDescriptor | null;
  validation: EditorValidationReport | null;
  history: DesktopEditorHistoryResponse | null;
  maskOverlays: Record<string, DesktopEditorMaskOverlayResponse>;
  tiles: Record<string, DesktopEditorTileResponse>;

  // Presentation & tool state
  activeTool: EditorToolId;
  inspectorTab: InspectorTabId;
  inspectorCollapsed: boolean;
  selectedRegionId: string | null;
  selectedLayerId: string | null;
  viewport: EditorViewport;
  cursorImagePos: Point2D | null;
  viewMode: CanvasViewMode;
  showRegions: boolean;
  showMaskOverlay: boolean;
  showTextBoxes: boolean;
  shortcutsOpen: boolean;

  // Brush, selection & clone settings
  brushDiameter: number;
  brushShape: BrushShape;
  selectionOp: MaskSelectionOperation;
  cloneSource: Point2D | null;
  clonePolicy: CloneSourcePolicy;
  cloneOpacity: number;

  // Async AI requests & save status
  activeAiRequests: Record<string, DesktopEditorAiRequestAck>;
  loading: boolean;
  composing: boolean;
  saving: boolean;
  lastSavedAt: number | null;
  lastExportReport: EditorExportReport | null;
  editorError: DesktopError | null;

  // Telemetry for long-webtoon culling
  visibleTileCount: number;
  visibleNodeCount: number;

  // Actions
  setActiveTool: (tool: EditorToolId) => void;
  setInspectorTab: (tab: InspectorTabId) => void;
  setInspectorCollapsed: (collapsed: boolean) => void;
  selectRegion: (regionId: string | null) => void;
  selectLayer: (layerId: string | null) => void;
  setViewport: (vp: EditorViewport) => void;
  setCursorImagePos: (pt: Point2D | null) => void;
  setViewMode: (mode: CanvasViewMode) => void;
  setOverlayFlag: (
    key: "showRegions" | "showMaskOverlay" | "showTextBoxes",
    value: boolean
  ) => void;
  setShortcutsOpen: (open: boolean) => void;
  setBrushDiameter: (d: number) => void;
  setBrushShape: (s: BrushShape) => void;
  setSelectionOp: (op: MaskSelectionOperation) => void;
  setCloneSource: (pt: Point2D | null) => void;
  setClonePolicy: (p: CloneSourcePolicy) => void;
  setCloneOpacity: (op: number) => void;
  setCanvasTelemetry: (tiles: number, nodes: number) => void;
  clearEditorError: () => void;

  openJobInEditor: (jobId: string) => Promise<void>;
  openImageInEditor: (imageId: string) => Promise<void>;
  applyCommand: (command: EditorCommand, refreshMaskRegionId?: string) => Promise<boolean>;
  undo: () => Promise<void>;
  redo: () => Promise<void>;
  saveNow: (silent?: boolean) => Promise<void>;
  refreshComposite: () => Promise<void>;
  loadRegionMaskOverlay: (regionId: string) => Promise<void>;
  ensureViewportTiles: (tileRects: ImageRect[]) => Promise<void>;
  validateNow: () => Promise<EditorValidationReport | null>;
  exportEditedImage: (
    destination: string,
    format?: DesktopOutputFormat,
    allowReviewWarnings?: boolean
  ) => Promise<EditorExportReport | null>;

  requestRegionOcr: (regionId: string, language?: OcrLanguage) => Promise<void>;
  requestRegionTranslation: (
    regionId: string,
    action: RetranslateAction,
    customInstruction?: string,
    profile?: TranslationProfile,
    modelId?: string
  ) => Promise<void>;
  requestRegionCleaning: (regionId: string, method: RegionCleanMethod) => Promise<void>;
  handleAiEvent: (evt: DesktopEditorAiEvent) => void;
}

let autosaveTimer: ReturnType<typeof setTimeout> | null = null;

function scheduleAutosave(getState: () => EditorStoreState) {
  if (autosaveTimer) clearTimeout(autosaveTimer);
  autosaveTimer = setTimeout(() => {
    const st = getState();
    if (st.documentId && st.snapshot?.document.dirty && !st.saving) {
      void st.saveNow(true);
    }
  }, 4000);
}

export const useEditorStore = create<EditorStoreState>((set, get) => ({
  documentId: null,
  snapshot: null,
  sourcePreview: null,
  compositePreview: null,
  validation: null,
  history: null,
  maskOverlays: {},
  tiles: {},

  activeTool: "select",
  inspectorTab: "region",
  inspectorCollapsed: false,
  selectedRegionId: null,
  selectedLayerId: null,
  viewport: { scale: 1, offsetX: 36, offsetY: 36 },
  cursorImagePos: null,
  viewMode: "composite",
  showRegions: true,
  showMaskOverlay: false,
  showTextBoxes: true,
  shortcutsOpen: false,

  brushDiameter: 20,
  brushShape: "round",
  selectionOp: "add_to_mask",
  cloneSource: null,
  clonePolicy: "immutable_original",
  cloneOpacity: 1.0,

  activeAiRequests: {},
  loading: false,
  composing: false,
  saving: false,
  lastSavedAt: null,
  lastExportReport: null,
  editorError: null,

  visibleTileCount: 0,
  visibleNodeCount: 0,

  setActiveTool: (activeTool) => {
    const maskTools = new Set([
      "brush",
      "eraser",
      "protect",
      "rect_select",
      "polygon_select",
      "clone",
    ]);
    if (maskTools.has(activeTool)) {
      set({ activeTool, inspectorTab: "mask" });
    } else if (activeTool === "text") {
      set({ activeTool, inspectorTab: "text" });
    } else if (activeTool === "add_region") {
      set({ activeTool, inspectorTab: "region" });
    } else {
      set({ activeTool });
    }
  },
  setInspectorTab: (inspectorTab) => set({ inspectorTab, inspectorCollapsed: false }),
  setInspectorCollapsed: (inspectorCollapsed) => set({ inspectorCollapsed }),
  selectRegion: (selectedRegionId) => {
    const doc = get().snapshot?.document;
    const matchedLayer = selectedRegionId
      ? doc?.text_layers.find((t) => t.region_id === selectedRegionId)?.layer_id ?? null
      : null;
    set({ selectedRegionId, selectedLayerId: matchedLayer });
    if (selectedRegionId && get().showMaskOverlay) {
      void get().loadRegionMaskOverlay(selectedRegionId);
    }
  },
  selectLayer: (selectedLayerId) => {
    const doc = get().snapshot?.document;
    const layer = selectedLayerId
      ? doc?.text_layers.find((t) => t.layer_id === selectedLayerId)
      : undefined;
    set({
      selectedLayerId,
      selectedRegionId: layer?.region_id ?? get().selectedRegionId,
    });
  },
  setViewport: (viewport) => set({ viewport }),
  setCursorImagePos: (cursorImagePos) => set({ cursorImagePos }),
  setViewMode: (viewMode) => set({ viewMode }),
  setOverlayFlag: (key, value) => {
    set({ [key]: value } as Pick<EditorStoreState, typeof key>);
    if (key === "showMaskOverlay" && value) {
      const rid = get().selectedRegionId ?? get().snapshot?.document.regions[0]?.region_id;
      if (rid) void get().loadRegionMaskOverlay(rid);
    }
  },
  setShortcutsOpen: (shortcutsOpen) => set({ shortcutsOpen }),
  setBrushDiameter: (d) => set({ brushDiameter: Math.max(2, Math.min(256, d)) }),
  setBrushShape: (brushShape) => set({ brushShape }),
  setSelectionOp: (selectionOp) => set({ selectionOp }),
  setCloneSource: (cloneSource) => set({ cloneSource }),
  setClonePolicy: (clonePolicy) => set({ clonePolicy }),
  setCloneOpacity: (op) => set({ cloneOpacity: Math.max(0.1, Math.min(1.0, op)) }),
  setCanvasTelemetry: (visibleTileCount, visibleNodeCount) =>
    set({ visibleTileCount, visibleNodeCount }),
  clearEditorError: () => set({ editorError: null }),

  openJobInEditor: async (jobId) => {
    set({ loading: true, editorError: null, tiles: {}, maskOverlays: {} });
    try {
      const opened = await editorApi.openDocument(jobId);
      const doc = opened.snapshot.document;
      const firstRegion =
        doc.regions.find((r) => r.class !== "bubble")?.region_id ??
        doc.regions[0]?.region_id ??
        null;
      const firstLayer =
        doc.text_layers.find((t) => t.region_id === firstRegion)?.layer_id ??
        doc.text_layers[0]?.layer_id ??
        null;
      const history = await editorApi.getHistory(doc.document_id).catch(() => null);
      set({
        documentId: doc.document_id,
        snapshot: opened.snapshot,
        sourcePreview: opened.source_preview,
        compositePreview: opened.composite_preview,
        validation: opened.validation,
        history,
        selectedRegionId: firstRegion,
        selectedLayerId: firstLayer,
        loading: false,
        lastSavedAt: Date.now(),
      });
      useDesktopStore.getState().setScreen("editor");
      if (opened.snapshot.recovery?.recovered_from_corruption) {
        useDesktopStore
          .getState()
          .pushToast(
            "warn",
            "Editör kurtarma uygulandı",
            opened.snapshot.recovery.warning ?? "Son geçerli revizyondan devam edildi."
          );
      }
    } catch (err) {
      const e = normalizeError(err);
      set({ loading: false, editorError: e });
      useDesktopStore.getState().pushToast("err", "Editör belgesi açılamadı", e.message);
    }
  },

  openImageInEditor: async (imageId) => {
    set({ loading: true, editorError: null, tiles: {}, maskOverlays: {} });
    try {
      const opened = await editorApi.openImage(imageId);
      const doc = opened.snapshot.document;
      set({
        documentId: doc.document_id,
        snapshot: opened.snapshot,
        sourcePreview: opened.source_preview,
        compositePreview: opened.composite_preview,
        validation: opened.validation,
        history: null,
        selectedRegionId: doc.regions[0]?.region_id ?? null,
        selectedLayerId: doc.text_layers[0]?.layer_id ?? null,
        loading: false,
        lastSavedAt: Date.now(),
      });
      useDesktopStore.getState().setScreen("editor");
    } catch (err) {
      const e = normalizeError(err);
      set({ loading: false, editorError: e });
      useDesktopStore.getState().pushToast("err", "Görsel editörde açılamadı", e.message);
    }
  },

  applyCommand: async (command, refreshMaskRegionId) => {
    const { documentId, snapshot } = get();
    if (!documentId || !snapshot) return false;
    set({ editorError: null });
    try {
      const nextSnap = await editorApi.applyCommand(
        documentId,
        snapshot.document.revision,
        command
      );
      const history = await editorApi.getHistory(documentId).catch(() => get().history);
      set({ snapshot: nextSnap, history, tiles: {} });
      scheduleAutosave(get);
      await get().refreshComposite();
      if (refreshMaskRegionId) {
        await get().loadRegionMaskOverlay(refreshMaskRegionId);
      }
      return true;
    } catch (err) {
      const e = normalizeError(err);
      set({ editorError: e });
      if (e.code === "revision_conflict") {
        const fresh = await editorApi.getSnapshot(documentId).catch(() => null);
        if (fresh) set({ snapshot: fresh });
      }
      useDesktopStore.getState().pushToast("err", "Düzenleme uygulanamadı", e.message);
      return false;
    }
  },

  undo: async () => {
    const { documentId, snapshot } = get();
    if (!documentId || !snapshot?.can_undo) return;
    try {
      const nextSnap = await editorApi.undo(documentId);
      const history = await editorApi.getHistory(documentId).catch(() => get().history);
      set({ snapshot: nextSnap, history, tiles: {}, editorError: null });
      scheduleAutosave(get);
      await get().refreshComposite();
      if (get().showMaskOverlay && get().selectedRegionId) {
        await get().loadRegionMaskOverlay(get().selectedRegionId!);
      }
    } catch (err) {
      set({ editorError: normalizeError(err) });
    }
  },

  redo: async () => {
    const { documentId, snapshot } = get();
    if (!documentId || !snapshot?.can_redo) return;
    try {
      const nextSnap = await editorApi.redo(documentId);
      const history = await editorApi.getHistory(documentId).catch(() => get().history);
      set({ snapshot: nextSnap, history, tiles: {}, editorError: null });
      scheduleAutosave(get);
      await get().refreshComposite();
      if (get().showMaskOverlay && get().selectedRegionId) {
        await get().loadRegionMaskOverlay(get().selectedRegionId!);
      }
    } catch (err) {
      set({ editorError: normalizeError(err) });
    }
  },

  saveNow: async (silent = false) => {
    const { documentId } = get();
    if (!documentId) return;
    set({ saving: true });
    try {
      const snap = await editorApi.save(documentId);
      set({ snapshot: snap, saving: false, lastSavedAt: Date.now() });
      // Keep batch page editor revision fresh so ZIP/CBZ export always uses latest saved edit!
      const { useBatchStore } = await import("../../batch/stores/useBatchStore");
      void useBatchStore
        .getState()
        .syncEditorSaveToBatch(snap.document.document_id, snap.document.revision);
      if (!silent) {
        useDesktopStore
          .getState()
          .pushToast("ok", "Editör belgesi kaydedildi", `Revizyon #${snap.document.revision}`);
      }
    } catch (err) {
      const e = normalizeError(err);
      set({ saving: false, editorError: e });
      useDesktopStore.getState().pushToast("err", "Kayıt başarısız", e.message);
    }
  },

  refreshComposite: async () => {
    const { documentId } = get();
    if (!documentId) return;
    set({ composing: true });
    try {
      const res = await editorApi.composePreview(documentId);
      set({
        compositePreview: res.preview,
        validation: res.validation,
        composing: false,
      });
    } catch (err) {
      set({ composing: false, editorError: normalizeError(err) });
    }
  },

  loadRegionMaskOverlay: async (regionId) => {
    const { documentId } = get();
    if (!documentId) return;
    try {
      const overlay = await editorApi.renderMaskOverlay(documentId, regionId);
      set((s) => ({
        maskOverlays: { ...s.maskOverlays, [regionId]: overlay },
      }));
    } catch {
      // Region may not have a mask yet; non-fatal.
    }
  },

  ensureViewportTiles: async (tileRects) => {
    const { documentId, snapshot, tiles } = get();
    if (!documentId || !snapshot) return;
    const rev = snapshot.document.revision;
    const missing = tileRects.filter((r) => {
      const key = `${rev}:${r.x0}_${r.y0}_${r.x1}_${r.y1}`;
      return !(key in tiles);
    });
    if (missing.length === 0) return;

    const loaded = await Promise.all(
      missing.slice(0, 4).map(async (rect) => {
        try {
          const res = await editorApi.composeTile(documentId, rect);
          return [`${rev}:${rect.x0}_${rect.y0}_${rect.x1}_${rect.y1}`, res] as const;
        } catch {
          return null;
        }
      })
    );
    const additions: Record<string, DesktopEditorTileResponse> = {};
    for (const pair of loaded) {
      if (pair) additions[pair[0]] = pair[1];
    }
    if (Object.keys(additions).length > 0) {
      set((s) => ({ tiles: { ...s.tiles, ...additions } }));
    }
  },

  validateNow: async () => {
    const { documentId } = get();
    if (!documentId) return null;
    try {
      const validation = await editorApi.validateDocument(documentId);
      set({ validation });
      useDesktopStore
        .getState()
        .pushToast(
          validation.passed ? "ok" : "warn",
          validation.passed ? "Belge doğrulaması geçti" : "Doğrulama uyarıları var",
          `Piksel bütünlüğü: ${validation.outside_allowed_changed_pixels} dış piksel, ${validation.protected_pixels_changed} korunan piksel.`
        );
      return validation;
    } catch (err) {
      const e = normalizeError(err);
      set({ editorError: e });
      return null;
    }
  },

  exportEditedImage: async (destination, format, allowReviewWarnings = false) => {
    const { documentId } = get();
    if (!documentId) return null;
    try {
      const report = await editorApi.exportDocument(
        documentId,
        destination,
        format,
        92,
        allowReviewWarnings
      );
      set({ lastExportReport: report, validation: report.validation, editorError: null });
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          "Düzenlenmiş görsel dışa aktarıldı",
          `${report.width}×${report.height} · ${(report.byte_size / 1024).toFixed(1)} KiB · Orijinal korundu`
        );
      return report;
    } catch (err) {
      const e = normalizeError(err);
      set({ editorError: e });
      useDesktopStore.getState().pushToast("err", "Dışa aktarma engellendi", e.message);
      return null;
    }
  },

  requestRegionOcr: async (regionId, language) => {
    const { documentId } = get();
    if (!documentId) return;
    try {
      const ack = await editorApi.requestRegionOcr(documentId, regionId, language);
      set((s) => ({
        activeAiRequests: { ...s.activeAiRequests, [ack.request_id]: ack },
      }));
      useDesktopStore
        .getState()
        .pushToast("info", "Bölgesel OCR başlatıldı", `Bölge: ${regionId}`);
    } catch (err) {
      const e = normalizeError(err);
      set({ editorError: e });
      useDesktopStore.getState().pushToast("err", "Bölgesel OCR başlatılamadı", e.message);
    }
  },

  requestRegionTranslation: async (
    regionId,
    action,
    customInstruction,
    profile,
    modelId
  ) => {
    const { documentId } = get();
    if (!documentId) return;
    try {
      const ack = await editorApi.requestRegionTranslation(
        documentId,
        regionId,
        action,
        customInstruction,
        profile,
        modelId
      );
      set((s) => ({
        activeAiRequests: { ...s.activeAiRequests, [ack.request_id]: ack },
      }));
      useDesktopStore
        .getState()
        .pushToast("info", "Bölgesel AI çevirisi başlatıldı", `Bölge: ${regionId}`);
    } catch (err) {
      const e = normalizeError(err);
      set({ editorError: e });
      useDesktopStore.getState().pushToast("err", "Bölgesel çeviri başlatılamadı", e.message);
    }
  },

  requestRegionCleaning: async (regionId, method) => {
    const { documentId } = get();
    if (!documentId) return;
    try {
      const ack = await editorApi.requestRegionCleaning(documentId, regionId, method);
      set((s) => ({
        activeAiRequests: { ...s.activeAiRequests, [ack.request_id]: ack },
      }));
      useDesktopStore
        .getState()
        .pushToast("info", "Bölgesel temizleme başlatıldı", `Yöntem: ${method}`);
    } catch (err) {
      const e = normalizeError(err);
      set({ editorError: e });
      useDesktopStore.getState().pushToast("err", "Temizleme başlatılamadı", e.message);
    }
  },

  handleAiEvent: (evt) => {
    set((s) => {
      const nextReqs = { ...s.activeAiRequests };
      delete nextReqs[evt.request_id];
      // Strictly ignore events belonging to another document!
      if (evt.document_id !== s.documentId) {
        return { activeAiRequests: nextReqs };
      }
      return {
        activeAiRequests: nextReqs,
        snapshot: evt.snapshot ?? s.snapshot,
        editorError: evt.error ?? s.editorError,
      };
    });

    if (evt.error) {
      useDesktopStore
        .getState()
        .pushToast("err", "Bölgesel AI işlemi başarısız", evt.error.message);
    } else if (evt.candidate) {
      const staleNote = evt.candidate.stale
        ? " (Uyarı: Eski revizyon — manuel düzenlemeler korundu)"
        : "";
      useDesktopStore
        .getState()
        .pushToast(
          evt.candidate.stale ? "warn" : "ok",
          "Yeni AI adayı hazır",
          `Bölge ${evt.region_id} için incelemeye hazır.${staleNote}`
        );
    }
  },
}));
