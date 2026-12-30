import { create } from "zustand";
import type { DesktopError } from "../../../types/backend";
import type {
  AssetType,
  BrandingAsset,
  ChapterPublicationResult,
  DesktopPublicationPreviewResponse,
  PackageVerificationReport,
  PublicationEvent,
  PublicationFinishedEvent,
  PublicationHistoryEntry,
  PublicationPlan,
  PublicationPlanEdit,
  PublicationProfile,
  PublicationProfilePatch,
  PublicationRequest,
  PublicationTabId,
  PublicationTemplate,
  WebsiteIntegrationStatus,
} from "../../../types/publication";
import { publicationApi } from "../services/publicationApi";

export type CompareViewMode = "side_by_side" | "slider" | "output_only" | "master_only";

interface PublicationState {
  activeTab: PublicationTabId;
  profiles: PublicationProfile[];
  templates: PublicationTemplate[];
  assets: BrandingAsset[];
  history: PublicationHistoryEntry[];
  websiteStatus: WebsiteIntegrationStatus | null;

  selectedBatchChapterId: string | null;
  selectedProfileId: string;
  selectedTemplateId: string | null;
  selectedPageTaskId: string | null;
  selectedSliceIndex: number;
  allowReviewRequired: boolean;
  overrides: PublicationProfilePatch;

  plan: PublicationPlan | null;
  preview: DesktopPublicationPreviewResponse | null;
  previewRequestSeq: number;
  compareMode: CompareViewMode;
  sliderPosition: number;
  showWatermarkPreview: boolean;
  zoomPercent: number;

  busy: boolean;
  previewLoading: boolean;
  preparing: boolean;
  activeProgress: PublicationEvent | null;
  lastResult: ChapterPublicationResult | null;
  lastVerification: PackageVerificationReport | null;
  error: DesktopError | null;

  setActiveTab: (tab: PublicationTabId) => void;
  setCompareMode: (mode: CompareViewMode) => void;
  setSliderPosition: (pos: number) => void;
  setShowWatermarkPreview: (show: boolean) => void;
  setZoomPercent: (zoom: number) => void;
  setSelectedProfileId: (id: string) => void;
  setSelectedTemplateId: (id: string | null) => void;
  setAllowReviewRequired: (allow: boolean) => void;
  setOverrides: (patch: PublicationProfilePatch) => void;
  clearError: () => void;

  bootstrap: () => Promise<void>;
  refreshHistory: () => Promise<void>;
  refreshAssets: (assetType?: AssetType | null) => Promise<void>;
  refreshProfiles: () => Promise<void>;
  importAsset: (path: string, assetType: AssetType, displayName?: string) => Promise<void>;
  removeAsset: (assetId: string) => Promise<void>;
  duplicateProfile: (profileId: string, newName?: string) => Promise<void>;

  buildPlanForChapter: (batchChapterId: string) => Promise<PublicationPlan | null>;
  applyPlanEdit: (edit: PublicationPlanEdit) => Promise<void>;
  renderCurrentPreview: (pageTaskId?: string, sliceIndex?: number) => Promise<void>;
  prepareActivePlan: () => Promise<ChapterPublicationResult | null>;
  exportActivePublication: (format: "folder" | "zip", destination: string) => Promise<void>;
  verifyPublication: (publicationId: string) => Promise<void>;
  revealPublicationOutput: (publicationId: string) => Promise<void>;

  handlePublicationEvent: (evt: PublicationEvent) => void;
  handlePublicationFinished: (evt: PublicationFinishedEvent) => void;
}

function toDesktopError(err: unknown): DesktopError {
  if (err && typeof err === "object" && "message" in err && "code" in err) {
    return err as DesktopError;
  }
  return {
    code: "publication_ui_error",
    message: err instanceof Error ? err.message : String(err),
    recoverable: true,
  };
}

export const usePublicationStore = create<PublicationState>((set, get) => ({
  activeTab: "workspace",
  profiles: [],
  templates: [],
  assets: [],
  history: [],
  websiteStatus: null,

  selectedBatchChapterId: null,
  selectedProfileId: "ruhmanga-balanced",
  selectedTemplateId: null,
  selectedPageTaskId: null,
  selectedSliceIndex: 0,
  allowReviewRequired: false,
  overrides: {},

  plan: null,
  preview: null,
  previewRequestSeq: 0,
  compareMode: "side_by_side",
  sliderPosition: 50,
  showWatermarkPreview: true,
  zoomPercent: 100,

  busy: false,
  previewLoading: false,
  preparing: false,
  activeProgress: null,
  lastResult: null,
  lastVerification: null,
  error: null,

  setActiveTab: (activeTab) => set({ activeTab }),
  setCompareMode: (compareMode) => set({ compareMode }),
  setSliderPosition: (sliderPosition) =>
    set({ sliderPosition: Math.max(0, Math.min(100, sliderPosition)) }),
  setShowWatermarkPreview: (showWatermarkPreview) => set({ showWatermarkPreview }),
  setZoomPercent: (zoomPercent) => set({ zoomPercent: Math.max(25, Math.min(400, zoomPercent)) }),
  setSelectedProfileId: (selectedProfileId) => set({ selectedProfileId }),
  setSelectedTemplateId: (selectedTemplateId) => set({ selectedTemplateId }),
  setAllowReviewRequired: (allowReviewRequired) => set({ allowReviewRequired }),
  setOverrides: (overrides) => set({ overrides }),
  clearError: () => set({ error: null }),

  bootstrap: async () => {
    set({ busy: true, error: null });
    try {
      const [profiles, templates, assets, history, websiteStatus] = await Promise.all([
        publicationApi.listProfiles(),
        publicationApi.listTemplates(),
        publicationApi.listAssets(null),
        publicationApi.listHistory(null, null, 100),
        publicationApi.getWebsiteStatus(),
      ]);
      set({ profiles, templates, assets, history, websiteStatus, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  refreshHistory: async () => {
    try {
      const history = await publicationApi.listHistory(null, null, 100);
      set({ history });
    } catch (err) {
      set({ error: toDesktopError(err) });
    }
  },

  refreshAssets: async (assetType = null) => {
    try {
      const assets = await publicationApi.listAssets(assetType);
      set({ assets });
    } catch (err) {
      set({ error: toDesktopError(err) });
    }
  },

  refreshProfiles: async () => {
    try {
      const profiles = await publicationApi.listProfiles();
      set({ profiles });
    } catch (err) {
      set({ error: toDesktopError(err) });
    }
  },

  importAsset: async (path, assetType, displayName) => {
    set({ busy: true, error: null });
    try {
      await publicationApi.importAsset(path, assetType, displayName ?? null, null, null);
      const assets = await publicationApi.listAssets(null);
      set({ assets, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  removeAsset: async (assetId) => {
    set({ busy: true, error: null });
    try {
      await publicationApi.removeAsset(assetId);
      const assets = await publicationApi.listAssets(null);
      set({ assets, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  duplicateProfile: async (profileId, newName) => {
    set({ busy: true, error: null });
    try {
      await publicationApi.duplicateProfile(profileId, newName);
      const profiles = await publicationApi.listProfiles();
      set({ profiles, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  buildPlanForChapter: async (batchChapterId) => {
    const st = get();
    set({ busy: true, error: null, selectedBatchChapterId: batchChapterId });
    try {
      const req: PublicationRequest = {
        batch_chapter_id: batchChapterId,
        profile_id: st.selectedProfileId,
        template_id: st.selectedTemplateId,
        overrides: Object.keys(st.overrides).length > 0 ? st.overrides : null,
        allow_review_required: st.allowReviewRequired,
        apply_series_overrides: true,
      };
      const plan = await publicationApi.createPlan(req);
      const firstPage = plan.master_pages[0]?.task_id ?? null;
      set({
        plan,
        selectedPageTaskId: firstPage,
        selectedSliceIndex: 0,
        preview: null,
        busy: false,
      });
      return plan;
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
      return null;
    }
  },

  applyPlanEdit: async (edit) => {
    const plan = get().plan;
    if (!plan) return;
    set({ busy: true, error: null });
    try {
      const updated = await publicationApi.updatePlan(plan.plan_id, plan.revision, edit);
      set({ plan: updated, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  renderCurrentPreview: async (pageTaskId, sliceIndex) => {
    const st = get();
    const plan = st.plan;
    const tid = pageTaskId ?? st.selectedPageTaskId ?? plan?.master_pages[0]?.task_id;
    if (!plan || !tid) return;
    const sIdx = sliceIndex ?? st.selectedSliceIndex;
    const reqSeq = st.previewRequestSeq + 1;
    set({
      previewRequestSeq: reqSeq,
      previewLoading: true,
      error: null,
      selectedPageTaskId: tid,
      selectedSliceIndex: sIdx,
    });
    try {
      const preview = await publicationApi.renderPreview(plan.plan_id, tid, sIdx, 1600);
      if (get().previewRequestSeq !== reqSeq) {
        return;
      }
      set({ preview, previewLoading: false });
    } catch (err) {
      if (get().previewRequestSeq !== reqSeq) {
        return;
      }
      set({ previewLoading: false, error: toDesktopError(err) });
    }
  },

  prepareActivePlan: async () => {
    const plan = get().plan;
    if (!plan) return null;
    set({ preparing: true, error: null, activeProgress: null });
    try {
      const res = await publicationApi.preparePublication(plan.plan_id, plan.revision);
      const history = await publicationApi.listHistory(null, null, 100);
      set({ preparing: false, lastResult: res, history });
      return res;
    } catch (err) {
      set({ preparing: false, error: toDesktopError(err) });
      return null;
    }
  },

  exportActivePublication: async (format, destination) => {
    const pubId = get().lastResult?.publication_id;
    if (!pubId) return;
    set({ busy: true, error: null });
    try {
      const res =
        format === "zip"
          ? await publicationApi.exportZip(pubId, destination, true)
          : await publicationApi.exportFolder(pubId, destination, true);
      const verification = await publicationApi.verifyPackage(res.publication_id);
      const history = await publicationApi.listHistory(null, null, 100);
      set({ lastResult: res, lastVerification: verification, history, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  verifyPublication: async (publicationId) => {
    set({ busy: true, error: null });
    try {
      const lastVerification = await publicationApi.verifyPackage(publicationId);
      set({ lastVerification, busy: false });
    } catch (err) {
      set({ busy: false, error: toDesktopError(err) });
    }
  },

  revealPublicationOutput: async (publicationId) => {
    try {
      await publicationApi.revealOutput(publicationId);
    } catch (err) {
      set({ error: toDesktopError(err) });
    }
  },

  handlePublicationEvent: (evt) => set({ activeProgress: evt }),

  handlePublicationFinished: (evt) => {
    set({
      preparing: false,
      lastResult: evt.result ?? get().lastResult,
      error: evt.error ?? null,
    });
    void get().refreshHistory();
  },
}));
