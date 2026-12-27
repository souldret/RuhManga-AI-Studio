import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Archive,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  FolderOpen,
  Image as ImageIcon,
  Layers,
  Plus,
  ShieldCheck,
  X,
} from "lucide-react";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type {
  BatchFailurePolicy,
  BatchProcessingMode,
  DuplicateResolution,
  MemorySnapshotPolicy,
  PageOrderPolicy,
} from "../../../types/batch";
import { formatBytes } from "../../../utils/format";
import { useMemoryStore } from "../../memory/stores/useMemoryStore";
import { batchApi } from "../services/batchApi";
import { useBatchStore } from "../stores/useBatchStore";

const STEP_LABELS = [
  "1. Kaynak",
  "2. Seri & Bölüm",
  "3. Sıralama",
  "4. Ayarlar",
  "5. Ön Kontrol",
  "6. Kuyruğa Ekle",
];

export function ImportWizardModal() {
  const open = useBatchStore((s) => s.wizardOpen);
  const step = useBatchStore((s) => s.wizardStep);
  const scanning = useBatchStore((s) => s.wizardScanning);
  const committing = useBatchStore((s) => s.wizardCommitting);
  const preselectedSeriesId = useBatchStore((s) => s.wizardPreselectedSeriesId);
  const plan = useBatchStore((s) => s.importPlan);
  const validation = useBatchStore((s) => s.importValidation);
  const batchName = useBatchStore((s) => s.importBatchName);
  const config = useBatchStore((s) => s.importConfig);

  const closeWizard = useBatchStore((s) => s.closeWizard);
  const setWizardStep = useBatchStore((s) => s.setWizardStep);
  const setImportBatchName = useBatchStore((s) => s.setImportBatchName);
  const setImportConfig = useBatchStore((s) => s.setImportConfig);
  const scanImport = useBatchStore((s) => s.scanImport);
  const editImport = useBatchStore((s) => s.editImport);
  const validateImport = useBatchStore((s) => s.validateImport);
  const commitImport = useBatchStore((s) => s.commitImport);

  const seriesList = useMemoryStore((s) => s.seriesList);
  const refreshSeriesList = useMemoryStore((s) => s.refreshSeriesList);
  const createSeries = useMemoryStore((s) => s.createSeries);
  const models = useDesktopStore((s) => s.models);

  const [selectedPaths, setSelectedPaths] = useState<string[]>([]);
  const [recursive, setRecursive] = useState(true);
  const [initialOrder, setInitialOrder] = useState<PageOrderPolicy>("natural");
  const [newSeriesTitle, setNewSeriesTitle] = useState("");
  const [creatingSeries, setCreatingSeries] = useState(false);
  const [selectedChapterKey, setSelectedChapterKey] = useState<string | null>(null);
  const [renameDrafts, setRenameDrafts] = useState<Record<string, string>>({});

  useEffect(() => {
    if (open) {
      void refreshSeriesList();
    }
  }, [open, refreshSeriesList]);

  useEffect(() => {
    const first = plan?.chapters[0];
    if (first && !selectedChapterKey) {
      setSelectedChapterKey(first.chapter_key);
    }
  }, [plan, selectedChapterKey]);

  useEffect(() => {
    if (open && step === 5 && plan) {
      void validateImport();
    }
  }, [open, step, plan, validateImport]);

  if (!open) return null;

  const translationModels = models.filter(
    (m) => m.kind.toLowerCase() === "translation" && m.status === "verified"
  );
  const missingCoreModels = models.filter(
    (m) =>
      ["detection", "segmentation", "inpainting"].includes(m.kind.toLowerCase()) &&
      m.status !== "verified"
  );

  const addPickedPaths = async (kind: "images" | "folders" | "archives") => {
    const picked =
      kind === "images"
        ? await batchApi.pickImagesDialog()
        : kind === "folders"
          ? await batchApi.pickFoldersDialog()
          : await batchApi.pickArchivesDialog();
    if (picked.length > 0) {
      setSelectedPaths((prev) => Array.from(new Set([...prev, ...picked])));
    }
  };

  const handleScan = async () => {
    if (selectedPaths.length === 0) return;
    await scanImport({
      input_paths: selectedPaths,
      recursive,
      series_id: preselectedSeriesId,
      page_order: initialOrder,
    });
  };

  const handleQuickCreateSeries = async () => {
    if (!newSeriesTitle.trim()) return;
    setCreatingSeries(true);
    try {
      const created = await createSeries({
        turkish_title: newSeriesTitle.trim(),
        original_title: "",
        source_language: config.source_language,
        translation_profile: config.translation_profile,
        genre: "",
        description: "",
      });
      if (created && plan) {
        await editImport({ operation: "set_series", series_id: created.series.series_id });
        setNewSeriesTitle("");
      }
    } finally {
      setCreatingSeries(false);
    }
  };

  const moveChapter = async (idx: number, delta: number) => {
    if (!plan) return;
    const keys = plan.chapters.map((c) => c.chapter_key);
    const target = idx + delta;
    if (target < 0 || target >= keys.length) return;
    const [item] = keys.splice(idx, 1);
    if (!item) return;
    keys.splice(target, 0, item);
    await editImport({ operation: "reorder_chapters", chapter_keys: keys });
  };

  const movePage = async (chapterKey: string, idx: number, delta: number) => {
    const ch = plan?.chapters.find((c) => c.chapter_key === chapterKey);
    if (!ch) return;
    const ids = ch.pages.map((p) => p.page_candidate_id);
    const target = idx + delta;
    if (target < 0 || target >= ids.length) return;
    const [item] = ids.splice(idx, 1);
    if (!item) return;
    ids.splice(target, 0, item);
    await editImport({
      operation: "reorder_pages",
      chapter_key: chapterKey,
      page_candidate_ids: ids,
    });
  };

  const activeChapter =
    plan?.chapters.find((c) => c.chapter_key === selectedChapterKey) ?? plan?.chapters[0] ?? null;

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="Toplu İçe Aktarma Sihirbazı">
      <div
        className="modal-card"
        style={{
          width: "min(960px, 94vw)",
          maxHeight: "90vh",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            paddingBottom: 10,
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Layers size={18} color="var(--accent)" />
            <h3 style={{ margin: 0, fontSize: 15 }}>Toplu Bölüm İçe Aktarma Sihirbazı</h3>
          </div>
          <button
            type="button"
            className="btn"
            style={{ padding: "4px 8px" }}
            onClick={() => void closeWizard(true)}
            title="İptal et ve kapat"
          >
            <X size={14} />
          </button>
        </div>

        {/* Stepper */}
        <div style={{ display: "flex", gap: 6, flexWrap: "wrap", padding: "10px 0" }}>
          {STEP_LABELS.map((label, i) => {
            const num = i + 1;
            const active = num === step;
            const done = num < step;
            const clickable = num === 1 || !!plan;
            return (
              <button
                key={label}
                type="button"
                disabled={!clickable}
                onClick={() => clickable && setWizardStep(num)}
                className={active ? "btn btn-primary" : "btn"}
                style={{
                  fontSize: 11.5,
                  padding: "4px 10px",
                  opacity: clickable ? 1 : 0.45,
                  borderColor: done ? "var(--ok)" : undefined,
                }}
              >
                {label}
              </button>
            );
          })}
        </div>

        {/* Body */}
        <div style={{ flex: 1, overflowY: "auto", padding: "6px 2px" }}>
          {/* STEP 1: Source selection */}
          {step === 1 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <p style={{ margin: 0, fontSize: 12.5, color: "var(--text-secondary)" }}>
                Orijinal görseller ve arşivler hiçbir zaman değiştirilmez. Güvenli tarama ve boyut
                doğrulaması sonrasında önizleme oluşturulur.
              </p>
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void addPickedPaths("images")}
                >
                  <ImageIcon size={14} /> Görseller Seç
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void addPickedPaths("folders")}
                >
                  <FolderOpen size={14} /> Klasör Seç
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void addPickedPaths("archives")}
                >
                  <Archive size={14} /> ZIP / CBZ Seç
                </button>
              </div>

              <div style={{ display: "flex", gap: 16, alignItems: "center", flexWrap: "wrap" }}>
                <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12.5 }}>
                  <input
                    type="checkbox"
                    checked={recursive}
                    onChange={(e) => setRecursive(e.target.checked)}
                  />
                  Alt klasörlerdeki bölümleri ve arşivleri özyinelemeli tara
                </label>
                <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12.5 }}>
                  Varsayılan Sıralama:
                  <select
                    className="input"
                    value={initialOrder}
                    onChange={(e) => setInitialOrder(e.target.value as PageOrderPolicy)}
                  >
                    <option value="natural">Otomatik Doğal Sıralama (1, 2, 10)</option>
                    <option value="file_name">Dosya Adına Göre</option>
                    <option value="archive_order">Arşiv Sırasına Göre</option>
                    <option value="manual">Manuel Sıralama</option>
                  </select>
                </label>
              </div>

              <div className="panel" style={{ padding: 10 }}>
                <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 6 }}>
                  Seçili Kaynaklar ({selectedPaths.length})
                </div>
                {selectedPaths.length === 0 ? (
                  <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                    Henüz dosya, klasör veya ZIP/CBZ arşivi seçilmedi.
                  </div>
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    {selectedPaths.map((p) => (
                      <div
                        key={p}
                        style={{
                          display: "flex",
                          justifyContent: "space-between",
                          alignItems: "center",
                          fontSize: 12,
                          padding: "4px 6px",
                          background: "var(--bg-elevated)",
                          borderRadius: 6,
                        }}
                      >
                        <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{p}</span>
                        <button
                          type="button"
                          className="btn"
                          style={{ padding: "2px 6px", fontSize: 11 }}
                          onClick={() => setSelectedPaths((prev) => prev.filter((x) => x !== p))}
                        >
                          Kaldır
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          )}

          {/* STEP 2: Series & Chapter binding */}
          {step === 2 && plan && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div className="panel" style={{ padding: 10 }}>
                <div style={{ fontSize: 12.5, fontWeight: 600, marginBottom: 8 }}>
                  Seri Bağlantısı (Seri Hafızası & Sözlük İzolasyonu)
                </div>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
                  <select
                    className="input"
                    style={{ minWidth: 260 }}
                    value={plan.series_id ?? ""}
                    onChange={(e) =>
                      void editImport({
                        operation: "set_series",
                        series_id: e.target.value || null,
                      })
                    }
                  >
                    <option value="">Seri Olmadan İşle (Bağımsız)</option>
                    {seriesList.map((s) => (
                      <option key={s.series.series_id} value={s.series.series_id}>
                        {s.series.turkish_title} ({s.series.source_language})
                      </option>
                    ))}
                  </select>
                  <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                    <input
                      className="input"
                      placeholder="Yeni seri adı..."
                      value={newSeriesTitle}
                      onChange={(e) => setNewSeriesTitle(e.target.value)}
                      style={{ width: 200 }}
                    />
                    <button
                      type="button"
                      className="btn"
                      disabled={creatingSeries || !newSeriesTitle.trim()}
                      onClick={() => void handleQuickCreateSeries()}
                    >
                      <Plus size={13} /> Yeni Seri Oluştur
                    </button>
                  </div>
                </div>
              </div>

              <div className="panel" style={{ padding: 10 }}>
                <div style={{ fontSize: 12.5, fontWeight: 600, marginBottom: 8 }}>
                  Bulunan Bölümler ({plan.chapters.length}) — Plan Revizyonu #{plan.revision}
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  {plan.chapters.map((ch, idx) => (
                    <div
                      key={ch.chapter_key}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        padding: "6px 8px",
                        background: "var(--bg-elevated)",
                        borderRadius: 6,
                        flexWrap: "wrap",
                      }}
                    >
                      <span className="badge">#{idx + 1}</span>
                      <input
                        className="input"
                        style={{ width: 210 }}
                        value={renameDrafts[ch.chapter_key] ?? ch.chapter_label}
                        onChange={(e) =>
                          setRenameDrafts((prev) => ({ ...prev, [ch.chapter_key]: e.target.value }))
                        }
                        onBlur={() => {
                          const next = (renameDrafts[ch.chapter_key] ?? ch.chapter_label).trim();
                          if (next && next !== ch.chapter_label) {
                            void editImport({
                              operation: "rename_chapter",
                              chapter_key: ch.chapter_key,
                              label: next,
                            });
                          }
                        }}
                      />
                      <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                        {ch.pages.length} sayfa · kronoloji: {ch.chronological_order}
                      </span>
                      {ch.grouping_ambiguous && (
                        <span className="badge badge-warn">Belirsiz Grup</span>
                      )}
                      <div style={{ marginLeft: "auto", display: "flex", gap: 4 }}>
                        <button
                          type="button"
                          className="btn"
                          style={{ padding: "2px 6px", fontSize: 11 }}
                          onClick={() =>
                            void editImport({
                              operation: "remove_chapter",
                              chapter_key: ch.chapter_key,
                            })
                          }
                        >
                          Çıkar
                        </button>
                        <button
                          type="button"
                          className="btn"
                          style={{ padding: "2px 6px" }}
                          disabled={idx === 0}
                          onClick={() => void moveChapter(idx, -1)}
                        >
                          <ArrowUp size={12} />
                        </button>
                        <button
                          type="button"
                          className="btn"
                          style={{ padding: "2px 6px" }}
                          disabled={idx === plan.chapters.length - 1}
                          onClick={() => void moveChapter(idx, 1)}
                        >
                          <ArrowDown size={12} />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}

          {/* STEP 3: Page ordering & duplicate actions */}
          {step === 3 && plan && (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                <span style={{ fontSize: 12.5 }}>
                  Sıralama: <strong>{plan.order_policy}</strong> (yukarı/aşağı butonlarıyla manuel
                  düzenleyebilirsiniz)
                </span>
                <select
                  className="input"
                  style={{ marginLeft: "auto" }}
                  value={activeChapter?.chapter_key ?? ""}
                  onChange={(e) => setSelectedChapterKey(e.target.value)}
                >
                  {plan.chapters.map((c) => (
                    <option key={c.chapter_key} value={c.chapter_key}>
                      {c.chapter_label} ({c.pages.length} sayfa)
                    </option>
                  ))}
                </select>
              </div>

              {activeChapter && (
                <div className="panel" style={{ padding: 8, maxHeight: 330, overflowY: "auto" }}>
                  <table className="data-table" style={{ width: "100%", fontSize: 12 }}>
                    <thead>
                      <tr>
                        <th>Seç</th>
                        <th>Sıra</th>
                        <th>Dosya Adı</th>
                        <th>Boyut / Format</th>
                        <th>Durum / Kopya</th>
                        <th>Sırala</th>
                      </tr>
                    </thead>
                    <tbody>
                      {activeChapter.pages.slice(0, 120).map((pg, idx) => (
                        <tr key={pg.page_candidate_id}>
                          <td>
                            <input
                              type="checkbox"
                              checked={pg.included}
                              onChange={(e) =>
                                void editImport({
                                  operation: "set_page_included",
                                  page_candidate_id: pg.page_candidate_id,
                                  included: e.target.checked,
                                })
                              }
                            />
                          </td>
                          <td>#{pg.proposed_order}</td>
                          <td>{pg.display_file_name}</td>
                          <td>
                            {pg.width}×{pg.height} {pg.actual_format.toUpperCase()} ·{" "}
                            {formatBytes(pg.file_size_bytes)}
                          </td>
                          <td>
                            {pg.status !== "ready" ? (
                              <span className="badge badge-err">{pg.status}</span>
                            ) : pg.duplicate_of_candidate_id || pg.duplicate_of_page_id ? (
                              <select
                                className="input"
                                style={{ fontSize: 11, padding: "2px 4px" }}
                                value={pg.duplicate_action}
                                onChange={(e) =>
                                  void editImport({
                                    operation: "set_duplicate_action",
                                    page_candidate_id: pg.page_candidate_id,
                                    action: e.target.value as DuplicateResolution,
                                  })
                                }
                              >
                                <option value="keep_both">Kopya: İkisini de Koru</option>
                                <option value="skip_duplicate">Kopya: Atla</option>
                                <option value="reuse_existing_page">Mevcut Sayfayı Kullan</option>
                                <option value="replace_source">Kaynağı Değiştir</option>
                              </select>
                            ) : (
                              <span className="badge badge-ok">Hazır</span>
                            )}
                          </td>
                          <td>
                            <div style={{ display: "flex", gap: 4 }}>
                              <button
                                type="button"
                                className="btn"
                                style={{ padding: "2px 5px" }}
                                disabled={idx === 0}
                                onClick={() => void movePage(activeChapter.chapter_key, idx, -1)}
                              >
                                <ArrowUp size={11} />
                              </button>
                              <button
                                type="button"
                                className="btn"
                                style={{ padding: "2px 5px" }}
                                disabled={idx === activeChapter.pages.length - 1}
                                onClick={() => void movePage(activeChapter.chapter_key, idx, 1)}
                              >
                                <ArrowDown size={11} />
                              </button>
                            </div>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                  {activeChapter.pages.length > 120 && (
                    <div style={{ fontSize: 11.5, color: "var(--text-muted)", padding: 6 }}>
                      İlk 120 sayfa gösteriliyor (toplam {activeChapter.pages.length} sayfa).
                    </div>
                  )}
                </div>
              )}
            </div>
          )}

          {/* STEP 4: Processing settings */}
          {step === 4 && plan && (
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
              <label style={{ fontSize: 12 }}>
                Kaynak Dil
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.source_language}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      source_language: e.target.value as typeof config.source_language,
                    })
                  }
                >
                  <option value="auto">Otomatik Algıla</option>
                  <option value="japanese">Japonca</option>
                  <option value="korean">Korece</option>
                  <option value="chinese_simplified">Çince (Basitleştirilmiş)</option>
                  <option value="chinese_traditional">Çince (Geleneksel)</option>
                  <option value="english">İngilizce</option>
                </select>
              </label>
              <label style={{ fontSize: 12 }}>
                Kalite Profili
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.preset}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      preset: e.target.value as typeof config.preset,
                    })
                  }
                >
                  <option value="fast">Hızlı</option>
                  <option value="balanced">Dengeli (Önerilen)</option>
                  <option value="accurate">Yüksek Kalite</option>
                </select>
              </label>
              <label style={{ fontSize: 12 }}>
                Çeviri Modeli (Yerel GGUF)
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.translation_model_id ?? ""}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      translation_model_id: e.target.value || null,
                    })
                  }
                >
                  <option value="">Varsayılan Doğrulanmış Model</option>
                  {translationModels.map((m) => (
                    <option key={m.model_id} value={m.model_id}>
                      {m.display_name}
                    </option>
                  ))}
                </select>
              </label>
              <label style={{ fontSize: 12 }}>
                Hesaplama Cihazı
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.compute_device}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      compute_device: e.target.value as typeof config.compute_device,
                    })
                  }
                >
                  <option value="auto">Otomatik (GPU + Güvenli CPU)</option>
                  <option value="cpu">Yalnızca CPU</option>
                  <option value="cuda">Katı CUDA (GPU)</option>
                </select>
              </label>
              <label style={{ fontSize: 12 }}>
                Planlama Modu
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.processing_mode}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      processing_mode: e.target.value as BatchProcessingMode,
                    })
                  }
                >
                  <option value="auto">Otomatik (Hibrit Pencere)</option>
                  <option value="hybrid">Hibrit Sınırlı Pencere</option>
                  <option value="page_by_page">Sayfa Sayfa</option>
                </select>
              </label>
              <label style={{ fontSize: 12 }}>
                Hata Politikası
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.failure_policy}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      failure_policy: e.target.value as BatchFailurePolicy,
                    })
                  }
                >
                  <option value="continue_with_review">İnceleme ile Devam Et</option>
                  <option value="stop_current_chapter">Yalnızca Hatalı Bölümü Durdur</option>
                  <option value="stop_entire_batch">Tüm Toplu İşlemi Durdur</option>
                </select>
              </label>
              <label style={{ fontSize: 12 }}>
                Hafıza Anlık Görüntü Politikası
                <select
                  className="input"
                  style={{ width: "100%", marginTop: 4 }}
                  value={config.context.snapshot_policy}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      context: {
                        ...config.context,
                        snapshot_policy: e.target.value as MemorySnapshotPolicy,
                      },
                    })
                  }
                >
                  <option value="frozen_chapter_snapshot">Dondurulmuş Bölüm Anlık Görüntüsü</option>
                  <option value="safe_boundary_update">Güvenli Sınırda Güncelle</option>
                  <option value="explicit_reprocessing">Açık Yeniden İşleme</option>
                </select>
              </label>
              <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12, marginTop: 18 }}>
                <input
                  type="checkbox"
                  checked={config.context.use_series_memory}
                  onChange={(e) =>
                    setImportConfig({
                      ...config,
                      context: { ...config.context, use_series_memory: e.target.checked },
                    })
                  }
                />
                Seri hafızası ve onaylı terim sözlüğünü kullan
              </label>
            </div>
          )}

          {/* STEP 5: Pre-commit validation */}
          {step === 5 && plan && (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 8 }}>
                <div className="panel" style={{ padding: 10 }}>
                  <div style={{ fontSize: 11, color: "var(--text-muted)" }}>Bölüm Sayısı</div>
                  <div style={{ fontSize: 18, fontWeight: 700 }}>{plan.chapters.length}</div>
                </div>
                <div className="panel" style={{ padding: 10 }}>
                  <div style={{ fontSize: 11, color: "var(--text-muted)" }}>Hazır Sayfa</div>
                  <div style={{ fontSize: 18, fontWeight: 700 }}>{plan.ready_candidates}</div>
                </div>
                <div className="panel" style={{ padding: 10 }}>
                  <div style={{ fontSize: 11, color: "var(--text-muted)" }}>Kopya / Geçersiz</div>
                  <div style={{ fontSize: 18, fontWeight: 700 }}>
                    {plan.duplicate_count} / {plan.invalid_candidates}
                  </div>
                </div>
                <div className="panel" style={{ padding: 10 }}>
                  <div style={{ fontSize: 11, color: "var(--text-muted)" }}>Tahmini Depolama</div>
                  <div style={{ fontSize: 14, fontWeight: 700 }}>
                    {formatBytes(plan.estimated_required_bytes)}
                  </div>
                  <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                    Boş: {plan.available_disk_bytes != null ? formatBytes(plan.available_disk_bytes) : "Bilinmiyor"}
                  </div>
                </div>
              </div>

              {missingCoreModels.length > 0 && (
                <div className="panel" style={{ padding: 10, borderColor: "var(--warn)" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, color: "var(--warn)", fontSize: 12.5 }}>
                    <AlertTriangle size={14} />
                    Eksik çekirdek AI modelleri tespit edildi:{" "}
                    {missingCoreModels.map((m) => m.display_name).join(", ")}
                  </div>
                </div>
              )}

              {validation && (
                <div className="panel" style={{ padding: 10 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, marginBottom: 6 }}>
                    {validation.valid ? (
                      <CheckCircle2 size={15} color="var(--ok)" />
                    ) : (
                      <AlertTriangle size={15} color="var(--err)" />
                    )}
                    <strong style={{ fontSize: 12.5 }}>
                      {validation.valid
                        ? "Ön kontrol başarılı — kaynak parmak izleri ve disk alanı doğrulandı."
                        : "Ön kontrol engelleyici hatalar tespit etti."}
                    </strong>
                  </div>
                  {validation.blocking_errors.map((err, i) => (
                    <div key={i} style={{ fontSize: 12, color: "var(--err)" }}>
                      • {err}
                    </div>
                  ))}
                  {validation.warnings.map((w, i) => (
                    <div key={i} style={{ fontSize: 12, color: "var(--warn)" }}>
                      • {w}
                    </div>
                  ))}
                  {plan.unsupported_files.length > 0 && (
                    <div style={{ fontSize: 11.5, color: "var(--text-muted)", marginTop: 6 }}>
                      Desteklenmeyen / atlanan dosya sayısı: {plan.unsupported_files.length}
                    </div>
                  )}
                </div>
              )}
            </div>
          )}

          {/* STEP 6: Final commit */}
          {step === 6 && plan && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div className="panel" style={{ padding: 12 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 8 }}>
                  <ShieldCheck size={16} color="var(--accent)" />
                  <strong style={{ fontSize: 13 }}>Kalıcı SQLite Kuyruğuna Ekle</strong>
                </div>
                <label style={{ fontSize: 12, display: "block", marginBottom: 8 }}>
                  Toplu İşlem Adı
                  <input
                    className="input"
                    style={{ width: "100%", marginTop: 4 }}
                    value={batchName}
                    onChange={(e) => setImportBatchName(e.target.value)}
                    placeholder={plan.display_name}
                  />
                </label>
                <p style={{ margin: 0, fontSize: 12, color: "var(--text-secondary)" }}>
                  Onaylandığında görseller değiştirilemez iç çalışma alanına kopyalanır, bölüm/sayfa
                  kimlikleri SQLite kuyruğuna kalıcı olarak kaydedilir ve uygulama kapansa bile
                  kuyruk korunur.
                </p>
              </div>
            </div>
          )}
        </div>

        {/* Footer */}
        <div
          style={{
            display: "flex",
            justifyContent: "space-between",
            paddingTop: 10,
            borderTop: "1px solid var(--border)",
          }}
        >
          <button
            type="button"
            className="btn"
            onClick={() => (step === 1 ? void closeWizard(true) : setWizardStep(step - 1))}
          >
            {step === 1 ? "İptal" : "Geri"}
          </button>
          <div style={{ display: "flex", gap: 8 }}>
            {step === 1 ? (
              <button
                type="button"
                className="btn btn-primary"
                disabled={selectedPaths.length === 0 || scanning}
                onClick={() => void handleScan()}
              >
                {scanning ? "Taranıyor..." : "Kaynakları Tara ve Önizle"}
              </button>
            ) : step < 6 ? (
              <button
                type="button"
                className="btn btn-primary"
                disabled={!plan || (step === 5 && validation !== null && !validation.valid)}
                onClick={() => setWizardStep(step + 1)}
              >
                Devam Et
              </button>
            ) : (
              <button
                type="button"
                className="btn btn-primary"
                disabled={committing || !plan}
                onClick={() => void commitImport()}
              >
                {committing ? "Kuyruğa Ekleniyor..." : "Onayla ve Kuyruğa Ekle"}
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
