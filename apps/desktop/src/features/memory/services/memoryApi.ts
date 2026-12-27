import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AddAliasResult,
  AliasKind,
  ApprovalStatus,
  AssignJobToPageInput,
  BackupMetadata,
  CandidateKind,
  ChapterRecord,
  ChapterSummaryRecord,
  CharacterRecord,
  CharacterRelationship,
  ConflictResolution,
  ConsistencyIssue,
  ContextSnapshotRecord,
  CreateChapterInput,
  CreateCharacterInput,
  CreateGlossaryInput,
  CreateRelationshipInput,
  CreateSeriesInput,
  CreateStoryFactInput,
  DatabaseStatusReport,
  GlossaryCategory,
  GlossaryImportPolicy,
  GlossaryImportPreview,
  GlossaryImportReport,
  GlossaryRevisionRecord,
  IntegrityReport,
  MemoryCandidate,
  MemoryConflict,
  PageRecord,
  PersistentGlossaryEntry,
  RestoreReport,
  RetrieveContextInput,
  SaveChapterSummaryInput,
  SaveTmInput,
  SeriesDetail,
  SeriesListItem,
  SeriesMemoryExportOptions,
  SeriesMemoryImportStats,
  SeriesSettings,
  StoryFactRecord,
  TranslationMemoryEntry,
  UpdateChapterInput,
  UpdateCharacterInput,
  UpdateGlossaryInput,
  UpdateSeriesInput,
} from "../../../types/memory";

export const memoryApi = {
  // Series, Chapters & Pages
  createSeries: (input: CreateSeriesInput) => invoke<SeriesDetail>("create_series", { input }),
  updateSeries: (seriesId: string, input: UpdateSeriesInput) =>
    invoke<SeriesDetail>("update_series", { seriesId, input }),
  updateSeriesSettings: (settings: SeriesSettings) =>
    invoke<SeriesSettings>("update_series_settings", { settings }),
  listSeries: (includeArchived = false, query?: string) =>
    invoke<SeriesListItem[]>("list_series", { includeArchived, query }),
  getSeries: (seriesId: string) => invoke<SeriesDetail>("get_series", { seriesId }),
  archiveSeries: (seriesId: string) => invoke<SeriesDetail>("archive_series", { seriesId }),
  restoreSeries: (seriesId: string) => invoke<SeriesDetail>("restore_series", { seriesId }),

  createChapter: (input: CreateChapterInput) => invoke<ChapterRecord>("create_chapter", { input }),
  updateChapter: (chapterId: string, input: UpdateChapterInput) =>
    invoke<ChapterRecord>("update_chapter", { chapterId, input }),
  listChapters: (seriesId: string) => invoke<ChapterRecord[]>("list_chapters", { seriesId }),
  assignJobToPage: (input: AssignJobToPageInput) =>
    invoke<PageRecord>("assign_job_to_page", { input }),
  getChapterPages: (chapterId: string) => invoke<PageRecord[]>("get_chapter_pages", { chapterId }),

  // Characters
  listCharacters: (seriesId: string, query?: string) =>
    invoke<CharacterRecord[]>("list_characters", { seriesId, query }),
  createCharacter: (input: CreateCharacterInput) =>
    invoke<CharacterRecord>("create_character", { input }),
  updateCharacter: (characterId: string, input: UpdateCharacterInput) =>
    invoke<CharacterRecord>("update_character", { characterId, input }),
  addCharacterAlias: (params: {
    seriesId: string;
    characterId: string;
    aliasText: string;
    aliasKind: AliasKind;
    sourceLanguage?: string;
    caseSensitive?: boolean;
    notes?: string;
  }) => invoke<AddAliasResult>("add_character_alias", params),
  addCharacterRelationship: (input: CreateRelationshipInput) =>
    invoke<CharacterRelationship>("add_character_relationship", { input }),

  // Glossary
  listGlossaryEntries: (params: {
    seriesId?: string | null;
    includeGlobal?: boolean;
    query?: string;
    category?: GlossaryCategory;
    lockedOnly?: boolean;
  }) => invoke<PersistentGlossaryEntry[]>("list_glossary_entries", params),
  createGlossaryEntry: (input: CreateGlossaryInput) =>
    invoke<PersistentGlossaryEntry>("create_glossary_entry", { input }),
  updateGlossaryEntry: (entryId: string, input: UpdateGlossaryInput) =>
    invoke<PersistentGlossaryEntry>("update_glossary_entry", { entryId, input }),
  listGlossaryRevisions: (entryId: string) =>
    invoke<GlossaryRevisionRecord[]>("list_glossary_revisions", { entryId }),
  previewGlossaryImport: (seriesId: string | null, rawContent: string, isCsv: boolean) =>
    invoke<GlossaryImportPreview>("preview_glossary_import", { seriesId, rawContent, isCsv }),
  importGlossary: (
    seriesId: string | null,
    rawContent: string,
    isCsv: boolean,
    policy: GlossaryImportPolicy
  ) => invoke<GlossaryImportReport>("import_glossary", { seriesId, rawContent, isCsv, policy }),
  exportGlossary: (seriesId: string | null, destination: string, asCsv: boolean) =>
    invoke<number>("export_glossary", { seriesId, destination, asCsv }),

  // Translation Memory
  searchTranslationMemory: (
    seriesId: string,
    query?: string,
    sourceLanguage?: string,
    limit = 100
  ) =>
    invoke<TranslationMemoryEntry[]>("search_translation_memory", {
      seriesId,
      query,
      sourceLanguage,
      limit,
    }),
  saveApprovedTranslation: (input: SaveTmInput) =>
    invoke<TranslationMemoryEntry>("save_approved_translation", { input }),
  updateTranslationMemory: (
    tmId: string,
    newTranslation: string,
    approvalStatus?: ApprovalStatus
  ) => invoke<TranslationMemoryEntry>("update_translation_memory", { tmId, newTranslation, approvalStatus }),

  // Story Memory, Candidates, Conflicts, Snapshots & Consistency
  listChapterSummaries: (seriesId: string) =>
    invoke<ChapterSummaryRecord[]>("list_chapter_summaries", { seriesId }),
  saveChapterSummary: (input: SaveChapterSummaryInput) =>
    invoke<ChapterSummaryRecord>("save_chapter_summary", { input }),
  listStoryFacts: (seriesId: string) =>
    invoke<StoryFactRecord[]>("list_story_facts", { seriesId }),
  createStoryFact: (input: CreateStoryFactInput) =>
    invoke<StoryFactRecord>("create_story_fact", { input }),
  listMemoryCandidates: (seriesId: string, statusFilter?: string) =>
    invoke<MemoryCandidate[]>("list_memory_candidates", { seriesId, statusFilter }),
  proposeMemoryCandidate: (params: {
    seriesId: string;
    chapterId?: string | null;
    kind: CandidateKind;
    sourceTerm: string;
    suggestedValue: string;
    category: string;
    evidenceRegions: string[];
  }) => invoke<MemoryCandidate | null>("propose_memory_candidate", params),
  approveMemoryCandidate: (candidateId: string, editedValue?: string, lockEntry = false) =>
    invoke<MemoryCandidate>("approve_memory_candidate", { candidateId, editedValue, lockEntry }),
  rejectMemoryCandidate: (candidateId: string) =>
    invoke<MemoryCandidate>("reject_memory_candidate", { candidateId }),
  listMemoryConflicts: (seriesId: string, openOnly = false) =>
    invoke<MemoryConflict[]>("list_memory_conflicts", { seriesId, openOnly }),
  resolveMemoryConflict: (
    conflictId: string,
    resolution: ConflictResolution,
    customValue?: string,
    note?: string
  ) =>
    invoke<MemoryConflict>("resolve_memory_conflict", {
      conflictId,
      resolution,
      customValue,
      note,
    }),

  retrieveContextSnapshot: (input: RetrieveContextInput) =>
    invoke<ContextSnapshotRecord>("retrieve_context_snapshot", { input }),
  inspectContextSnapshot: (snapshotId: string) =>
    invoke<ContextSnapshotRecord>("inspect_context_snapshot", { snapshotId }),
  listContextSnapshots: (seriesId: string, limit = 30) =>
    invoke<ContextSnapshotRecord[]>("list_context_snapshots", { seriesId, limit }),
  validateSeriesConsistency: (params: {
    seriesId: string;
    chapterId?: string | null;
    chapterOrder?: number | null;
    regions: Array<[string, string, string]>;
    snapshotId?: string | null;
  }) => invoke<ConsistencyIssue[]>("validate_series_consistency", params),

  exportSeriesMemory: (
    seriesId: string,
    destination: string,
    options?: SeriesMemoryExportOptions
  ) => invoke<string>("export_series_memory", { seriesId, destination, options }),
  importSeriesMemory: (targetSeriesId: string, sourcePath: string) =>
    invoke<SeriesMemoryImportStats>("import_series_memory", { targetSeriesId, sourcePath }),

  // SQLite Database Status & Backup
  getDatabaseStatus: () => invoke<DatabaseStatusReport>("get_database_status"),
  verifyDatabaseIntegrity: () => invoke<IntegrityReport>("verify_database_integrity"),
  createDatabaseBackup: (label?: string) => invoke<BackupMetadata>("create_database_backup", { label }),
  listDatabaseBackups: () => invoke<BackupMetadata[]>("list_database_backups"),
  verifyDatabaseBackup: (backupPath: string) =>
    invoke<BackupMetadata>("verify_database_backup", { backupPath }),
  restoreDatabaseBackup: (backupPath: string) =>
    invoke<RestoreReport>("restore_database_backup", { backupPath }),

  // Native File Dialogs for Glossary & Series Memory Export/Import
  saveGlossaryDialog: (defaultName: string, asCsv: boolean) =>
    save({
      title: asCsv ? "Terim Sözlüğünü CSV Olarak Dışa Aktar" : "Terim Sözlüğünü JSON Olarak Dışa Aktar",
      defaultPath: defaultName,
      filters: asCsv
        ? [{ name: "CSV (UTF-8)", extensions: ["csv"] }]
        : [{ name: "JSON Sözlük", extensions: ["json"] }],
    }),
  saveSeriesMemoryDialog: (defaultName: string) =>
    save({
      title: "Seri Hafızasını Dışa Aktar",
      defaultPath: defaultName,
      filters: [{ name: "Seri Hafızası (JSON)", extensions: ["json"] }],
    }),
  openSeriesMemoryDialog: async (): Promise<string | null> => {
    const selected = await open({
      title: "Seri Hafızası JSON Dosyası Seç",
      multiple: false,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (!selected) return null;
    return Array.isArray(selected) ? selected[0] ?? null : selected;
  },
};
