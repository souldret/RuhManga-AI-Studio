import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AssetType,
  BrandingAsset,
  BrandingAssetUsage,
  ChapterPublicationResult,
  DesktopBrandingAssetImportResponse,
  DesktopBrandingAssetInspect,
  DesktopPublicationPreviewResponse,
  PackageVerificationReport,
  PublicationEvent,
  PublicationFinishedEvent,
  PublicationHistoryEntry,
  PublicationPlan,
  PublicationPlanEdit,
  PublicationProfile,
  PublicationProfileConfig,
  PublicationRequest,
  PublicationTemplate,
  PublicationValidationReport,
  SeriesPublicationSettings,
  WebsiteIntegrationStatus,
} from "../../../types/publication";

export const publicationApi = {
  // Native OS file/folder pickers
  pickBrandingAssetDialog: async (): Promise<string | null> => {
    const res = await open({
      multiple: false,
      title: "Marka veya Watermark Görseli Seçin",
      filters: [{ name: "Görseller", extensions: ["png", "webp", "jpg", "jpeg"] }],
    });
    return typeof res === "string" ? res : null;
  },

  pickExportFolderDialog: async (): Promise<string | null> => {
    const res = await open({
      multiple: false,
      directory: true,
      title: "Yayın Dışa Aktarma Klasörü Seçin",
    });
    return typeof res === "string" ? res : null;
  },

  pickExportZipDialog: async (defaultName: string): Promise<string | null> => {
    const res = await save({
      title: "Yayın ZIP Paketini Kaydet",
      defaultPath: defaultName,
      filters: [{ name: "ZIP Yayın Paketi", extensions: ["zip"] }],
    });
    return typeof res === "string" ? res : null;
  },

  // Profiles & templates
  listProfiles: (): Promise<PublicationProfile[]> => invoke("list_publication_profiles"),

  createProfile: (
    name: string,
    description: string,
    config: PublicationProfileConfig
  ): Promise<PublicationProfile> =>
    invoke("create_publication_profile", { name, description, config }),

  updateProfile: (
    profileId: string,
    name: string | null,
    description: string | null,
    config: PublicationProfileConfig
  ): Promise<PublicationProfile> =>
    invoke("update_publication_profile", {
      profileId,
      name,
      description,
      config,
    }),

  duplicateProfile: (profileId: string, newName?: string): Promise<PublicationProfile> =>
    invoke("duplicate_publication_profile", {
      profileId,
      newName: newName ?? null,
    }),

  listTemplates: (): Promise<PublicationTemplate[]> => invoke("list_publication_templates"),

  saveTemplate: (template: PublicationTemplate): Promise<PublicationTemplate> =>
    invoke("save_publication_template", { template }),

  getSeriesSettings: (seriesId: string): Promise<SeriesPublicationSettings | null> =>
    invoke("get_series_publication_settings", { seriesId }),

  saveSeriesSettings: (
    settings: SeriesPublicationSettings
  ): Promise<SeriesPublicationSettings> =>
    invoke("save_series_publication_settings", { settings }),

  // Branding Asset Library
  listAssets: (assetType?: AssetType | null): Promise<BrandingAsset[]> =>
    invoke("list_branding_assets", { assetType: assetType ?? null }),

  importAsset: (
    inputPath: string,
    assetType: AssetType,
    displayName?: string | null,
    existingAssetId?: string | null,
    licenseInfo?: string | null
  ): Promise<DesktopBrandingAssetImportResponse> =>
    invoke("import_branding_asset", {
      inputPath,
      assetType,
      displayName: displayName ?? null,
      existingAssetId: existingAssetId ?? null,
      licenseInfo: licenseInfo ?? null,
    }),

  inspectAsset: (
    assetId: string,
    revision?: number | null
  ): Promise<DesktopBrandingAssetInspect> =>
    invoke("inspect_branding_asset", { assetId, revision: revision ?? null }),

  removeAsset: (assetId: string): Promise<BrandingAssetUsage> =>
    invoke("remove_branding_asset", { assetId }),

  // Planning, Validation & Real Preview
  createPlan: (request: PublicationRequest): Promise<PublicationPlan> =>
    invoke("create_publication_plan", { request }),

  getPlan: (planId: string): Promise<PublicationPlan> =>
    invoke("get_publication_plan", { planId }),

  updatePlan: (
    planId: string,
    expectedRevision: number,
    edit: PublicationPlanEdit
  ): Promise<PublicationPlan> =>
    invoke("update_publication_plan", { planId, expectedRevision, edit }),

  validatePlan: (planId: string): Promise<PublicationValidationReport> =>
    invoke("validate_publication_plan", { planId }),

  renderPreview: (
    planId: string,
    pageTaskId: string,
    sliceIndex = 0,
    maxEdge = 1600
  ): Promise<DesktopPublicationPreviewResponse> =>
    invoke("render_publication_preview", {
      planId,
      pageTaskId,
      sliceIndex,
      maxEdge,
    }),

  // Preparation, Export, Verification, History
  preparePublication: (
    planId: string,
    expectedRevision?: number | null
  ): Promise<ChapterPublicationResult> =>
    invoke("prepare_publication", { planId, expectedRevision: expectedRevision ?? null }),

  cancelPublication: (publicationId: string): Promise<void> =>
    invoke("cancel_publication", { publicationId }),

  resumePublication: (publicationId: string): Promise<ChapterPublicationResult> =>
    invoke("resume_publication", { publicationId }),

  exportFolder: (
    publicationId: string,
    destinationDir: string,
    overwriteExisting = false
  ): Promise<ChapterPublicationResult> =>
    invoke("export_publication_folder", {
      publicationId,
      destinationDir,
      overwriteExisting,
    }),

  exportZip: (
    publicationId: string,
    destinationPath: string,
    overwriteExisting = false
  ): Promise<ChapterPublicationResult> =>
    invoke("export_publication_zip", {
      publicationId,
      destinationPath,
      overwriteExisting,
    }),

  verifyPackage: (publicationId: string): Promise<PackageVerificationReport> =>
    invoke("verify_publication_package", { publicationId }),

  listHistory: (
    seriesId?: string | null,
    chapterId?: string | null,
    limit = 100
  ): Promise<PublicationHistoryEntry[]> =>
    invoke("list_publication_history", {
      seriesId: seriesId ?? null,
      chapterId: chapterId ?? null,
      limit,
    }),

  getWebsiteStatus: (): Promise<WebsiteIntegrationStatus> =>
    invoke("get_website_integration_status"),

  revealOutput: (publicationId: string): Promise<string> =>
    invoke("reveal_publication_output", { publicationId }),

  // Live backend events
  listenPublicationEvent: (handler: (evt: PublicationEvent) => void): Promise<UnlistenFn> =>
    listen<PublicationEvent>("publication://event", (e) => handler(e.payload)),

  listenPublicationFinished: (
    handler: (evt: PublicationFinishedEvent) => void
  ): Promise<UnlistenFn> =>
    listen<PublicationFinishedEvent>("publication://finished", (e) => handler(e.payload)),
};
