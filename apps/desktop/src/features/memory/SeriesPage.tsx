import { useEffect, useState } from "react";
import {
  Archive,
  ArrowLeft,
  BookMarked,
  BookOpen,
  Download,
  Eye,
  FileText,
  Layers,
  PenTool,
  Plus,
  RotateCcw,
  Save,
  Settings as SettingsIcon,
  Sparkles,
  Upload,
  Users,
} from "lucide-react";
import { normalizeError } from "../../services/tauriApi";
import { useDesktopStore } from "../../stores/useDesktopStore";
import type { SeriesSettings, SeriesTabId } from "../../types/memory";
import { formatDateTime } from "../../utils/format";
import { useBatchStore } from "../batch/stores/useBatchStore";
import { useEditorStore } from "../editor/stores/useEditorStore";
import { CharactersTab } from "./panels/CharactersTab";
import { ContextInspectorModal } from "./panels/ContextInspectorModal";
import { DatabaseBackupPanel } from "./panels/DatabaseBackupPanel";
import { GlossaryTab } from "./panels/GlossaryTab";
import { StoryMemoryTab } from "./panels/StoryMemoryTab";
import { SuggestionsConflictsTab } from "./panels/SuggestionsConflictsTab";
import { TranslationMemoryTab } from "./panels/TranslationMemoryTab";
import { memoryApi } from "./services/memoryApi";
import { useMemoryStore } from "./stores/useMemoryStore";

const TABS: Array<{ id: SeriesTabId; label: string; icon: typeof BookMarked }> = [
  { id: "overview", label: "Genel Bakış", icon: BookMarked },
  { id: "chapters", label: "Bölümler", icon: Layers },
  { id: "characters", label: "Karakterler", icon: Users },
  { id: "glossary", label: "Terim Sözlüğü", icon: FileText },
  { id: "tm", label: "Çeviri Hafızası", icon: BookOpen },
  { id: "story", label: "Hikâye Hafızası", icon: BookOpen },
  { id: "suggestions", label: "AI Önerileri", icon: Sparkles },
  { id: "settings", label: "Ayarlar", icon: SettingsIcon },
];

export function SeriesPage() {
  const seriesList = useMemoryStore((s) => s.seriesList);
  const includeArchived = useMemoryStore((s) => s.includeArchived);
  const seriesQuery = useMemoryStore((s) => s.seriesQuery);
  const selectedSeries = useMemoryStore((s) => s.selectedSeries);
  const activeTab = useMemoryStore((s) => s.activeTab);
  const chapters = useMemoryStore((s) => s.chapters);
  const chapterPages = useMemoryStore((s) => s.chapterPages);
  const characters = useMemoryStore((s) => s.characters);
  const glossary = useMemoryStore((s) => s.glossary);
  const translationMemory = useMemoryStore((s) => s.translationMemory);
  const summaries = useMemoryStore((s) => s.summaries);
  const storyFacts = useMemoryStore((s) => s.storyFacts);
  const candidates = useMemoryStore((s) => s.candidates);
  const conflicts = useMemoryStore((s) => s.conflicts);
  const snapshots = useMemoryStore((s) => s.snapshots);

  const setActiveTab = useMemoryStore((s) => s.setActiveTab);
  const setIncludeArchived = useMemoryStore((s) => s.setIncludeArchived);
  const setSeriesQuery = useMemoryStore((s) => s.setSeriesQuery);
  const closeSeriesDetail = useMemoryStore((s) => s.closeSeriesDetail);
  const refreshSeriesList = useMemoryStore((s) => s.refreshSeriesList);
  const openSeries = useMemoryStore((s) => s.openSeries);
  const refreshActiveSeriesData = useMemoryStore((s) => s.refreshActiveSeriesData);
  const createSeries = useMemoryStore((s) => s.createSeries);
  const saveSeriesSettings = useMemoryStore((s) => s.saveSeriesSettings);
  const archiveSeries = useMemoryStore((s) => s.archiveSeries);
  const restoreSeries = useMemoryStore((s) => s.restoreSeries);
  const createChapter = useMemoryStore((s) => s.createChapter);
  const loadChapterPages = useMemoryStore((s) => s.loadChapterPages);

  const [showNewForm, setShowNewForm] = useState(false);
  const [newTrTitle, setNewTrTitle] = useState("");
  const [newOrigTitle, setNewOrigTitle] = useState("");
  const [newLang, setNewLang] = useState("korean");
  const [newProfile, setNewProfile] = useState("murim");
  const [newGenre, setNewGenre] = useState("");
  const [newDesc, setNewDesc] = useState("");

  const [newChLabel, setNewChLabel] = useState("");
  const [newChTitle, setNewChTitle] = useState("");
  const [newChOrder, setNewChOrder] = useState("");

  const [settingsDraft, setSettingsDraft] = useState<SeriesSettings | null>(null);
  const [showInspector, setShowInspector] = useState(false);

  useEffect(() => {
    void refreshSeriesList();
  }, [refreshSeriesList]);

  useEffect(() => {
    if (selectedSeries) {
      setSettingsDraft(selectedSeries.settings);
    }
  }, [selectedSeries]);

  const handleCreateSeries = async () => {
    if (!newTrTitle.trim()) return;
    const created = await createSeries({
      turkish_title: newTrTitle.trim(),
      original_title: newOrigTitle.trim(),
      source_language: newLang,
      translation_profile: newProfile,
      genre: newGenre.trim(),
      description: newDesc.trim(),
    });
    if (created) {
      setShowNewForm(false);
      setNewTrTitle("");
      setNewOrigTitle("");
      setNewGenre("");
      setNewDesc("");
    }
  };

  const handleAddChapter = async () => {
    if (!selectedSeries || !newChLabel.trim()) return;
    await createChapter({
      series_id: selectedSeries.series.series_id,
      chapter_label: newChLabel.trim(),
      chapter_title: newChTitle.trim(),
      chronological_order: newChOrder.trim() ? Number(newChOrder) : null,
    });
    setNewChLabel("");
    setNewChTitle("");
    setNewChOrder("");
  };

  const handleExportSeriesMemory = async () => {
    if (!selectedSeries) return;
    try {
      const safeName = selectedSeries.series.turkish_title.replace(/[^a-zA-Z0-9_-]+/g, "_") || "seri";
      const dest = await memoryApi.saveSeriesMemoryDialog(`${safeName}_hafiza.json`);
      if (!dest) return;
      await memoryApi.exportSeriesMemory(selectedSeries.series.series_id, dest);
      useDesktopStore.getState().pushToast("ok", "Seri Hafızası Dışa Aktarıldı", dest);
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Dışa aktarma hatası", normalizeError(err).message);
    }
  };

  const handleImportSeriesMemory = async () => {
    if (!selectedSeries) return;
    try {
      const src = await memoryApi.openSeriesMemoryDialog();
      if (!src) return;
      const stats = await memoryApi.importSeriesMemory(selectedSeries.series.series_id, src);
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          "Seri Hafızası İçe Aktarıldı",
          `${stats.characters_imported} karakter, ${stats.glossary_imported} terim, ${stats.translation_memory_imported} TM, ${stats.story_facts_imported} gerçek.`
        );
      await refreshActiveSeriesData();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "İçe aktarma hatası", normalizeError(err).message);
    }
  };

  // --- Series Library View ---
  if (!selectedSeries) {
    return (
      <div className="page-scroll">
        <div className="page-header">
          <div>
            <h1 className="page-title">Seri Kütüphanesi ve Kalıcı Hafıza</h1>
            <p className="page-desc">
              Her manga / manhwa serisi kendi yalıtılmış karakter veritabanı, kilitli terim sözlüğü,
              onaylı çeviri hafızası ve spoiler korumalı bölüm bağlamına sahiptir.
            </p>
          </div>
          <div className="header-actions">
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setShowNewForm((v) => !v)}
            >
              <Plus size={14} /> Yeni Seri Oluştur
            </button>
          </div>
        </div>

        {showNewForm && (
          <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <strong style={{ fontSize: 13.5 }}>Yeni Seri Kaydı</strong>
            <div className="grid-2" style={{ gap: 8 }}>
              <div className="field">
                <label htmlFor="new-series-tr">Türkçe Seri Adı *</label>
                <input
                  id="new-series-tr"
                  className="input"
                  value={newTrTitle}
                  onChange={(e) => setNewTrTitle(e.target.value)}
                  placeholder="Örn: Göksel İblisin Dönüşü"
                />
              </div>
              <div className="field">
                <label htmlFor="new-series-orig">Orijinal Seri Adı</label>
                <input
                  id="new-series-orig"
                  className="input"
                  value={newOrigTitle}
                  onChange={(e) => setNewOrigTitle(e.target.value)}
                  placeholder="Örn: 천마귀환"
                />
              </div>
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 8 }}>
              <div className="field">
                <label>Kaynak Dil</label>
                <select className="select" value={newLang} onChange={(e) => setNewLang(e.target.value)}>
                  <option value="korean">Korece (Manhwa)</option>
                  <option value="japanese">Japonca (Manga)</option>
                  <option value="chinese_simplified">Basitleştirilmiş Çince</option>
                  <option value="chinese_traditional">Geleneksel Çince</option>
                  <option value="english">İngilizce</option>
                  <option value="auto">Otomatik</option>
                </select>
              </div>
              <div className="field">
                <label>Çeviri Profili</label>
                <select
                  className="select"
                  value={newProfile}
                  onChange={(e) => setNewProfile(e.target.value)}
                >
                  <option value="general">Genel Doğal Türkçe</option>
                  <option value="murim">Murim / Dövüş Sanatları</option>
                  <option value="fantasy">Fantastik / Aksiyon</option>
                  <option value="system">Sistem / Avcı</option>
                  <option value="modern">Modern / Günlük</option>
                  <option value="romance">Romantik / Dram</option>
                </select>
              </div>
              <div className="field">
                <label>Tür / Etiket</label>
                <input
                  className="input"
                  value={newGenre}
                  onChange={(e) => setNewGenre(e.target.value)}
                  placeholder="Murim, Aksiyon"
                />
              </div>
            </div>
            <div className="field">
              <label>Kısa Açıklama</label>
              <textarea
                className="textarea"
                rows={2}
                value={newDesc}
                onChange={(e) => setNewDesc(e.target.value)}
                placeholder="Serinin evreni ve genel çeviri tonu..."
              />
            </div>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <button type="button" className="btn" onClick={() => setShowNewForm(false)}>
                Vazgeç
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={!newTrTitle.trim()}
                onClick={() => void handleCreateSeries()}
              >
                <Save size={14} /> Seriyi Kaydet
              </button>
            </div>
          </div>
        )}

        <div className="card" style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
          <input
            className="input"
            style={{ maxWidth: 320 }}
            value={seriesQuery}
            onChange={(e) => setSeriesQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void refreshSeriesList();
            }}
            placeholder="Seri adı ara (Türkçe veya orijinal)..."
          />
          <button type="button" className="btn btn-sm" onClick={() => void refreshSeriesList()}>
            Ara
          </button>
          <label style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 6, marginLeft: "auto" }}>
            <input
              type="checkbox"
              checked={includeArchived}
              onChange={(e) => setIncludeArchived(e.target.checked)}
            />
            Arşivlenmiş serileri göster
          </label>
        </div>

        {seriesList.length === 0 ? (
          <div className="card" style={{ color: "var(--text-secondary)", fontSize: 13 }}>
            Henüz kayıtlı seri yok. Tekil sayfa çevirileri seri olmadan çalışmaya devam eder; bölüm
            bazlı tutarlılık için <strong>Yeni Seri Oluştur</strong> ile kalıcı hafıza başlatabilirsiniz.
          </div>
        ) : (
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(330px, 1fr))", gap: 12 }}>
            {seriesList.map(({ series, stats }) => (
              <div
                key={series.series_id}
                className="card"
                style={{ display: "flex", flexDirection: "column", gap: 8 }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", gap: 8 }}>
                  <div>
                    <div style={{ fontWeight: 700, fontSize: 15 }}>{series.turkish_title}</div>
                    {series.original_title && (
                      <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                        {series.original_title}
                      </div>
                    )}
                  </div>
                  <span
                    className={`badge ${series.status === "archived" ? "badge-warn" : "badge-ok"}`}
                  >
                    {series.status === "archived" ? "Arşivli" : series.source_language}
                  </span>
                </div>

                {series.description && (
                  <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                    {series.description.slice(0, 140)}
                  </div>
                )}

                <div
                  style={{
                    display: "grid",
                    gridTemplateColumns: "repeat(3, 1fr)",
                    gap: 6,
                    fontSize: 11.5,
                    color: "var(--text-secondary)",
                  }}
                >
                  <span>Bölüm: <strong>{stats.chapter_count}</strong></span>
                  <span>Karakter: <strong>{stats.character_count}</strong></span>
                  <span>Terim: <strong>{stats.approved_glossary_count}</strong> ({stats.locked_glossary_count} kilitli)</span>
                  <span>TM: <strong>{stats.translation_memory_count}</strong></span>
                  <span>Öneri: <strong>{stats.pending_candidate_count}</strong></span>
                  <span>Çelişki: <strong style={{ color: stats.open_conflict_count > 0 ? "var(--warn)" : undefined }}>{stats.open_conflict_count}</strong></span>
                </div>

                <div style={{ display: "flex", gap: 6, marginTop: "auto", paddingTop: 4 }}>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    style={{ flex: 1 }}
                    onClick={() => void openSeries(series.series_id, "overview")}
                  >
                    Seri Hafızasını Aç
                  </button>
                  {series.status === "archived" && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void restoreSeries(series.series_id)}
                    >
                      <RotateCcw size={12} /> Geri Al
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}

        <DatabaseBackupPanel />
      </div>
    );
  }

  // --- Series Detail View (8 Tabs) ---
  const { series, stats } = selectedSeries;
  const openConflictCount = conflicts.filter((c) => c.status === "open").length;
  const pendingCount = candidates.filter((c) => c.status === "pending_review").length;

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <button
            type="button"
            className="btn btn-sm"
            style={{ marginBottom: 6 }}
            onClick={closeSeriesDetail}
          >
            <ArrowLeft size={12} /> Seri Kütüphanesine Dön
          </button>
          <h1 className="page-title">{series.turkish_title}</h1>
          <p className="page-desc">
            {series.original_title || "Orijinal ad girilmemiş"} · Dil: {series.source_language} ·
            Profil: {series.translation_profile} · Hafıza rev {series.memory_revision}
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn btn-sm" onClick={() => setShowInspector(true)}>
            <Eye size={13} /> Bağlam Denetleyici ({snapshots.length})
          </button>
          <button type="button" className="btn btn-sm" onClick={() => void handleExportSeriesMemory()}>
            <Download size={13} /> Dışa Aktar
          </button>
          <button type="button" className="btn btn-sm" onClick={() => void handleImportSeriesMemory()}>
            <Upload size={13} /> İçe Aktar
          </button>
        </div>
      </div>

      {/* 8-Tab Navigation Bar */}
      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }} role="tablist" aria-label="Seri Sekmeleri">
        {TABS.map(({ id, label, icon: Icon }) => {
          const badge =
            id === "suggestions" && pendingCount + openConflictCount > 0
              ? pendingCount + openConflictCount
              : null;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={activeTab === id}
              className={`btn btn-sm ${activeTab === id ? "btn-primary" : ""}`}
              onClick={() => setActiveTab(id)}
            >
              <Icon size={13} /> {label}
              {badge != null && (
                <span className="badge badge-warn" style={{ marginLeft: 4 }}>
                  {badge}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {/* Tab 1: Overview */}
      {activeTab === "overview" && (
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(160px, 1fr))", gap: 10 }}>
            <div className="stat-card">
              <span className="stat-label">Bölümler / Sayfalar</span>
              <strong>
                {stats.chapter_count} bölüm · {stats.page_count} sayfa
              </strong>
            </div>
            <div className="stat-card">
              <span className="stat-label">Karakterler</span>
              <strong>{stats.character_count} onaylı</strong>
            </div>
            <div className="stat-card">
              <span className="stat-label">Terim Sözlüğü</span>
              <strong>
                {stats.approved_glossary_count} ({stats.locked_glossary_count} kilitli)
              </strong>
            </div>
            <div className="stat-card">
              <span className="stat-label">Çeviri Hafızası (TM)</span>
              <strong>{stats.translation_memory_count} kayıt</strong>
            </div>
            <div className="stat-card">
              <span className="stat-label">Bekleyen Öneri / Çelişki</span>
              <strong>
                {pendingCount} öneri · {openConflictCount} çelişki
              </strong>
            </div>
          </div>

          <div className="grid-2">
            <div className="card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <strong style={{ fontSize: 13 }}>Seri Özeti ve İzolasyon Politikası</strong>
              <p style={{ fontSize: 12.5, color: "var(--text-secondary)", margin: 0 }}>
                {series.description || "Seri açıklaması eklenmemiş."}
              </p>
              <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 4 }}>
                • Seri Kimliği: <code className="mono">{series.series_id}</code>
                <br />• Spoiler Koruması:{" "}
                <strong>
                  {selectedSeries.settings.allow_future_chapter_context
                    ? "Gelecek bölümlere izin veriliyor"
                    : "Etkin (yalnızca mevcut ve önceki bölümler)"}
                </strong>
                <br />• Bağlam Token Bütçesi: <strong>{selectedSeries.settings.context_token_budget}</strong>
                <br />• Kilitli Terim Denetimi:{" "}
                <strong>{selectedSeries.settings.enforce_locked_terminology ? "Etkin" : "Pasif"}</strong>
              </div>
            </div>

            <div className="card" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <strong style={{ fontSize: 13 }}>Son Bağlam Anlık Görüntüleri ({snapshots.length})</strong>
              {snapshots.length === 0 ? (
                <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                  Henüz bağlam anlık görüntüsü oluşturulmadı. Çeviri başlattığınızda veya Bağlam
                  Denetleyicisini kullandığınızda değişmez anlık görüntüler kaydedilir.
                </div>
              ) : (
                snapshots.slice(0, 4).map((sn) => (
                  <div
                    key={sn.snapshot_id}
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      fontSize: 12,
                      padding: "4px 0",
                      borderBottom: "1px solid var(--border)",
                    }}
                  >
                    <span className="mono">{sn.snapshot_id.slice(0, 14)}</span>
                    <span>
                      {sn.retrieved_entries.length} kayıt · {sn.estimated_tokens_used}/{sn.token_budget} tok
                    </span>
                    {sn.stale ? (
                      <span className="badge badge-warn">Eski</span>
                    ) : (
                      <span className="badge badge-ok">Güncel</span>
                    )}
                  </div>
                ))
              )}
            </div>
          </div>
        </div>
      )}

      {/* Tab 2: Chapters */}
      {activeTab === "chapters" && (
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="card" style={{ display: "flex", gap: 8, alignItems: "flex-end", flexWrap: "wrap" }}>
            <div className="field" style={{ width: 150 }}>
              <label>Bölüm Etiketi *</label>
              <input
                className="input"
                value={newChLabel}
                onChange={(e) => setNewChLabel(e.target.value)}
                placeholder="Örn: 10.5 veya Ek 1"
              />
            </div>
            <div className="field" style={{ flex: 1, minWidth: 200 }}>
              <label>Bölüm Başlığı</label>
              <input
                className="input"
                value={newChTitle}
                onChange={(e) => setNewChTitle(e.target.value)}
                placeholder="İsteğe bağlı bölüm adı"
              />
            </div>
            <div className="field" style={{ width: 150 }}>
              <label>Kronolojik Sıra (Tam Sayı)</label>
              <input
                className="input"
                type="number"
                value={newChOrder}
                onChange={(e) => setNewChOrder(e.target.value)}
                placeholder="Otomatik"
              />
            </div>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!newChLabel.trim()}
              onClick={() => void handleAddChapter()}
            >
              <Plus size={14} /> Bölüm Ekle
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => {
                useBatchStore.getState().openWizard(series.series_id);
                useDesktopStore.getState().setScreen("batch");
              }}
            >
              <Layers size={14} /> Toplu Bölüm İçe Aktar
            </button>
          </div>

          <div className="card">
            <strong style={{ fontSize: 13 }}>Bölümler ({chapters.length}) — Açık Kronolojik Sıraya Göre</strong>
            <div style={{ overflowX: "auto", marginTop: 8 }}>
              <table className="table">
                <thead>
                  <tr>
                    <th>Sıra</th>
                    <th>Etiket</th>
                    <th>Başlık</th>
                    <th>Sayfalar</th>
                    <th>Çeviri Durumu</th>
                    <th>Güncelleme</th>
                    <th style={{ textAlign: "right" }}>İşlem</th>
                  </tr>
                </thead>
                <tbody>
                  {chapters.map((ch) => {
                    const firstLinkedJobId = chapterPages[ch.chapter_id]?.[0]?.linked_job_id;
                    return (
                      <tr key={ch.chapter_id}>
                        <td className="mono">#{ch.chronological_order}</td>
                        <td style={{ fontWeight: 600 }}>{ch.chapter_label}</td>
                        <td>{ch.chapter_title || "—"}</td>
                        <td>{ch.page_count}</td>
                        <td>
                          <span className="badge">{ch.translation_status}</span>
                        </td>
                        <td style={{ fontSize: 11.5 }}>{formatDateTime(ch.updated_unix_ms)}</td>
                        <td style={{ textAlign: "right" }}>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => void loadChapterPages(ch.chapter_id)}
                          >
                            Sayfaları Göster
                          </button>
                          {firstLinkedJobId && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              style={{ marginLeft: 4 }}
                              onClick={() =>
                                void useEditorStore.getState().openJobInEditor(firstLinkedJobId)
                              }
                            >
                              <PenTool size={12} /> Editörde Aç
                            </button>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                  {chapters.length === 0 && (
                    <tr>
                      <td colSpan={7} style={{ color: "var(--text-muted)" }}>
                        Henüz bölüm eklenmedi. `Prologue`, `10.5`, `10.10`, `Extra 1` gibi etiketler
                        açık tamsayı `chronological_order` ile çakışmasız sıralanır.
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
          </div>
        </div>
      )}

      {/* Tab 3: Characters */}
      {activeTab === "characters" && (
        <CharactersTab seriesId={series.series_id} characters={characters} />
      )}

      {/* Tab 4: Glossary */}
      {activeTab === "glossary" && (
        <GlossaryTab seriesId={series.series_id} entries={glossary} />
      )}

      {/* Tab 5: Translation Memory */}
      {activeTab === "tm" && (
        <TranslationMemoryTab
          seriesId={series.series_id}
          chapters={chapters}
          entries={translationMemory}
        />
      )}

      {/* Tab 6: Story Memory */}
      {activeTab === "story" && (
        <StoryMemoryTab
          seriesId={series.series_id}
          chapters={chapters}
          summaries={summaries}
          facts={storyFacts}
        />
      )}

      {/* Tab 7: AI Suggestions & Conflicts */}
      {activeTab === "suggestions" && (
        <SuggestionsConflictsTab candidates={candidates} conflicts={conflicts} />
      )}

      {/* Tab 8: Series Settings */}
      {activeTab === "settings" && settingsDraft && (
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <strong style={{ fontSize: 13.5 }}>Seri Hafıza ve Bağlam Ayarları</strong>
            <div style={{ display: "flex", gap: 6 }}>
              <button
                type="button"
                className="btn btn-sm btn-danger"
                onClick={() => void archiveSeries(series.series_id)}
              >
                <Archive size={12} /> Seriyi Arşivle
              </button>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={() => void saveSeriesSettings(settingsDraft)}
              >
                <Save size={12} /> Ayarları Kaydet
              </button>
            </div>
          </div>

          <div className="grid-2" style={{ gap: 10 }}>
            <div className="field">
              <label>Bağlam Token Bütçesi (256 – 8192)</label>
              <input
                type="number"
                className="input"
                min={256}
                max={8192}
                value={settingsDraft.context_token_budget}
                onChange={(e) =>
                  setSettingsDraft({
                    ...settingsDraft,
                    context_token_budget: Number(e.target.value),
                  })
                }
              />
            </div>
            <div className="field">
              <label>Varsayılan Yazı Tipi (İsteğe Bağlı)</label>
              <input
                className="input"
                value={settingsDraft.default_font_family ?? ""}
                onChange={(e) =>
                  setSettingsDraft({
                    ...settingsDraft,
                    default_font_family: e.target.value.trim() || null,
                  })
                }
                placeholder="Genel ayarı kullanmak için boş bırakın"
              />
            </div>
          </div>

          <div className="field">
            <label>Seri Notları / Çeviri Rehberi</label>
            <textarea
              className="textarea"
              rows={3}
              value={settingsDraft.series_notes}
              onChange={(e) => setSettingsDraft({ ...settingsDraft, series_notes: e.target.value })}
              placeholder="Özel hitap kuralları, kültürel notlar, ton tercihleri..."
            />
          </div>

          <div className="grid-2" style={{ gap: 8 }}>
            {(
              [
                ["include_glossary", "Terim sözlüğünü bağlama dahil et"],
                ["include_characters", "Karakter hafızasını bağlama dahil et"],
                ["include_translation_memory", "Onaylı çeviri hafızasını dahil et"],
                ["include_chapter_summaries", "Bölüm özetlerini dahil et"],
                ["include_story_facts", "Hikâye gerçeklerini dahil et"],
                ["enforce_locked_terminology", "Kilitli terim tutarlılığını zorunlu kıl"],
                [
                  "allow_future_chapter_context",
                  "Gelecek bölüm bağlamına izin ver (Varsayılan KAPALI — Spoiler riski)",
                ],
              ] as Array<[keyof SeriesSettings, string]>
            ).map(([key, label]) => (
              <label key={key} style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 6 }}>
                <input
                  type="checkbox"
                  checked={Boolean(settingsDraft[key])}
                  onChange={(e) =>
                    setSettingsDraft({ ...settingsDraft, [key]: e.target.checked })
                  }
                />
                {label}
              </label>
            ))}
          </div>
        </div>
      )}

      {showInspector && (
        <ContextInspectorModal
          seriesId={series.series_id}
          chapters={chapters}
          snapshots={snapshots}
          onClose={() => setShowInspector(false)}
          onSnapshotCreated={() => void refreshActiveSeriesData()}
        />
      )}
    </div>
  );
}
