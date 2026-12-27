import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type { PreviewDescriptor } from "../../../types/backend";
import type {
  BatchChapterRecord,
  BatchConfig,
  BatchDetail,
  BatchEventRecord,
  BatchExportOutcome,
  BatchFinishedEvent,
  BatchProgress,
  BatchRecord,
  BatchReviewItem,
  BatchStatistics,
  ChapterEditorNavigation,
  ChapterValidationReport,
  CommitImportRequest,
  CommitImportResult,
  CreateBatchRequest,
  ExportPlan,
  ExportRequest,
  ExportResultRecord,
  ImportPlan,
  ImportPlanEdit,
  ImportScanRequest,
  ImportValidationReport,
  PageRetryRequest,
  PageStatusBundle,
  PageTaskRecord,
  QueuePriority,
  QueueReorderAction,
} from "../../../types/batch";
import type { DesktopEditorOpenResponse } from "../../../types/editor";

export interface OpenBatchPageEditorResponse {
  editor: DesktopEditorOpenResponse;
  navigation: ChapterEditorNavigation;
}

export const batchApi = {
  // Native OS file/folder/archive pickers
  pickImagesDialog: async (): Promise<string[]> => {
    const res = await open({
      multiple: true,
      title: "Toplu İşlem İçin Görselleri Seçin",
      filters: [{ name: "Manga Görselleri", extensions: ["png", "jpg", "jpeg", "webp"] }],
    });
    if (!res) return [];
    return Array.isArray(res) ? res : [res];
  },

  pickFoldersDialog: async (): Promise<string[]> => {
    const res = await open({
      multiple: true,
      directory: true,
      title: "Bölüm veya Seri Klasörü Seçin",
    });
    if (!res) return [];
    return Array.isArray(res) ? res : [res];
  },

  pickArchivesDialog: async (): Promise<string[]> => {
    const res = await open({
      multiple: true,
      title: "ZIP / CBZ Bölüm Arşivi Seçin",
      filters: [{ name: "Bölüm Arşivleri", extensions: ["zip", "cbz"] }],
    });
    if (!res) return [];
    return Array.isArray(res) ? res : [res];
  },

  pickExportFolderDialog: async (): Promise<string | null> => {
    const res = await open({
      multiple: false,
      directory: true,
      title: "Dışa Aktarma Hedef Klasörünü Seçin",
    });
    if (!res) return null;
    return Array.isArray(res) ? res[0] ?? null : res;
  },

  // Import plan lifecycle
  scanImportSources: (request: ImportScanRequest) =>
    invoke<ImportPlan>("scan_import_sources", { request }),
  getImportPlan: (planId: string) => invoke<ImportPlan>("get_import_plan", { planId }),
  updateImportOrder: (planId: string, expectedRevision: number, edit: ImportPlanEdit) =>
    invoke<ImportPlan>("update_import_order", { planId, expectedRevision, edit }),
  validateImportPlan: (planId: string) =>
    invoke<ImportValidationReport>("validate_import_plan", { planId }),
  commitImportPlan: (request: CommitImportRequest) =>
    invoke<CommitImportResult>("commit_import_plan", { request }),
  cancelImport: (planId: string) => invoke<void>("cancel_import", { planId }),

  // Batch queue & control
  createBatch: (request: CreateBatchRequest) => invoke<BatchRecord>("create_batch", { request }),
  getBatch: (batchId: string) => invoke<BatchDetail>("get_batch", { batchId }),
  listBatches: (limit?: number) => invoke<BatchRecord[]>("list_batches", { limit }),
  listInterruptedBatches: () => invoke<BatchRecord[]>("list_interrupted_batches"),
  updateBatchConfig: (batchId: string, config: BatchConfig) =>
    invoke<BatchRecord>("update_batch_config", { batchId, config }),
  startBatch: (batchId: string) => invoke<BatchDetail>("start_batch", { batchId }),
  pauseBatch: (batchId: string) => invoke<BatchRecord>("pause_batch", { batchId }),
  resumeBatch: (batchId: string) => invoke<BatchDetail>("resume_batch", { batchId }),
  cancelBatch: (batchId: string) => invoke<BatchRecord>("cancel_batch", { batchId }),

  // Chapters & pages
  listBatchChapters: (batchId: string) =>
    invoke<BatchChapterRecord[]>("list_batch_chapters", { batchId }),
  listChapterPages: (batchChapterId: string) =>
    invoke<PageTaskRecord[]>("list_chapter_pages", { batchChapterId }),
  reorderQueueItem: (batchChapterId: string, action: QueueReorderAction) =>
    invoke<BatchChapterRecord[]>("reorder_queue_item", { batchChapterId, action }),
  updateQueuePriority: (batchChapterId: string, priority: QueuePriority) =>
    invoke<BatchChapterRecord>("update_queue_priority", { batchChapterId, priority }),
  pauseChapter: (batchChapterId: string) =>
    invoke<BatchChapterRecord>("pause_chapter", { batchChapterId }),
  resumeChapter: (batchChapterId: string) =>
    invoke<BatchChapterRecord>("resume_chapter", { batchChapterId }),
  cancelChapter: (batchChapterId: string) =>
    invoke<BatchChapterRecord>("cancel_chapter", { batchChapterId }),
  retryChapter: (
    batchChapterId: string,
    failedOnly = true,
    allowOverwriteManualEdits = false
  ) =>
    invoke<number>("retry_chapter", {
      batchChapterId,
      failedOnly,
      allowOverwriteManualEdits,
    }),
  retryFailedBatchPages: (batchId: string) =>
    invoke<number>("retry_failed_batch_pages", { batchId }),
  retryPage: (taskId: string, request: PageRetryRequest) =>
    invoke<PageTaskRecord>("retry_page", { taskId, request }),
  cancelPage: (taskId: string) => invoke<PageTaskRecord>("cancel_page", { taskId }),
  getPageProcessingStatus: (taskId: string) =>
    invoke<PageStatusBundle>("get_page_processing_status", { taskId }),
  getBatchPageThumbnail: (taskId: string, maxEdge = 220) =>
    invoke<PreviewDescriptor>("get_batch_page_thumbnail", { taskId, maxEdge }),

  // Editor navigation & lock sync
  openPageEditor: (taskId: string) =>
    invoke<OpenBatchPageEditorResponse>("open_page_editor", { taskId }),
  releasePageEditorLock: (taskId: string) =>
    invoke<void>("release_page_editor_lock", { taskId }),
  syncBatchPageEditorSave: (taskId: string, editorDocumentId: string, editorRevision: number) =>
    invoke<PageTaskRecord>("sync_batch_page_editor_save", {
      taskId,
      editorDocumentId,
      editorRevision,
    }),
  getChapterEditorNavigation: (taskId: string) =>
    invoke<ChapterEditorNavigation>("get_chapter_editor_navigation", { taskId }),

  // Progress, review & validation
  getBatchProgress: (batchId: string) => invoke<BatchProgress>("get_batch_progress", { batchId }),
  getBatchStatistics: (batchId: string) =>
    invoke<BatchStatistics>("get_batch_statistics", { batchId }),
  getBatchReviewItems: (batchId: string) =>
    invoke<BatchReviewItem[]>("get_batch_review_items", { batchId }),
  acknowledgeBatchPageReview: (taskId: string, acknowledged: boolean) =>
    invoke<PageTaskRecord>("acknowledge_batch_page_review", { taskId, acknowledged }),
  validateChapterOutput: (chapterId: string) =>
    invoke<ChapterValidationReport>("validate_chapter_output", { chapterId }),

  // Export
  planChapterExport: (request: ExportRequest) =>
    invoke<ExportPlan>("plan_chapter_export", { request }),
  exportChapter: (request: ExportRequest) =>
    invoke<BatchExportOutcome>("export_chapter", { request }),
  exportBatch: (request: ExportRequest) => invoke<BatchExportOutcome>("export_batch", { request }),
  cancelExport: (batchId: string) => invoke<void>("cancel_export", { batchId }),
  getExportResult: (exportId: string) =>
    invoke<ExportResultRecord>("get_export_result", { exportId }),
  listExportResults: (batchId?: string, chapterId?: string) =>
    invoke<ExportResultRecord[]>("list_export_results", { batchId, chapterId }),

  // Live events
  listenBatchEvent: (cb: (evt: BatchEventRecord) => void): Promise<UnlistenFn> =>
    listen<BatchEventRecord>("batch://event", (e) => cb(e.payload)),
  listenBatchFinished: (cb: (evt: BatchFinishedEvent) => void): Promise<UnlistenFn> =>
    listen<BatchFinishedEvent>("batch://finished", (e) => cb(e.payload)),
};
