//! Unified `MemoryService` facade shared by Desktop Tauri backend, CLI, Editor, and Pipeline.

use std::path::Path;
use std::sync::Arc;

use ruhmanga_storage::{
    BackupMetadata, DatabaseStatusReport, IntegrityReport, RestoreReport, StorageConfig,
    StorageDatabase, list_backups, verify_backup_file,
};

use crate::characters;
use crate::error::MemoryResult;
use crate::glossary;
use crate::retrieval;
use crate::series;
use crate::story;
use crate::translation_memory;
use crate::types::{
    AliasKind, ApprovalStatus, AssignJobToPageInput, CandidateKind, ChapterRecord,
    ChapterSummaryRecord, CharacterAlias, CharacterRecord, CharacterRelationship,
    ConflictResolution, ConsistencyIssue, ConsistencyReason, ContextSnapshotRecord,
    CreateChapterInput, CreateCharacterInput, CreateGlossaryInput, CreateRelationshipInput,
    CreateSeriesInput, CreateStoryFactInput, GlossaryCategory, GlossaryImportPolicy,
    GlossaryImportPreview, GlossaryImportReport, GlossaryRevisionRecord, MemoryCandidate,
    MemoryConflict, PageRecord, PersistentGlossaryEntry, RetrieveContextInput,
    SaveChapterSummaryInput, SaveTmInput, SeriesDetail, SeriesListItem, SeriesMemoryExportBundle,
    SeriesMemoryExportOptions, SeriesSettings, SeriesStatus, StoryFactRecord,
    TranslationMemoryContextBundle, TranslationMemoryEntry, UpdateChapterInput,
    UpdateCharacterInput, UpdateGlossaryInput, UpdateSeriesInput,
};

/// Central thread-safe persistent memory service wrapping `Arc<StorageDatabase>`.
#[derive(Debug, Clone)]
pub struct MemoryService {
    db: Arc<StorageDatabase>,
}

impl MemoryService {
    #[must_use]
    pub fn new(db: Arc<StorageDatabase>) -> Self {
        Self { db }
    }

    pub fn open_default(app_version: &str) -> MemoryResult<Self> {
        let db = StorageDatabase::open(StorageConfig::discover_default(app_version))?;
        Ok(Self::new(Arc::new(db)))
    }

    pub fn open_under_root(root: &Path, app_version: &str) -> MemoryResult<Self> {
        let db = StorageDatabase::open(StorageConfig::under_root(root, app_version))?;
        Ok(Self::new(Arc::new(db)))
    }

    /// Opens an existing SQLite database file directly (used by frozen batch memory snapshots
    /// so a running batch reads an immutable point-in-time copy of series memory).
    pub fn open_database_file(db_path: &Path, app_version: &str) -> MemoryResult<Self> {
        let backups_dir = db_path
            .parent()
            .map(|parent| parent.join("backups"))
            .unwrap_or_else(|| Path::new("backups").to_path_buf());
        let db = StorageDatabase::open(StorageConfig {
            db_path: db_path.to_path_buf(),
            backups_dir,
            busy_timeout_ms: ruhmanga_storage::DEFAULT_BUSY_TIMEOUT_MS,
            prefer_wal: true,
            backup_retention: 2,
            app_version: app_version.to_owned(),
        })?;
        Ok(Self::new(Arc::new(db)))
    }

    #[must_use]
    pub fn database(&self) -> &Arc<StorageDatabase> {
        &self.db
    }

    // ---- Database & Backups ----

    pub fn database_status(&self) -> MemoryResult<DatabaseStatusReport> {
        Ok(self.db.status()?)
    }

    pub fn verify_database(&self, jobs_dir: Option<&Path>) -> MemoryResult<IntegrityReport> {
        Ok(self.db.verify_integrity(jobs_dir)?)
    }

    pub fn create_backup(&self, label: &str) -> MemoryResult<BackupMetadata> {
        Ok(self.db.create_backup(label)?)
    }

    pub fn create_backup_at(&self, destination: &Path) -> MemoryResult<BackupMetadata> {
        Ok(self.db.create_backup_at(destination)?)
    }

    pub fn list_backups(&self) -> MemoryResult<Vec<BackupMetadata>> {
        Ok(list_backups(self.db.backups_dir())?)
    }

    pub fn verify_backup(&self, backup_path: &Path) -> MemoryResult<BackupMetadata> {
        Ok(verify_backup_file(backup_path)?)
    }

    pub fn restore_backup(
        &self,
        backup_path: &Path,
        jobs_dir: Option<&Path>,
    ) -> MemoryResult<RestoreReport> {
        Ok(self.db.restore_backup(backup_path, jobs_dir)?)
    }

    // ---- Series, Chapters & Pages ----

    pub fn create_series(&self, input: CreateSeriesInput) -> MemoryResult<SeriesDetail> {
        series::create_series(&self.db, input)
    }

    pub fn update_series(
        &self,
        series_id: &str,
        input: UpdateSeriesInput,
    ) -> MemoryResult<SeriesDetail> {
        series::update_series(&self.db, series_id, input)
    }

    pub fn update_series_settings(&self, settings: SeriesSettings) -> MemoryResult<SeriesSettings> {
        series::update_series_settings(&self.db, settings)
    }

    pub fn archive_series(&self, series_id: &str) -> MemoryResult<SeriesDetail> {
        series::set_series_status(&self.db, series_id, SeriesStatus::Archived)
    }

    pub fn restore_series(&self, series_id: &str) -> MemoryResult<SeriesDetail> {
        series::set_series_status(&self.db, series_id, SeriesStatus::Active)
    }

    pub fn list_series(
        &self,
        include_archived: bool,
        query: Option<&str>,
    ) -> MemoryResult<Vec<SeriesListItem>> {
        series::list_series(&self.db, include_archived, query)
    }

    pub fn get_series(&self, series_id: &str) -> MemoryResult<SeriesDetail> {
        series::get_series_detail(&self.db, series_id)
    }

    pub fn create_chapter(&self, input: CreateChapterInput) -> MemoryResult<ChapterRecord> {
        series::create_chapter(&self.db, input)
    }

    pub fn update_chapter(
        &self,
        chapter_id: &str,
        input: UpdateChapterInput,
    ) -> MemoryResult<ChapterRecord> {
        series::update_chapter(&self.db, chapter_id, input)
    }

    pub fn list_chapters(&self, series_id: &str) -> MemoryResult<Vec<ChapterRecord>> {
        series::list_chapters(&self.db, series_id)
    }

    pub fn assign_job_to_page(&self, input: AssignJobToPageInput) -> MemoryResult<PageRecord> {
        series::assign_job_to_page(&self.db, input)
    }

    pub fn list_chapter_pages(&self, chapter_id: &str) -> MemoryResult<Vec<PageRecord>> {
        series::list_chapter_pages(&self.db, chapter_id)
    }

    pub fn find_job_series_link(
        &self,
        job_id: &str,
    ) -> MemoryResult<Option<(String, String, String)>> {
        series::find_job_series_link(&self.db, job_id)
    }

    // ---- Characters ----

    pub fn create_character(&self, input: CreateCharacterInput) -> MemoryResult<CharacterRecord> {
        characters::create_character(&self.db, input)
    }

    pub fn update_character(
        &self,
        character_id: &str,
        input: UpdateCharacterInput,
    ) -> MemoryResult<CharacterRecord> {
        characters::update_character(&self.db, character_id, input)
    }

    pub fn list_characters(
        &self,
        series_id: &str,
        query: Option<&str>,
    ) -> MemoryResult<Vec<CharacterRecord>> {
        characters::list_characters(&self.db, series_id, query)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_character_alias(
        &self,
        series_id: &str,
        character_id: &str,
        alias_text: &str,
        alias_kind: AliasKind,
        source_language: Option<&str>,
        case_sensitive: bool,
        notes: &str,
    ) -> MemoryResult<(CharacterAlias, Vec<String>)> {
        characters::add_character_alias(
            &self.db,
            series_id,
            character_id,
            alias_text,
            alias_kind,
            source_language,
            case_sensitive,
            notes,
        )
    }

    pub fn add_character_relationship(
        &self,
        input: CreateRelationshipInput,
    ) -> MemoryResult<CharacterRelationship> {
        characters::add_character_relationship(&self.db, input)
    }

    // ---- Glossary ----

    pub fn create_glossary_entry(
        &self,
        input: CreateGlossaryInput,
    ) -> MemoryResult<PersistentGlossaryEntry> {
        glossary::create_glossary_entry(&self.db, input)
    }

    pub fn update_glossary_entry(
        &self,
        entry_id: &str,
        input: UpdateGlossaryInput,
    ) -> MemoryResult<PersistentGlossaryEntry> {
        glossary::update_glossary_entry(&self.db, entry_id, input)
    }

    pub fn list_glossary_entries(
        &self,
        series_id: Option<&str>,
        include_global: bool,
        query: Option<&str>,
        category: Option<GlossaryCategory>,
        locked_only: bool,
    ) -> MemoryResult<Vec<PersistentGlossaryEntry>> {
        glossary::list_glossary_entries(
            &self.db,
            series_id,
            include_global,
            query,
            category,
            locked_only,
        )
    }

    pub fn list_glossary_revisions(
        &self,
        entry_id: &str,
    ) -> MemoryResult<Vec<GlossaryRevisionRecord>> {
        glossary::list_glossary_revisions(&self.db, entry_id)
    }

    pub fn preview_glossary_import(
        &self,
        series_id: Option<&str>,
        raw: &str,
        is_csv: bool,
    ) -> MemoryResult<GlossaryImportPreview> {
        glossary::preview_glossary_import(&self.db, series_id, raw, is_csv)
    }

    pub fn import_glossary(
        &self,
        series_id: Option<&str>,
        raw: &str,
        is_csv: bool,
        policy: GlossaryImportPolicy,
    ) -> MemoryResult<GlossaryImportReport> {
        glossary::import_glossary(&self.db, series_id, raw, is_csv, policy)
    }

    pub fn export_glossary_string(
        &self,
        series_id: Option<&str>,
        as_csv: bool,
    ) -> MemoryResult<String> {
        glossary::export_glossary_string(&self.db, series_id, as_csv)
    }

    pub fn export_glossary_to_file(
        &self,
        series_id: Option<&str>,
        destination: &Path,
        as_csv: bool,
    ) -> MemoryResult<usize> {
        glossary::export_glossary_to_file(&self.db, series_id, destination, as_csv)
    }

    // ---- Translation Memory ----

    pub fn save_approved_translation(
        &self,
        input: SaveTmInput,
    ) -> MemoryResult<TranslationMemoryEntry> {
        translation_memory::save_approved_translation(&self.db, input)
    }

    pub fn update_translation_memory(
        &self,
        tm_id: &str,
        new_translation: &str,
        approval_status: Option<ApprovalStatus>,
    ) -> MemoryResult<TranslationMemoryEntry> {
        translation_memory::update_translation_memory(
            &self.db,
            tm_id,
            new_translation,
            approval_status,
        )
    }

    pub fn search_translation_memory(
        &self,
        series_id: &str,
        query: Option<&str>,
        source_language: Option<&str>,
        limit: usize,
    ) -> MemoryResult<Vec<TranslationMemoryEntry>> {
        translation_memory::search_translation_memory(
            &self.db,
            series_id,
            query,
            source_language,
            limit,
        )
    }

    // ---- Story Memory, Candidates & Conflicts ----

    pub fn save_chapter_summary(
        &self,
        input: SaveChapterSummaryInput,
    ) -> MemoryResult<ChapterSummaryRecord> {
        story::save_chapter_summary(&self.db, input)
    }

    pub fn get_chapter_summary(
        &self,
        chapter_id: &str,
    ) -> MemoryResult<Option<ChapterSummaryRecord>> {
        story::get_chapter_summary(&self.db, chapter_id)
    }

    pub fn list_chapter_summaries(
        &self,
        series_id: &str,
    ) -> MemoryResult<Vec<ChapterSummaryRecord>> {
        story::list_chapter_summaries(&self.db, series_id)
    }

    pub fn create_story_fact(&self, input: CreateStoryFactInput) -> MemoryResult<StoryFactRecord> {
        story::create_story_fact(&self.db, input)
    }

    pub fn list_story_facts(&self, series_id: &str) -> MemoryResult<Vec<StoryFactRecord>> {
        story::list_story_facts(&self.db, series_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn propose_memory_candidate(
        &self,
        series_id: &str,
        chapter_id: Option<&str>,
        kind: CandidateKind,
        source_term: &str,
        suggested_value: &str,
        category: &str,
        evidence_regions: &[String],
        model_id: Option<&str>,
        confidence: Option<f64>,
    ) -> MemoryResult<Option<MemoryCandidate>> {
        story::propose_memory_candidate(
            &self.db,
            series_id,
            chapter_id,
            kind,
            source_term,
            suggested_value,
            category,
            evidence_regions,
            model_id,
            confidence,
        )
    }

    pub fn extract_terminology_candidates(
        &self,
        series_id: &str,
        chapter_id: Option<&str>,
        pairs: &[(String, String, String)],
    ) -> MemoryResult<Vec<MemoryCandidate>> {
        story::extract_terminology_candidates_heuristic(&self.db, series_id, chapter_id, pairs)
    }

    pub fn list_memory_candidates(
        &self,
        series_id: &str,
        status_filter: Option<&str>,
    ) -> MemoryResult<Vec<MemoryCandidate>> {
        story::list_memory_candidates(&self.db, series_id, status_filter)
    }

    pub fn approve_memory_candidate(
        &self,
        candidate_id: &str,
        edited_value: Option<&str>,
        lock_entry: bool,
    ) -> MemoryResult<MemoryCandidate> {
        story::approve_memory_candidate(&self.db, candidate_id, edited_value, lock_entry)
    }

    pub fn reject_memory_candidate(&self, candidate_id: &str) -> MemoryResult<MemoryCandidate> {
        story::reject_memory_candidate(&self.db, candidate_id)
    }

    pub fn list_memory_conflicts(
        &self,
        series_id: &str,
        open_only: bool,
    ) -> MemoryResult<Vec<MemoryConflict>> {
        story::list_memory_conflicts(&self.db, series_id, open_only)
    }

    pub fn resolve_memory_conflict(
        &self,
        conflict_id: &str,
        resolution: ConflictResolution,
        custom_value: Option<&str>,
        note: Option<&str>,
    ) -> MemoryResult<MemoryConflict> {
        story::resolve_memory_conflict(&self.db, conflict_id, resolution, custom_value, note)
    }

    // ---- Context Retrieval, Snapshots, Consistency & Series Export/Import ----

    pub fn retrieve_context_and_snapshot(
        &self,
        input: &RetrieveContextInput,
    ) -> MemoryResult<TranslationMemoryContextBundle> {
        retrieval::retrieve_context_and_create_snapshot(&self.db, input)
    }

    pub fn get_context_snapshot(&self, snapshot_id: &str) -> MemoryResult<ContextSnapshotRecord> {
        retrieval::get_context_snapshot(&self.db, snapshot_id)
    }

    pub fn list_context_snapshots(
        &self,
        series_id: &str,
        limit: usize,
    ) -> MemoryResult<Vec<ContextSnapshotRecord>> {
        retrieval::list_context_snapshots(&self.db, series_id, limit)
    }

    pub fn validate_consistency(
        &self,
        series_id: &str,
        chapter_id: Option<&str>,
        chapter_order: Option<i64>,
        regions: &[(String, String, String)],
        snapshot_id: Option<&str>,
    ) -> MemoryResult<Vec<ConsistencyIssue>> {
        retrieval::validate_translation_consistency(
            &self.db,
            series_id,
            chapter_id,
            chapter_order,
            regions,
            snapshot_id,
        )
    }

    pub fn save_consistency_exception(
        &self,
        series_id: &str,
        chapter_id: Option<&str>,
        region_id: &str,
        reason: ConsistencyReason,
        note: &str,
    ) -> MemoryResult<()> {
        retrieval::save_consistency_exception(
            &self.db, series_id, chapter_id, region_id, reason, note,
        )
    }

    pub fn export_series_memory(
        &self,
        series_id: &str,
        opts: &SeriesMemoryExportOptions,
    ) -> MemoryResult<SeriesMemoryExportBundle> {
        story::export_series_memory(&self.db, series_id, opts)
    }

    pub fn import_series_memory(
        &self,
        target_series_id: &str,
        bundle: &SeriesMemoryExportBundle,
    ) -> MemoryResult<(usize, usize, usize, usize)> {
        story::import_series_memory(&self.db, target_series_id, bundle)
    }
}
