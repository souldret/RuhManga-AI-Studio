import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Copy,
  Eye,
  EyeOff,
  FolderOpen,
  FolderOutput,
  Globe,
  History,
  Image as ImageIcon,
  Layers,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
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
import { buildPreviewUrl } from "../../services/tauriApi";
import type {
  AssetType,
  CompressionMode,
  OutputImageFormat,
  PublicationTabId,
  SliceMode,
  WatermarkDistribution,
  WatermarkPosition,
} from "../../types/publication";
import { useBatchStore } from "../batch/stores/useBatchStore";
import { publicationApi } from "./services/publicationApi";
import { usePublicationStore, type CompareViewMode } from "./stores/usePublicationStore";
import "./publication.css";

const TABS: Array<{ id: PublicationTabId; label: string; icon: typeof Layers }> = [
  { id: "workspace", label: "Yayın Hazırlama", icon: Sparkles },
  { id: "profiles", label: "Yayın Profilleri", icon: Layers },
  { id: "watermarks", label: "Watermark Kütüphanesi", icon: ImageIcon },
  { id: "chapter_assets", label: "Bölüm Görselleri", icon: FolderOutput },
  { id: "optimization", label: "Optimizasyon", icon: Sliders },
  { id: "history", label: "Yayın Geçmişi", icon: History },
  { id: "website", label: "Site Bağlantısı", icon: Globe },
];

const POSITION_GRID: Array<{ pos: WatermarkPosition; label: string; short: string }> = [
  { pos: "top_left", label: "Sol Üst", short: "↖" },
  { pos: "top_center", label: "Üst Orta", short: "↑" },
  { pos: "top_right", label: "Sağ Üst", short: "↗" },
  { pos: "middle_left", label: "Sol Orta", short: "←" },
  { pos: "center", label: "Merkez", short: "•" },
  { pos: "middle_right", label: "Sağ Orta", short: "→" },
  { pos: "bottom_left", label: "Sol Alt", short: "↙" },
  { pos: "bottom_center", label: "Alt Orta", short: "↓" },
  { pos: "bottom_right", label: "Sağ Alt", short: "↘" },
];

type DistKind = "every_page" | "first_page_only" | "last_page_only" | "first_and_last" | "every_nth_page";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function formatTimestamp(ms: number): string {
  if (!ms) return "—";
  try {
    return new Date(ms).toLocaleString("tr-TR", {
      day: "2-digit",
      month: "2-digit",
      year: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return "—";
  }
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

function readinessBadgeClass(status: string): string {
  if (status === "ready" || status === "exported_locally" || status === "prepared") {
    return "badge badge-ok";
  }
  if (status === "ready_with_review" || status === "stale" || status === "interrupted") {
    return "badge badge-warn";
  }
  if (status === "blocked" || status === "failed" || status === "incomplete") {
    return "badge badge-err";
  }
  return "badge badge-neutral";
}

function assetTypeLabelTr(type: AssetType): string {
  const map: Record<AssetType, string> = {
    watermark: "Watermark (PNG)",
    chapter_end: "Bölüm Sonu Görseli",
    chapter_start: "Bölüm Başı Görseli",
    logo: "Logo",
    credit_page: "Emek / Kredi Sayfası",
    seasonal_asset: "Sezon Görseli",
    translator_credits: "Çevirmen Kredisi",
    editor_credits: "Editör Kredisi",
    announcement: "Duyuru",
  };
  return map[type] ?? type;
}

export function PublicationPage() {
  const store = usePublicationStore();
  const batches = useBatchStore((s) => s.batches);
  const selectedBatch = useBatchStore((s) => s.selectedBatch);
  const refreshBatches = useBatchStore((s) => s.refreshBatches);
  const selectBatch = useBatchStore((s) => s.selectBatch);

  const [selectedBatchId, setSelectedBatchId] = useState<string>("");
  const [leftCollapsed, setLeftCollapsed] = useState(false);
  const [rightCollapsed, setRightCollapsed] = useState(false);

  // Asset library controls
  const [newAssetType, setNewAssetType] = useState<AssetType>("watermark");

  // Watermark controls (synced with selected profile)
  const [wmSourceKind, setWmSourceKind] = useState<"text" | "png">("text");
  const [wmPngAssetId, setWmPngAssetId] = useState<string>("");
  const [textWatermarkInput, setTextWatermarkInput] = useState<string>("ruhmanga.net");
  const [wmPosition, setWmPosition] = useState<WatermarkPosition>("automatic");
  const [wmOpacity, setWmOpacity] = useState<number>(80);
  const [wmRelativeWidth, setWmRelativeWidth] = useState<number>(22);
  const [wmRotation, setWmRotation] = useState<number>(0);
  const [wmMarginX, setWmMarginX] = useState<number>(20);
  const [wmMarginY, setWmMarginY] = useState<number>(20);
  const [wmDistKind, setWmDistKind] = useState<DistKind>("every_page");
  const [wmDistEveryN, setWmDistEveryN] = useState<number>(2);

  // Optimization & Slicing controls (synced with selected profile)
  const [optFormat, setOptFormat] = useState<OutputImageFormat>("webp");
  const [optMode, setOptMode] = useState<CompressionMode>("adaptive");
  const [optQuality, setOptQuality] = useState<number>(85);
  const [optMinQuality, setOptMinQuality] = useState<number>(78);
  const [optTargetKb, setOptTargetKb] = useState<string>("");
  const [sliceEnabled, setSliceEnabled] = useState<boolean>(true);
  const [sliceMode, setSliceMode] = useState<SliceMode>("encoder_aware");
  const [sliceMaxHeight, setSliceMaxHeight] = useState<number>(12000);

  // Chapter branding assets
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

  const activeProfile = useMemo(
    () => store.profiles.find((p) => p.profile_id === store.selectedProfileId),
    [store.profiles, store.selectedProfileId]
  );

  // Sync property controls whenever the user switches publication profile
  useEffect(() => {
    if (!activeProfile) return;
    const cfg = activeProfile.config;
    setOptFormat(cfg.optimization.format);
    setOptMode(cfg.optimization.mode);
    setOptQuality(cfg.optimization.quality);
    setOptMinQuality(cfg.optimization.min_quality);
    setOptTargetKb(
      cfg.optimization.target_file_size_bytes
        ? String(Math.round(cfg.optimization.target_file_size_bytes / 1024))
        : ""
    );
    setSliceEnabled(cfg.slicing.enabled);
    setSliceMode(cfg.slicing.mode);
    setSliceMaxHeight(cfg.slicing.max_height_px);

    if (cfg.watermark.source.kind === "png") {
      setWmSourceKind("png");
      setWmPngAssetId(cfg.watermark.source.asset_id ?? "");
    } else {
      setWmSourceKind("text");
      setTextWatermarkInput(cfg.watermark.source.text || "ruhmanga.net");
    }
    setWmPosition(cfg.watermark.placement.position);
    setWmOpacity(Math.round(cfg.watermark.placement.opacity * 100));
    setWmRelativeWidth(Math.round(cfg.watermark.placement.relative_width * 100));
    setWmRotation(cfg.watermark.placement.rotation_degrees);
    setWmMarginX(cfg.watermark.placement.horizontal_margin_px);
    setWmMarginY(cfg.watermark.placement.vertical_margin_px);

    const dist = cfg.watermark.distribution;
    if (dist.kind === "every_nth_page") {
      setWmDistKind("every_nth_page");
      setWmDistEveryN(dist.every);
    } else if (
      dist.kind === "every_page" ||
      dist.kind === "first_page_only" ||
      dist.kind === "last_page_only" ||
      dist.kind === "first_and_last"
    ) {
      setWmDistKind(dist.kind);
    }
  }, [activeProfile]);

  const chapters = selectedBatch?.chapters ?? [];
  const lossyQualityEnabled = optFormat !== "png" && optMode !== "lossless";
  const watermarkAssets = useMemo(
    () => store.assets.filter((a) => a.asset_type === "watermark" || a.asset_type === "logo"),
    [store.assets]
  );

  const currentPageIndex = useMemo(() => {
    if (!store.plan || !store.selectedPageTaskId) return -1;
    return store.plan.master_pages.findIndex((p) => p.task_id === store.selectedPageTaskId);
  }, [store.plan, store.selectedPageTaskId]);

  const buildDistribution = (): WatermarkDistribution => {
    if (!store.showWatermarkPreview) return { kind: "disabled" };
    if (wmDistKind === "every_nth_page") {
      return { kind: "every_nth_page", every: Math.max(2, wmDistEveryN), offset: 0 };
    }
    return { kind: wmDistKind };
  };

  const handleApplyAndPlan = async (chapterId?: string) => {
    const targetChapter = chapterId ?? store.selectedBatchChapterId ?? chapters[0]?.batch_chapter_id;
    if (!targetChapter) return;
    const baseCfg = activeProfile?.config;
    if (baseCfg) {
      const textDefaults =
        baseCfg.watermark.source.kind === "text"
          ? baseCfg.watermark.source
          : {
              kind: "text" as const,
              text: textWatermarkInput || "ruhmanga.net",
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
              rotation_degrees: wmRotation,
            };

      store.setOverrides({
        watermark: {
          ...baseCfg.watermark,
          enabled: store.showWatermarkPreview,
          source:
            wmSourceKind === "png" && wmPngAssetId
              ? { kind: "png", asset_id: wmPngAssetId, asset_revision: null }
              : {
                  ...textDefaults,
                  text: textWatermarkInput || "ruhmanga.net",
                  rotation_degrees: wmRotation,
                },
          placement: {
            ...baseCfg.watermark.placement,
            position: wmPosition,
            horizontal_margin_px: wmMarginX,
            vertical_margin_px: wmMarginY,
            opacity: wmOpacity / 100,
            relative_width: wmRelativeWidth / 100,
            rotation_degrees: wmRotation,
          },
          distribution: buildDistribution(),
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

  const handleStepPage = (delta: number) => {
    if (!store.plan || currentPageIndex < 0) return;
    const next = store.plan.master_pages[currentPageIndex + delta];
    if (next) {
      void store.renderCurrentPreview(next.task_id, 0);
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
    <div className="pub-root">
      {/* Studio Header & Tabs */}
      <header className="pub-header">
        <div className="pub-header-top">
          <div className="pub-title-group">
            <div className="pub-title-row">
              <h1 className="pub-title">Yayın Merkezi</h1>
              <span className="pub-target-pill">
                <Globe size={11} />
                ruhmanga.net
              </span>
            </div>
            <p className="pub-subtitle">
              Tahribatsız yayın hazırlama, akıllı watermark, WebP/PNG/JPEG optimizasyonu ve
              doğrulanmış ZIP paketleme
            </p>
          </div>

          <div className="pub-header-actions">
            <button
              type="button"
              className="btn btn-sm"
              disabled={store.busy}
              onClick={() => void store.bootstrap()}
            >
              <RefreshCw size={13} />
              Yenile
            </button>

            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={!store.plan || store.preparing}
              onClick={() => void store.prepareActivePlan()}
            >
              <Play size={13} />
              {store.preparing ? "Hazırlanıyor…" : "Yayını Hazırla"}
            </button>

            {store.lastResult && (
              <>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void handleExport("zip")}
                >
                  <Archive size={13} />
                  ZIP Olarak Dışa Aktar
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void handleExport("folder")}
                >
                  <FolderOutput size={13} />
                  Klasör Dışa Aktar
                </button>
              </>
            )}
          </div>
        </div>

        <nav className="pub-tabbar" role="tablist" aria-label="Yayın Merkezi Sekmeleri">
          {TABS.map((t) => {
            const Icon = t.icon;
            const active = store.activeTab === t.id;
            return (
              <button
                key={t.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => store.setActiveTab(t.id)}
                className={`pub-tab ${active ? "active" : ""}`}
              >
                <Icon size={13} />
                {t.label}
              </button>
            );
          })}
        </nav>
      </header>

      {/* Error Banner */}
      {store.error && (
        <div className="pub-error-banner" role="alert">
          <div className="pub-error-body">
            <AlertTriangle size={15} style={{ flexShrink: 0, marginTop: 1 }} />
            <div>
              <div style={{ fontWeight: 600 }}>{store.error.message}</div>
              {store.error.suggested_action && (
                <div className="pub-error-hint">{store.error.suggested_action}</div>
              )}
            </div>
          </div>
          <button type="button" className="btn btn-sm btn-ghost" onClick={store.clearError}>
            Kapat
          </button>
        </div>
      )}

      {/* Main Content */}
      <div className="pub-body">
        {store.activeTab === "workspace" && (
          <div className="pub-workspace">
            {/* Context Selection Toolbar */}
            <div className="pub-toolbar">
              <div className="pub-toolbar-group">
                <select
                  aria-label="Toplu İşlem Seç"
                  value={selectedBatchId}
                  onChange={(e) => {
                    setSelectedBatchId(e.target.value);
                    if (e.target.value) void selectBatch(e.target.value);
                  }}
                  className="select pub-toolbar-select"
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
                  className="select pub-toolbar-select"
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
                  className="select pub-toolbar-select"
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
                  className="select pub-toolbar-select"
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
                  className="btn btn-sm"
                  disabled={store.busy || store.previewLoading}
                  onClick={() => void handleApplyAndPlan()}
                >
                  <Eye size={13} />
                  Planla ve Önizle
                </button>
              </div>

              <div className="pub-toolbar-group">
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  title={leftCollapsed ? "Sayfa Panelini Göster" : "Sayfa Panelini Gizle"}
                  aria-label={leftCollapsed ? "Sayfa Panelini Göster" : "Sayfa Panelini Gizle"}
                  onClick={() => setLeftCollapsed((v) => !v)}
                >
                  {leftCollapsed ? <PanelLeftOpen size={14} /> : <PanelLeftClose size={14} />}
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  title={rightCollapsed ? "Ayarlar Panelini Göster" : "Ayarlar Panelini Gizle"}
                  aria-label={rightCollapsed ? "Ayarlar Panelini Göster" : "Ayarlar Panelini Gizle"}
                  onClick={() => setRightCollapsed((v) => !v)}
                >
                  {rightCollapsed ? <PanelRightOpen size={14} /> : <PanelRightClose size={14} />}
                </button>
              </div>
            </div>

            {/* 3-Column Studio Grid */}
            <div
              className={`pub-grid ${leftCollapsed ? "left-collapsed" : ""} ${
                rightCollapsed ? "right-collapsed" : ""
              }`}
            >
              {/* Left Pane: Chapter Pages */}
              <aside className="pub-pane-left" aria-label="Bölüm Sayfaları">
                <div className="pub-pane-header">
                  <span className="pub-pane-title">Bölüm Sayfaları</span>
                  {store.plan && (
                    <span className="badge badge-neutral">
                      {store.plan.source_page_count} → {store.plan.output_image_count}
                    </span>
                  )}
                </div>
                <div className="pub-pane-scroll">
                  {!store.plan ? (
                    <div className="empty-state">
                      <ImageIcon size={22} style={{ color: "var(--text-muted)" }} />
                      <div>
                        Üst araç çubuğundan tamamlanmış bir bölüm seçip{" "}
                        <strong>Planla ve Önizle</strong> düğmesine basın.
                      </div>
                    </div>
                  ) : (
                    store.plan.master_pages.map((mp) => {
                      const active = store.selectedPageTaskId === mp.task_id;
                      return (
                        <button
                          key={mp.task_id}
                          type="button"
                          onClick={() => void store.renderCurrentPreview(mp.task_id, 0)}
                          className={`pub-page-item ${active ? "active" : ""}`}
                        >
                          <div className="pub-page-item-top">
                            <span className="pub-page-name">
                              #{mp.page_order} · {mp.source_file_name}
                            </span>
                            <span className="pub-page-dims">
                              {mp.master_width}×{mp.master_height}
                            </span>
                          </div>
                          <div className="pub-page-meta">
                            <span>{mp.slices.length} parça</span>
                            <span>·</span>
                            <span>WM: {mp.watermark.applied ? "Aktif" : "Atlandı"}</span>
                            {mp.watermark.collision_count > 0 && (
                              <span className="badge badge-warn">
                                {mp.watermark.collision_count} çakışma
                              </span>
                            )}
                          </div>
                        </button>
                      );
                    })
                  )}
                </div>
              </aside>

              {/* Center Pane: Large Visual Preview */}
              <section className="pub-pane-center" aria-label="Görsel Önizleme">
                <div className="pub-preview-bar">
                  <div className="segmented" role="group" aria-label="Karşılaştırma Modu">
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
                        className={store.compareMode === mode ? "active" : ""}
                      >
                        {label}
                      </button>
                    ))}
                  </div>

                  <div className="pub-preview-controls">
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={!store.plan || currentPageIndex <= 0}
                      aria-label="Önceki Sayfa"
                      title="Önceki Sayfa"
                      onClick={() => handleStepPage(-1)}
                    >
                      <ChevronLeft size={13} />
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={
                        !store.plan ||
                        currentPageIndex < 0 ||
                        currentPageIndex >= store.plan.master_pages.length - 1
                      }
                      aria-label="Sonraki Sayfa"
                      title="Sonraki Sayfa"
                      onClick={() => handleStepPage(1)}
                    >
                      <ChevronRight size={13} />
                    </button>

                    <button
                      type="button"
                      className={`btn btn-sm ${store.showWatermarkPreview ? "btn-primary" : ""}`}
                      onClick={() => store.setShowWatermarkPreview(!store.showWatermarkPreview)}
                    >
                      {store.showWatermarkPreview ? <Eye size={13} /> : <EyeOff size={13} />}
                      Watermark
                    </button>

                    <button
                      type="button"
                      className="btn btn-sm"
                      aria-label="Uzaklaştır"
                      onClick={() => store.setZoomPercent(store.zoomPercent - 25)}
                    >
                      <ZoomOut size={13} />
                    </button>
                    <span className="pub-zoom-readout">{store.zoomPercent}%</span>
                    <button
                      type="button"
                      className="btn btn-sm"
                      aria-label="Yakınlaştır"
                      onClick={() => store.setZoomPercent(store.zoomPercent + 25)}
                    >
                      <ZoomIn size={13} />
                    </button>
                  </div>
                </div>

                {store.compareMode === "slider" && (
                  <div className="pub-slider-bar">
                    <span>Master</span>
                    <input
                      type="range"
                      aria-label="Karşılaştırma Kaydırıcısı"
                      min={0}
                      max={100}
                      value={store.sliderPosition}
                      onChange={(e) => store.setSliderPosition(Number(e.target.value))}
                    />
                    <span>Yayın ({store.sliderPosition}%)</span>
                  </div>
                )}

                <div className="pub-stage">
                  {store.previewLoading ? (
                    <div className="empty-state">
                      <RefreshCw size={20} style={{ color: "var(--accent)" }} />
                      <div>Gerçek Rust sıkıştırma ve watermark önizlemesi hesaplanıyor…</div>
                    </div>
                  ) : !store.preview ? (
                    <div className="empty-state" style={{ maxWidth: 420 }}>
                      <Sparkles size={22} style={{ color: "var(--accent)" }} />
                      <div style={{ fontWeight: 600, color: "var(--text-primary)" }}>
                        Gerçek Yayın Önizlemesi
                      </div>
                      <div>
                        Burada CSS taklidi yerine Rust encoder ve watermark motorunun ürettiği
                        gerçek çıktı görseli ve dosya boyutu ölçümleri gösterilir.
                      </div>
                    </div>
                  ) : store.compareMode === "side_by_side" ? (
                    <div className="pub-side-by-side">
                      <div className="pub-preview-frame">
                        <span className="pub-preview-caption">
                          Çevrilmiş Master · {formatBytes(store.preview.report.master_bytes)}
                        </span>
                        <img
                          src={buildPreviewUrl(store.preview.master_preview) ?? ""}
                          alt="Çevrilmiş Master"
                          style={{ width: `${store.zoomPercent}%` }}
                          className="pub-preview-img"
                        />
                      </div>
                      <div className="pub-preview-frame">
                        <span className="pub-preview-caption" style={{ color: "#cfb7ff" }}>
                          Yayın Çıktısı · {formatBytes(store.preview.report.output_bytes)} ·{" "}
                          {store.preview.report.quality.verified_format.toUpperCase()}
                        </span>
                        <img
                          src={buildPreviewUrl(store.preview.output_preview) ?? ""}
                          alt="Yayın Çıktısı"
                          style={{ width: `${store.zoomPercent}%` }}
                          className="pub-preview-img accent-border"
                        />
                      </div>
                    </div>
                  ) : store.compareMode === "slider" ? (
                    <div
                      className="pub-compare-slider-wrap"
                      style={{ width: `${store.zoomPercent}%` }}
                    >
                      <img
                        src={buildPreviewUrl(store.preview.master_preview) ?? ""}
                        alt="Çevrilmiş Master"
                        className="pub-compare-base"
                      />
                      <div
                        className="pub-compare-overlay"
                        style={{ clipPath: `inset(0 0 0 ${100 - store.sliderPosition}%)` }}
                      >
                        <img
                          src={buildPreviewUrl(store.preview.output_preview) ?? ""}
                          alt="Yayın Çıktısı"
                        />
                      </div>
                      <div
                        className="pub-compare-divider"
                        style={{ left: `${100 - store.sliderPosition}%` }}
                      />
                      <span className="pub-compare-tag left">Master</span>
                      <span className="pub-compare-tag right">
                        Yayın ({store.preview.report.quality.verified_format.toUpperCase()})
                      </span>
                    </div>
                  ) : store.compareMode === "master_only" ? (
                    <img
                      src={buildPreviewUrl(store.preview.master_preview) ?? ""}
                      alt="Çevrilmiş Master"
                      style={{ width: `${store.zoomPercent}%` }}
                      className="pub-preview-img"
                    />
                  ) : (
                    <img
                      src={buildPreviewUrl(store.preview.output_preview) ?? ""}
                      alt="Yayın Çıktısı"
                      style={{ width: `${store.zoomPercent}%` }}
                      className="pub-preview-img accent-border"
                    />
                  )}
                </div>

                {/* Live Backend Preview Metrics */}
                {store.preview && (
                  <div className="pub-metrics-strip">
                    <div className="pub-metric">
                      <span className="pub-metric-label">Master → Çıktı</span>
                      <span className="pub-metric-value">
                        {formatBytes(store.preview.report.master_bytes)} →{" "}
                        {formatBytes(store.preview.report.output_bytes)}
                      </span>
                    </div>
                    <div className="pub-metric">
                      <span className="pub-metric-label">Ölçülen Tasarruf</span>
                      <span className="pub-metric-value" style={{ color: "var(--ok)" }}>
                        {store.preview.report.reduction_percent !== null
                          ? `%${store.preview.report.reduction_percent.toFixed(1)}`
                          : "Geometri değişti"}
                      </span>
                    </div>
                    <div className="pub-metric">
                      <span className="pub-metric-label">Kodlama / SSIM</span>
                      <span className="pub-metric-value">
                        {store.preview.report.encode_ms.toFixed(1)} ms ·{" "}
                        {store.preview.report.quality.full_ssim.toFixed(4)}
                      </span>
                    </div>
                    <div className="pub-metric">
                      <span className="pub-metric-label">Watermark</span>
                      <span
                        className="pub-metric-value"
                        style={{
                          color:
                            store.preview.report.watermark.collision_count > 0
                              ? "var(--warn)"
                              : "#cfb7ff",
                        }}
                      >
                        {store.preview.report.watermark.applied
                          ? `${store.preview.report.watermark.position_used ?? "Aktif"}${
                              store.preview.report.watermark.collision_count > 0
                                ? ` (${store.preview.report.watermark.collision_count} çakışma)`
                                : ""
                            }`
                          : "Atlandı"}
                      </span>
                    </div>
                  </div>
                )}
              </section>

              {/* Right Pane: Contextual Property Inspector */}
              <aside className="pub-pane-right" aria-label="Yayın Ayarları">
                <div className="pub-pane-header">
                  <span className="pub-pane-title">Yayın Ayarları</span>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    disabled={store.busy || store.previewLoading || !store.selectedBatchChapterId}
                    onClick={() => void handleApplyAndPlan()}
                  >
                    Önizle
                  </button>
                </div>

                <div className="pub-pane-scroll">
                  {/* Watermark Section */}
                  <div className="pub-section">
                    <div className="pub-section-head">
                      <span className="pub-section-title">
                        <ImageIcon size={13} /> Watermark
                      </span>
                      <label className="pub-checkbox-row" style={{ fontSize: 11.5 }}>
                        <input
                          type="checkbox"
                          checked={store.showWatermarkPreview}
                          onChange={(e) => store.setShowWatermarkPreview(e.target.checked)}
                        />
                        Aktif
                      </label>
                    </div>

                    <div className="segmented" style={{ width: "100%" }}>
                      <button
                        type="button"
                        style={{ flex: 1 }}
                        className={wmSourceKind === "text" ? "active" : ""}
                        onClick={() => setWmSourceKind("text")}
                      >
                        Metin
                      </button>
                      <button
                        type="button"
                        style={{ flex: 1 }}
                        className={wmSourceKind === "png" ? "active" : ""}
                        onClick={() => setWmSourceKind("png")}
                      >
                        PNG Görsel
                      </button>
                    </div>

                    {wmSourceKind === "text" ? (
                      <div className="field">
                        <label htmlFor="pub-wm-text">Watermark Metni</label>
                        <input
                          id="pub-wm-text"
                          type="text"
                          className="input"
                          value={textWatermarkInput}
                          onChange={(e) => setTextWatermarkInput(e.target.value)}
                        />
                      </div>
                    ) : (
                      <div className="field">
                        <label htmlFor="pub-wm-png">PNG Watermark Seç</label>
                        <div style={{ display: "flex", gap: 6 }}>
                          <select
                            id="pub-wm-png"
                            className="select"
                            value={wmPngAssetId}
                            onChange={(e) => setWmPngAssetId(e.target.value)}
                          >
                            <option value="">Görsel seçin…</option>
                            {watermarkAssets.map((a) => (
                              <option key={a.asset_id} value={a.asset_id}>
                                {a.display_name} ({a.width}×{a.height})
                              </option>
                            ))}
                          </select>
                          <button
                            type="button"
                            className="btn btn-sm"
                            title="Yeni PNG Watermark Yükle"
                            aria-label="Yeni PNG Watermark Yükle"
                            onClick={() => void handleImportAsset("watermark")}
                          >
                            <Upload size={13} />
                          </button>
                        </div>
                      </div>
                    )}

                    <div className="field">
                      <label>Konum</label>
                      <button
                        type="button"
                        className={`btn btn-sm ${wmPosition === "automatic" ? "btn-primary" : ""}`}
                        onClick={() => setWmPosition("automatic")}
                      >
                        Otomatik (Akıllı Çakışma Önleme)
                      </button>
                      <div className="pub-pos-grid" role="group" aria-label="Watermark Konum Izgarası">
                        {POSITION_GRID.map((cell) => (
                          <button
                            key={cell.pos}
                            type="button"
                            title={cell.label}
                            aria-label={cell.label}
                            aria-pressed={wmPosition === cell.pos}
                            className={`pub-pos-cell ${wmPosition === cell.pos ? "active" : ""}`}
                            onClick={() => setWmPosition(cell.pos)}
                          >
                            {cell.short}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div className="pub-row-2">
                      <div className="field">
                        <label htmlFor="pub-wm-opacity">Şeffaflık (%{wmOpacity})</label>
                        <input
                          id="pub-wm-opacity"
                          type="range"
                          min={10}
                          max={100}
                          value={wmOpacity}
                          onChange={(e) => setWmOpacity(Number(e.target.value))}
                        />
                      </div>
                      <div className="field">
                        <label htmlFor="pub-wm-width">Genişlik (%{wmRelativeWidth})</label>
                        <input
                          id="pub-wm-width"
                          type="range"
                          min={10}
                          max={50}
                          value={wmRelativeWidth}
                          onChange={(e) => setWmRelativeWidth(Number(e.target.value))}
                        />
                      </div>
                    </div>

                    <div className="pub-row-2">
                      <div className="field">
                        <label htmlFor="pub-wm-rot">Döndürme ({wmRotation}°)</label>
                        <input
                          id="pub-wm-rot"
                          type="range"
                          min={-45}
                          max={45}
                          value={wmRotation}
                          onChange={(e) => setWmRotation(Number(e.target.value))}
                        />
                      </div>
                      <div className="field">
                        <label htmlFor="pub-wm-dist">Dağılım</label>
                        <select
                          id="pub-wm-dist"
                          className="select"
                          value={wmDistKind}
                          onChange={(e) => setWmDistKind(e.target.value as DistKind)}
                        >
                          <option value="every_page">Her Sayfa</option>
                          <option value="first_page_only">Yalnızca İlk</option>
                          <option value="last_page_only">Yalnızca Son</option>
                          <option value="first_and_last">İlk ve Son</option>
                          <option value="every_nth_page">Her N. Sayfa</option>
                        </select>
                      </div>
                    </div>

                    {wmDistKind === "every_nth_page" && (
                      <div className="field">
                        <label htmlFor="pub-wm-everyn">Her kaç sayfada bir</label>
                        <input
                          id="pub-wm-everyn"
                          type="number"
                          min={2}
                          max={20}
                          className="input"
                          value={wmDistEveryN}
                          onChange={(e) => setWmDistEveryN(Math.max(2, Number(e.target.value) || 2))}
                        />
                      </div>
                    )}
                  </div>

                  {/* Format & Compression Section */}
                  <div className="pub-section">
                    <div className="pub-section-head">
                      <span className="pub-section-title">
                        <Sliders size={13} /> Görsel Formatı ve Kalite
                      </span>
                    </div>

                    <div className="pub-row-2">
                      <div className="field">
                        <label htmlFor="pub-opt-format">Görsel Formatı</label>
                        <select
                          id="pub-opt-format"
                          aria-label="Görsel Formatı"
                          value={optFormat}
                          onChange={(e) => {
                            const f = e.target.value as OutputImageFormat;
                            setOptFormat(f);
                            if (f === "png") setOptMode("lossless");
                            if (f === "jpeg" && optMode === "lossless") setOptMode("lossy");
                          }}
                          className="select"
                        >
                          <option value="webp">WebP (libwebp)</option>
                          <option value="png">PNG (Kayıpsız)</option>
                          <option value="jpeg">JPEG</option>
                        </select>
                      </div>

                      <div className="field">
                        <label htmlFor="pub-opt-mode">Sıkıştırma</label>
                        <select
                          id="pub-opt-mode"
                          aria-label="Sıkıştırma Modu"
                          value={optFormat === "png" ? "lossless" : optMode}
                          onChange={(e) => setOptMode(e.target.value as CompressionMode)}
                          disabled={optFormat === "png"}
                          className="select"
                        >
                          {optFormat !== "jpeg" && <option value="lossless">Kayıpsız</option>}
                          {optFormat !== "png" && <option value="lossy">Kayıplı</option>}
                          {optFormat !== "png" && <option value="adaptive">Otomatik</option>}
                        </select>
                      </div>
                    </div>

                    <div className="field">
                      <label htmlFor="pub-opt-quality">
                        Kalite ({lossyQualityEnabled ? `q${optQuality}` : "Kayıpsız — Devre Dışı"})
                      </label>
                      <input
                        id="pub-opt-quality"
                        type="range"
                        min={60}
                        max={100}
                        disabled={!lossyQualityEnabled}
                        value={optQuality}
                        onChange={(e) => setOptQuality(Number(e.target.value))}
                      />
                    </div>
                  </div>

                  {/* Quick Chapter End Asset */}
                  <div className="pub-section">
                    <div className="pub-section-head">
                      <span className="pub-section-title">
                        <FolderOutput size={13} /> Bölüm Sonu Görseli
                      </span>
                    </div>
                    <div className="field">
                      <select
                        aria-label="Bölüm Sonu Görseli"
                        className="select"
                        value={selectedEndAssetId}
                        onChange={(e) => setSelectedEndAssetId(e.target.value)}
                      >
                        <option value="">Devre Dışı</option>
                        {store.assets.map((a) => (
                          <option key={a.asset_id} value={a.asset_id}>
                            {a.display_name} ({a.width}×{a.height})
                          </option>
                        ))}
                      </select>
                    </div>
                  </div>

                  {/* Advanced Collapsible Options */}
                  <details className="pub-details">
                    <summary>Gelişmiş Seçenekler</summary>
                    <div className="pub-details-body">
                      <div className="pub-row-2">
                        <div className="field">
                          <label htmlFor="pub-wm-mx">Yatay Boşluk (px)</label>
                          <input
                            id="pub-wm-mx"
                            type="number"
                            min={0}
                            max={200}
                            className="input"
                            value={wmMarginX}
                            onChange={(e) => setWmMarginX(Number(e.target.value) || 0)}
                          />
                        </div>
                        <div className="field">
                          <label htmlFor="pub-wm-my">Dikey Boşluk (px)</label>
                          <input
                            id="pub-wm-my"
                            type="number"
                            min={0}
                            max={200}
                            className="input"
                            value={wmMarginY}
                            onChange={(e) => setWmMarginY(Number(e.target.value) || 0)}
                          />
                        </div>
                      </div>

                      <div className="field">
                        <label htmlFor="pub-target-kb">Hedef Dosya Boyutu (KiB)</label>
                        <input
                          id="pub-target-kb"
                          type="number"
                          min={50}
                          placeholder="Örn: 380"
                          className="input"
                          value={optTargetKb}
                          onChange={(e) => setOptTargetKb(e.target.value)}
                        />
                      </div>

                      <div className="field">
                        <label htmlFor="pub-min-q">Minimum Kalite Tabanı (q{optMinQuality})</label>
                        <input
                          id="pub-min-q"
                          type="range"
                          min={60}
                          max={95}
                          disabled={!lossyQualityEnabled}
                          value={optMinQuality}
                          onChange={(e) => setOptMinQuality(Number(e.target.value))}
                        />
                      </div>

                      <label className="pub-checkbox-row">
                        <input
                          type="checkbox"
                          checked={sliceEnabled}
                          onChange={(e) => setSliceEnabled(e.target.checked)}
                        />
                        Uzun Webtoon Bölme (max {sliceMaxHeight} px)
                      </label>

                      <label className="pub-checkbox-row">
                        <input
                          type="checkbox"
                          checked={store.allowReviewRequired}
                          onChange={(e) => store.setAllowReviewRequired(e.target.checked)}
                        />
                        İnceleme uyarılı bölümlere açık onay ver
                      </label>
                    </div>
                  </details>
                </div>
              </aside>
            </div>

            {/* Bottom Workspace Status Footer */}
            <footer className="pub-footer">
              <div className="pub-footer-group">
                <span style={{ color: "var(--text-secondary)" }}>Doğrulama:</span>
                <span
                  className={
                    store.plan ? readinessBadgeClass(store.plan.readiness) : "badge badge-neutral"
                  }
                >
                  {store.plan ? statusBadgeLabel(store.plan.readiness) : "Plan bekleniyor"}
                </span>

                {store.plan && (
                  <span style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                    {store.plan.source_page_count} sayfa · {store.plan.branding_image_count} marka ·{" "}
                    {formatBytes(store.plan.estimated_master_bytes)} master
                  </span>
                )}

                {store.activeProgress && (
                  <span className="badge badge-info">
                    {store.activeProgress.message} ({store.activeProgress.progress_current}/
                    {store.activeProgress.progress_total})
                  </span>
                )}
              </div>

              <div className="pub-footer-group">
                {store.lastResult && (
                  <span className="badge badge-ok">
                    <CheckCircle2 size={12} />
                    {store.lastResult.output_image_count} çıktı ·{" "}
                    {formatBytes(store.lastResult.master_total_bytes)} →{" "}
                    {formatBytes(store.lastResult.final_total_bytes)} ·{" "}
                    {store.lastResult.duration_ms} ms (0 AI)
                  </span>
                )}

                {store.lastVerification && (
                  <span
                    className={
                      store.lastVerification.verified ? "badge badge-ok" : "badge badge-err"
                    }
                  >
                    <ShieldCheck size={12} />
                    {store.lastVerification.verified
                      ? `Paket Doğrulandı (${store.lastVerification.actual_image_count} görsel)`
                      : "Paket Doğrulama Hatası"}
                  </span>
                )}
              </div>
            </footer>
          </div>
        )}

        {store.activeTab === "profiles" && (
          <div className="pub-scroll-view">
            <div className="page-header">
              <div>
                <h2 className="page-title" style={{ fontSize: 15 }}>
                  Yayın Profilleri
                </h2>
                <p className="page-desc">
                  {store.profiles.length} kayıtlı profil — profil değişiklikleri eski paketleri
                  etkilemez.
                </p>
              </div>
            </div>

            <div className="pub-cards-grid">
              {store.profiles.map((p) => {
                const isSelected = store.selectedProfileId === p.profile_id;
                return (
                  <div
                    key={p.profile_id}
                    className={`pub-profile-card ${isSelected ? "active" : ""}`}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "flex-start",
                        justifyContent: "space-between",
                        gap: 8,
                      }}
                    >
                      <div>
                        <div style={{ fontWeight: 600, fontSize: 13.5 }}>{p.name}</div>
                        <div className="mono" style={{ color: "var(--text-muted)", marginTop: 2 }}>
                          {p.profile_id} · rev {p.revision}
                        </div>
                      </div>
                      {p.is_builtin && <span className="badge badge-neutral">Yerleşik</span>}
                    </div>

                    <p style={{ margin: 0, fontSize: 12, color: "var(--text-secondary)" }}>
                      {p.description}
                    </p>

                    <div className="pub-tag-row">
                      <span className="badge badge-neutral">
                        Format: {p.config.optimization.format.toUpperCase()}
                      </span>
                      <span className="badge badge-neutral">Mod: {p.config.optimization.mode}</span>
                      <span className="badge badge-neutral">
                        Watermark: {p.config.watermark.enabled ? "Açık" : "Kapalı"}
                      </span>
                    </div>

                    <div style={{ display: "flex", gap: 8, marginTop: "auto", paddingTop: 4 }}>
                      <button
                        type="button"
                        className={`btn btn-sm ${isSelected ? "btn-primary" : ""}`}
                        onClick={() => {
                          store.setSelectedProfileId(p.profile_id);
                          store.setActiveTab("workspace");
                        }}
                      >
                        {isSelected ? "Seçili" : "Seç"}
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => void store.duplicateProfile(p.profile_id)}
                      >
                        <Copy size={12} />
                        Çoğalt
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {store.activeTab === "watermarks" && (
          <div className="pub-scroll-view">
            <div className="page-header">
              <div>
                <h2 className="page-title" style={{ fontSize: 15 }}>
                  Watermark ve Marka Kütüphanesi
                </h2>
                <p className="page-desc">
                  Şeffaf PNG watermark, logo, bölüm başı/sonu ve sezon görselleri (SHA-256
                  doğrulamalı).
                </p>
              </div>
              <div className="header-actions">
                <select
                  aria-label="Görsel Türü"
                  value={newAssetType}
                  onChange={(e) => setNewAssetType(e.target.value as AssetType)}
                  className="select"
                  style={{ width: "auto", minWidth: 180 }}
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
                  className="btn btn-sm btn-primary"
                  onClick={() => void handleImportAsset(newAssetType)}
                >
                  <Upload size={13} />
                  Görsel İçe Aktar
                </button>
              </div>
            </div>

            {store.assets.length === 0 ? (
              <div className="empty-state">
                <ImageIcon size={24} style={{ color: "var(--text-muted)" }} />
                <div>
                  Henüz içe aktarılmış marka görseli yok. Şeffaf PNG watermark veya bölüm sonu
                  görseli ekleyin.
                </div>
              </div>
            ) : (
              <div className="pub-cards-grid">
                {store.assets.map((a) => (
                  <div key={`${a.asset_id}-${a.revision}`} className="pub-asset-card">
                    <div className="pub-asset-thumb">
                      <ImageIcon size={28} style={{ color: "var(--text-muted)" }} />
                    </div>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "flex-start",
                        justifyContent: "space-between",
                        gap: 8,
                      }}
                    >
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontWeight: 600, fontSize: 13 }}>{a.display_name}</div>
                        <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2 }}>
                          {assetTypeLabelTr(a.asset_type)} · {a.width}×{a.height} ·{" "}
                          {a.original_format.toUpperCase()} {a.has_alpha ? "(Alfa)" : ""}
                        </div>
                      </div>
                      <button
                        type="button"
                        className="btn btn-sm btn-danger"
                        aria-label="Görseli Sil"
                        title="Güvenli Kaldır"
                        onClick={() => void store.removeAsset(a.asset_id)}
                      >
                        <Trash2 size={13} />
                      </button>
                    </div>
                    <div className="mono" style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                      SHA-256: {a.sha256.slice(0, 20)}… · rev {a.revision}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {store.activeTab === "chapter_assets" && (
          <div className="pub-scroll-view">
            <div className="card" style={{ maxWidth: 680, display: "flex", flexDirection: "column", gap: 14 }}>
              <div>
                <h2 className="card-title" style={{ marginBottom: 4 }}>
                  Bölüm Başı ve Bölüm Sonu Görselleri
                </h2>
                <p className="page-desc" style={{ margin: 0 }}>
                  Eklenen marka sayfaları ayrı <code>page_type</code> ile kaydedilir ve çevrilen
                  manga sayfa sayısını etkilemez. Çevirmen/editör isimleri otomatik uydurulmaz.
                </p>
              </div>

              <div className="grid-2">
                <div className="field">
                  <label htmlFor="pub-ch-start">Bölüm Başı Görseli (İsteğe Bağlı)</label>
                  <select
                    id="pub-ch-start"
                    value={selectedStartAssetId}
                    onChange={(e) => setSelectedStartAssetId(e.target.value)}
                    className="select"
                  >
                    <option value="">Devre Dışı</option>
                    {store.assets.map((a) => (
                      <option key={a.asset_id} value={a.asset_id}>
                        {a.display_name} ({a.width}×{a.height})
                      </option>
                    ))}
                  </select>
                </div>

                <div className="field">
                  <label htmlFor="pub-ch-end">Bölüm Sonu Görseli (Ayrı Sayfa)</label>
                  <select
                    id="pub-ch-end"
                    value={selectedEndAssetId}
                    onChange={(e) => setSelectedEndAssetId(e.target.value)}
                    className="select"
                  >
                    <option value="">Devre Dışı</option>
                    {store.assets.map((a) => (
                      <option key={a.asset_id} value={a.asset_id}>
                        {a.display_name} ({a.width}×{a.height})
                      </option>
                    ))}
                  </select>
                </div>
              </div>

              {store.templates.length > 0 && (
                <div>
                  <div style={{ fontWeight: 600, fontSize: 12, marginBottom: 8 }}>
                    Sezon ve Marka Şablonları
                  </div>
                  <div className="pub-tag-row">
                    {store.templates.map((t) => (
                      <button
                        key={t.template_id}
                        type="button"
                        className={`btn btn-sm ${
                          store.selectedTemplateId === t.template_id ? "btn-primary" : ""
                        }`}
                        onClick={() =>
                          store.setSelectedTemplateId(
                            store.selectedTemplateId === t.template_id ? null : t.template_id
                          )
                        }
                      >
                        {t.name}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          </div>
        )}

        {store.activeTab === "optimization" && (
          <div className="pub-scroll-view">
            <div className="card" style={{ maxWidth: 680, display: "flex", flexDirection: "column", gap: 14 }}>
              <h2 className="card-title" style={{ marginBottom: 0 }}>
                Görsel Optimizasyonu ve Uzun Webtoon Bölme
              </h2>

              <div className="grid-2">
                <div className="field">
                  <label htmlFor="pub-opt-target-kb">Hedef Dosya Boyutu (KiB — İsteğe Bağlı)</label>
                  <input
                    id="pub-opt-target-kb"
                    type="number"
                    min={50}
                    placeholder="Örn: 380"
                    value={optTargetKb}
                    onChange={(e) => setOptTargetKb(e.target.value)}
                    className="input"
                  />
                </div>

                <div className="field">
                  <label htmlFor="pub-opt-min-q">Minimum Kalite Tabanı ({optMinQuality})</label>
                  <input
                    id="pub-opt-min-q"
                    type="range"
                    min={60}
                    max={95}
                    disabled={!lossyQualityEnabled}
                    value={optMinQuality}
                    onChange={(e) => setOptMinQuality(Number(e.target.value))}
                  />
                </div>

                <div className="field">
                  <label htmlFor="pub-slice-mode">Bölme Stratejisi</label>
                  <select
                    id="pub-slice-mode"
                    value={sliceMode}
                    disabled={!sliceEnabled}
                    onChange={(e) => setSliceMode(e.target.value as SliceMode)}
                    className="select"
                  >
                    <option value="encoder_aware">Encoder-Aware (Önerilen)</option>
                    <option value="smart_boundary">Akıllı Sınır (Balon/Yazı Koruma)</option>
                    <option value="fixed_height">Sabit Yükseklik</option>
                  </select>
                </div>

                <div className="field">
                  <label htmlFor="pub-slice-maxh">Maksimum Dilim Yüksekliği (px)</label>
                  <input
                    id="pub-slice-maxh"
                    type="number"
                    min={512}
                    max={16383}
                    disabled={!sliceEnabled}
                    value={sliceMaxHeight}
                    onChange={(e) => setSliceMaxHeight(Number(e.target.value))}
                    className="input"
                  />
                </div>
              </div>

              <label className="pub-checkbox-row">
                <input
                  type="checkbox"
                  checked={sliceEnabled}
                  onChange={(e) => setSliceEnabled(e.target.checked)}
                />
                Uzun Webtoon Otomatik Bölme (WebP max 16.383 px sınırına güvenli uyum)
              </label>
            </div>
          </div>
        )}

        {store.activeTab === "history" && (
          <div className="pub-scroll-view">
            <div className="page-header">
              <div>
                <h2 className="page-title" style={{ fontSize: 15 }}>
                  Yayın Geçmişi
                </h2>
                <p className="page-desc">
                  Hazırlanan yerel yayın paketleri, boyut kazanımları ve bütünlük doğrulamaları.
                </p>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void store.refreshHistory()}
              >
                <RefreshCw size={12} />
                Listeyi Yenile
              </button>
            </div>

            {store.history.length === 0 ? (
              <div className="empty-state">
                <History size={22} style={{ color: "var(--text-muted)" }} />
                <div>Henüz kayıtlı yayın geçmişi bulunmuyor.</div>
              </div>
            ) : (
              <div className="card" style={{ padding: 0, overflowX: "auto" }}>
                <table className="table">
                  <thead>
                    <tr>
                      <th>Bölüm</th>
                      <th>Tarih</th>
                      <th>Profil</th>
                      <th>Format</th>
                      <th>Çıktı</th>
                      <th>Boyut</th>
                      <th>Durum</th>
                      <th>İşlemler</th>
                    </tr>
                  </thead>
                  <tbody>
                    {store.history.map((h) => (
                      <tr key={h.publication_id}>
                        <td style={{ fontWeight: 600 }}>{h.chapter_label}</td>
                        <td style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                          {formatTimestamp(h.created_unix_ms)}
                        </td>
                        <td className="mono">{h.profile_id}</td>
                        <td style={{ textTransform: "uppercase" }}>{h.format}</td>
                        <td>
                          {h.output_image_count} ({h.branding_image_count} marka)
                        </td>
                        <td className="mono">
                          {formatBytes(h.master_size_bytes)} → {formatBytes(h.final_size_bytes)}
                        </td>
                        <td>
                          <span className={readinessBadgeClass(h.status)}>
                            {statusBadgeLabel(h.status)}
                          </span>
                        </td>
                        <td>
                          <div style={{ display: "flex", gap: 6 }}>
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => void store.verifyPublication(h.publication_id)}
                            >
                              <ShieldCheck size={12} />
                              Doğrula
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm"
                              title="Çıktı Klasörünü Aç"
                              onClick={() => void store.revealPublicationOutput(h.publication_id)}
                            >
                              <FolderOpen size={12} />
                              Klasörü Aç
                            </button>
                          </div>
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
          <div className="pub-scroll-view">
            <div className="card" style={{ maxWidth: 680, display: "flex", flexDirection: "column", gap: 14 }}>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
                <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                  <Globe size={18} style={{ color: "var(--accent)" }} />
                  <div>
                    <h2 className="card-title" style={{ marginBottom: 2 }}>
                      Site Bağlantısı — {store.websiteStatus?.target_site ?? "https://ruhmanga.net"}
                    </h2>
                    <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                      Doğrudan uzak sunucu yükleme durumu (tahmin veya sahte bağlantı kullanılmaz)
                    </div>
                  </div>
                </div>
                <span className="badge badge-warn">
                  {store.websiteStatus?.status_label ?? "Yapılandırılmadı"}
                </span>
              </div>

              <p style={{ margin: 0, fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.55 }}>
                {store.websiteStatus?.message ??
                  "ruhmanga.net için doğrulanmış bir yükleme API sözleşmesi mevcut değil. Tüm yayın paketleri çevrimdışı yerel klasör ve doğrulanmış ZIP olarak hazırlanır."}
              </p>

              <div className="stat-card" style={{ gap: 6 }}>
                <strong style={{ fontSize: 12 }}>Gerçek API Entegrasyonu İçin Gerekenler</strong>
                <ul style={{ margin: 0, paddingLeft: 18, color: "var(--text-secondary)", fontSize: 12 }}>
                  {(store.websiteStatus?.capabilities.missing_requirements ?? []).map((req) => (
                    <li key={req}>{req}</li>
                  ))}
                </ul>
              </div>

              <div className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                Kimlik Bilgisi Deposu:{" "}
                {store.websiteStatus?.credential_store_status ??
                  "os_credential_manager_unconfigured"}{" "}
                (Düz metin SQLite/JSON/log saklama kesinlikle devre dışıdır.)
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
