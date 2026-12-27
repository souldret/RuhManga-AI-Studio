import { create } from "zustand";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type {
  BackupMetadata,
  ChapterRecord,
  ChapterSummaryRecord,
  CharacterRecord,
  ContextSnapshotRecord,
  CreateChapterInput,
  CreateCharacterInput,
  CreateGlossaryInput,
  CreateRelationshipInput,
  CreateSeriesInput,
  CreateStoryFactInput,
  DatabaseStatusReport,
  IntegrityReport,
  MemoryCandidate,
  MemoryConflict,
  PageRecord,
  PersistentGlossaryEntry,
  SaveChapterSummaryInput,
  SaveTmInput,
  SeriesDetail,
  SeriesListItem,
  SeriesSettings,
  SeriesTabId,
  StoryFactRecord,
  TranslationMemoryEntry,
  UpdateSeriesInput,
} from "../../../types/memory";
import { memoryApi } from "../services/memoryApi";

interface MemoryStoreState {
  seriesList: SeriesListItem[];
  includeArchived: boolean;
  seriesQuery: string;
  loading: boolean;

  selectedSeriesId: string | null;
  selectedSeries: SeriesDetail | null;
  activeTab: SeriesTabId;

  chapters: ChapterRecord[];
  selectedChapterId: string | null;
  chapterPages: Record<string, PageRecord[]>;

  characters: CharacterRecord[];
  glossary: PersistentGlossaryEntry[];
  translationMemory: TranslationMemoryEntry[];
  summaries: ChapterSummaryRecord[];
  storyFacts: StoryFactRecord[];
  candidates: MemoryCandidate[];
  conflicts: MemoryConflict[];
  snapshots: ContextSnapshotRecord[];

  dbStatus: DatabaseStatusReport | null;
  backups: BackupMetadata[];
  lastIntegrity: IntegrityReport | null;

  // Actions
  setActiveTab: (tab: SeriesTabId) => void;
  setIncludeArchived: (v: boolean) => void;
  setSeriesQuery: (q: string) => void;
  closeSeriesDetail: () => void;

  refreshSeriesList: () => Promise<void>;
  openSeries: (seriesId: string, tab?: SeriesTabId) => Promise<void>;
  refreshActiveSeriesData: () => Promise<void>;
  refreshDatabaseStatus: () => Promise<void>;

  createSeries: (input: CreateSeriesInput) => Promise<SeriesDetail | null>;
  updateSeries: (seriesId: string, input: UpdateSeriesInput) => Promise<void>;
  saveSeriesSettings: (settings: SeriesSettings) => Promise<void>;
  archiveSeries: (seriesId: string) => Promise<void>;
  restoreSeries: (seriesId: string) => Promise<void>;

  createChapter: (input: CreateChapterInput) => Promise<ChapterRecord | null>;
  loadChapterPages: (chapterId: string) => Promise<void>;

  createCharacter: (input: CreateCharacterInput) => Promise<void>;
  toggleCharacterLock: (c: CharacterRecord) => Promise<void>;
  addRelationship: (input: CreateRelationshipInput) => Promise<void>;

  createGlossary: (input: CreateGlossaryInput) => Promise<void>;
  toggleGlossaryLock: (entry: PersistentGlossaryEntry) => Promise<void>;

  saveTm: (input: SaveTmInput) => Promise<void>;
  saveSummary: (input: SaveChapterSummaryInput) => Promise<void>;
  createFact: (input: CreateStoryFactInput) => Promise<void>;

  approveCandidate: (candidateId: string, editedValue?: string, lockEntry?: boolean) => Promise<void>;
  rejectCandidate: (candidateId: string) => Promise<void>;
  resolveConflict: (
    conflictId: string,
    resolution: "keep_existing" | "accept_proposed" | "custom_value",
    customValue?: string,
    note?: string
  ) => Promise<void>;

  createBackup: (label?: string) => Promise<void>;
  verifyIntegrity: () => Promise<void>;
  restoreBackup: (backupPath: string) => Promise<void>;
}

function toast(kind: "ok" | "warn" | "err" | "info", title: string, detail?: string) {
  useDesktopStore.getState().pushToast(kind, title, detail);
}

export const useMemoryStore = create<MemoryStoreState>((set, get) => ({
  seriesList: [],
  includeArchived: false,
  seriesQuery: "",
  loading: false,

  selectedSeriesId: null,
  selectedSeries: null,
  activeTab: "overview",

  chapters: [],
  selectedChapterId: null,
  chapterPages: {},

  characters: [],
  glossary: [],
  translationMemory: [],
  summaries: [],
  storyFacts: [],
  candidates: [],
  conflicts: [],
  snapshots: [],

  dbStatus: null,
  backups: [],
  lastIntegrity: null,

  setActiveTab: (activeTab) => set({ activeTab }),
  setIncludeArchived: (includeArchived) => {
    set({ includeArchived });
    void get().refreshSeriesList();
  },
  setSeriesQuery: (seriesQuery) => set({ seriesQuery }),
  closeSeriesDetail: () => set({ selectedSeriesId: null, selectedSeries: null }),

  refreshSeriesList: async () => {
    set({ loading: true });
    try {
      const { includeArchived, seriesQuery } = get();
      const seriesList = await memoryApi.listSeries(
        includeArchived,
        seriesQuery.trim() || undefined
      );
      set({ seriesList, loading: false });
    } catch (err) {
      set({ loading: false });
      toast("err", "Seri listesi alınamadı", normalizeError(err).message);
    }
  },

  openSeries: async (seriesId, tab) => {
    set({
      selectedSeriesId: seriesId,
      activeTab: tab ?? get().activeTab,
      loading: true,
    });
    await get().refreshActiveSeriesData();
  },

  refreshActiveSeriesData: async () => {
    const sid = get().selectedSeriesId;
    if (!sid) return;
    set({ loading: true });
    try {
      const [
        selectedSeries,
        chapters,
        characters,
        glossary,
        translationMemory,
        summaries,
        storyFacts,
        candidates,
        conflicts,
        snapshots,
      ] = await Promise.all([
        memoryApi.getSeries(sid),
        memoryApi.listChapters(sid),
        memoryApi.listCharacters(sid),
        memoryApi.listGlossaryEntries({ seriesId: sid, includeGlobal: true }),
        memoryApi.searchTranslationMemory(sid, undefined, undefined, 200),
        memoryApi.listChapterSummaries(sid),
        memoryApi.listStoryFacts(sid),
        memoryApi.listMemoryCandidates(sid),
        memoryApi.listMemoryConflicts(sid, false),
        memoryApi.listContextSnapshots(sid, 30),
      ]);
      set({
        selectedSeries,
        chapters,
        characters,
        glossary,
        translationMemory,
        summaries,
        storyFacts,
        candidates,
        conflicts,
        snapshots,
        loading: false,
      });
    } catch (err) {
      set({ loading: false });
      toast("err", "Seri hafızası yüklenemedi", normalizeError(err).message);
    }
  },

  refreshDatabaseStatus: async () => {
    try {
      const [dbStatus, backups] = await Promise.all([
        memoryApi.getDatabaseStatus(),
        memoryApi.listDatabaseBackups(),
      ]);
      set({ dbStatus, backups });
    } catch (err) {
      toast("err", "Veritabanı durumu alınamadı", normalizeError(err).message);
    }
  },

  createSeries: async (input) => {
    try {
      const detail = await memoryApi.createSeries(input);
      toast("ok", "Seri Oluşturuldu", detail.series.turkish_title);
      await get().refreshSeriesList();
      await get().openSeries(detail.series.series_id, "overview");
      return detail;
    } catch (err) {
      toast("err", "Seri oluşturulamadı", normalizeError(err).message);
      return null;
    }
  },

  updateSeries: async (seriesId, input) => {
    try {
      const updated = await memoryApi.updateSeries(seriesId, input);
      set({ selectedSeries: updated });
      toast("ok", "Seri Bilgileri Güncellendi");
      await get().refreshSeriesList();
    } catch (err) {
      toast("err", "Seri güncellenemedi", normalizeError(err).message);
    }
  },

  saveSeriesSettings: async (settings) => {
    try {
      const saved = await memoryApi.updateSeriesSettings(settings);
      set((s) => ({
        selectedSeries: s.selectedSeries ? { ...s.selectedSeries, settings: saved } : null,
      }));
      toast("ok", "Seri Hafıza Ayarları Kaydedildi");
    } catch (err) {
      toast("err", "Seri ayarları kaydedilemedi", normalizeError(err).message);
    }
  },

  archiveSeries: async (seriesId) => {
    try {
      await memoryApi.archiveSeries(seriesId);
      toast("info", "Seri Arşivlendi");
      set({ selectedSeriesId: null, selectedSeries: null });
      await get().refreshSeriesList();
    } catch (err) {
      toast("err", "Arşivleme hatası", normalizeError(err).message);
    }
  },

  restoreSeries: async (seriesId) => {
    try {
      await memoryApi.restoreSeries(seriesId);
      toast("ok", "Seri Arşivden Çıkarıldı");
      await get().refreshSeriesList();
    } catch (err) {
      toast("err", "Geri alma hatası", normalizeError(err).message);
    }
  },

  createChapter: async (input) => {
    try {
      const ch = await memoryApi.createChapter(input);
      toast("ok", "Bölüm Eklendi", `${ch.chapter_label} (sıra #${ch.chronological_order})`);
      await get().refreshActiveSeriesData();
      return ch;
    } catch (err) {
      toast("err", "Bölüm eklenemedi", normalizeError(err).message);
      return null;
    }
  },

  loadChapterPages: async (chapterId) => {
    try {
      const pages = await memoryApi.getChapterPages(chapterId);
      set((s) => ({
        selectedChapterId: chapterId,
        chapterPages: { ...s.chapterPages, [chapterId]: pages },
      }));
    } catch (err) {
      toast("err", "Bölüm sayfaları alınamadı", normalizeError(err).message);
    }
  },

  createCharacter: async (input) => {
    try {
      await memoryApi.createCharacter(input);
      toast("ok", "Karakter Kaydedildi", `${input.original_name} → ${input.approved_turkish_name}`);
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Karakter kaydedilemedi", normalizeError(err).message);
    }
  },

  toggleCharacterLock: async (c) => {
    try {
      await memoryApi.updateCharacter(c.character_id, {
        locked: !c.locked,
        allow_locked_override: true,
      });
      toast("ok", !c.locked ? "Karakter Kilitlendi" : "Karakter Kilidi Açıldı", c.approved_turkish_name);
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Kilit güncellenemedi", normalizeError(err).message);
    }
  },

  addRelationship: async (input) => {
    try {
      await memoryApi.addCharacterRelationship(input);
      toast("ok", "Karakter İlişkisi Eklendi");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "İlişki eklenemedi", normalizeError(err).message);
    }
  },

  createGlossary: async (input) => {
    try {
      await memoryApi.createGlossaryEntry(input);
      toast("ok", "Terim Kaydedildi", `${input.source_term} → ${input.approved_turkish_term}`);
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Terim kaydedilemedi", normalizeError(err).message);
    }
  },

  toggleGlossaryLock: async (entry) => {
    try {
      await memoryApi.updateGlossaryEntry(entry.entry_id, {
        locked: !entry.locked,
        allow_locked_override: true,
        reason: entry.locked ? "Kullanıcı kilidi açtı" : "Kullanıcı terimi kilitledi",
      });
      toast("ok", !entry.locked ? "Terim Kilitlendi" : "Terim Kilidi Açıldı", entry.source_term);
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Terim kilidi güncellenemedi", normalizeError(err).message);
    }
  },

  saveTm: async (input) => {
    try {
      await memoryApi.saveApprovedTranslation(input);
      toast("ok", "Çeviri Hafızasına Kaydedildi");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Çeviri hafızası kaydedilemedi", normalizeError(err).message);
    }
  },

  saveSummary: async (input) => {
    try {
      await memoryApi.saveChapterSummary(input);
      toast("ok", "Bölüm Özeti Kaydedildi");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Bölüm özeti kaydedilemedi", normalizeError(err).message);
    }
  },

  createFact: async (input) => {
    try {
      await memoryApi.createStoryFact(input);
      toast("ok", "Hikâye Gerçeği Eklendi");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Hikâye gerçeği eklenemedi", normalizeError(err).message);
    }
  },

  approveCandidate: async (candidateId, editedValue, lockEntry = false) => {
    try {
      await memoryApi.approveMemoryCandidate(candidateId, editedValue, lockEntry);
      toast("ok", "AI Önerisi Onaylandı ve Hafızaya Eklendi");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Öneri onaylanamadı", normalizeError(err).message);
    }
  },

  rejectCandidate: async (candidateId) => {
    try {
      await memoryApi.rejectMemoryCandidate(candidateId);
      toast("info", "AI Önerisi Reddedildi");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Öneri reddedilemedi", normalizeError(err).message);
    }
  },

  resolveConflict: async (conflictId, resolution, customValue, note) => {
    try {
      await memoryApi.resolveMemoryConflict(conflictId, resolution, customValue, note);
      toast("ok", "Hafıza Çelişkisi Çözüldü");
      await get().refreshActiveSeriesData();
    } catch (err) {
      toast("err", "Çelişki çözülemedi", normalizeError(err).message);
    }
  },

  createBackup: async (label) => {
    try {
      const meta = await memoryApi.createDatabaseBackup(label);
      toast("ok", "Çevrimiçi Yedek Oluşturuldu", `${meta.backup_id} (SHA-256 doğrulandı)`);
      await get().refreshDatabaseStatus();
    } catch (err) {
      toast("err", "Yedek oluşturulamadı", normalizeError(err).message);
    }
  },

  verifyIntegrity: async () => {
    try {
      const rep = await memoryApi.verifyDatabaseIntegrity();
      set({ lastIntegrity: rep });
      toast(
        rep.ok ? "ok" : "warn",
        rep.ok ? "Veritabanı Bütünlüğü Doğrulandı" : "Veritabanı Uyarısı",
        rep.ok ? "PRAGMA integrity_check, FK ve FTS5 sorunsuz." : rep.integrity_messages.join("; ")
      );
    } catch (err) {
      toast("err", "Bütünlük doğrulaması başarısız", normalizeError(err).message);
    }
  },

  restoreBackup: async (backupPath) => {
    try {
      const rep = await memoryApi.restoreDatabaseBackup(backupPath);
      toast(
        "ok",
        "Veritabanı Geri Yüklendi",
        `Önce güvenlik yedeği alındı (${rep.pre_restore_backup.backup_id}).`
      );
      await get().refreshDatabaseStatus();
      await get().refreshSeriesList();
      if (get().selectedSeriesId) {
        await get().refreshActiveSeriesData();
      }
    } catch (err) {
      toast("err", "Yedek geri yüklenemedi", normalizeError(err).message);
    }
  },
}));
