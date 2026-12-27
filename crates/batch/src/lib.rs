//! `ruhmanga-batch` — Advanced chapter batch import, persistent SQLite job queue,
//! resource-aware scheduling, crash recovery, completeness validation, and verified
//! Folder / ZIP / CBZ export for RuhManga AI Studio (Task 015).

#![forbid(unsafe_code)]

pub mod archive;
pub mod config;
pub mod discovery;
pub mod error;
pub mod export;
pub mod import;
pub mod ordering;
pub mod queue;
pub mod scheduler;
pub mod state;
pub mod types;
pub mod util;
pub mod validation;

pub use archive::{
    ArchiveEntryKind, ArchiveEntryMetadata, ArchiveInspection, ExtractedArchive,
    ExtractedArchiveEntry, NormalizedArchivePath, archive_kind_label, extract_archive_images,
    inspect_archive, is_ignored_system_entry, is_nested_archive_name, is_supported_image_extension,
    is_zip_or_cbz_path, lowercase_extension, validate_archive_entry_path,
};
pub use config::{
    ArchiveCompression, ArchiveLimits, BATCH_CONFIG_SCHEMA_VERSION, BatchConfig,
    BatchContextConfig, BatchExportPreference, BatchWorkspacePaths, ChapterOrderPolicy,
    DiscoveryLimits, DuplicateResolution, EXPORT_MANIFEST_SCHEMA_VERSION, ExportFilenamePolicy,
    ExportFormat, ExportPolicy, IMPORT_PLAN_SCHEMA_VERSION, ImportScanRequest, PageOrderPolicy,
    available_disk_space_bytes,
};
pub use discovery::{DiscoveredUnit, DiscoveredUnitSource, DiscoveryOutput, discover_sources};
pub use error::{BatchError, BatchResult};
pub use export::{export_batch_chapters, plan_chapter_export};
pub use import::{
    apply_import_plan_edit, cancel_import_plan, commit_import_plan, scan_and_create_import_plan,
    validate_import_plan,
};
pub use ordering::{
    ChapterNumberKey, ChapterSortKey, ParsedChapterLabel, assign_chronological_orders,
    chapter_label_cmp, detect_ambiguous_part_name, is_reserved_windows_name, natural_cmp,
    parse_chapter_label, sanitize_label_for_filename, sorted_naturally,
};
pub use queue::{
    ClaimedPageTask, CompletePageOutcome, NewBatchChapter, NewBatchEvent, NewBatchPage,
    NewBatchSpec,
};
pub use scheduler::{
    BatchService, PageExecutionBackend, PageExecutionContext, PageExecutionOutcome,
    RealPipelinePageBackend,
};
pub use state::{
    BatchFailurePolicy, BatchProcessingMode, BatchStatus, ChapterReadiness, ChapterStatus,
    ContextDependencyPolicy, GroupingSource, ImportStatus, MemorySnapshotPolicy,
    PageExportEligibility, QueuePriority, QueueStatus,
};
pub use types::{
    BatchChapterId, BatchChapterRecord, BatchCheckpointRecord, BatchContextSnapshotRecord,
    BatchDetail, BatchEventRecord, BatchExportOutcome, BatchId, BatchProgress, BatchRecord,
    BatchReviewItem, BatchStatistics, ChapterProgress, ChapterValidationReport,
    CommitImportRequest, CommitImportResult, CreateBatchRequest, DuplicateCandidate,
    ExportBlockedChapter, ExportId, ExportManifest, ExportManifestPage, ExportPlan,
    ExportPlannedChapter, ExportRequest, ExportResultRecord, ImportCandidateStatus,
    ImportChapterCandidate, ImportIssue, ImportIssueKind, ImportIssueSeverity, ImportPageCandidate,
    ImportPlan, ImportPlanEdit, ImportPlanId, ImportSourceKind, ImportValidationReport,
    PageProgress, PageRetryRequest, PageTaskId, PageTaskRecord, PageValidationRecord,
    QueueReorderAction, SourceFingerprintEntry, StageLoadSummary, TaskAttemptDetail,
    TaskAttemptRecord, UnsupportedImportFile, generate_entity_id,
};
pub use validation::{
    ChapterEditorNavigation, ChapterNavigationEntry, build_chapter_editor_navigation,
    collect_batch_review_items, validate_chapter_completeness,
};
