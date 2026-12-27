//! Type-safe data structures for import planning, persistent batch queue, context snapshots,
//! validation, review, statistics, and export manifests.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{
    ArchiveLimits, BatchConfig, DuplicateResolution, ExportFilenamePolicy, ExportFormat,
    ExportPolicy, PageOrderPolicy,
};
use crate::error::{BatchError, BatchResult};
use crate::state::{
    BatchStatus, ChapterReadiness, ChapterStatus, GroupingSource, ImportStatus,
    PageExportEligibility, QueuePriority, QueueStatus,
};

static ID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Generates a collision-resistant local entity ID (`<prefix>-<unix_ms>-<short_hash>`).
#[must_use]
pub fn generate_entity_id(prefix: &str) -> String {
    use std::sync::atomic::Ordering;
    let seq = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
    let now = ruhmanga_storage::now_unix_ms();
    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    hasher.update(now.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(seq.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("{prefix}-{now}-{hex}")
}

fn validate_id(raw: &str, what: &str) -> BatchResult<()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(BatchError::invalid_input(format!(
            "invalid {what} `{raw}` (must be 1..=128 characters)"
        )));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(BatchError::invalid_input(format!(
            "{what} `{raw}` contains forbidden characters"
        )));
    }
    Ok(())
}

macro_rules! string_id {
    ($name:ident, $prefix:literal, $label:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn generate() -> Self {
                Self(generate_entity_id($prefix))
            }

            pub fn parse(raw: &str) -> BatchResult<Self> {
                validate_id(raw, $label)?;
                Ok(Self(raw.trim().to_owned()))
            }

            #[must_use]
            pub fn from_trusted_db(raw: impl Into<String>) -> Self {
                Self(raw.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(BatchId, "batch", "batch id");
string_id!(ImportPlanId, "imp", "import plan id");
string_id!(BatchChapterId, "bch", "batch chapter id");
string_id!(PageTaskId, "bpt", "page task id");
string_id!(ExportId, "exp", "export id");

// ---------------------------------------------------------------------------
// Import plan structures
// ---------------------------------------------------------------------------

/// Classification of the selected import source(s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportSourceKind {
    SingleImage,
    MultipleImages,
    Folder,
    MultipleFolders,
    ZipArchive,
    CbzArchive,
    #[default]
    Mixed,
}

impl ImportSourceKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleImage => "single_image",
            Self::MultipleImages => "multiple_images",
            Self::Folder => "folder",
            Self::MultipleFolders => "multiple_folders",
            Self::ZipArchive => "zip_archive",
            Self::CbzArchive => "cbz_archive",
            Self::Mixed => "mixed",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "single_image" => Self::SingleImage,
            "multiple_images" => Self::MultipleImages,
            "folder" => Self::Folder,
            "multiple_folders" => Self::MultipleFolders,
            "zip_archive" => Self::ZipArchive,
            "cbz_archive" => Self::CbzArchive,
            _ => Self::Mixed,
        }
    }
}

/// Severity of an import issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportIssueSeverity {
    Info,
    Warning,
    Error,
}

/// Structured import warning/error category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportIssueKind {
    UnsupportedFile,
    UnsupportedArchive,
    InvalidImage,
    ExtensionMismatch,
    DuplicateContent,
    DuplicateExistingPage,
    AmbiguousGrouping,
    IgnoredSystemFile,
    NestedArchiveIgnored,
    SymlinkSkipped,
    PermissionDenied,
    LimitReached,
    UnsafeArchiveEntry,
    ArchiveRejected,
    SourceChanged,
    EmptyChapter,
    ManualEdit,
}

impl ImportIssueKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedFile => "unsupported_file",
            Self::UnsupportedArchive => "unsupported_archive",
            Self::InvalidImage => "invalid_image",
            Self::ExtensionMismatch => "extension_mismatch",
            Self::DuplicateContent => "duplicate_content",
            Self::DuplicateExistingPage => "duplicate_existing_page",
            Self::AmbiguousGrouping => "ambiguous_grouping",
            Self::IgnoredSystemFile => "ignored_system_file",
            Self::NestedArchiveIgnored => "nested_archive_ignored",
            Self::SymlinkSkipped => "symlink_skipped",
            Self::PermissionDenied => "permission_denied",
            Self::LimitReached => "limit_reached",
            Self::UnsafeArchiveEntry => "unsafe_archive_entry",
            Self::ArchiveRejected => "archive_rejected",
            Self::SourceChanged => "source_changed",
            Self::EmptyChapter => "empty_chapter",
            Self::ManualEdit => "manual_edit",
        }
    }
}

/// One diagnostic item surfaced in import preview and persisted manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportIssue {
    pub kind: ImportIssueKind,
    pub severity: ImportIssueSeverity,
    pub message: String,
    pub source: Option<String>,
    pub page_candidate_id: Option<String>,
    pub chapter_key: Option<String>,
}

/// Candidate status for a discovered image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportCandidateStatus {
    #[default]
    Ready,
    Unsupported,
    Invalid,
    Duplicate,
}

impl ImportCandidateStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Unsupported => "unsupported",
            Self::Invalid => "invalid",
            Self::Duplicate => "duplicate",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "unsupported" => Self::Unsupported,
            "invalid" => Self::Invalid,
            "duplicate" => Self::Duplicate,
            _ => Self::Ready,
        }
    }
}

/// One import page candidate (image from file/folder or validated archive entry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPageCandidate {
    /// Stable candidate identity (survives order edits; never derived from filename only).
    pub page_candidate_id: String,
    /// Stable identity of the source (absolute path or `archive!entry` locator).
    pub source_identity: String,
    /// Human-readable original filename/entry name.
    pub display_file_name: String,
    /// `image` or `archive`.
    pub source_kind: String,
    /// Original file path or original archive path.
    pub source_origin: String,
    /// Archive entry name when `source_kind == "archive"`.
    pub archive_entry_name: Option<String>,
    /// Pre-extracted validated staging path (for archive entries) or source path (for files).
    pub source_path: String,
    /// Exact byte size measured during validation.
    pub file_size_bytes: u64,
    pub width: u32,
    pub height: u32,
    /// Actual detected format (`png`/`jpeg`/`webp`), never trusted from extension alone.
    pub actual_format: String,
    /// SHA-256 of exact source bytes.
    pub sha256: String,
    /// Current state after validation.
    pub status: ImportCandidateStatus,
    /// Candidate is included in the committed import unless false.
    pub included: bool,
    /// Proposed 1-based page order within its chapter.
    pub proposed_order: usize,
    /// Duplicate handling decision (defaults to KeepBoth).
    pub duplicate_action: DuplicateResolution,
    /// Existing page identity if duplicate of a persisted page.
    pub duplicate_of_page_id: Option<String>,
    /// Existing chapter identity for duplicate_of_page_id.
    pub duplicate_of_chapter_id: Option<String>,
    /// Existing series identity for duplicate_of_page_id.
    pub duplicate_of_series_id: Option<String>,
    /// Candidate id of another new candidate with identical SHA-256.
    pub duplicate_of_candidate_id: Option<String>,
    pub source_modified_unix_ms: Option<u64>,
}

/// One chapter grouping candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportChapterCandidate {
    /// Stable chapter-key identity inside the import plan (`ch-key-...`).
    pub chapter_key: String,
    /// Display chapter label proposed from folder/archive name.
    pub chapter_label: String,
    /// 1-based chapter order.
    pub proposed_order: usize,
    /// Explicit integer chronological order proposal (step 100, never float-derived).
    pub chronological_order: i64,
    pub grouping_source: GroupingSource,
    /// True when files like `chapter_15_part_1` / `_part_2` were detected and need user decision.
    pub grouping_ambiguous: bool,
    /// Optional existing persisted chapter this group should attach to.
    pub existing_chapter_id: Option<String>,
    pub pages: Vec<ImportPageCandidate>,
}

/// File that was scanned but not accepted as a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsupportedImportFile {
    pub source: String,
    pub file_name: String,
    pub reason: String,
}

/// Duplicate candidate surfaced to the user (always a warning; never auto-deleted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateCandidate {
    pub page_candidate_id: String,
    pub chapter_key: String,
    pub sha256: String,
    pub existing_page_id: Option<String>,
    pub existing_chapter_id: Option<String>,
    pub existing_series_id: Option<String>,
    pub duplicate_candidate_id: Option<String>,
    pub detail: String,
}

/// Input file fingerprint captured at plan creation; re-verified at commit time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFingerprintEntry {
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

/// Complete canonical import plan preview with revision and fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPlan {
    pub schema_version: u32,
    pub plan_id: ImportPlanId,
    pub revision: u64,
    pub status: ImportStatus,
    pub display_name: String,
    pub source_kind: ImportSourceKind,
    pub source_root: String,
    pub series_id: Option<String>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    /// Canonical SHA-256 of all candidate/ordering inputs (used for stale plan detection).
    pub fingerprint: String,
    pub order_policy: PageOrderPolicy,
    pub chapters: Vec<ImportChapterCandidate>,
    pub unsupported_files: Vec<UnsupportedImportFile>,
    pub issues: Vec<ImportIssue>,
    pub duplicate_candidates: Vec<DuplicateCandidate>,
    pub source_fingerprints: Vec<SourceFingerprintEntry>,
    pub archive_limits: ArchiveLimits,
    pub estimated_extraction_bytes: u64,
    pub estimated_required_bytes: u64,
    pub available_disk_bytes: Option<u64>,
    pub disk_reserve_bytes: u64,
    pub disk_sufficient: Option<bool>,
    /// Staging directory for pre-extracted archive validation (cleaned on cancel/commit).
    pub staging_dir: Option<String>,
    pub total_chapters: usize,
    pub total_candidates: usize,
    pub ready_candidates: usize,
    pub invalid_candidates: usize,
    pub unsupported_count: usize,
    pub duplicate_count: usize,
    pub ambiguous_chapter_count: usize,
}

impl ImportPlan {
    /// Recomputes derived counts after any plan edit.
    pub fn recompute_summary(&mut self) {
        self.total_chapters = self.chapters.len();
        self.total_candidates = self.chapters.iter().map(|c| c.pages.len()).sum();
        self.ready_candidates = self
            .chapters
            .iter()
            .flat_map(|c| &c.pages)
            .filter(|p| p.status == ImportCandidateStatus::Ready && p.included)
            .count();
        self.invalid_candidates = self
            .chapters
            .iter()
            .flat_map(|c| &c.pages)
            .filter(|p| p.status == ImportCandidateStatus::Invalid)
            .count();
        self.unsupported_count = self.unsupported_files.len();
        self.duplicate_count = self.duplicate_candidates.len();
        self.ambiguous_chapter_count = self
            .chapters
            .iter()
            .filter(|c| c.grouping_ambiguous)
            .count();
    }

    /// Computes a deterministic fingerprint covering all selected sources and orderings.
    #[must_use]
    pub fn compute_fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.source_kind.as_str().as_bytes());
        hasher.update(self.source_root.as_bytes());
        hasher.update(self.series_id.as_deref().unwrap_or("").as_bytes());
        for (i, ch) in self.chapters.iter().enumerate() {
            hasher.update((i as u64).to_le_bytes());
            hasher.update(ch.chapter_key.as_bytes());
            hasher.update(ch.chapter_label.as_bytes());
            hasher.update(ch.grouping_ambiguous.to_string().as_bytes());
            hasher.update(ch.existing_chapter_id.as_deref().unwrap_or("").as_bytes());
            for p in &ch.pages {
                hasher.update(p.page_candidate_id.as_bytes());
                hasher.update(p.sha256.as_bytes());
                hasher.update(p.proposed_order.to_le_bytes());
                hasher.update(p.included.to_string().as_bytes());
                hasher.update(format!("{:?}", p.duplicate_action).as_bytes());
            }
        }
        let mut hex = String::with_capacity(64);
        for b in hasher.finalize() {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    }

    /// Finds a page candidate and its chapter key.
    #[must_use]
    pub fn find_page(
        &self,
        page_candidate_id: &str,
    ) -> Option<(&ImportChapterCandidate, &ImportPageCandidate)> {
        for ch in &self.chapters {
            if let Some(p) = ch
                .pages
                .iter()
                .find(|p| p.page_candidate_id == page_candidate_id)
            {
                return Some((ch, p));
            }
        }
        None
    }
}

/// Editable plan operations (all bump `revision` and recompute fingerprint).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ImportPlanEdit {
    RemovePage {
        page_candidate_id: String,
    },
    RemoveChapter {
        chapter_key: String,
    },
    ReorderPages {
        chapter_key: String,
        page_candidate_ids: Vec<String>,
    },
    ReorderChapters {
        chapter_keys: Vec<String>,
    },
    RenameChapter {
        chapter_key: String,
        label: String,
    },
    MergeChapters {
        chapter_keys: Vec<String>,
        label: Option<String>,
    },
    SplitChapter {
        chapter_key: String,
        page_candidate_ids: Vec<String>,
        new_label: String,
    },
    MovePage {
        page_candidate_id: String,
        target_chapter_key: String,
    },
    SetPageIncluded {
        page_candidate_id: String,
        included: bool,
    },
    SetDuplicateAction {
        page_candidate_id: String,
        action: DuplicateResolution,
    },
    AssignExistingChapter {
        chapter_key: String,
        existing_chapter_id: Option<String>,
    },
    SetSeries {
        series_id: Option<String>,
    },
    SetAmbiguousAcknowledged {
        chapter_key: String,
        acknowledged: bool,
    },
}

/// Validation report for an import plan before commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportValidationReport {
    pub plan_id: ImportPlanId,
    pub revision: u64,
    pub valid: bool,
    pub blocking_errors: Vec<String>,
    pub warnings: Vec<String>,
    pub chapter_count: usize,
    pub selected_page_count: usize,
    pub duplicate_count: usize,
    pub invalid_count: usize,
    pub ambiguous_chapter_count: usize,
    pub estimated_required_bytes: u64,
    pub available_disk_bytes: Option<u64>,
}

/// Options supplied when committing a canonical import plan into a persistent batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitImportRequest {
    pub plan_id: ImportPlanId,
    pub expected_revision: u64,
    #[serde(default)]
    pub batch_name: Option<String>,
    #[serde(default)]
    pub config: BatchConfig,
}

/// Result of committing an import plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitImportResult {
    pub import_id: ImportPlanId,
    pub batch_id: BatchId,
    pub chapter_ids: Vec<String>,
    pub batch_chapter_ids: Vec<String>,
    pub created_chapter_count: usize,
    pub created_page_count: usize,
    pub skipped_duplicate_count: usize,
    pub imported_bytes: u64,
}

// ---------------------------------------------------------------------------
// Batch persistent records
// ---------------------------------------------------------------------------

/// Persisted batch job header.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchRecord {
    pub batch_id: BatchId,
    pub name: String,
    pub series_id: Option<String>,
    pub source_import_id: Option<String>,
    pub status: BatchStatus,
    pub pipeline_config_json: String,
    pub config: BatchConfig,
    pub hardware_profile: String,
    pub quality_preset: String,
    pub priority: QueuePriority,
    pub explicit_order: i64,
    pub pause_requested: bool,
    pub cancel_requested: bool,
    pub current_chapter_id: Option<String>,
    pub current_page_id: Option<String>,
    pub current_stage: Option<String>,
    pub memory_snapshot_ref: Option<String>,
    pub memory_snapshot_ids: Vec<String>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    pub started_unix_ms: Option<u64>,
    pub completed_unix_ms: Option<u64>,
    pub last_error: Option<String>,
}

/// Persisted batch chapter row (links to canonical `chapters` when series-bound).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchChapterRecord {
    pub batch_chapter_id: BatchChapterId,
    pub batch_id: BatchId,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    pub group_label: String,
    pub grouping_source: GroupingSource,
    pub grouping_ambiguous: bool,
    pub chronological_order: i64,
    pub explicit_order: i64,
    pub priority: QueuePriority,
    pub status: ChapterStatus,
    pub page_count: usize,
    pub completed_pages: usize,
    pub review_pages: usize,
    pub failed_pages: usize,
    pub cancelled_pages: usize,
    pub paused: bool,
    pub current_stage: Option<String>,
    pub started_unix_ms: Option<u64>,
    pub completed_unix_ms: Option<u64>,
    pub readiness: ChapterReadiness,
    pub export_status: String,
    pub last_error: Option<String>,
}

/// Persisted persistent page task queue row (one row per page).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageTaskRecord {
    pub task_id: PageTaskId,
    pub batch_id: BatchId,
    pub batch_chapter_id: BatchChapterId,
    pub chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub explicit_order: i64,
    pub priority: QueuePriority,
    pub source_kind: String,
    pub source_origin: String,
    pub source_staged_path: String,
    pub source_file_name: String,
    pub source_sha256: String,
    pub source_size_bytes: u64,
    pub image_width: u32,
    pub image_height: u32,
    pub image_format: String,
    pub status: QueueStatus,
    pub stage: Option<String>,
    pub claim_owner: Option<String>,
    pub claim_expires_unix_ms: Option<u64>,
    pub cancel_requested: bool,
    pub attempt_count: u32,
    pub max_attempts: u32,
    pub active_attempt_id: Option<String>,
    pub pipeline_job_id: Option<String>,
    pub retry_from_stage: Option<String>,
    pub last_checkpoint_ref: Option<String>,
    pub context_snapshot_id: Option<String>,
    pub output_path: Option<String>,
    pub output_sha256: Option<String>,
    pub output_revision: i64,
    pub editor_document_id: Option<String>,
    pub editor_revision: Option<i64>,
    pub review_required: bool,
    pub review_acknowledged: bool,
    pub review_reasons: Vec<String>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub elapsed_ms: f64,
    pub processed_regions: usize,
    pub stage_cache_hits: u32,
    pub stage_executions: u32,
    pub model_load_ms: f64,
    pub model_load_count: u32,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    pub started_unix_ms: Option<u64>,
    pub completed_unix_ms: Option<u64>,
}

/// One persistent task attempt record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAttemptRecord {
    pub attempt_id: String,
    pub task_id: PageTaskId,
    pub attempt_number: u32,
    pub claim_owner: String,
    pub status: String,
    pub pipeline_job_id: Option<String>,
    pub started_unix_ms: u64,
    pub completed_unix_ms: Option<u64>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

/// One persisted stage/page checkpoint record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchCheckpointRecord {
    pub checkpoint_id: String,
    pub batch_id: BatchId,
    pub task_id: PageTaskId,
    pub stage: String,
    pub pipeline_job_id: Option<String>,
    pub config_hash: Option<String>,
    pub source_sha256: String,
    pub output_sha256: Option<String>,
    pub artifact_ref: String,
    pub created_unix_ms: u64,
}

/// Batch-level frozen memory snapshot reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchContextSnapshotRecord {
    pub id: String,
    pub batch_id: BatchId,
    pub chapter_id: Option<String>,
    pub task_id: Option<String>,
    pub page_id: Option<String>,
    pub policy: String,
    pub memory_snapshot_db: Option<String>,
    pub series_memory_revision: Option<i64>,
    pub glossary_revision: Option<i64>,
    pub context_snapshot_id: Option<String>,
    pub dependency_fingerprint: Option<String>,
    pub frozen: bool,
    pub created_unix_ms: u64,
}

/// Persistent bounded batch event record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchEventRecord {
    pub event_seq: i64,
    pub batch_id: Option<String>,
    pub chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub pipeline_job_id: Option<String>,
    pub attempt_id: Option<String>,
    pub event_kind: String,
    pub message: String,
    pub payload_json: String,
    pub timestamp_unix_ms: u64,
}

/// Combined batch detail response for UI/CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchDetail {
    pub batch: BatchRecord,
    pub chapters: Vec<BatchChapterRecord>,
    pub progress: BatchProgress,
    pub statistics: BatchStatistics,
    pub events: Vec<BatchEventRecord>,
}

/// Batch creation request for existing persisted chapters (no import).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateBatchRequest {
    pub name: String,
    pub series_id: Option<String>,
    pub chapter_ids: Vec<String>,
    #[serde(default)]
    pub config: BatchConfig,
    #[serde(default)]
    pub priority: QueuePriority,
}

/// Queue item reordering operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueReorderAction {
    MoveUp,
    MoveDown,
    MoveToTop,
    MoveToBottom,
}

// ---------------------------------------------------------------------------
// Progress, statistics, review, validation
// ---------------------------------------------------------------------------

/// Batch progress snapshot (page counts and region counts are reported separately).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchProgress {
    pub batch_id: BatchId,
    pub status: BatchStatus,
    pub total_chapters: usize,
    pub completed_chapters: usize,
    pub active_chapters: usize,
    pub pending_chapters: usize,
    pub total_pages: usize,
    pub completed_pages: usize,
    pub running_pages: usize,
    pub failed_pages: usize,
    pub review_required_pages: usize,
    pub cancelled_pages: usize,
    pub queued_pages: usize,
    pub paused_pages: usize,
    pub processed_text_regions: usize,
    pub current_chapter_id: Option<String>,
    pub current_page_id: Option<String>,
    pub current_stage: Option<String>,
    pub progress_method: String,
    /// Honest ETA only from >= 2 measured completed pages; `None` otherwise (never fabricated).
    pub estimated_remaining_seconds: Option<f64>,
    pub eta_basis: String,
}

/// Chapter progress snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterProgress {
    pub batch_chapter_id: BatchChapterId,
    pub chapter_label: String,
    pub status: ChapterStatus,
    pub total_pages: usize,
    pub completed_pages: usize,
    pub review_pages: usize,
    pub failed_pages: usize,
    pub cancelled_pages: usize,
    pub readiness: ChapterReadiness,
}

/// Per-page progress snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageProgress {
    pub task_id: PageTaskId,
    pub page_order: i64,
    pub status: QueueStatus,
    pub stage: Option<String>,
    pub attempt_count: u32,
    pub review_required: bool,
    pub output_available: bool,
}

/// Measured batch statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BatchStatistics {
    pub total_pages: usize,
    pub successful_pages: usize,
    pub review_required_pages: usize,
    pub failed_pages: usize,
    pub cancelled_pages: usize,
    pub total_attempts: u32,
    pub total_retries: u32,
    pub total_wall_ms: f64,
    pub average_page_ms: Option<f64>,
    pub pages_per_minute: Option<f64>,
    pub processed_text_regions: usize,
    pub output_bytes: u64,
    pub model_load_ms_total: f64,
    pub model_load_count: u32,
    pub stage_cache_hits: u32,
    pub stage_executions: u32,
    pub peak_memory_pressure: Option<String>,
    pub database_size_bytes: u64,
}

/// Review item surfaced for a page/region requiring human attention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchReviewItem {
    pub batch_id: BatchId,
    pub batch_chapter_id: BatchChapterId,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    pub task_id: PageTaskId,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub pipeline_job_id: Option<String>,
    pub region_id: Option<String>,
    pub error_category: String,
    pub reason: String,
    pub relevant_artifact: Option<String>,
    pub suggested_action: String,
    /// True only when a human acknowledged the review; NEVER implies technical validity.
    pub human_acknowledged: bool,
    pub technical_valid: bool,
}

/// Validated per-page export state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageValidationRecord {
    pub task_id: PageTaskId,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub status: QueueStatus,
    pub eligibility: PageExportEligibility,
    pub reasons: Vec<String>,
    pub pipeline_job_id: Option<String>,
    pub output_path: Option<String>,
    pub output_sha256: Option<String>,
    pub output_width: Option<u32>,
    pub output_height: Option<u32>,
    pub editor_document_id: Option<String>,
    pub editor_revision: Option<i64>,
    pub review_required: bool,
}

/// Full chapter completeness validation report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterValidationReport {
    pub batch_id: BatchId,
    pub batch_chapter_id: BatchChapterId,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    pub readiness: ChapterReadiness,
    pub expected_pages: usize,
    pub actual_pages: usize,
    pub eligible_pages: usize,
    pub review_required_pages: usize,
    pub failed_pages: usize,
    pub missing_pages: usize,
    pub pages: Vec<PageValidationRecord>,
    pub issues: Vec<String>,
    pub validated_unix_ms: u64,
}

// ---------------------------------------------------------------------------
// Export structures
// ---------------------------------------------------------------------------

/// Options for exporting one or more chapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRequest {
    pub batch_id: BatchId,
    /// `None` exports all eligible chapters in the batch; `Some` exports selected batch chapter IDs.
    #[serde(default)]
    pub batch_chapter_ids: Option<Vec<String>>,
    pub format: ExportFormat,
    pub output_dir: std::path::PathBuf,
    #[serde(default)]
    pub filename_policy: ExportFilenamePolicy,
    #[serde(default)]
    pub compression: crate::config::ArchiveCompression,
    #[serde(default)]
    pub policy: ExportPolicy,
    /// Explicit permission to overwrite existing destination files/folders.
    #[serde(default)]
    pub overwrite_existing: bool,
}

/// Export planning preview (no filesystem writes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPlan {
    pub batch_id: BatchId,
    pub format: ExportFormat,
    pub output_dir: String,
    pub chapters: Vec<ExportPlannedChapter>,
    pub blocked_chapters: Vec<ExportBlockedChapter>,
    pub estimated_total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPlannedChapter {
    pub batch_chapter_id: BatchChapterId,
    pub chapter_label: String,
    pub target_name: String,
    pub readiness: ChapterReadiness,
    pub expected_pages: usize,
    pub exportable_pages: usize,
    pub fallback_pages: usize,
    pub partial: bool,
    pub publication_ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportBlockedChapter {
    pub batch_chapter_id: BatchChapterId,
    pub chapter_label: String,
    pub readiness: ChapterReadiness,
    pub reasons: Vec<String>,
}

/// Manifest page entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportManifestPage {
    pub page_id: Option<String>,
    pub task_id: String,
    pub order: i64,
    pub filename: String,
    /// `translated` or `original_fallback` or `missing`.
    pub status: String,
    pub source_fingerprint: String,
    pub output_sha256: Option<String>,
    pub source_revision: i64,
    pub source_sha256: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub review_required: bool,
    pub editor_document_revision: Option<i64>,
    pub technical_valid: bool,
}

/// Versioned export manifest persisted in SQLite and written beside the exported chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportManifest {
    pub schema_version: u32,
    pub export_id: ExportId,
    pub batch_id: BatchId,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub chapter_label: String,
    /// `completed`, `completed_with_review`, `partial`, `failed`.
    pub status: String,
    pub format: ExportFormat,
    pub policy: ExportPolicy,
    pub filename_policy: ExportFilenamePolicy,
    pub compression: crate::config::ArchiveCompression,
    pub expected_pages: usize,
    pub exported_pages: usize,
    pub translated_pages: usize,
    pub original_fallback_pages: usize,
    pub missing_pages: Vec<i64>,
    pub failed_page_references: Vec<String>,
    pub review_required_page_references: Vec<String>,
    pub pages: Vec<ExportManifestPage>,
    pub output_path: String,
    pub manifest_path: String,
    pub archive_sha256: Option<String>,
    /// True only for technically complete, verified exports (never for partial fallback output).
    pub publication_ready: bool,
    pub export_configuration: ExportRequest,
    pub created_unix_ms: u64,
}

/// Persisted export result record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportResultRecord {
    pub export_id: ExportId,
    pub batch_id: BatchId,
    pub chapter_id: Option<String>,
    pub format: ExportFormat,
    pub status: String,
    pub policy: ExportPolicy,
    pub output_path: Option<String>,
    pub manifest_path: Option<String>,
    pub archive_sha256: Option<String>,
    pub expected_pages: usize,
    pub exported_pages: usize,
    pub translated_pages: usize,
    pub fallback_pages: usize,
    pub publication_ready: bool,
    pub manifest: ExportManifest,
    pub created_unix_ms: u64,
}

/// Explicit retry request for one page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PageRetryRequest {
    #[serde(default)]
    pub from_stage: Option<String>,
    #[serde(default)]
    pub allow_overwrite_manual_edits: bool,
    #[serde(default)]
    pub stages_only: bool,
}

/// Export of per-stage metrics for diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct StageLoadSummary {
    pub model_load_count: u32,
    pub model_identity: Option<String>,
    pub runtime_identity: Option<String>,
    pub effective_provider: Option<String>,
    pub stage_durations_ms: BTreeMap<String, f64>,
}

/// Combined result of one export invocation (possibly multiple chapters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchExportOutcome {
    pub batch_id: BatchId,
    pub results: Vec<ExportResultRecord>,
    pub blocked_chapters: Vec<ExportBlockedChapter>,
}

/// Attempt-level stage snapshot for diagnostics and stale-response protection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAttemptDetail {
    pub attempt_id: String,
    pub task_id: PageTaskId,
    pub attempt_number: u32,
    pub claim_owner: String,
    pub status: String,
    pub pipeline_job_id: Option<String>,
    pub stages_json: String,
}
