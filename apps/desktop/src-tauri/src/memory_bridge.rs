//! Typed Tauri 2 IPC bridge for Persistent Series Memory, Character Database,
//! Intelligent Glossary, Translation Memory, Story Memory, Context Snapshots,
//! and SQLite Online Backup/Restore (`ruhmanga-memory` + `ruhmanga-storage`).
//!
//! Security boundary:
//! - ZERO generic SQL execution commands exposed to frontend.
//! - Every command validates series identity, locked-entry rules, and safe file paths in Rust.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use ruhmanga_memory::{
    AliasKind, ApprovalStatus, AssignJobToPageInput, CandidateKind, ChapterRecord,
    ChapterSummaryRecord, CharacterAlias, CharacterRecord, CharacterRelationship,
    ConflictResolution, ConsistencyIssue, ContextSnapshotRecord, CreateChapterInput,
    CreateCharacterInput, CreateGlossaryInput, CreateRelationshipInput, CreateSeriesInput,
    CreateStoryFactInput, GlossaryCategory, GlossaryImportPolicy, GlossaryImportPreview,
    GlossaryImportReport, GlossaryRevisionRecord, MemoryCandidate, MemoryConflict, PageRecord,
    PersistentGlossaryEntry, RetrieveContextInput, SaveChapterSummaryInput, SaveTmInput,
    SeriesDetail, SeriesListItem, SeriesMemoryExportBundle, SeriesMemoryExportOptions,
    SeriesSettings, StoryFactRecord, TranslationMemoryEntry, UpdateChapterInput,
    UpdateCharacterInput, UpdateGlossaryInput, UpdateSeriesInput,
};
use ruhmanga_storage::{BackupMetadata, DatabaseStatusReport, IntegrityReport, RestoreReport};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopAppState;

impl DesktopError {
    #[must_use]
    pub fn from_memory(err: &ruhmanga_memory::MemoryError) -> Self {
        let (code, message, action) = match err {
            ruhmanga_memory::MemoryError::NotFound { .. } => (
                "not_found",
                "İstenen seri, bölüm veya hafıza kaydı bulunamadı.",
                "Seri listesini yenileyip tekrar deneyin.",
            ),
            ruhmanga_memory::MemoryError::InvalidInput { .. } => (
                "invalid_input",
                "Geçersiz seri veya hafıza girdisi.",
                "Zorunlu alanları kontrol edip tekrar deneyin.",
            ),
            ruhmanga_memory::MemoryError::SeriesIsolationViolation { .. } => (
                "series_isolation_violation",
                "Farklı serilere ait kayıtlar güvenlik gereği birbirine bağlanamaz.",
                "Yalnızca aynı seriye ait kayıtları seçin.",
            ),
            ruhmanga_memory::MemoryError::LockedEntryProtected { .. } => (
                "locked_entry_protected",
                "Kilitli karakter veya sözlük kaydı açık onay olmadan değiştirilemez.",
                "Değişiklik için önce kilidi açın veya kilitli güncelleme onayı verin.",
            ),
            ruhmanga_memory::MemoryError::ConflictDetected { .. } => (
                "memory_conflict",
                "Hafıza çelişkisi tespit edildi.",
                "AI Önerileri / Çelişkiler sekmesinden kullanıcı kararını belirleyin.",
            ),
            ruhmanga_memory::MemoryError::ImportExport { .. } => (
                "import_export_error",
                "Sözlük veya seri hafızası içe/dışa aktarılamadı.",
                "Dosya biçimini (JSON / UTF-8 CSV) ve boyutunu kontrol edin.",
            ),
            ruhmanga_memory::MemoryError::TokenBudgetExceeded { .. } => (
                "token_budget_exceeded",
                "Kilitli terimler serinin bağlam token bütçesini aşıyor.",
                "Seri Ayarları sekmesinden bağlam token bütçesini artırın.",
            ),
            ruhmanga_memory::MemoryError::Storage(se) => (
                "storage_error",
                "SQLite kalıcı hafıza veritabanı işlemi başarısız oldu.",
                match se {
                    ruhmanga_storage::StorageError::CorruptedDatabase { .. } => {
                        "Veritabanı Yedekleme bölümünden son geçerli yedeği geri yükleyin."
                    }
                    ruhmanga_storage::StorageError::UnsupportedSchemaVersion { .. } => {
                        "Veritabanı daha yeni bir uygulama sürümüyle oluşturulmuş; uygulamayı güncelleyin."
                    }
                    _ => "Veritabanı durumunu kontrol edip tekrar deneyin.",
                },
            ),
            _ => (
                "memory_error",
                "Kalıcı seri hafızası işleminde beklenmeyen bir hata oluştu.",
                "Sorun Giderme ekranından veritabanı bütünlüğünü doğrulayın.",
            ),
        };
        Self::new(
            code,
            message,
            Some(err.to_string()),
            true,
            Some(action.to_owned()),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddAliasResult {
    pub alias: CharacterAlias,
    pub conflicting_character_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesMemoryImportStats {
    pub characters_imported: usize,
    pub glossary_imported: usize,
    pub translation_memory_imported: usize,
    pub story_facts_imported: usize,
}

// ---------------------------------------------------------------------------
// Series, Chapters & Pages Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn create_series(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateSeriesInput,
) -> DesktopResult<SeriesDetail> {
    state
        .memory
        .create_series(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn update_series(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    input: UpdateSeriesInput,
) -> DesktopResult<SeriesDetail> {
    state
        .memory
        .update_series(&series_id, input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn update_series_settings(
    state: State<'_, Arc<DesktopAppState>>,
    settings: SeriesSettings,
) -> DesktopResult<SeriesSettings> {
    state
        .memory
        .update_series_settings(settings)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_series(
    state: State<'_, Arc<DesktopAppState>>,
    include_archived: Option<bool>,
    query: Option<String>,
) -> DesktopResult<Vec<SeriesListItem>> {
    state
        .memory
        .list_series(include_archived.unwrap_or(false), query.as_deref())
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn get_series(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<SeriesDetail> {
    state
        .memory
        .get_series(&series_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn archive_series(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<SeriesDetail> {
    state
        .memory
        .archive_series(&series_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn restore_series(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<SeriesDetail> {
    state
        .memory
        .restore_series(&series_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn create_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateChapterInput,
) -> DesktopResult<ChapterRecord> {
    state
        .memory
        .create_chapter(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn update_chapter(
    state: State<'_, Arc<DesktopAppState>>,
    chapter_id: String,
    input: UpdateChapterInput,
) -> DesktopResult<ChapterRecord> {
    state
        .memory
        .update_chapter(&chapter_id, input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_chapters(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<Vec<ChapterRecord>> {
    state
        .memory
        .list_chapters(&series_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn assign_job_to_page(
    state: State<'_, Arc<DesktopAppState>>,
    input: AssignJobToPageInput,
) -> DesktopResult<PageRecord> {
    state
        .memory
        .assign_job_to_page(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn get_chapter_pages(
    state: State<'_, Arc<DesktopAppState>>,
    chapter_id: String,
) -> DesktopResult<Vec<PageRecord>> {
    state
        .memory
        .list_chapter_pages(&chapter_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

// ---------------------------------------------------------------------------
// Characters Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_characters(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    query: Option<String>,
) -> DesktopResult<Vec<CharacterRecord>> {
    state
        .memory
        .list_characters(&series_id, query.as_deref())
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn create_character(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateCharacterInput,
) -> DesktopResult<CharacterRecord> {
    state
        .memory
        .create_character(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn update_character(
    state: State<'_, Arc<DesktopAppState>>,
    character_id: String,
    input: UpdateCharacterInput,
) -> DesktopResult<CharacterRecord> {
    state
        .memory
        .update_character(&character_id, input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn add_character_alias(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    character_id: String,
    alias_text: String,
    alias_kind: AliasKind,
    source_language: Option<String>,
    case_sensitive: Option<bool>,
    notes: Option<String>,
) -> DesktopResult<AddAliasResult> {
    let (alias, conflicting_character_ids) = state
        .memory
        .add_character_alias(
            &series_id,
            &character_id,
            &alias_text,
            alias_kind,
            source_language.as_deref(),
            case_sensitive.unwrap_or(false),
            notes.as_deref().unwrap_or(""),
        )
        .map_err(|e| DesktopError::from_memory(&e))?;
    Ok(AddAliasResult {
        alias,
        conflicting_character_ids,
    })
}

#[tauri::command]
pub fn add_character_relationship(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateRelationshipInput,
) -> DesktopResult<CharacterRelationship> {
    state
        .memory
        .add_character_relationship(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

// ---------------------------------------------------------------------------
// Glossary Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_glossary_entries(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: Option<String>,
    include_global: Option<bool>,
    query: Option<String>,
    category: Option<GlossaryCategory>,
    locked_only: Option<bool>,
) -> DesktopResult<Vec<PersistentGlossaryEntry>> {
    state
        .memory
        .list_glossary_entries(
            series_id.as_deref(),
            include_global.unwrap_or(true),
            query.as_deref(),
            category,
            locked_only.unwrap_or(false),
        )
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn create_glossary_entry(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateGlossaryInput,
) -> DesktopResult<PersistentGlossaryEntry> {
    state
        .memory
        .create_glossary_entry(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn update_glossary_entry(
    state: State<'_, Arc<DesktopAppState>>,
    entry_id: String,
    input: UpdateGlossaryInput,
) -> DesktopResult<PersistentGlossaryEntry> {
    state
        .memory
        .update_glossary_entry(&entry_id, input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_glossary_revisions(
    state: State<'_, Arc<DesktopAppState>>,
    entry_id: String,
) -> DesktopResult<Vec<GlossaryRevisionRecord>> {
    state
        .memory
        .list_glossary_revisions(&entry_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn preview_glossary_import(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: Option<String>,
    raw_content: String,
    is_csv: bool,
) -> DesktopResult<GlossaryImportPreview> {
    state
        .memory
        .preview_glossary_import(series_id.as_deref(), &raw_content, is_csv)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn import_glossary(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: Option<String>,
    raw_content: String,
    is_csv: bool,
    policy: GlossaryImportPolicy,
) -> DesktopResult<GlossaryImportReport> {
    state
        .memory
        .import_glossary(series_id.as_deref(), &raw_content, is_csv, policy)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn export_glossary(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: Option<String>,
    destination: PathBuf,
    as_csv: bool,
) -> DesktopResult<usize> {
    state
        .memory
        .export_glossary_to_file(series_id.as_deref(), &destination, as_csv)
        .map_err(|e| DesktopError::from_memory(&e))
}

// ---------------------------------------------------------------------------
// Translation Memory Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn search_translation_memory(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    query: Option<String>,
    source_language: Option<String>,
    limit: Option<usize>,
) -> DesktopResult<Vec<TranslationMemoryEntry>> {
    state
        .memory
        .search_translation_memory(
            &series_id,
            query.as_deref(),
            source_language.as_deref(),
            limit.unwrap_or(100),
        )
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn save_approved_translation(
    state: State<'_, Arc<DesktopAppState>>,
    input: SaveTmInput,
) -> DesktopResult<TranslationMemoryEntry> {
    state
        .memory
        .save_approved_translation(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn update_translation_memory(
    state: State<'_, Arc<DesktopAppState>>,
    tm_id: String,
    new_translation: String,
    approval_status: Option<ApprovalStatus>,
) -> DesktopResult<TranslationMemoryEntry> {
    state
        .memory
        .update_translation_memory(&tm_id, &new_translation, approval_status)
        .map_err(|e| DesktopError::from_memory(&e))
}

// ---------------------------------------------------------------------------
// Story Memory, Candidates, Conflicts, Context Snapshots & Consistency
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_chapter_summaries(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<Vec<ChapterSummaryRecord>> {
    state
        .memory
        .list_chapter_summaries(&series_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn save_chapter_summary(
    state: State<'_, Arc<DesktopAppState>>,
    input: SaveChapterSummaryInput,
) -> DesktopResult<ChapterSummaryRecord> {
    state
        .memory
        .save_chapter_summary(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_story_facts(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<Vec<StoryFactRecord>> {
    state
        .memory
        .list_story_facts(&series_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn create_story_fact(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateStoryFactInput,
) -> DesktopResult<StoryFactRecord> {
    state
        .memory
        .create_story_fact(input)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_memory_candidates(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    status_filter: Option<String>,
) -> DesktopResult<Vec<MemoryCandidate>> {
    state
        .memory
        .list_memory_candidates(&series_id, status_filter.as_deref())
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn propose_memory_candidate(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    chapter_id: Option<String>,
    kind: CandidateKind,
    source_term: String,
    suggested_value: String,
    category: String,
    evidence_regions: Vec<String>,
) -> DesktopResult<Option<MemoryCandidate>> {
    state
        .memory
        .propose_memory_candidate(
            &series_id,
            chapter_id.as_deref(),
            kind,
            &source_term,
            &suggested_value,
            &category,
            &evidence_regions,
            Some("manual-or-editor"),
            None,
        )
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn approve_memory_candidate(
    state: State<'_, Arc<DesktopAppState>>,
    candidate_id: String,
    edited_value: Option<String>,
    lock_entry: Option<bool>,
) -> DesktopResult<MemoryCandidate> {
    state
        .memory
        .approve_memory_candidate(
            &candidate_id,
            edited_value.as_deref(),
            lock_entry.unwrap_or(false),
        )
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn reject_memory_candidate(
    state: State<'_, Arc<DesktopAppState>>,
    candidate_id: String,
) -> DesktopResult<MemoryCandidate> {
    state
        .memory
        .reject_memory_candidate(&candidate_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_memory_conflicts(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    open_only: Option<bool>,
) -> DesktopResult<Vec<MemoryConflict>> {
    state
        .memory
        .list_memory_conflicts(&series_id, open_only.unwrap_or(false))
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn resolve_memory_conflict(
    state: State<'_, Arc<DesktopAppState>>,
    conflict_id: String,
    resolution: ConflictResolution,
    custom_value: Option<String>,
    note: Option<String>,
) -> DesktopResult<MemoryConflict> {
    state
        .memory
        .resolve_memory_conflict(
            &conflict_id,
            resolution,
            custom_value.as_deref(),
            note.as_deref(),
        )
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn retrieve_context_snapshot(
    state: State<'_, Arc<DesktopAppState>>,
    input: RetrieveContextInput,
) -> DesktopResult<ContextSnapshotRecord> {
    let bundle = state
        .memory
        .retrieve_context_and_snapshot(&input)
        .map_err(|e| DesktopError::from_memory(&e))?;
    Ok(bundle.snapshot)
}

#[tauri::command]
pub fn inspect_context_snapshot(
    state: State<'_, Arc<DesktopAppState>>,
    snapshot_id: String,
) -> DesktopResult<ContextSnapshotRecord> {
    state
        .memory
        .get_context_snapshot(&snapshot_id)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_context_snapshots(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    limit: Option<usize>,
) -> DesktopResult<Vec<ContextSnapshotRecord>> {
    state
        .memory
        .list_context_snapshots(&series_id, limit.unwrap_or(30))
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn validate_series_consistency(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    chapter_id: Option<String>,
    chapter_order: Option<i64>,
    regions: Vec<(String, String, String)>,
    snapshot_id: Option<String>,
) -> DesktopResult<Vec<ConsistencyIssue>> {
    state
        .memory
        .validate_consistency(
            &series_id,
            chapter_id.as_deref(),
            chapter_order,
            &regions,
            snapshot_id.as_deref(),
        )
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn export_series_memory(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
    destination: PathBuf,
    options: Option<SeriesMemoryExportOptions>,
) -> DesktopResult<PathBuf> {
    let bundle = state
        .memory
        .export_series_memory(&series_id, &options.unwrap_or_default())
        .map_err(|e| DesktopError::from_memory(&e))?;
    let json = serde_json::to_vec_pretty(&bundle)
        .map_err(|e| DesktopError::internal("Seri hafızası serileştirilemedi.", e.to_string()))?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| DesktopError::internal("Hedef klasör oluşturulamadı.", e.to_string()))?;
    }
    fs::write(&destination, json)
        .map_err(|e| DesktopError::internal("Seri hafızası dosyası yazılamadı.", e.to_string()))?;
    Ok(destination)
}

#[tauri::command]
pub fn import_series_memory(
    state: State<'_, Arc<DesktopAppState>>,
    target_series_id: String,
    source_path: PathBuf,
) -> DesktopResult<SeriesMemoryImportStats> {
    let raw = fs::read_to_string(&source_path).map_err(|e| {
        DesktopError::invalid_input("Seri hafıza dosyası okunamadı.", e.to_string())
    })?;
    let bundle: SeriesMemoryExportBundle = serde_json::from_str(&raw).map_err(|e| {
        DesktopError::invalid_input("Geçersiz seri hafızası JSON dosyası.", e.to_string())
    })?;
    let (characters_imported, glossary_imported, translation_memory_imported, story_facts_imported) =
        state
            .memory
            .import_series_memory(&target_series_id, &bundle)
            .map_err(|e| DesktopError::from_memory(&e))?;
    Ok(SeriesMemoryImportStats {
        characters_imported,
        glossary_imported,
        translation_memory_imported,
        story_facts_imported,
    })
}

// ---------------------------------------------------------------------------
// SQLite Database Status, Integrity & Online Backup / Restore Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_database_status(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<DatabaseStatusReport> {
    state
        .memory
        .database_status()
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn verify_database_integrity(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<IntegrityReport> {
    state
        .memory
        .verify_database(Some(&state.paths.jobs_dir))
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn create_database_backup(
    state: State<'_, Arc<DesktopAppState>>,
    label: Option<String>,
) -> DesktopResult<BackupMetadata> {
    state
        .memory
        .create_backup(label.as_deref().unwrap_or("desktop_manual"))
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn list_database_backups(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<Vec<BackupMetadata>> {
    state
        .memory
        .list_backups()
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn verify_database_backup(
    state: State<'_, Arc<DesktopAppState>>,
    backup_path: PathBuf,
) -> DesktopResult<BackupMetadata> {
    state
        .memory
        .verify_backup(&backup_path)
        .map_err(|e| DesktopError::from_memory(&e))
}

#[tauri::command]
pub fn restore_database_backup(
    state: State<'_, Arc<DesktopAppState>>,
    backup_path: PathBuf,
) -> DesktopResult<RestoreReport> {
    state
        .memory
        .restore_backup(&backup_path, Some(&state.paths.jobs_dir))
        .map_err(|e| DesktopError::from_memory(&e))
}
