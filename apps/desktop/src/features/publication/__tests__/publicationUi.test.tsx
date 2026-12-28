import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { PublicationPage } from "../PublicationPage";
import { publicationApi } from "../services/publicationApi";
import { usePublicationStore } from "../stores/usePublicationStore";
import { useBatchStore } from "../../batch/stores/useBatchStore";

vi.mock("../services/publicationApi", () => ({
  publicationApi: {
    pickBrandingAssetDialog: vi.fn(),
    pickExportFolderDialog: vi.fn(),
    pickExportZipDialog: vi.fn(),
    listProfiles: vi.fn(),
    createProfile: vi.fn(),
    updateProfile: vi.fn(),
    duplicateProfile: vi.fn(),
    listTemplates: vi.fn(),
    saveTemplate: vi.fn(),
    getSeriesSettings: vi.fn(),
    saveSeriesSettings: vi.fn(),
    listAssets: vi.fn(),
    importAsset: vi.fn(),
    inspectAsset: vi.fn(),
    removeAsset: vi.fn(),
    createPlan: vi.fn(),
    getPlan: vi.fn(),
    updatePlan: vi.fn(),
    validatePlan: vi.fn(),
    renderPreview: vi.fn(),
    preparePublication: vi.fn(),
    cancelPublication: vi.fn(),
    resumePublication: vi.fn(),
    exportFolder: vi.fn(),
    exportZip: vi.fn(),
    verifyPackage: vi.fn(),
    listHistory: vi.fn(),
    getWebsiteStatus: vi.fn(),
    listenPublicationEvent: vi.fn(),
    listenPublicationFinished: vi.fn(),
  },
}));

const MOCK_PROFILES = [
  {
    profile_id: "ruhmanga-balanced",
    name: "RuhManga — Dengeli",
    description: "Dengeli WebP profili",
    is_builtin: true,
    revision: 1,
    created_unix_ms: 1,
    updated_unix_ms: 1,
    config: {
      schema_version: 1,
      target: "ruhmanga.net",
      watermark: {
        enabled: true,
        source: {
          kind: "text" as const,
          text: "ruhmanga.net",
          font_family: "Balsamiq Sans",
          font_weight: 700,
          font_size_px: null,
          fill_color: [255, 255, 255] as [number, number, number],
          stroke_enabled: true,
          stroke_color: [20, 22, 28] as [number, number, number],
          stroke_width_px: 2,
          shadow_enabled: true,
          shadow_color: [0, 0, 0] as [number, number, number],
          shadow_opacity: 0.45,
          shadow_offset_x_px: 1.5,
          shadow_offset_y_px: 1.5,
          shadow_blur_px: 2,
          letter_spacing_px: 0,
          rotation_degrees: 0,
        },
        placement: {
          position: "automatic" as const,
          horizontal_margin_px: 20,
          vertical_margin_px: 20,
          relative_width: 0.22,
          absolute_width_px: null,
          opacity: 0.8,
          rotation_degrees: 0,
          min_width_px: 72,
          max_width_px: 420,
          max_page_width_fraction: 0.55,
          max_page_area_fraction: 0.25,
          repeated_vertical_interval_px: null,
          manual_pages: {},
        },
        distribution: { kind: "every_page" as const },
      },
      chapter_assets: { chapter_start: null, chapter_end: null, credits: [] },
      optimization: {
        format: "webp" as const,
        mode: "adaptive" as const,
        policy: "adaptive_by_content" as const,
        quality: 85,
        min_quality: 78,
        target_file_size_bytes: null,
        max_file_size_bytes: null,
        strict_max_file_size: false,
        max_encode_attempts: 6,
        png_effort: "best" as const,
        jpeg_background_rgb: [255, 255, 255] as [number, number, number],
      },
      resize: {
        mode: { mode: "maximum_width" as const, max_width: 1600 },
        allow_upscale: false,
        interpolation: "Lanczos3",
      },
      slicing: {
        enabled: true,
        mode: "encoder_aware" as const,
        max_height_px: 12000,
        min_slice_height_px: 128,
        boundary_search_radius_px: 180,
      },
      merge: { enabled: false, max_merged_height_px: 8000, max_merged_pixels: 40000000 },
      filename_policy: { policy: "sequential" as const },
      archive_compression: "stored" as const,
      export_zip_default: true,
    },
  },
];

const MOCK_WEBSITE_STATUS = {
  target_site: "https://ruhmanga.net",
  mode: "local_export_only" as const,
  status_label: "Yapılandırılmadı — Yalnızca Yerel Dışa Aktarma",
  configured: false,
  api_documentation_verified: false,
  credential_store_status: "os_credential_manager_unconfigured (plaintext fallback disabled)",
  message: "ruhmanga.net için doğrulanmış bir yükleme API sözleşmesi mevcut değil.",
  capabilities: {
    adapter_id: "local_export_only",
    mode: "local_export_only",
    target_origin: "https://ruhmanga.net",
    configured: false,
    supports_drafts: false,
    supports_remote_verification: false,
    supports_idempotency_key: false,
    max_file_size_bytes: null,
    max_parallel_uploads: 0,
    allowed_formats: ["webp", "png", "jpeg"],
    missing_requirements: ["Doğrulanmış ruhmanga.net API dokümantasyonu"],
  },
};

describe("PublicationPage — Yayın Merkezi UI", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    usePublicationStore.setState({
      activeTab: "workspace",
      profiles: [],
      templates: [],
      assets: [],
      history: [],
      websiteStatus: null,
      plan: null,
      preview: null,
      lastResult: null,
      lastVerification: null,
      error: null,
    });
    useBatchStore.setState({
      batches: [],
      selectedBatch: null,
      refreshBatches: vi.fn().mockResolvedValue(undefined),
      selectBatch: vi.fn().mockResolvedValue(undefined),
    });

    vi.mocked(publicationApi.listProfiles).mockResolvedValue(MOCK_PROFILES);
    vi.mocked(publicationApi.listTemplates).mockResolvedValue([]);
    vi.mocked(publicationApi.listAssets).mockResolvedValue([]);
    vi.mocked(publicationApi.listHistory).mockResolvedValue([
      {
        publication_id: "pub-101",
        plan_id: "pplan-1",
        series_id: null,
        chapter_id: null,
        batch_chapter_id: "bch-1",
        chapter_label: "Chapter 101",
        profile_id: "ruhmanga-balanced",
        profile_revision: 1,
        format: "webp",
        source_page_count: 2,
        output_image_count: 2,
        branding_image_count: 0,
        master_size_bytes: 200_000,
        final_size_bytes: 95_000,
        duration_ms: 48,
        export_destination: "Chapter_101.zip",
        output_checksum: "abc123",
        archive_sha256: "def456",
        status: "exported_locally",
        readiness: "ready",
        review_status: "not_required",
        local_validation_status: "ready",
        remote_status: null,
        created_unix_ms: 1700000000000,
        completed_unix_ms: 1700000000048,
        stale: false,
      },
    ]);
    vi.mocked(publicationApi.getWebsiteStatus).mockResolvedValue(MOCK_WEBSITE_STATUS);
  });

  it("renders Yayın Merkezi with all 7 Turkish tabs and target ruhmanga.net", async () => {
    render(<PublicationPage />);
    expect(screen.getByText("Yayın Merkezi")).toBeInTheDocument();
    expect(screen.getByText("ruhmanga.net")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yayın Hazırlama" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yayın Profilleri" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Watermark Kütüphanesi" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Bölüm Görselleri" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Optimizasyon" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yayın Geçmişi" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Site Bağlantısı" })).toBeInTheDocument();

    await waitFor(() => {
      expect(publicationApi.listProfiles).toHaveBeenCalledTimes(1);
    });
  });

  it("disables lossy quality slider when PNG lossless format is selected", async () => {
    render(<PublicationPage />);
    await waitFor(() => expect(publicationApi.listProfiles).toHaveBeenCalled());
    const formatSelect = screen.getByLabelText("Görsel Formatı");
    fireEvent.change(formatSelect, { target: { value: "png" } });
    expect(screen.getByText(/Kayıpsız — Devre Dışı/i)).toBeInTheDocument();
  });

  it("honestly displays Site Bağlantısı as Yapılandırılmadı without fake connected state", async () => {
    render(<PublicationPage />);
    await waitFor(() => expect(publicationApi.getWebsiteStatus).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("button", { name: "Site Bağlantısı" }));
    expect(
      screen.getByText("Yapılandırılmadı — Yalnızca Yerel Dışa Aktarma")
    ).toBeInTheDocument();
    expect(
      screen.getByText(/Doğrulanmış ruhmanga\.net API dokümantasyonu/i)
    ).toBeInTheDocument();
  });

  it("renders Yayın Profilleri and Yayın Geçmişi records from backend", async () => {
    render(<PublicationPage />);
    await waitFor(() => expect(publicationApi.listHistory).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("button", { name: "Yayın Profilleri" }));
    expect(screen.getByText("RuhManga — Dengeli")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Yayın Geçmişi" }));
    expect(screen.getByText("Chapter 101")).toBeInTheDocument();
    expect(screen.getByText("Yerel Dışa Aktarıldı")).toBeInTheDocument();
  });
});
