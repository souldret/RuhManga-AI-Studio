import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  DesktopOutputFormat,
  OcrLanguage,
  PreviewDescriptor,
  TranslationProfile,
} from "../../../types/backend";
import type {
  DesktopEditorAiEvent,
  DesktopEditorAiRequestAck,
  DesktopEditorComposeResponse,
  DesktopEditorHistoryResponse,
  DesktopEditorMaskOverlayResponse,
  DesktopEditorOpenResponse,
  DesktopEditorTileResponse,
  EditorCommand,
  EditorExportReport,
  EditorSessionSnapshot,
  EditorValidationReport,
  ImageRect,
  RegionCleanMethod,
  RetranslateAction,
} from "../../../types/editor";

export const editorApi = {
  openDocument: (jobId: string) =>
    invoke<DesktopEditorOpenResponse>("open_editor_document", { jobId }),

  openImage: (imageId: string) =>
    invoke<DesktopEditorOpenResponse>("open_editor_image", { imageId }),

  getSnapshot: (documentId: string) =>
    invoke<EditorSessionSnapshot>("get_editor_snapshot", { documentId }),

  getHistory: (documentId: string) =>
    invoke<DesktopEditorHistoryResponse>("get_editor_history", { documentId }),

  applyCommand: (
    documentId: string,
    expectedRevision: number,
    command: EditorCommand
  ) =>
    invoke<EditorSessionSnapshot>("apply_editor_command", {
      documentId,
      expectedRevision,
      command,
    }),

  undo: (documentId: string) =>
    invoke<EditorSessionSnapshot>("undo_editor_command", { documentId }),

  redo: (documentId: string) =>
    invoke<EditorSessionSnapshot>("redo_editor_command", { documentId }),

  save: (documentId: string) =>
    invoke<EditorSessionSnapshot>("save_editor_document", { documentId }),

  composePreview: (documentId: string, maxEdge?: number) =>
    invoke<DesktopEditorComposeResponse>("compose_editor_preview", {
      documentId,
      maxEdge,
    }),

  composeTile: (documentId: string, tileRect: ImageRect) =>
    invoke<DesktopEditorTileResponse>("compose_editor_tile", {
      documentId,
      tileRect,
    }),

  renderMaskOverlay: (documentId: string, regionId: string) =>
    invoke<DesktopEditorMaskOverlayResponse>("render_editor_mask_overlay", {
      documentId,
      regionId,
    }),

  getAssetPreview: (documentId: string, relativeAsset: string) =>
    invoke<PreviewDescriptor>("get_editor_asset_preview", {
      documentId,
      relativeAsset,
    }),

  validateDocument: (documentId: string) =>
    invoke<EditorValidationReport>("validate_editor_document", { documentId }),

  exportDocument: (
    documentId: string,
    destination: string,
    format?: DesktopOutputFormat,
    jpegQuality?: number,
    allowReviewWarnings = false
  ) =>
    invoke<EditorExportReport>("export_editor_document", {
      documentId,
      destination,
      format,
      jpegQuality,
      allowReviewWarnings,
    }),

  requestRegionOcr: (
    documentId: string,
    regionId: string,
    language?: OcrLanguage
  ) =>
    invoke<DesktopEditorAiRequestAck>("request_region_ocr", {
      documentId,
      regionId,
      language,
    }),

  requestRegionTranslation: (
    documentId: string,
    regionId: string,
    action: RetranslateAction,
    customInstruction?: string,
    profile?: TranslationProfile,
    modelId?: string
  ) =>
    invoke<DesktopEditorAiRequestAck>("request_region_translation", {
      documentId,
      regionId,
      action,
      customInstruction,
      profile,
      modelId,
    }),

  requestRegionCleaning: (
    documentId: string,
    regionId: string,
    method: RegionCleanMethod
  ) =>
    invoke<DesktopEditorAiRequestAck>("request_region_cleaning", {
      documentId,
      regionId,
      method,
    }),

  listenAiCandidate: (cb: (event: DesktopEditorAiEvent) => void): Promise<UnlistenFn> =>
    listen<DesktopEditorAiEvent>("editor://ai-candidate", (e) => cb(e.payload)),
};
