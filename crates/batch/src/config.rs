//! Versioned batch, import/archive, context, and export configuration.

use std::path::{Path, PathBuf};

use ruhmanga_inference::ComputeDevice;
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_pipeline::PipelineOutputFormat;
use ruhmanga_pipeline::PipelinePreset;
use ruhmanga_resources::HardwareProfile;
use ruhmanga_translation::TranslationProfile;
use serde::{Deserialize, Serialize};

use crate::error::{BatchError, BatchResult};
use crate::state::{
    BatchFailurePolicy, BatchProcessingMode, ContextDependencyPolicy, MemorySnapshotPolicy,
};

pub const BATCH_CONFIG_SCHEMA_VERSION: u32 = 1;
pub const IMPORT_PLAN_SCHEMA_VERSION: u32 = 1;
pub const EXPORT_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Configurable security limits applied to untrusted ZIP/CBZ archives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveLimits {
    /// Maximum archive file size on disk (`2 GiB`).
    pub max_archive_file_size_bytes: u64,
    /// Maximum total entries in the central directory (`5,000`).
    pub max_entries: usize,
    /// Maximum declared or actual uncompressed size of one entry (`100 MiB`).
    pub max_single_entry_uncompressed_bytes: u64,
    /// Maximum total extracted bytes per archive (`10 GiB`).
    pub max_total_extracted_bytes: u64,
    /// Maximum allowed extracted/compressed ratio (`200x`). Enforced using both declared
    /// metadata (early rejection) and actual bytes read (no trust in central-directory sizes).
    pub max_compression_ratio: u64,
    /// Maximum time budget for extracting one archive in seconds (`0` = no time cap beyond callers).
    pub max_extraction_duration_secs: u64,
    /// Maximum path depth inside archive (`16`).
    pub max_path_depth: usize,
    /// Maximum entry name length in Unicode scalar values (`240`).
    pub max_entry_name_chars: usize,
    /// Minimum remaining free disk space after extraction (`256 MiB`).
    pub min_free_disk_reserve_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_archive_file_size_bytes: 2 * 1024 * 1024 * 1024,
            max_entries: 5_000,
            max_single_entry_uncompressed_bytes: 100 * 1024 * 1024,
            max_total_extracted_bytes: 10 * 1024 * 1024 * 1024,
            max_compression_ratio: 200,
            max_extraction_duration_secs: 300,
            max_path_depth: 16,
            max_entry_name_chars: 240,
            min_free_disk_reserve_bytes: 256 * 1024 * 1024,
        }
    }
}

impl ArchiveLimits {
    pub fn validate(&self) -> BatchResult<()> {
        if self.max_entries == 0
            || self.max_single_entry_uncompressed_bytes == 0
            || self.max_total_extracted_bytes == 0
            || self.max_compression_ratio == 0
            || self.max_path_depth == 0
            || self.max_entry_name_chars == 0
        {
            return Err(BatchError::invalid_config(
                "archive limits must all be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Folder traversal and bounded validation configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryLimits {
    pub max_recursion_depth: usize,
    pub max_files_scanned: usize,
    pub max_archive_files: usize,
    pub validation_worker_threads: usize,
    pub max_pages_per_chapter: usize,
    pub include_hidden: bool,
}

impl Default for DiscoveryLimits {
    fn default() -> Self {
        Self {
            max_recursion_depth: 8,
            max_files_scanned: 20_000,
            max_archive_files: 500,
            validation_worker_threads: 4,
            max_pages_per_chapter: 5_000,
            include_hidden: false,
        }
    }
}

impl DiscoveryLimits {
    pub fn validate(&self) -> BatchResult<()> {
        if self.max_recursion_depth == 0
            || self.max_files_scanned == 0
            || self.max_archive_files == 0
            || self.max_pages_per_chapter == 0
        {
            return Err(BatchError::invalid_config(
                "discovery limits must all be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Context and memory snapshot policy snapshot frozen into a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchContextConfig {
    #[serde(default)]
    pub snapshot_policy: MemorySnapshotPolicy,
    #[serde(default)]
    pub dependency_policy: ContextDependencyPolicy,
    /// When false, `series_id = None` standalone batches skip memory retrieval completely.
    #[serde(default = "default_true")]
    pub use_series_memory: bool,
    #[serde(default)]
    pub context_token_budget: Option<u32>,
}

fn default_true() -> bool {
    true
}

fn default_compute_device() -> ComputeDevice {
    ComputeDevice::Auto
}

impl Default for BatchContextConfig {
    fn default() -> Self {
        Self {
            snapshot_policy: MemorySnapshotPolicy::FrozenChapterSnapshot,
            dependency_policy: ContextDependencyPolicy::UseApprovedSnapshot,
            use_series_memory: true,
            context_token_budget: None,
        }
    }
}

/// Complete effective batch configuration stored with the batch manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub processing_mode: BatchProcessingMode,
    /// Maximum pages grouped into one consecutive model-reuse window.
    pub page_window_size: usize,
    /// Maximum active page tasks across the batch (bounded by resource manager; default 1).
    pub max_active_page_tasks: usize,
    /// Maximum automatic attempts per page (first attempt + automatic recovery retries).
    pub max_page_attempts: usize,
    /// Hard total retry budget per page across all stages (prevents nested retry explosion).
    pub total_retry_budget: usize,
    #[serde(default)]
    pub preset: PipelinePreset,
    #[serde(default = "default_compute_device")]
    pub compute_device: ComputeDevice,
    #[serde(default)]
    pub hardware_profile: HardwareProfile,
    #[serde(default)]
    pub source_language: OcrLanguage,
    #[serde(default)]
    pub translation_profile: TranslationProfile,
    #[serde(default)]
    pub translation_model_id: Option<String>,
    #[serde(default)]
    pub failure_policy: BatchFailurePolicy,
    #[serde(default)]
    pub context: BatchContextConfig,
    #[serde(default)]
    pub output_format: PipelineOutputFormat,
    #[serde(default)]
    pub debug_enabled: bool,
    #[serde(default = "default_true")]
    pub cache_enabled: bool,
    #[serde(default = "default_true")]
    pub checkpoint_enabled: bool,
    /// When explicitly enabled, interrupted batches resume automatically on service startup.
    #[serde(default)]
    pub auto_resume_on_start: bool,
    #[serde(default)]
    pub max_consecutive_global_failures: usize,
    #[serde(default)]
    pub archive_limits: ArchiveLimits,
}

impl Default for BatchConfig {
    fn default() -> Self {
        Self {
            schema_version: BATCH_CONFIG_SCHEMA_VERSION,
            processing_mode: BatchProcessingMode::Auto,
            page_window_size: 2,
            max_active_page_tasks: 1,
            max_page_attempts: 2,
            total_retry_budget: 4,
            preset: PipelinePreset::Balanced,
            compute_device: ComputeDevice::Auto,
            hardware_profile: HardwareProfile::Auto,
            source_language: OcrLanguage::Auto,
            translation_profile: TranslationProfile::General,
            translation_model_id: None,
            failure_policy: BatchFailurePolicy::ContinueWithReview,
            context: BatchContextConfig::default(),
            output_format: PipelineOutputFormat::Png,
            debug_enabled: false,
            cache_enabled: true,
            checkpoint_enabled: true,
            auto_resume_on_start: false,
            max_consecutive_global_failures: 2,
            archive_limits: ArchiveLimits::default(),
        }
    }
}

impl BatchConfig {
    pub fn validate(&self) -> BatchResult<()> {
        if self.schema_version != BATCH_CONFIG_SCHEMA_VERSION {
            return Err(BatchError::invalid_config(format!(
                "unsupported batch config schema_version `{}` (expected {BATCH_CONFIG_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if self.processing_mode == BatchProcessingMode::StageByStage {
            return Err(BatchError::invalid_config(
                "StageByStage mode is not supported by the current persistent per-page pipeline engine; use Auto, PageByPage, or Hybrid",
            ));
        }
        if self.page_window_size == 0 || self.page_window_size > 64 {
            return Err(BatchError::invalid_config(
                "page_window_size must be between 1 and 64",
            ));
        }
        if self.max_active_page_tasks == 0 || self.max_active_page_tasks > 4 {
            return Err(BatchError::invalid_config(
                "max_active_page_tasks must be between 1 and 4 (conservative GPU concurrency)",
            ));
        }
        if self.max_page_attempts == 0 || self.max_page_attempts > 5 {
            return Err(BatchError::invalid_config(
                "max_page_attempts must be between 1 and 5",
            ));
        }
        if self.total_retry_budget > 8 {
            return Err(BatchError::invalid_config(
                "total_retry_budget must be <= 8 to prevent nested retry explosion",
            ));
        }
        self.archive_limits.validate()?;
        Ok(())
    }

    /// Resolves the concrete processing mode (`Auto` -> `Hybrid` when window > 1).
    #[must_use]
    pub const fn effective_processing_mode(&self) -> BatchProcessingMode {
        match self.processing_mode {
            BatchProcessingMode::Auto => {
                if self.page_window_size > 1 {
                    BatchProcessingMode::Hybrid
                } else {
                    BatchProcessingMode::PageByPage
                }
            }
            other => other,
        }
    }
}

/// Source selection for multi-image, folder, and archive import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportScanRequest {
    /// Selected files, folders, or `.zip`/`.cbz` archives.
    pub input_paths: Vec<PathBuf>,
    /// Recursively discover chapter folders and archives inside selected folders.
    #[serde(default = "default_true")]
    pub recursive: bool,
    #[serde(default)]
    pub series_id: Option<String>,
    #[serde(default)]
    pub page_order: PageOrderPolicy,
    #[serde(default)]
    pub discovery_limits: DiscoveryLimits,
    #[serde(default)]
    pub archive_limits: ArchiveLimits,
    /// Optional workspace root for staging archive pre-extraction (defaults to service workspace).
    #[serde(default)]
    pub staging_root: Option<PathBuf>,
}

/// Page ordering strategy applied to import candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PageOrderPolicy {
    /// Natural numeric ordering (1, 2, 3, 10, 11) with deterministic Unicode tie-breaks.
    #[default]
    Natural,
    /// File-name lexicographic ordering (same natural comparator, explicit alias for UI).
    FileName,
    /// Preserve ZIP central directory / folder enumeration order.
    ArchiveOrder,
    /// Manual ordering supplied by the user.
    Manual,
}

/// Chapter ordering strategy applied to import candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChapterOrderPolicy {
    /// Deterministic chronology parser (numbers, decimals, Prologue/Extra/Side Story).
    #[default]
    Natural,
    /// File-name lexicographic ordering.
    FileName,
    /// Manual ordering supplied by the user.
    Manual,
}

/// Duplicate handling action for a candidate page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateResolution {
    /// Keep both (default; never deletes automatically).
    #[default]
    KeepBoth,
    /// Skip importing the duplicate candidate.
    SkipDuplicate,
    /// Reuse compatible existing page (keeps existing page identity and artifacts).
    ReuseExistingPage,
    /// Replace page source after confirmation (requires explicit commit flag and invalidates stale artifacts).
    ReplaceSource,
}

/// Export archive/folder format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    #[default]
    Folder,
    Zip,
    Cbz,
}

impl ExportFormat {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Zip => "zip",
            Self::Cbz => "cbz",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "zip" => Self::Zip,
            "cbz" => Self::Cbz,
            _ => Self::Folder,
        }
    }
}

/// Policy for chapters with failed/missing pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExportPolicy {
    /// Default: export only technically valid eligible chapters (Ready / ReviewRequired).
    #[default]
    OnlyEligible,
    /// Explicit partial export: failed/missing pages fall back to their unmodified original image.
    FailedPagesAsOriginal,
    /// Explicit partial export: export only successful pages (manifest lists missing pages).
    SuccessfulPagesOnly,
}

impl ExportPolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnlyEligible => "only_eligible",
            Self::FailedPagesAsOriginal => "failed_pages_as_original",
            Self::SuccessfulPagesOnly => "successful_pages_only",
        }
    }
}

/// Safe deterministic output filename policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExportFilenamePolicy {
    /// `001.png`, `002.png`, ... (zero-padded width = max(3, digits(page_count))).
    #[default]
    Sequential,
    /// Sanitized original filename (extension follows actual output format).
    OriginalFilename,
    /// `<prefix>_001.png`.
    CustomPrefix { prefix: String },
}

/// ZIP entry compression selection (benchmarked; images are already compressed so Stored is default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveCompression {
    /// Store entries without recompressing PNG/JPEG/WebP data (fast, low CPU, deterministic).
    #[default]
    Stored,
    /// Deflate entries (useful for uncompressed synthetic or BMP-like payloads; slower on PNG).
    Deflate,
}

/// Export preferences embedded in the batch manifest for future publication integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchExportPreference {
    #[serde(default)]
    pub default_format: ExportFormat,
    #[serde(default)]
    pub filename_policy: ExportFilenamePolicy,
    #[serde(default)]
    pub compression: ArchiveCompression,
    #[serde(default)]
    pub policy: ExportPolicy,
}

impl Default for BatchExportPreference {
    fn default() -> Self {
        Self {
            default_format: ExportFormat::Zip,
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Stored,
            policy: ExportPolicy::OnlyEligible,
        }
    }
}

/// Default workspace layout for batch staging, immutable assets, snapshots, and exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchWorkspacePaths {
    pub batch_root: PathBuf,
    pub staging_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub snapshots_dir: PathBuf,
    pub exports_dir: PathBuf,
}

impl BatchWorkspacePaths {
    #[must_use]
    pub fn under_root(root: &Path) -> Self {
        let batch_root = root.join("batch");
        Self {
            staging_dir: batch_root.join("staging"),
            assets_dir: batch_root.join("assets"),
            snapshots_dir: batch_root.join("snapshots"),
            exports_dir: batch_root.join("exports"),
            batch_root,
        }
    }

    pub fn ensure_dirs(&self) -> BatchResult<()> {
        for dir in [
            &self.batch_root,
            &self.staging_dir,
            &self.assets_dir,
            &self.snapshots_dir,
            &self.exports_dir,
        ] {
            std::fs::create_dir_all(dir).map_err(|e| BatchError::io(dir, &e))?;
        }
        Ok(())
    }
}

/// Queries real free disk space for the volume containing `path` using `sysinfo`.
#[must_use]
pub fn available_disk_space_bytes(path: &Path) -> Option<u64> {
    let probe = if path.exists() {
        path.to_path_buf()
    } else {
        path.ancestors()
            .find(|p| p.exists())
            .map(Path::to_path_buf)?
    };
    let probe_canonical = std::fs::canonicalize(&probe).unwrap_or(probe);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64)> = None;
    for disk in &disks {
        let mount = disk.mount_point();
        if probe_canonical.starts_with(mount) {
            let len = mount.as_os_str().len();
            if best.is_none_or(|(best_len, _)| len > best_len) {
                best = Some((len, disk.available_space()));
            }
        }
    }
    best.map(|(_, bytes)| bytes)
}
