import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SeriesPage } from "../features/memory/SeriesPage";
import { ContextInspectorModal } from "../features/memory/panels/ContextInspectorModal";
import { SuggestionsConflictsTab } from "../features/memory/panels/SuggestionsConflictsTab";
import { useMemoryStore } from "../features/memory/stores/useMemoryStore";
import type {
  ChapterRecord,
  ContextSnapshotRecord,
  MemoryCandidate,
  MemoryConflict,
  SeriesDetail,
} from "../types/memory";

const SAMPLE_SERIES: SeriesDetail = {
  series: {
    series_id: "ser-test-001",
    turkish_title: "Göksel İblisin Dönüşü",
    original_title: "천마귀환",
    alternative_titles: ["Return of the Heavenly Demon"],
    source_language: "korean",
    target_language: "turkish",
    genre: "Murim",
    translation_profile: "murim",
    description: "Test serisi açıklaması.",
    cover_image_path: null,
    status: "active",
    memory_revision: 4,
    created_unix_ms: 1700000000000,
    updated_unix_ms: 1700000001000,
  },
  settings: {
    series_id: "ser-test-001",
    default_translation_model: null,
    default_ocr_language: "korean",
    default_font_family: "Balsamiq Sans",
    default_style_preset: null,
    context_token_budget: 1536,
    include_glossary: true,
    include_characters: true,
    include_translation_memory: true,
    include_chapter_summaries: true,
    include_story_facts: true,
    allow_future_chapter_context: false,
    enforce_locked_terminology: true,
    series_notes: "Ustalara siz, rakiplere sen.",
    updated_unix_ms: 1700000001000,
  },
  stats: {
    chapter_count: 2,
    completed_chapter_count: 1,
    review_chapter_count: 0,
    page_count: 4,
    character_count: 2,
    approved_glossary_count: 3,
    locked_glossary_count: 2,
    translation_memory_count: 2,
    pending_candidate_count: 1,
    open_conflict_count: 1,
  },
};

const SAMPLE_CHAPTERS: ChapterRecord[] = [
  {
    chapter_id: "ch-1",
    series_id: "ser-test-001",
    chapter_label: "1",
    chapter_title: "Başlangıç",
    chronological_order: 1,
    source_language: "korean",
    translation_status: "completed",
    review_status: "approved",
    summary_status: "approved",
    page_count: 2,
    created_unix_ms: 1700000000000,
    updated_unix_ms: 1700000001000,
  },
  {
    chapter_id: "ch-2",
    series_id: "ser-test-001",
    chapter_label: "10.5",
    chapter_title: "Özel Ek",
    chronological_order: 2,
    source_language: "korean",
    translation_status: "pending",
    review_status: "pending",
    summary_status: "none",
    page_count: 2,
    created_unix_ms: 1700000002000,
    updated_unix_ms: 1700000003000,
  },
];

const SAMPLE_CANDIDATE: MemoryCandidate = {
  candidate_id: "cand-1",
  series_id: "ser-test-001",
  chapter_id: "ch-1",
  candidate_kind: "glossary",
  source_term: "혈교",
  suggested_value: "Kan Tarikatı",
  category: "sect",
  evidence_regions: ["reg-001"],
  model_id: "hy-mt3-7b-q4-k-m",
  confidence: 0.88,
  status: "pending_review",
  created_unix_ms: 1700000000000,
  updated_unix_ms: 1700000000000,
};

const SAMPLE_CONFLICT: MemoryConflict = {
  conflict_id: "conf-1",
  series_id: "ser-test-001",
  entity_kind: "glossary",
  existing_entity_id: "gl-1",
  conflicting_source: "천마신교",
  existing_value: "Göksel İblis Tarikatı",
  proposed_value: "Gök Şeytan Mezhebi",
  reason: "İçe aktarma çelişkisi (kilitli terim)",
  status: "open",
  resolution_note: null,
  created_unix_ms: 1700000000000,
  updated_unix_ms: 1700000000000,
};

const SAMPLE_SNAPSHOT: ContextSnapshotRecord = {
  snapshot_id: "snap-test-001",
  series_id: "ser-test-001",
  chapter_id: "ch-2",
  chapter_order: 2,
  page_id: null,
  glossary_revision: 3,
  character_memory_revision: 2,
  story_memory_revision: 1,
  translation_memory_revision: 2,
  retrieved_entries: [
    {
      entity_kind: "glossary",
      entity_id: "gl-1",
      revision: 3,
      label: "천마신교",
      value: "Göksel İblis Tarikatı",
      locked: true,
      reason: "locked_term_matched_in_source",
      estimated_tokens: 12,
    },
  ],
  context_payload_hash: "a1b2c3d4e5f6a1b2c3d4e5f6",
  dependency_fingerprint: "dep-fp-1234567890",
  prompt_version: "task014-v1",
  token_budget: 1536,
  estimated_tokens_used: 48,
  stale: false,
  stale_reason: null,
  created_unix_ms: 1700000004000,
};

describe("Task 014 Turkish Series Memory UI", () => {
  beforeEach(() => {
    useMemoryStore.setState({
      seriesList: [{ series: SAMPLE_SERIES.series, stats: SAMPLE_SERIES.stats }],
      selectedSeriesId: null,
      selectedSeries: null,
      activeTab: "overview",
      chapters: SAMPLE_CHAPTERS,
      characters: [],
      glossary: [],
      translationMemory: [],
      summaries: [],
      storyFacts: [],
      candidates: [SAMPLE_CANDIDATE],
      conflicts: [SAMPLE_CONFLICT],
      snapshots: [SAMPLE_SNAPSHOT],
      dbStatus: {
        db_path: "C:/LocalAppData/RuhManga AI Studio/database/studio.sqlite3",
        backups_dir: "C:/LocalAppData/RuhManga AI Studio/database/backups",
        sqlite_version: "3.51.0",
        schema_version: 4,
        latest_supported_schema_version: 4,
        journal_mode: "wal",
        wal_fallback_used: false,
        foreign_keys_enabled: true,
        fts5_available: true,
        encrypted_at_rest: false,
        db_file_size_bytes: 163840,
        wal_file_size_bytes: 0,
        series_count: 1,
        chapter_count: 2,
        character_count: 2,
        glossary_count: 3,
        translation_memory_count: 2,
        snapshot_count: 1,
        backup_count: 1,
        applied_migrations: [],
      },
      backups: [],
      refreshSeriesList: vi.fn().mockResolvedValue(undefined),
      refreshDatabaseStatus: vi.fn().mockResolvedValue(undefined),
    });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("renders Turkish Series Library and database status panel", () => {
    render(<SeriesPage />);
    expect(screen.getByText("Seri Kütüphanesi ve Kalıcı Hafıza")).toBeInTheDocument();
    expect(screen.getByText("Göksel İblisin Dönüşü")).toBeInTheDocument();
    expect(screen.getByText(/Kalıcı SQLite Hafıza Veritabanı/)).toBeInTheDocument();
    expect(screen.getByText(/v3\.51\.0 · Şema v4/)).toBeInTheDocument();
  });

  it("renders all 8 tabs in Series Detail and switches cleanly", () => {
    useMemoryStore.setState({
      selectedSeriesId: SAMPLE_SERIES.series.series_id,
      selectedSeries: SAMPLE_SERIES,
      activeTab: "overview",
    });

    render(<SeriesPage />);
    const tabs = [
      "Genel Bakış",
      "Bölümler",
      "Karakterler",
      "Terim Sözlüğü",
      "Çeviri Hafızası",
      "Hikâye Hafızası",
      "AI Önerileri",
      "Ayarlar",
    ];
    for (const label of tabs) {
      expect(screen.getByRole("tab", { name: new RegExp(label) })).toBeInTheDocument();
    }

    fireEvent.click(screen.getByRole("tab", { name: /Bölümler/ }));
    expect(screen.getByText("10.5")).toBeInTheDocument();
    expect(screen.getByText("#2")).toBeInTheDocument();
  });

  it("supports explicit human approval and conflict resolution actions", () => {
    const approveSpy = vi.fn().mockResolvedValue(undefined);
    const rejectSpy = vi.fn().mockResolvedValue(undefined);
    const resolveSpy = vi.fn().mockResolvedValue(undefined);
    useMemoryStore.setState({
      approveCandidate: approveSpy,
      rejectCandidate: rejectSpy,
      resolveConflict: resolveSpy,
    });

    render(
      <SuggestionsConflictsTab
        candidates={[SAMPLE_CANDIDATE]}
        conflicts={[SAMPLE_CONFLICT]}
      />
    );

    expect(screen.getByText("혈교")).toBeInTheDocument();
    expect(screen.getByText("천마신교")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Onayla ve Kilitle/ }));
    expect(approveSpy).toHaveBeenCalledWith("cand-1", "Kan Tarikatı", true);

    fireEvent.click(screen.getByRole("button", { name: "Mevcutu Koru" }));
    expect(resolveSpy).toHaveBeenCalledWith("conf-1", "keep_existing");
  });

  it("displays immutable context snapshot entries and token usage in Context Inspector", () => {
    const onClose = vi.fn();
    render(
      <ContextInspectorModal
        seriesId={SAMPLE_SERIES.series.series_id}
        chapters={SAMPLE_CHAPTERS}
        snapshots={[SAMPLE_SNAPSHOT]}
        initialSnapshot={SAMPLE_SNAPSHOT}
        onClose={onClose}
      />
    );

    expect(screen.getByText(/Bağlam Denetleyici/)).toBeInTheDocument();
    expect(screen.getByText("Göksel İblis Tarikatı")).toBeInTheDocument();
    expect(screen.getByText(/Sözlük rev 3/)).toBeInTheDocument();
    expect(screen.getByText(/locked_term_matched_in_source/)).toBeInTheDocument();
  });
});
