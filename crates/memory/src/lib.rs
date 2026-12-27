//! Persistent Series Memory, Character Database, Intelligent Glossary,
//! Translation Memory, Spoiler-Aware Context Retrieval, and Consistency Validation
//! for RuhManga AI Studio (`ruhmanga-memory`).
//!
//! Zero ONNX Runtime or `llama.cpp` runtime dependency: memory retrieval and search
//! operate 100% offline against bundled SQLite.

pub mod characters;
pub mod error;
pub mod glossary;
pub mod normalize;
pub mod retrieval;
pub mod series;
pub mod service;
pub mod story;
pub mod translation_memory;
pub mod types;

pub use error::{MemoryError, MemoryResult};
pub use normalize::{
    conservative_fuzzy_similarity, contains_cjk_or_hangul, escape_csv_cell, next_entity_id,
    normalize_search_key, parse_csv_rows, text_matches_term,
};
pub use service::MemoryService;
pub use types::{
    AliasKind, ApprovalStatus, AssignJobToPageInput, CandidateKind, ChapterRecord,
    ChapterSummaryRecord, CharacterAlias, CharacterRecord, CharacterRelationship,
    ConflictResolution, ConsistencyIssue, ConsistencyReason, ContextSnapshotRecord,
    CreateChapterInput, CreateCharacterInput, CreateGlossaryInput, CreateRelationshipInput,
    CreateSeriesInput, CreateStoryFactInput, GlossaryCategory, GlossaryImportPolicy,
    GlossaryImportPreview, GlossaryImportReport, GlossaryRevisionRecord, GlossaryScope,
    MemoryCandidate, MemoryConflict, PageRecord, PersistentGlossaryEntry,
    RETRIEVAL_ALGORITHM_VERSION, RelationshipType, RetrieveContextInput, RetrievedEntryInfo,
    SERIES_EXPORT_SCHEMA_VERSION, SaveChapterSummaryInput, SaveTmInput, SeriesDetail,
    SeriesListItem, SeriesMemoryExportBundle, SeriesMemoryExportOptions, SeriesRecord,
    SeriesSettings, SeriesStats, SeriesStatus, StoryFactRecord, TmMatchKind, TmMatchResult,
    TranslationMemoryContextBundle, TranslationMemoryEntry, UpdateChapterInput,
    UpdateCharacterInput, UpdateGlossaryInput, UpdateSeriesInput, parse_translation_language,
    parse_translation_profile,
};
