import { create } from "zustand";
import { isTauriRuntime, normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type { PreviewDescriptor } from "../../../types/backend";
import type {
  BatchConfig,
  BatchDetail,
  BatchEventRecord,
  BatchExportOutcome,
  BatchFinishedEvent,
  BatchRecord,
  BatchReviewItem,
  BatchViewTab,
  ChapterEditorNavigation,
  ChapterValidationReport,
  ExportPlan,
  ExportRequest,
  ExportResultRecord,
  ImportPlan,
  ImportPlanEdit,
  ImportScanRequest,
  ImportValidationReport,
  PageRetryRequest,
  PageTaskRecord,
  QueuePriority,
  QueueReorderAction,
} from "../../../types/batch";
import { defaultBatchConfig } from "../../../types/batch";
import { useEditorStore } from "../../editor/stores/useEditorStore";
import { batchApi } from "../services/batchApi";

const MAX_LIVE_EVENTS = 80;

interface BatchStoreState {
  batches: BatchRecord[];
  interruptedBatches: BatchRecord[];
  selectedBatchId: string | null;
  selectedBatch: BatchDetail | null;
  activeTab: BatchViewTab;
  seriesFilterId: string | null;

  // Expanded chapters & lazy paginated page lists / thumbnails
  expandedChapters: Record<string, boolean>;
  chapterPages: Record<string, PageTaskRecord[]>;
  chapterPageSlice: Record<string, number>;
  pageThumbnails: Record<string, PreviewDescriptor>;

  // Review, validation & export state
  reviewItems: BatchReviewItem[];
  chapterValidations: Record<string, ChapterValidationReport>;
  exportResults: ExportResultRecord[];
  exportPlan: ExportPlan | null;
  lastExportOutcome: BatchExportOutcome | null;
  exportModalOpen: boolean;
  exportTargetChapterId: string | null;

  // 6-step Import Wizard
  wizardOpen: boolean;
  wizardStep: number;
  wizardScanning: boolean;
  wizardCommitting: boolean;
  wizardPreselectedSeriesId: string | null;
  importPlan: ImportPlan | null;
  importValidation: ImportValidationReport | null;
  importBatchName: string;
  importConfig: BatchConfig;

  // Live events & loading
  liveEvents: BatchEventRecord[];
  loading: boolean;
  runningBatchId: string | null;

  // Active Task 013 Editor chapter navigation link
  editorNavigation: ChapterEditorNavigation | null;
  editorActiveTaskId: string | null;

  // Task 028 Quick Batch Translation state
  quickPendingPaths: string[];
  quickAutoExportDir: string | null;
  quickAutoExportByBatch: Record<string, string>;
  quickStarting: boolean;

  // Actions
  setQuickPendingPaths: (paths: string[]) => void;
  addQuickPendingPaths: (paths: string[]) => void;
  removeQuickPendingPath: (path: string) => void;
  clearQuickPendingPaths: () => void;
  setQuickAutoExportDir: (dir: string | null) => void;
  startQuickBatch: (opts: {
    inputPaths: string[];
    sourceLanguage: BatchConfig["source_language"];
    preset: BatchConfig["preset"];
    computeDevice: BatchConfig["compute_device"];
    seriesId: string | null;
    failurePolicy: BatchConfig["failure_policy"];
    autoExportDir: string | null;
  }) => Promise<void>;
  setActiveTab: (tab: BatchViewTab) => void;
  setSeriesFilterId: (seriesId: string | null) => void;
  openWizard: (seriesId?: string | null) => void;
  closeWizard: (cancelPendingPlan?: boolean) => Promise<void>;
  setWizardStep: (step: number) => void;
  setImportBatchName: (name: string) => void;
  setImportConfig: (cfg: BatchConfig) => void;
  openExportModal: (chapterId?: string | null) => void;
  closeExportModal: () => void;

  refreshBatches: () => Promise<void>;
  selectBatch: (batchId: string) => Promise<void>;
  refreshSelectedBatch: () => Promise<void>;
  toggleChapterExpanded: (batchChapterId: string) => Promise<void>;
  setChapterPageNumber: (batchChapterId: string, pageNum: number) => void;
  loadThumbnailsForTasks: (taskIds: string[]) => Promise<void>;

  scanImport: (req: ImportScanRequest) => Promise<ImportPlan | null>;
  editImport: (edit: ImportPlanEdit) => Promise<ImportPlan | null>;
  validateImport: () => Promise<ImportValidationReport | null>;
  commitImport: () => Promise<string | null>;

  startBatch: (batchId: string) => Promise<void>;
  pauseBatch: (batchId: string) => Promise<void>;
  resumeBatch: (batchId: string) => Promise<void>;
  cancelBatch: (batchId: string) => Promise<void>;
  saveBatchConfig: (batchId: string, config: BatchConfig) => Promise<void>;

  reorderChapter: (batchChapterId: string, action: QueueReorderAction) => Promise<void>;
  setChapterPriority: (batchChapterId: string, priority: QueuePriority) => Promise<void>;
  pauseChapter: (batchChapterId: string) => Promise<void>;
  resumeChapter: (batchChapterId: string) => Promise<void>;
  cancelChapter: (batchChapterId: string) => Promise<void>;
  retryChapter: (batchChapterId: string, failedOnly?: boolean) => Promise<void>;
  retryFailedPages: (batchId: string) => Promise<void>;
  retryPage: (taskId: string, req?: Partial<PageRetryRequest>) => Promise<void>;
  cancelPage: (taskId: string) => Promise<void>;
  acknowledgeReview: (taskId: string, ack: boolean) => Promise<void>;

  validateChapter: (chapterId: string) => Promise<ChapterValidationReport | null>;
  planExport: (req: ExportRequest) => Promise<ExportPlan | null>;
  executeExport: (req: ExportRequest) => Promise<BatchExportOutcome | null>;

  openBatchPageInEditor: (taskId: string) => Promise<void>;
  syncEditorSaveToBatch: (documentId: string, revision: number) => Promise<void>;
  releaseActiveEditorPageLock: () => Promise<void>;

  handleBatchEvent: (evt: BatchEventRecord) => void;
  handleBatchFinished: (evt: BatchFinishedEvent) => void;
}

export const useBatchStore = create<BatchStoreState>((set, get) => ({
  batches: [],
  interruptedBatches: [],
  selectedBatchId: null,
  selectedBatch: null,
  activeTab: "queue",
  seriesFilterId: null,

  expandedChapters: {},
  chapterPages: {},
  chapterPageSlice: {},
  pageThumbnails: {},

  reviewItems: [],
  chapterValidations: {},
  exportResults: [],
  exportPlan: null,
  lastExportOutcome: null,
  exportModalOpen: false,
  exportTargetChapterId: null,

  wizardOpen: false,
  wizardStep: 1,
  wizardScanning: false,
  wizardCommitting: false,
  wizardPreselectedSeriesId: null,
  importPlan: null,
  importValidation: null,
  importBatchName: "",
  importConfig: defaultBatchConfig(),

  liveEvents: [],
  loading: false,
  runningBatchId: null,

  editorNavigation: null,
  editorActiveTaskId: null,

  quickPendingPaths: [],
  quickAutoExportDir: null,
  quickAutoExportByBatch: {},
  quickStarting: false,

  setQuickPendingPaths: (paths) => set({ quickPendingPaths: Array.from(new Set(paths)) }),
  addQuickPendingPaths: (paths) =>
    set((s) => ({ quickPendingPaths: Array.from(new Set([...s.quickPendingPaths, ...paths])) })),
  removeQuickPendingPath: (path) =>
    set((s) => ({ quickPendingPaths: s.quickPendingPaths.filter((p) => p !== path) })),
  clearQuickPendingPaths: () => set({ quickPendingPaths: [] }),
  setQuickAutoExportDir: (dir) => set({ quickAutoExportDir: dir }),

  startQuickBatch: async (opts) => {
    set({ quickStarting: true });
    try {
      const plan = await batchApi.scanImportSources({
        input_paths: opts.inputPaths,
        recursive: true,
        series_id: opts.seriesId,
        page_order: "natural",
      });
      if (plan.ready_candidates === 0) {
        useDesktopStore
          .getState()
          .pushToast("warn", "Geçerli Görsel Bulunamadı", "Seçilen kaynaklarda desteklenen görsel bulunamadı.");
        return;
      }
      let rev = plan.revision;
      if (plan.ambiguous_chapter_count > 0) {
        for (const ch of plan.chapters) {
          if (ch.grouping_ambiguous) {
            const updated = await batchApi.updateImportOrder(plan.plan_id, rev, {
              operation: "set_ambiguous_acknowledged",
              chapter_key: ch.chapter_key,
              acknowledged: true,
            });
            rev = updated.revision;
          }
        }
      }
      const settings = useDesktopStore.getState().settings;
      const cfg: BatchConfig = {
        ...defaultBatchConfig(),
        source_language: opts.sourceLanguage,
        preset: opts.preset,
        compute_device: opts.computeDevice,
        failure_policy: opts.failurePolicy,
        translation_model_id: settings?.translation_model_id ?? null,
        context: {
          ...defaultBatchConfig().context,
          use_series_memory: Boolean(opts.seriesId),
        },
      };
      const committed = await batchApi.commitImportPlan({
        plan_id: plan.plan_id,
        expected_revision: rev,
        batch_name: null,
        config: cfg,
      });
      if (opts.autoExportDir) {
        set((s) => ({
          quickAutoExportByBatch: {
            ...s.quickAutoExportByBatch,
            [committed.batch_id]: opts.autoExportDir as string,
          },
        }));
      }
      set({ quickPendingPaths: [] });
      await get().refreshBatches();
      await get().selectBatch(committed.batch_id);
      await get().startBatch(committed.batch_id);
    } catch (err) {
      useDesktopStore
        .getState()
        .pushToast("err", "Hızlı Toplu Çeviri Başlatılamadı", normalizeError(err).message);
    } finally {
      set({ quickStarting: false });
    }
  },

  setActiveTab: (tab) => set({ activeTab: tab }),
  setSeriesFilterId: (seriesId) => set({ seriesFilterId: seriesId }),

  openWizard: (seriesId = null) =>
    set({
      wizardOpen: true,
      wizardStep: 1,
      wizardPreselectedSeriesId: seriesId,
      importPlan: null,
      importValidation: null,
      importBatchName: "",
      importConfig: defaultBatchConfig(),
    }),

  closeWizard: async (cancelPendingPlan = true) => {
    const plan = get().importPlan;
    if (cancelPendingPlan && plan && isTauriRuntime()) {
      try {
        await batchApi.cancelImport(plan.plan_id);
      } catch {
        // Ignore if already committed/cancelled
      }
    }
    set({
      wizardOpen: false,
      wizardStep: 1,
      importPlan: null,
      importValidation: null,
    });
  },

  setWizardStep: (step) => set({ wizardStep: Math.max(1, Math.min(6, step)) }),
  setImportBatchName: (name) => set({ importBatchName: name }),
  setImportConfig: (cfg) => set({ importConfig: cfg }),

  openExportModal: (chapterId = null) =>
    set({
      exportModalOpen: true,
      exportTargetChapterId: chapterId,
      exportPlan: null,
      lastExportOutcome: null,
    }),

  closeExportModal: () =>
    set({
      exportModalOpen: false,
      exportTargetChapterId: null,
    }),

  refreshBatches: async () => {
    if (!isTauriRuntime()) return;
    set({ loading: true });
    try {
      const [batches, interrupted] = await Promise.all([
        batchApi.listBatches(100),
        batchApi.listInterruptedBatches(),
      ]);
      const running = batches.find((b) => b.status === "running")?.batch_id ?? null;
      set({ batches, interruptedBatches: interrupted, runningBatchId: running });
      const current = get().selectedBatchId;
      const firstBatch = batches[0];
      if (current && batches.some((b) => b.batch_id === current)) {
        await get().selectBatch(current);
      } else if (!current && firstBatch) {
        await get().selectBatch(firstBatch.batch_id);
      }
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Toplu işlem listesi alınamadı", e.message);
    } finally {
      set({ loading: false });
    }
  },

  selectBatch: async (batchId) => {
    if (!isTauriRuntime()) return;
    set({ selectedBatchId: batchId, loading: true });
    try {
      const [detail, reviews, exports] = await Promise.all([
        batchApi.getBatch(batchId),
        batchApi.getBatchReviewItems(batchId),
        batchApi.listExportResults(batchId),
      ]);
      set({
        selectedBatch: detail,
        reviewItems: reviews,
        exportResults: exports,
        liveEvents: detail.events.slice(-MAX_LIVE_EVENTS),
        runningBatchId: detail.batch.status === "running" ? batchId : get().runningBatchId,
      });

      // Refresh pages for any currently expanded chapter in this batch.
      const expanded = get().expandedChapters;
      const openChs = detail.chapters.filter((c) => expanded[c.batch_chapter_id]);
      if (openChs.length > 0) {
        const fetched = await Promise.all(
          openChs.map(async (c) => [c.batch_chapter_id, await batchApi.listChapterPages(c.batch_chapter_id)] as const)
        );
        const nextMap = { ...get().chapterPages };
        for (const [cid, pgs] of fetched) {
          nextMap[cid] = pgs;
        }
        set({ chapterPages: nextMap });
      }
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Toplu işlem detayı alınamadı", e.message);
    } finally {
      set({ loading: false });
    }
  },

  refreshSelectedBatch: async () => {
    const bid = get().selectedBatchId;
    if (bid) {
      await get().selectBatch(bid);
    }
  },

  toggleChapterExpanded: async (batchChapterId) => {
    const currently = !!get().expandedChapters[batchChapterId];
    const nextExpanded = { ...get().expandedChapters, [batchChapterId]: !currently };
    set({ expandedChapters: nextExpanded });
    if (!currently && isTauriRuntime()) {
      try {
        const pages = await batchApi.listChapterPages(batchChapterId);
        set({
          chapterPages: { ...get().chapterPages, [batchChapterId]: pages },
          chapterPageSlice: { ...get().chapterPageSlice, [batchChapterId]: 0 },
        });
        // Lazily load thumbnails only for first visible page slice (12 pages max at a time!)
        const firstSliceIds = pages.slice(0, 12).map((p) => p.task_id);
        void get().loadThumbnailsForTasks(firstSliceIds);
      } catch (err) {
        const e = normalizeError(err);
        useDesktopStore.getState().pushToast("err", "Bölüm sayfaları alınamadı", e.message);
      }
    }
  },

  setChapterPageNumber: (batchChapterId, pageNum) => {
    set({
      chapterPageSlice: { ...get().chapterPageSlice, [batchChapterId]: Math.max(0, pageNum) },
    });
    const pages = get().chapterPages[batchChapterId] ?? [];
    const slice = pages.slice(pageNum * 12, (pageNum + 1) * 12).map((p) => p.task_id);
    void get().loadThumbnailsForTasks(slice);
  },

  loadThumbnailsForTasks: async (taskIds) => {
    if (!isTauriRuntime()) return;
    const existing = get().pageThumbnails;
    const missing = taskIds.filter((id) => !existing[id]);
    if (missing.length === 0) return;
    const nextThumbs = { ...existing };
    // Bounded small batch (4 concurrent max) so memory stays tiny
    for (let i = 0; i < missing.length; i += 4) {
      const chunk = missing.slice(i, i + 4);
      const loaded = await Promise.all(
        chunk.map(async (tid) => {
          try {
            return [tid, await batchApi.getBatchPageThumbnail(tid, 180)] as const;
          } catch {
            return null;
          }
        })
      );
      for (const item of loaded) {
        if (item) nextThumbs[item[0]] = item[1];
      }
    }
    set({ pageThumbnails: nextThumbs });
  },

  scanImport: async (req) => {
    set({ wizardScanning: true });
    try {
      const plan = await batchApi.scanImportSources(req);
      set({
        importPlan: plan,
        importBatchName: plan.display_name,
        importValidation: null,
        wizardStep: 2,
      });
      return plan;
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Kaynak tarama başarısız", e.message);
      return null;
    } finally {
      set({ wizardScanning: false });
    }
  },

  editImport: async (edit) => {
    const plan = get().importPlan;
    if (!plan) return null;
    try {
      const updated = await batchApi.updateImportOrder(plan.plan_id, plan.revision, edit);
      set({ importPlan: updated, importValidation: null });
      return updated;
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Plan güncellenemedi", e.message);
      return null;
    }
  },

  validateImport: async () => {
    const plan = get().importPlan;
    if (!plan) return null;
    try {
      const report = await batchApi.validateImportPlan(plan.plan_id);
      set({ importValidation: report });
      return report;
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Ön kontrol başarısız", e.message);
      return null;
    }
  },

  commitImport: async () => {
    const { importPlan, importBatchName, importConfig } = get();
    if (!importPlan) return null;
    set({ wizardCommitting: true });
    try {
      const result = await batchApi.commitImportPlan({
        plan_id: importPlan.plan_id,
        expected_revision: importPlan.revision,
        batch_name: importBatchName.trim() || null,
        config: importConfig,
      });
      set({
        wizardOpen: false,
        wizardStep: 1,
        importPlan: null,
        importValidation: null,
        selectedBatchId: result.batch_id,
      });
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          "Toplu işlem kuyruğa eklendi",
          `${result.created_chapter_count} bölüm, ${result.created_page_count} sayfa hazır.`
        );
      await get().refreshBatches();
      await get().selectBatch(result.batch_id);
      return result.batch_id;
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Kuyruğa ekleme başarısız", e.message);
      return null;
    } finally {
      set({ wizardCommitting: false });
    }
  },

  startBatch: async (batchId) => {
    try {
      const detail = await batchApi.startBatch(batchId);
      set({ selectedBatch: detail, selectedBatchId: batchId, runningBatchId: batchId });
      useDesktopStore.getState().pushToast("info", "Toplu çeviri başlatıldı", detail.batch.name);
      await get().refreshBatches();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Toplu işlem başlatılamadı", e.message);
    }
  },

  pauseBatch: async (batchId) => {
    try {
      await batchApi.pauseBatch(batchId);
      useDesktopStore
        .getState()
        .pushToast("info", "Duraklatma istendi", "Aktif sayfa güvenli kontrol noktasında duracak.");
      await get().refreshSelectedBatch();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Duraklatılamadı", e.message);
    }
  },

  resumeBatch: async (batchId) => {
    try {
      const detail = await batchApi.resumeBatch(batchId);
      set({ selectedBatch: detail, selectedBatchId: batchId, runningBatchId: batchId });
      useDesktopStore.getState().pushToast("info", "Toplu işlem devam ettiriliyor", detail.batch.name);
      await get().refreshBatches();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Devam ettirilemedi", e.message);
    }
  },

  cancelBatch: async (batchId) => {
    try {
      await batchApi.cancelBatch(batchId);
      useDesktopStore
        .getState()
        .pushToast("warn", "İptal istendi", "Tamamlanmış sayfalar ve kontrol noktaları korunur.");
      await get().refreshSelectedBatch();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "İptal edilemedi", e.message);
    }
  },

  saveBatchConfig: async (batchId, config) => {
    try {
      await batchApi.updateBatchConfig(batchId, config);
      useDesktopStore.getState().pushToast("ok", "Toplu işlem ayarları kaydedildi");
      await get().refreshSelectedBatch();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Ayarlar kaydedilemedi", e.message);
    }
  },

  reorderChapter: async (batchChapterId, action) => {
    try {
      await batchApi.reorderQueueItem(batchChapterId, action);
      await get().refreshSelectedBatch();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Sıralama güncellenemedi", e.message);
    }
  },

  setChapterPriority: async (batchChapterId, priority) => {
    try {
      await batchApi.updateQueuePriority(batchChapterId, priority);
      await get().refreshSelectedBatch();
    } catch (err) {
      const e = normalizeError(err);
      useDesktopStore.getState().pushToast("err", "Öncelik güncellenemedi", e.message);
    }
  },

  pauseChapter: async (batchChapterId) => {
    try {
      await batchApi.pauseChapter(batchChapterId);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Bölüm duraklatılamadı", normalizeError(err).message);
    }
  },

  resumeChapter: async (batchChapterId) => {
    try {
      await batchApi.resumeChapter(batchChapterId);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Bölüm sürdürülemedi", normalizeError(err).message);
    }
  },

  cancelChapter: async (batchChapterId) => {
    try {
      await batchApi.cancelChapter(batchChapterId);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Bölüm iptal edilemedi", normalizeError(err).message);
    }
  },

  retryChapter: async (batchChapterId, failedOnly = true) => {
    try {
      const count = await batchApi.retryChapter(batchChapterId, failedOnly, false);
      useDesktopStore.getState().pushToast("ok", `${count} sayfa yeniden kuyruğa alındı`);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Bölüm yeniden denenemedi", normalizeError(err).message);
    }
  },

  retryFailedPages: async (batchId) => {
    try {
      const count = await batchApi.retryFailedBatchPages(batchId);
      useDesktopStore
        .getState()
        .pushToast("ok", `${count} başarısız sayfa yeniden kuyruğa eklendi`);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Yeniden deneme başarısız", normalizeError(err).message);
    }
  },

  retryPage: async (taskId, req) => {
    try {
      await batchApi.retryPage(taskId, {
        from_stage: req?.from_stage ?? null,
        allow_overwrite_manual_edits: req?.allow_overwrite_manual_edits ?? false,
        stages_only: req?.stages_only ?? false,
      });
      useDesktopStore.getState().pushToast("ok", "Sayfa yeniden kuyruğa alındı");
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Sayfa yeniden denenemedi", normalizeError(err).message);
    }
  },

  cancelPage: async (taskId) => {
    try {
      await batchApi.cancelPage(taskId);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Sayfa iptal edilemedi", normalizeError(err).message);
    }
  },

  acknowledgeReview: async (taskId, ack) => {
    try {
      await batchApi.acknowledgeBatchPageReview(taskId, ack);
      await get().refreshSelectedBatch();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "İnceleme durumu güncellenemedi", normalizeError(err).message);
    }
  },

  validateChapter: async (chapterId) => {
    try {
      const rep = await batchApi.validateChapterOutput(chapterId);
      set({
        chapterValidations: { ...get().chapterValidations, [chapterId]: rep },
      });
      return rep;
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Bölüm doğrulaması başarısız", normalizeError(err).message);
      return null;
    }
  },

  planExport: async (req) => {
    try {
      const plan = await batchApi.planChapterExport(req);
      set({ exportPlan: plan });
      return plan;
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Dışa aktarma planı oluşturulamadı", normalizeError(err).message);
      return null;
    }
  },

  executeExport: async (req) => {
    try {
      const out = await batchApi.exportBatch(req);
      set({ lastExportOutcome: out });
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          `${out.results.length} bölüm dışa aktarıldı`,
          out.blocked_chapters.length > 0
            ? `${out.blocked_chapters.length} eksik bölüm standart politika gereği atlandı.`
            : "Arşiv bütünlüğü ve manifest doğrulandı."
        );
      await get().refreshSelectedBatch();
      return out;
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Dışa aktarma başarısız", normalizeError(err).message);
      return null;
    }
  },

  openBatchPageInEditor: async (taskId) => {
    const prevTask = get().editorActiveTaskId;
    if (prevTask && prevTask !== taskId) {
      try {
        await batchApi.releasePageEditorLock(prevTask);
      } catch {
        // Ignore
      }
    }
    try {
      const resp = await batchApi.openPageEditor(taskId);
      // Load the already-opened editor response into useEditorStore via job/image id
      const doc = resp.editor.snapshot.document;
      if (doc.job_id) {
        await useEditorStore.getState().openJobInEditor(doc.job_id);
      } else {
        useEditorStore.setState({
          documentId: doc.document_id,
          snapshot: resp.editor.snapshot,
          sourcePreview: resp.editor.source_preview,
          compositePreview: resp.editor.composite_preview,
          validation: resp.editor.validation,
          editorError: null,
        });
      }
      set({
        editorNavigation: resp.navigation,
        editorActiveTaskId: taskId,
      });
      useDesktopStore.getState().setScreen("editor");
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Sayfa editörde açılamadı", normalizeError(err).message);
    }
  },

  syncEditorSaveToBatch: async (documentId, revision) => {
    const taskId = get().editorActiveTaskId;
    if (!taskId || !isTauriRuntime()) return;
    try {
      await batchApi.syncBatchPageEditorSave(taskId, documentId, revision);
      await get().refreshSelectedBatch();
    } catch {
      // Non-fatal
    }
  },

  releaseActiveEditorPageLock: async () => {
    const taskId = get().editorActiveTaskId;
    if (taskId && isTauriRuntime()) {
      try {
        await batchApi.releasePageEditorLock(taskId);
      } catch {
        // Non-fatal
      }
    }
    set({ editorActiveTaskId: null, editorNavigation: null });
  },

  handleBatchEvent: (evt) => {
    set((s) => ({
      liveEvents: [...s.liveEvents, evt].slice(-MAX_LIVE_EVENTS),
    }));
    if (
      evt.batch_id &&
      evt.batch_id === get().selectedBatchId &&
      ["page_completed", "page_failed", "batch_started", "batch_completed", "queue_paused"].includes(
        evt.event_kind
      )
    ) {
      void get().refreshSelectedBatch();
    }
  },

  handleBatchFinished: (evt) => {
    const autoDir = get().quickAutoExportByBatch[evt.batch_id];
    set((s) => {
      const nextMap = { ...s.quickAutoExportByBatch };
      delete nextMap[evt.batch_id];
      return {
        runningBatchId: s.runningBatchId === evt.batch_id ? null : s.runningBatchId,
        selectedBatch:
          s.selectedBatchId === evt.batch_id && evt.detail ? evt.detail : s.selectedBatch,
        quickAutoExportByBatch: nextMap,
      };
    });
    if (evt.error) {
      useDesktopStore.getState().pushToast("err", "Toplu işlem hata ile sonlandı", evt.error.message);
    } else {
      useDesktopStore
        .getState()
        .pushToast("ok", "Toplu işlem tamamlandı", `Durum: ${evt.status}`);
      if (
        autoDir &&
        (evt.status === "completed" ||
          evt.status === "completed_with_review" ||
          evt.status === "partially_completed")
      ) {
        void batchApi
          .exportBatch({
            batch_id: evt.batch_id,
            batch_chapter_ids: null,
            output_dir: autoDir,
            format: "folder",
            compression: "deflate",
            policy: "only_eligible",
            filename_policy: "original_filename",
            overwrite_existing: false,
          })
          .then((outcome) => {
            const exportedTotal = outcome.results.reduce((s, r) => s + r.exported_pages, 0);
            useDesktopStore
              .getState()
              .pushToast(
                "ok",
                "Sonuçlar Otomatik Kaydedildi",
                `${exportedTotal} sayfa ${autoDir} klasörüne kaydedildi.`
              );
          })
          .catch((err) => {
            useDesktopStore
              .getState()
              .pushToast("warn", "Otomatik Dışa Aktarma Başarısız", normalizeError(err).message);
          });
      }
    }
    void get().refreshBatches();
  },
}));
