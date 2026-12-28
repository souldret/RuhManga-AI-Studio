import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  Copy,
  Eye,
  EyeOff,
  FolderOutput,
  Globe,
  History,
  Image as ImageIcon,
  Layers,
  Play,
  RefreshCw,
  ShieldCheck,
  Sliders,
  Sparkles,
  Trash2,
  Upload,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { useBatchStore } from "../batch/stores/useBatchStore";
import { buildPreviewUrl } from "../../services/tauriApi";
import type {
  AssetType,
  CompressionMode,
  OutputImageFormat,
  PublicationTabId,
  SliceMode,
  WatermarkPosition,
} from "../../types/publication";
import { publicationApi } from "./services/publicationApi";
import { usePublicationStore, type CompareViewMode } from "./stores/usePublicationStore";

const TABS: Array<{ id: PublicationTabId; label: string; icon: typeof Layers }> = [
  { id: "workspace", label: "Yayın Hazırlama", icon: Sparkles },
  { id: "profiles", label: "Yayın Profilleri", icon: Layers },
  { id: "watermarks", label: "Watermark Kütüphanesi", icon: ImageIcon },
  { id: "chapter_assets", label: "Bölüm Görselleri", icon: FolderOutput },
  { id: "optimization", label: "Optimizasyon", icon: Sliders },
  { id: "history", label: "Yayın Geçmişi", icon: History },
  { id: "website", label: "Site Bağlantısı", icon: Globe },
];

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function statusBadgeLabel(status: string): string {
  const map: Record<string, string> = {
    ready: "Yayına Hazır",
    ready_with_review: "İnceleme Gerekli",
    incomplete: "Eksik Bölüm",
    blocked: "Engellendi",
    draft: "Taslak",
    preparing: "Hazırlanıyor",
    prepared: "Hazırlandı",
    exported_locally: "Yerel Dışa Aktarıldı",
    interrupted: "Yarıda Kaldı",
    stale: "Güncel Değil (Eski)",
    cancelled: "İptal Edildi",
    failed: "Başarısız",
  };
  return map[status] ?? status;
}

export function PublicationPage() {
  const store = usePublicationStore();
  const batches = useBatchStore((s) => s.batches);
  const selectedBatch = useBatchStore((s) => s.selectedBatch);
  const refreshBatches = useBatchStore((s) => s.refreshBatches);
  const selectBatch = useBatchStore((s) => s.selectBatch);

  const [selectedBatchId, setSelectedBatchId] = useState<string>("");
  const [newAssetType, setNewAssetType] = useState<AssetType>("watermark");
  const [textWatermarkInput, setTextWatermarkInput] = useState<string>("ruhmanga.net");
  const [wmPosition, setWmPosition] = useState<WatermarkPosition>("automatic");
  const [wmOpacity, setWmOpacity] = useState<number>(80);
  const [wmRelativeWidth, setWmRelativeWidth] = useState<number>(22);
  const [wmRotation, setWmRotation] = useState<number>(0);

  const [optFormat, setOptFormat] = useState<OutputImageFormat>("webp");
  const [optMode, setOptMode] = useState<CompressionMode>("adaptive");
  const [optQuality, setOptQuality] = useState<number>(85);
  const [optMinQuality, setOptMinQuality] = useState<number>(78);
  const [optTargetKb, setOptTargetKb] = useState<string>("");
  const [sliceEnabled, setSliceEnabled] = useState<boolean>(true);
  const [sliceMode, setSliceMode] = useState<SliceMode>("encoder_aware");
  const [sliceMaxHeight, setSliceMaxHeight] = useState<number>(12000);
  const [selectedEndAssetId, setSelectedEndAssetId] = useState<string>("");
  const [selectedStartAssetId, setSelectedStartAssetId] = useState<string>("");

  useEffect(() => {
    void store.bootstrap();
    void refreshBatches();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const first = batches[0];
    if (!selectedBatchId && first) {
      setSelectedBatchId(first.batch_id);
      void selectBatch(first.batch_id);
    }
  }, [batches, selectedBatchId, selectBatch]);

  const chapters = selectedBatch?.chapters ?? [];
  const activeProfile = store.profiles.find((p) => p.profile_id === store.selectedProfileId);
  const lossyQualityEnabled = optFormat !== "png" && optMode !== "lossless";

  const handleApplyAndPlan = async (chapterId?: string) => {
    const targetChapter = chapterId ?? store.selectedBatchChapterId ?? chapters[0]?.batch_chapter_id;
    if (!targetChapter) return;
    const baseCfg = activeProfile?.config;
    if (baseCfg) {
      store.setOverrides({
        watermark: {
          ...baseCfg.watermark,
          enabled: store.showWatermarkPreview,
          source:
            baseCfg.watermark.source.kind === "text"
              ? { ...baseCfg.watermark.source, text: textWatermarkInput || "ruhmanga.net" }
              : baseCfg.watermark.source,
          placement: {
            ...baseCfg.watermark.placement,
            position: wmPosition,
            opacity: wmOpacity / 100,
            relative_width: wmRelativeWidth / 100,
            rotation_degrees: wmRotation,
          },
        },
        optimization: {
          ...baseCfg.optimization,
          format: optFormat,
          mode: optFormat === "png" ? "lossless" : optMode,
          quality: optFormat === "png" ? 100 : optQuality,
          min_quality: optFormat === "png" ? 100 : Math.min(optMinQuality, optQuality),
          target_file_size_bytes: optTargetKb ? Number(optTargetKb) * 1024 : null,
        },
        slicing: {
          ...baseCfg.slicing,
          enabled: sliceEnabled,
          mode: sliceMode,
          max_height_px: sliceMaxHeight,
        },
        chapter_assets: {
          chapter_start: selectedStartAssetId
            ? {
                enabled: true,
                asset_id: selectedStartAssetId,
                page_type: "chapter_start",
              }
            : null,
          chapter_end: selectedEndAssetId
            ? {
                enabled: true,
                asset_id: selectedEndAssetId,
                placement: "append_as_separate_page",
                max_appended_height_px: 8000,
                append_background_rgb: [255, 255, 255],
                append_resize_asset_to_width: true,
              }
            : null,
          credits: [],
        },
      });
    }
    const plan = await store.buildPlanForChapter(targetChapter);
    const firstMaster = plan?.master_pages[0];
    if (plan && firstMaster) {
      await store.renderCurrentPreview(firstMaster.task_id, 0);
    }
  };

  const handleImportAsset = async (assetType: AssetType) => {
    const picked = await publicationApi.pickBrandingAssetDialog();
    if (!picked) return;
    await store.importAsset(picked, assetType);
  };

  const handleExport = async (format: "folder" | "zip") => {
    if (!store.lastResult) return;
    const dest =
      format === "zip"
        ? await publicationApi.pickExportZipDialog(
            `${store.plan?.chapter.chapter_folder_token ?? "Bolum"}.zip`
          )
        : await publicationApi.pickExportFolderDialog();
    if (!dest) return;
    await store.exportActivePublication(format, dest);
  };

  return (
    <div className="flex h-full flex-col bg-[#121318] text-zinc-100">
      {/* Header & Top Navigation Tabs */}
      <div className="border-b border-zinc-800/90 bg-[#171921] px-5 pt-4 pb-2">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h1 className="text-lg font-semibold tracking-tight text-white">Yayın Merkezi</h1>
            <p className="text-xs text-zinc-400">
              RuhManga.net için tahribatsız yayın hazırlama, akıllı watermark, WebP/PNG/JPEG
              optimizasyonu ve doğrulanmış ZIP paketleme
            </p>
          </div>
          <div className="flex items-center gap-2">
            <span className="rounded-md border border-zinc-700 bg-zinc-900/90 px-2.5 py-1 text-[11px] text-zinc-300">
              Hedef: <strong className="text-violet-300">ruhmanga.net</strong>
            </span>
            <button
              type="button"
              onClick={() => void store.bootstrap()}
              className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-800/80 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-700"
            >
              <RefreshCw className="h-3.5 w-3.5" />
              Yenile
            </button>
          </div>
        </div>

        <div className="mt-3 flex flex-wrap gap-1">
          {TABS.map((t) => {
            const Icon = t.icon;
            const active = store.activeTab === t.id;
            return (
              <button
                key={t.id}
                type="button"
                onClick={() => store.setActiveTab(t.id)}
                className={`inline-flex items-center gap-1.5 rounded-t-md px-3 py-1.5 text-xs font-medium transition ${
                  active
                    ? "border-b-2 border-violet-500 bg-violet-600/15 text-violet-200"
                    : "text-zinc-400 hover:bg-zinc-800/60 hover:text-zinc-200"
                }`}
              >
                <Icon className="h-3.5 w-3.5" />
                {t.label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Error banner */}
      {store.error && (
        <div className="mx-5 mt-3 flex items-start justify-between gap-3 rounded-lg border border-red-500/40 bg-red-950/40 px-3.5 py-2.5 text-xs text-red-200">
          <div className="flex items-start gap-2">
            <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-red-400" />
            <div>
              <div className="font-medium">{store.error.message}</div>
              {store.error.suggested_action && (
                <div className="mt-0.5 text-red-300/80">{store.error.suggested_action}</div>
              )}
            </div>
          </div>
          <button
            type="button"
            onClick={store.clearError}
            className="text-red-300 hover:text-white"
          >
            Kapat
          </button>
        </div>
      )}

      {/* Main Content Area */}
      <div className="min-h-0 flex-1 overflow-auto p-5">
        {store.activeTab === "workspace" && (
          <div className="flex h-full flex-col gap-4">
            {/* Top Workspace Toolbar */}
            <div className="flex flex-wrap items-center gap-2 rounded-lg border border-zinc-800 bg-[#171921] p-3">
              <select
                aria-label="Toplu İşlem Seç"
                value={selectedBatchId}
                onChange={(e) => {
                  setSelectedBatchId(e.target.value);
                  if (e.target.value) void selectBatch(e.target.value);
                }}
                className="rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
              >
                <option value="">Toplu İşlem Seçin…</option>
                {batches.map((b) => (
                  <option key={b.batch_id} value={b.batch_id}>
                    {b.name}
                  </option>
                ))}
              </select>

              <select
                aria-label="Bölüm Seç"
                value={store.selectedBatchChapterId ?? ""}
                onChange={(e) => {
                  if (e.target.value) void handleApplyAndPlan(e.target.value);
                }}
                className="rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
              >
                <option value="">Bölüm Seçin…</option>
                {chapters.map((c) => (
                  <option key={c.batch_chapter_id} value={c.batch_chapter_id}>
                    {c.chapter_label} ({c.completed_pages}/{c.page_count} sayfa)
                  </option>
                ))}
              </select>

              <select
                aria-label="Yayın Profili Seç"
                value={store.selectedProfileId}
                onChange={(e) => store.setSelectedProfileId(e.target.value)}
                className="rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
              >
                {store.profiles.map((p) => (
                  <option key={p.profile_id} value={p.profile_id}>
                    {p.name}
                  </option>
                ))}
              </select>

              <select
                aria-label="Sezon Şablonu"
                value={store.selectedTemplateId ?? ""}
                onChange={(e) => store.setSelectedTemplateId(e.target.value || null)}
                className="rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
              >
                <option value="">Şablon: Normal</option>
                {store.templates.map((t) => (
                  <option key={t.template_id} value={t.template_id}>
                    {t.name}
                  </option>
                ))}
              </select>

              <button
                type="button"
                onClick={() => void handleApplyAndPlan()}
                disabled={store.busy || store.previewLoading}
                className="inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
              >
                <Eye className="h-3.5 w-3.5" />
                Planla ve Önizle
              </button>

              <button
                type="button"
                onClick={() => void store.prepareActivePlan()}
                disabled={!store.plan || store.preparing}
                className="inline-flex items-center gap-1.5 rounded-md bg-violet-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-violet-500 disabled:opacity-50"
              >
                <Play className="h-3.5 w-3.5" />
                {store.preparing ? "Hazırlanıyor…" : "Yayını Hazırla"}
              </button>

              {store.lastResult && (
                <>
                  <button
                    type="button"
                    onClick={() => void handleExport("zip")}
                    className="inline-flex items-center gap-1.5 rounded-md border border-emerald-500/40 bg-emerald-600/20 px-3 py-1.5 text-xs font-medium text-emerald-200 hover:bg-emerald-600/30"
                  >
                    <Archive className="h-3.5 w-3.5" />
                    ZIP Olarak Dışa Aktar
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleExport("folder")}
                    className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-700"
                  >
                    <FolderOutput className="h-3.5 w-3.5" />
                    Klasör Dışa Aktar
                  </button>
                </>
              )}
            </div>

            {/* 3-Column Workspace */}
            <div className="grid min-h-[420px] flex-1 grid-cols-1 gap-4 lg:grid-cols-12">
              {/* Left Panel: Pages & Planned Outputs */}
              <div className="flex flex-col rounded-lg border border-zinc-800 bg-[#171921] p-3 lg:col-span-3">
                <div className="mb-2 flex items-center justify-between">
                  <span className="text-xs font-semibold text-zinc-200">Bölüm Sayfaları</span>
                  {store.plan && (
                    <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] text-zinc-300">
                      {store.plan.source_page_count} master → {store.plan.output_image_count} çıktı
                    </span>
                  )}
                </div>
                <div className="flex-1 space-y-1.5 overflow-auto">
                  {!store.plan ? (
                    <p className="text-xs text-zinc-500">
                      Önizleme ve doğrulama için üst çubuktan tamamlanmış bir bölüm seçip{" "}
                      <strong>Planla ve Önizle</strong> düğmesine basın.
                    </p>
                  ) : (
                    store.plan.master_pages.map((mp) => {
                      const active = store.selectedPageTaskId === mp.task_id;
                      return (
                        <button
                          key={mp.task_id}
                          type="button"
                          onClick={() => void store.renderCurrentPreview(mp.task_id, 0)}
                          className={`w-full rounded-md border p-2 text-left text-xs transition ${
                            active
                              ? "border-violet-500 bg-violet-600/15 text-white"
                              : "border-zinc-800 bg-zinc-900/60 text-zinc-300 hover:border-zinc-700"
                          }`}
                        >
                          <div className="flex items-center justify-between">
                            <span className="font-medium">
                              Sayfa {mp.page_order} — {mp.source_file_name}
                            </span>
                            <span className="text-[10px] text-zinc-400">
                              {mp.master_width}×{mp.master_height}
                            </span>
                          </div>
                          <div className="mt-1 flex items-center gap-2 text-[10px] text-zinc-400">
                            <span>{mp.slices.length} parça</span>
                            <span>•</span>
                            <span>
                              Watermark: {mp.watermark.applied ? "Aktif" : "Atlandı"}
                            </span>
                            {mp.watermark.collision_count > 0 && (
                              <span className="text-amber-400">
                                ({mp.watermark.collision_count} çakışma)
                              </span>
                            )}
                          </div>
                        </button>
                      );
                    })
                  )}
                </div>
              </div>

              {/* Center Panel: Before/After Master vs Real Encoded Preview */}
              <div className="flex flex-col rounded-lg border border-zinc-800 bg-[#171921] p-3 lg:col-span-6">
                <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-1">
                    {(
                      [
                        ["side_by_side", "Yan Yana"],
                        ["slider", "Kaydırıcı"],
                        ["output_only", "Yayın Çıktısı"],
                        ["master_only", "Master"],
                      ] as Array<[CompareViewMode, string]>
                    ).map(([mode, label]) => (
                      <button
                        key={mode}
                        type="button"
                        onClick={() => store.setCompareMode(mode)}
                        className={`rounded px-2 py-1 text-[11px] ${
                          store.compareMode === mode
                            ? "bg-violet-600 text-white"
                            : "bg-zinc-800 text-zinc-300 hover:bg-zinc-700"
                        }`}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => store.setShowWatermarkPreview(!store.showWatermarkPreview)}
                      className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700"
                    >
                      {store.showWatermarkPreview ? (
                        <Eye className="h-3 w-3 text-violet-400" />
                      ) : (
                        <EyeOff className="h-3 w-3 text-zinc-400" />
                      )}
                      Watermark
                    </button>
                    <button
                      type="button"
                      aria-label="Uzaklaştır"
                      onClick={() => store.setZoomPercent(store.zoomPercent - 25)}
                      className="rounded bg-zinc-800 p-1 text-zinc-300 hover:bg-zinc-700"
                    >
                      <ZoomOut className="h-3.5 w-3.5" />
                    </button>
                    <span className="w-10 text-center text-[11px] text-zinc-300">
                      {store.zoomPercent}%
                    </span>
                    <button
                      type="button"
                      aria-label="Yakınlaştır"
                      onClick={() => store.setZoomPercent(store.zoomPercent + 25)}
                      className="rounded bg-zinc-800 p-1 text-zinc-300 hover:bg-zinc-700"
                    >
                      <ZoomIn className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>

                {store.compareMode === "slider" && (
                  <div className="mb-2 flex items-center gap-2 text-[11px] text-zinc-400">
                    <span>Master</span>
                    <input
                      type="range"
                      min={0}
                      max={100}
                      value={store.sliderPosition}
                      onChange={(e) => store.setSliderPosition(Number(e.target.value))}
                      className="flex-1 accent-violet-500"
                    />
                    <span>Yayın ({store.sliderPosition}%)</span>
                  </div>
                )}

                <div className="relative flex min-h-[300px] flex-1 items-center justify-center overflow-auto rounded-md border border-zinc-800 bg-[#0d0e13] p-2">
                  {store.previewLoading ? (
                    <span className="text-xs text-zinc-400">
                      Gerçek backend önizlemesi ve sıkıştırma ölçümü oluşturuluyor…
                    </span>
                  ) : !store.preview ? (
                    <span className="text-xs text-zinc-500">
                      Gerçek yayın önizlemesi burada görüntülenecek (CSS taklidi yerine gerçek Rust
                      render çıktısı).
                    </span>
                  ) : store.compareMode === "side_by_side" ? (
                    <div className="grid w-full grid-cols-2 gap-3">
                      <div className="flex flex-col items-center">
                        <span className="mb-1 text-[10px] text-zinc-400">
                          Çevrilmiş Master ({formatBytes(store.preview.report.master_bytes)})
                        </span>
                        <img
                          src={buildPreviewUrl(store.preview.master_preview) ?? ""}
                          alt="Çevrilmiş Master"
                          style={{ width: `${store.zoomPercent}%` }}
                          className="max-w-full rounded border border-zinc-800 object-contain"
                        />
                      </div>
                      <div className="flex flex-col items-center">
                        <span className="mb-1 text-[10px] text-violet-300">
                          Yayın Çıktısı ({formatBytes(store.preview.report.output_bytes)} •{" "}
                          {store.preview.report.quality.verified_format.toUpperCase()})
                        </span>
                        <img
                          src={buildPreviewUrl(store.preview.output_preview) ?? ""}
                          alt="Yayın Çıktısı"
                          style={{ width: `${store.zoomPercent}%` }}
                          className="max-w-full rounded border border-violet-500/40 object-contain"
                        />
                      </div>
                    </div>
                  ) : store.compareMode === "master_only" ? (
                    <img
                      src={buildPreviewUrl(store.preview.master_preview) ?? ""}
                      alt="Çevrilmiş Master"
                      style={{ width: `${store.zoomPercent}%` }}
                      className="max-w-full rounded object-contain"
                    />
                  ) : (
                    <img
                      src={buildPreviewUrl(store.preview.output_preview) ?? ""}
                      alt="Yayın Çıktısı"
                      style={{ width: `${store.zoomPercent}%` }}
                      className="max-w-full rounded object-contain"
                    />
                  )}
                </div>

                {/* Live Real Preview Measurements */}
                {store.preview && (
                  <div className="mt-2 grid grid-cols-2 gap-2 rounded-md border border-zinc-800 bg-zinc-900/70 p-2 text-[11px] sm:grid-cols-4">
                    <div>
                      <div className="text-zinc-500">Master → Çıktı</div>
                      <div className="font-medium text-zinc-100">
                        {formatBytes(store.preview.report.master_bytes)} →{" "}
                        {formatBytes(store.preview.report.output_bytes)}
                      </div>
                    </div>
                    <div>
                      <div className="text-zinc-500">Ölçülen Tasarruf</div>
                      <div className="font-medium text-emerald-300">
                        {store.preview.report.reduction_percent !== null
                          ? `%${store.preview.report.reduction_percent.toFixed(1)}`
                          : "Geometri değişti"}
                      </div>
                    </div>
                    <div>
                      <div className="text-zinc-500">Kodlama / SSIM</div>
                      <div className="font-medium text-zinc-100">
                        {store.preview.report.encode_ms.toFixed(1)} ms •{" "}
                        {store.preview.report.quality.full_ssim.toFixed(4)}
                      </div>
                    </div>
                    <div>
                      <div className="text-zinc-500">Watermark</div>
                      <div className="font-medium text-violet-300">
                        {store.preview.report.watermark.applied
                          ? store.preview.report.watermark.position_used ?? "Uygulandı"
                          : "Atlandı"}
                      </div>
                    </div>
                  </div>
                )}
              </div>

              {/* Right Panel: Quick Watermark, Format, Quality & Slicing Controls */}
              <div className="flex flex-col gap-3 rounded-lg border border-zinc-800 bg-[#171921] p-3 lg:col-span-3">
                <div className="text-xs font-semibold text-zinc-200">Hızlı Yayın Ayarları</div>

                <label className="space-y-1 text-xs">
                  <span className="text-zinc-400">Metin Watermark</span>
                  <input
                    type="text"
                    value={textWatermarkInput}
                    onChange={(e) => setTextWatermarkInput(e.target.value)}
                    className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1 text-xs text-zinc-100"
                  />
                </label>

                <label className="space-y-1 text-xs">
                  <span className="text-zinc-400">Watermark Konumu</span>
                  <select
                    value={wmPosition}
                    onChange={(e) => setWmPosition(e.target.value as WatermarkPosition)}
                    className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1 text-xs text-zinc-100"
                  >
                    <option value="automatic">Otomatik (Akıllı Çakışma Önleme)</option>
                    <option value="bottom_right">Sağ Alt</option>
                    <option value="bottom_left">Sol Alt</option>
                    <option value="top_right">Sağ Üst</option>
                    <option value="top_left">Sol Üst</option>
                    <option value="bottom_center">Alt Orta</option>
                    <option value="top_center">Üst Orta</option>
                    <option value="center">Merkez</option>
                  </select>
                </label>

                <div className="grid grid-cols-2 gap-2 text-xs">
                  <label className="space-y-1">
                    <span className="text-zinc-400">Şeffaflık (%{wmOpacity})</span>
                    <input
                      type="range"
                      min={10}
                      max={100}
                      value={wmOpacity}
                      onChange={(e) => setWmOpacity(Number(e.target.value))}
                      className="w-full accent-violet-500"
                    />
                  </label>
                  <label className="space-y-1">
                    <span className="text-zinc-400">Genişlik (%{wmRelativeWidth})</span>
                    <input
                      type="range"
                      min={10}
                      max={50}
                      value={wmRelativeWidth}
                      onChange={(e) => setWmRelativeWidth(Number(e.target.value))}
                      className="w-full accent-violet-500"
                    />
                  </label>
                </div>

                <label className="space-y-1 text-xs">
                  <span className="text-zinc-400">Döndürme ({wmRotation}°)</span>
                  <input
                    type="range"
                    min={-45}
                    max={45}
                    value={wmRotation}
                    onChange={(e) => setWmRotation(Number(e.target.value))}
                    className="w-full accent-violet-500"
                  />
                </label>

                <div className="border-t border-zinc-800 pt-2">
                  <div className="grid grid-cols-2 gap-2 text-xs">
                    <label className="space-y-1">
                      <span className="text-zinc-400">Format</span>
                      <select
                        aria-label="Görsel Formatı"
                        value={optFormat}
                        onChange={(e) => {
                          const f = e.target.value as OutputImageFormat;
                          setOptFormat(f);
                          if (f === "png") setOptMode("lossless");
                          if (f === "jpeg" && optMode === "lossless") setOptMode("lossy");
                        }}
                        className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1 text-xs text-zinc-100"
                      >
                        <option value="webp">WebP (libwebp)</option>
                        <option value="png">PNG (Kayıpsız)</option>
                        <option value="jpeg">JPEG</option>
                      </select>
                    </label>
                    <label className="space-y-1">
                      <span className="text-zinc-400">Sıkıştırma</span>
                      <select
                        aria-label="Sıkıştırma Modu"
                        value={optFormat === "png" ? "lossless" : optMode}
                        onChange={(e) => setOptMode(e.target.value as CompressionMode)}
                        disabled={optFormat === "png"}
                        className="w-full rounded border border-zinc-700 bg-zinc-900 px-2 py-1 text-xs text-zinc-100 disabled:opacity-50"
                      >
                        {optFormat !== "jpeg" && <option value="lossless">Kayıpsız</option>}
                        {optFormat !== "png" && <option value="lossy">Kayıplı</option>}
                        {optFormat !== "png" && <option value="adaptive">Otomatik</option>}
                      </select>
                    </label>
                  </div>
                </div>

                <label className="space-y-1 text-xs">
                  <span className="text-zinc-400">
                    Kalite ({lossyQualityEnabled ? `q${optQuality}` : "Kayıpsız — Devre Dışı"})
                  </span>
                  <input
                    type="range"
                    min={60}
                    max={100}
                    disabled={!lossyQualityEnabled}
                    value={optQuality}
                    onChange={(e) => setOptQuality(Number(e.target.value))}
                    className="w-full accent-violet-500 disabled:opacity-40"
                  />
                </label>

                <label className="flex items-center gap-2 text-xs text-zinc-300">
                  <input
                    type="checkbox"
                    checked={store.allowReviewRequired}
                    onChange={(e) => store.setAllowReviewRequired(e.target.checked)}
                    className="accent-violet-500"
                  />
                  İnceleme uyarılı bölümlere açık onay ver
                </label>
              </div>
            </div>

            {/* Bottom Status & Progress Strip */}
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-zinc-800 bg-[#171921] px-4 py-2.5 text-xs">
              <div className="flex items-center gap-3">
                <span className="text-zinc-400">Doğrulama:</span>
                <strong className="text-zinc-100">
                  {store.plan ? statusBadgeLabel(store.plan.readiness) : "Plan bekleniyor"}
                </strong>
                {store.activeProgress && (
                  <span className="text-violet-300">
                    {store.activeProgress.message} ({store.activeProgress.progress_current}/
                    {store.activeProgress.progress_total})
                  </span>
                )}
              </div>
              {store.lastResult && (
                <div className="flex items-center gap-3 text-emerald-300">
                  <CheckCircle2 className="h-4 w-4" />
                  <span>
                    {store.lastResult.output_image_count} çıktı •{" "}
                    {formatBytes(store.lastResult.master_total_bytes)} →{" "}
                    {formatBytes(store.lastResult.final_total_bytes)} •{" "}
                    {store.lastResult.duration_ms} ms (0 AI model çağrısı)
                  </span>
                </div>
              )}
              {store.lastVerification && (
                <span
                  className={`inline-flex items-center gap-1 rounded px-2 py-0.5 text-[11px] ${
                    store.lastVerification.verified
                      ? "bg-emerald-500/20 text-emerald-300"
                      : "bg-red-500/20 text-red-300"
                  }`}
                >
                  <ShieldCheck className="h-3.5 w-3.5" />
                  {store.lastVerification.verified
                    ? `Paket Doğrulandı (${store.lastVerification.actual_image_count} görsel)`
                    : "Paket Doğrulama Hatası"}
                </span>
              )}
            </div>
          </div>
        )}

        {store.activeTab === "profiles" && (
          <div className="space-y-4">
            <div className="flex items-center justify-between">
              <h2 className="text-sm font-semibold text-white">Yayın Profilleri</h2>
              <span className="text-xs text-zinc-400">
                {store.profiles.length} kayıtlı profil (5 yerleşik RuhManga profili)
              </span>
            </div>
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
              {store.profiles.map((p) => (
                <div
                  key={p.profile_id}
                  className={`rounded-lg border p-4 ${
                    store.selectedProfileId === p.profile_id
                      ? "border-violet-500 bg-violet-600/10"
                      : "border-zinc-800 bg-[#171921]"
                  }`}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div>
                      <div className="text-sm font-semibold text-white">{p.name}</div>
                      <div className="text-[11px] text-zinc-400">
                        {p.profile_id} • rev {p.revision}
                      </div>
                    </div>
                    {p.is_builtin && (
                      <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] text-zinc-300">
                        Yerleşik
                      </span>
                    )}
                  </div>
                  <p className="mt-2 text-xs text-zinc-300">{p.description}</p>
                  <div className="mt-3 flex flex-wrap gap-1.5 text-[10px] text-zinc-300">
                    <span className="rounded bg-zinc-800 px-2 py-0.5">
                      Format: {p.config.optimization.format.toUpperCase()}
                    </span>
                    <span className="rounded bg-zinc-800 px-2 py-0.5">
                      Mod: {p.config.optimization.mode}
                    </span>
                    <span className="rounded bg-zinc-800 px-2 py-0.5">
                      Watermark: {p.config.watermark.enabled ? "Açık" : "Kapalı"}
                    </span>
                  </div>
                  <div className="mt-3 flex gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        store.setSelectedProfileId(p.profile_id);
                        store.setActiveTab("workspace");
                      }}
                      className="rounded bg-violet-600 px-2.5 py-1 text-xs text-white hover:bg-violet-500"
                    >
                      Seç
                    </button>
                    <button
                      type="button"
                      onClick={() => void store.duplicateProfile(p.profile_id)}
                      className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-800 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-700"
                    >
                      <Copy className="h-3 w-3" />
                      Çoğalt
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}

        {store.activeTab === "watermarks" && (
          <div className="space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold text-white">Watermark ve Marka Kütüphanesi</h2>
                <p className="text-xs text-zinc-400">
                  Şeffaf PNG watermark, logo, bölüm başı/sonu ve sezon görselleri (SHA-256 doğrulamalı)
                </p>
              </div>
              <div className="flex items-center gap-2">
                <select
                  aria-label="Görsel Türü"
                  value={newAssetType}
                  onChange={(e) => setNewAssetType(e.target.value as AssetType)}
                  className="rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
                >
                  <option value="watermark">Watermark (PNG)</option>
                  <option value="chapter_end">Bölüm Sonu Görseli</option>
                  <option value="chapter_start">Bölüm Başı Görseli</option>
                  <option value="logo">Logo</option>
                  <option value="credit_page">Emek / Kredi Sayfası</option>
                  <option value="seasonal_asset">Sezon Görseli</option>
                </select>
                <button
                  type="button"
                  onClick={() => void handleImportAsset(newAssetType)}
                  className="inline-flex items-center gap-1.5 rounded bg-violet-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-violet-500"
                >
                  <Upload className="h-3.5 w-3.5" />
                  Görsel İçe Aktar
                </button>
              </div>
            </div>

            {store.assets.length === 0 ? (
              <div className="rounded-lg border border-dashed border-zinc-700 p-8 text-center text-xs text-zinc-400">
                Henüz içe aktarılmış marka görseli yok. Şeffaf PNG watermark veya bölüm sonu
                görseli ekleyin.
              </div>
            ) : (
              <div className="grid grid-cols-1 gap-3 md:grid-cols-2 lg:grid-cols-3">
                {store.assets.map((a) => (
                  <div
                    key={`${a.asset_id}-${a.revision}`}
                    className="rounded-lg border border-zinc-800 bg-[#171921] p-3 text-xs"
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div>
                        <div className="font-semibold text-white">{a.display_name}</div>
                        <div className="text-[11px] text-zinc-400">
                          {a.asset_type} • rev {a.revision} • {a.width}×{a.height} •{" "}
                          {a.original_format.toUpperCase()} {a.has_alpha ? "(Alfa)" : ""}
                        </div>
                      </div>
                      <button
                        type="button"
                        aria-label="Görseli Sil"
                        onClick={() => void store.removeAsset(a.asset_id)}
                        className="rounded p-1 text-zinc-400 hover:bg-red-950/50 hover:text-red-300"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                    <div className="mt-2 truncate font-mono text-[10px] text-zinc-500">
                      SHA-256: {a.sha256.slice(0, 20)}…
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {store.activeTab === "chapter_assets" && (
          <div className="max-w-2xl space-y-4 rounded-lg border border-zinc-800 bg-[#171921] p-4">
            <h2 className="text-sm font-semibold text-white">Bölüm Başı ve Bölüm Sonu Görselleri</h2>
            <p className="text-xs text-zinc-400">
              Eklenen marka sayfaları ayrı <code>page_type</code> ile kaydedilir ve çevrilen manga
              sayfa sayısını etkilemez. Çevirmen/editör isimleri asla otomatik uydurulmaz.
            </p>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <label className="space-y-1 text-xs">
                <span className="text-zinc-300">Bölüm Başı Görseli (İsteğe Bağlı)</span>
                <select
                  value={selectedStartAssetId}
                  onChange={(e) => setSelectedStartAssetId(e.target.value)}
                  className="w-full rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
                >
                  <option value="">Devre Dışı</option>
                  {store.assets.map((a) => (
                    <option key={a.asset_id} value={a.asset_id}>
                      {a.display_name} ({a.width}×{a.height})
                    </option>
                  ))}
                </select>
              </label>

              <label className="space-y-1 text-xs">
                <span className="text-zinc-300">Bölüm Sonu Görseli (Ayrı Sayfa)</span>
                <select
                  value={selectedEndAssetId}
                  onChange={(e) => setSelectedEndAssetId(e.target.value)}
                  className="w-full rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
                >
                  <option value="">Devre Dışı</option>
                  {store.assets.map((a) => (
                    <option key={a.asset_id} value={a.asset_id}>
                      {a.display_name} ({a.width}×{a.height})
                    </option>
                  ))}
                </select>
              </label>
            </div>
          </div>
        )}

        {store.activeTab === "optimization" && (
          <div className="max-w-2xl space-y-4 rounded-lg border border-zinc-800 bg-[#171921] p-4 text-xs">
            <h2 className="text-sm font-semibold text-white">
              Görsel Optimizasyonu ve Uzun Webtoon Bölme
            </h2>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <label className="space-y-1">
                <span className="text-zinc-400">Hedef Dosya Boyutu (KiB — İsteğe Bağlı)</span>
                <input
                  type="number"
                  min={50}
                  placeholder="Örn: 380"
                  value={optTargetKb}
                  onChange={(e) => setOptTargetKb(e.target.value)}
                  className="w-full rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-zinc-100"
                />
              </label>
              <label className="space-y-1">
                <span className="text-zinc-400">Minimum Kalite Tabanı ({optMinQuality})</span>
                <input
                  type="range"
                  min={60}
                  max={95}
                  disabled={!lossyQualityEnabled}
                  value={optMinQuality}
                  onChange={(e) => setOptMinQuality(Number(e.target.value))}
                  className="w-full accent-violet-500 disabled:opacity-40"
                />
              </label>
              <label className="flex items-center gap-2 text-zinc-200">
                <input
                  type="checkbox"
                  checked={sliceEnabled}
                  onChange={(e) => setSliceEnabled(e.target.checked)}
                  className="accent-violet-500"
                />
                Uzun Webtoon Otomatik Bölme (WebP max 16.383 px)
              </label>
              <label className="space-y-1">
                <span className="text-zinc-400">Bölme Stratejisi</span>
                <select
                  value={sliceMode}
                  disabled={!sliceEnabled}
                  onChange={(e) => setSliceMode(e.target.value as SliceMode)}
                  className="w-full rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-zinc-100 disabled:opacity-40"
                >
                  <option value="encoder_aware">Encoder-Aware (Önerilen)</option>
                  <option value="smart_boundary">Akıllı Sınır (Balon/Yazı Koruma)</option>
                  <option value="fixed_height">Sabit Yükseklik</option>
                </select>
              </label>
              <label className="space-y-1">
                <span className="text-zinc-400">Maksimum Dilim Yüksekliği (px)</span>
                <input
                  type="number"
                  min={512}
                  max={16383}
                  disabled={!sliceEnabled}
                  value={sliceMaxHeight}
                  onChange={(e) => setSliceMaxHeight(Number(e.target.value))}
                  className="w-full rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-zinc-100 disabled:opacity-40"
                />
              </label>
            </div>
          </div>
        )}

        {store.activeTab === "history" && (
          <div className="space-y-3">
            <div className="flex items-center justify-between">
              <h2 className="text-sm font-semibold text-white">Yayın Geçmişi</h2>
              <button
                type="button"
                onClick={() => void store.refreshHistory()}
                className="rounded border border-zinc-700 bg-zinc-800 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-700"
              >
                Listeyi Yenile
              </button>
            </div>
            {store.history.length === 0 ? (
              <div className="rounded-lg border border-zinc-800 bg-[#171921] p-6 text-center text-xs text-zinc-400">
                Henüz kayıtlı yayın geçmişi bulunmuyor.
              </div>
            ) : (
              <div className="overflow-x-auto rounded-lg border border-zinc-800 bg-[#171921]">
                <table className="w-full text-left text-xs">
                  <thead className="border-b border-zinc-800 text-[11px] text-zinc-400">
                    <tr>
                      <th className="px-3 py-2">Bölüm</th>
                      <th className="px-3 py-2">Profil</th>
                      <th className="px-3 py-2">Format</th>
                      <th className="px-3 py-2">Çıktı</th>
                      <th className="px-3 py-2">Boyut</th>
                      <th className="px-3 py-2">Durum</th>
                      <th className="px-3 py-2">İşlem</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-zinc-800/80">
                    {store.history.map((h) => (
                      <tr key={h.publication_id}>
                        <td className="px-3 py-2 font-medium text-white">{h.chapter_label}</td>
                        <td className="px-3 py-2 text-zinc-300">{h.profile_id}</td>
                        <td className="px-3 py-2 uppercase text-zinc-300">{h.format}</td>
                        <td className="px-3 py-2 text-zinc-300">
                          {h.output_image_count} ({h.branding_image_count} marka)
                        </td>
                        <td className="px-3 py-2 text-zinc-300">
                          {formatBytes(h.master_size_bytes)} → {formatBytes(h.final_size_bytes)}
                        </td>
                        <td className="px-3 py-2">
                          <span className="rounded bg-zinc-800 px-2 py-0.5 text-[11px] text-zinc-200">
                            {statusBadgeLabel(h.status)}
                          </span>
                        </td>
                        <td className="px-3 py-2">
                          <button
                            type="button"
                            onClick={() => void store.verifyPublication(h.publication_id)}
                            className="rounded border border-zinc-700 bg-zinc-800 px-2 py-0.5 text-[11px] text-zinc-200 hover:bg-zinc-700"
                          >
                            Doğrula
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        )}

        {store.activeTab === "website" && (
          <div className="max-w-2xl space-y-4 rounded-lg border border-zinc-800 bg-[#171921] p-5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Globe className="h-5 w-5 text-violet-400" />
                <div>
                  <h2 className="text-sm font-semibold text-white">
                    Site Bağlantısı — {store.websiteStatus?.target_site ?? "https://ruhmanga.net"}
                  </h2>
                  <p className="text-xs text-zinc-400">
                    Doğrudan uzak sunucu yükleme durumu (tahmin veya sahte bağlantı kullanılmaz)
                  </p>
                </div>
              </div>
              <span className="rounded-md border border-amber-500/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200">
                {store.websiteStatus?.status_label ?? "Yapılandırılmadı"}
              </span>
            </div>

            <p className="text-xs leading-relaxed text-zinc-300">
              {store.websiteStatus?.message ??
                "ruhmanga.net için doğrulanmış bir yükleme API sözleşmesi mevcut değil. Tüm yayın paketleri çevrimdışı yerel klasör ve doğrulanmış ZIP olarak hazırlanır."}
            </p>

            <div className="rounded-md border border-zinc-800 bg-zinc-900/70 p-3 text-xs">
              <div className="mb-1.5 font-semibold text-zinc-200">
                Gerçek API Entegrasyonu İçin Gerekenler
              </div>
              <ul className="list-disc space-y-1 pl-4 text-zinc-400">
                {(store.websiteStatus?.capabilities.missing_requirements ?? []).map((req) => (
                  <li key={req}>{req}</li>
                ))}
              </ul>
            </div>

            <div className="text-[11px] text-zinc-500">
              Kimlik Bilgisi Deposu:{" "}
              <code>{store.websiteStatus?.credential_store_status ?? "os_credential_manager_unconfigured"}</code>{" "}
              (Düz metin SQLite/JSON/log saklama kesinlikle devre dışıdır.)
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
