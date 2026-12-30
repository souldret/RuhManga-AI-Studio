//! Versioned job, checkpoint, preflight, planning, validation, and result schemas
//! (`schema_version = 1`) for `ruhmanga-pipeline` (Phases D, G, H, K, L, Y, Z).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{PipelineConfig, PipelineOutputFormat, PipelinePreset};
use crate::error::{PipelineError, PipelineErrorRecord, PipelineResultError};
use crate::stage::{DependencyGraph, PipelineStage, StageStatus};

pub const PIPELINE_SCHEMA_VERSION: u32 = 1;

/// Validated, path-traversal-safe unique Job identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct JobId(String);

impl JobId {
    /// Validates an existing job ID string against path traversal, separators, and reserved names.
    pub fn parse(raw: &str) -> PipelineResultError<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 96 {
            return Err(PipelineError::invalid_input(format!(
                "invalid job_id `{raw}` (must be 1..=96 safe characters)"
            )));
        }
        if !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(PipelineError::invalid_input(format!(
                "job_id `{raw}` contains forbidden characters (only ASCII alphanumeric, `-`, `_` allowed)"
            )));
        }
        let upper = trimmed.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "LPT1"
        ) {
            return Err(PipelineError::invalid_input(format!(
                "job_id `{raw}` uses a reserved OS filename"
            )));
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Generates a unique collision-resistant JobId (`job-<unix_ms>-<short_hash>`).
    #[must_use]
    pub fn generate(source_sha256: &str, counter: u64) -> Self {
        let ts = crate::progress::now_unix_ms();
        let short = &source_sha256[..8.min(source_sha256.len())];
        Self(format!("job-{ts}-{short}-{counter:03}"))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Persistent 14-state job lifecycle machine with strict validated transitions (Phase K).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Created,
    Preflighting,
    Queued,
    Running,
    PauseRequested,
    Paused,
    CancelRequested,
    Cancelled,
    Interrupted,
    Completed,
    CompletedWithReview,
    PartiallyCompleted,
    Failed,
    Blocked,
}

impl JobStatus {
    /// Validates whether `self -> next` is a legal state transition.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        if matches!((self, next), (a, b) if a as u8 == b as u8) {
            return true;
        }
        match self {
            Self::Created => matches!(
                next,
                Self::Preflighting
                    | Self::Queued
                    | Self::Running
                    | Self::Blocked
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Preflighting => matches!(
                next,
                Self::Queued | Self::Running | Self::Blocked | Self::Failed | Self::Cancelled
            ),
            Self::Queued => matches!(
                next,
                Self::Running
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Blocked
                    | Self::Failed
            ),
            Self::Running => matches!(
                next,
                Self::PauseRequested
                    | Self::Paused
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Interrupted
                    | Self::Completed
                    | Self::CompletedWithReview
                    | Self::PartiallyCompleted
                    | Self::Failed
                    | Self::Blocked
            ),
            Self::PauseRequested => matches!(
                next,
                Self::Paused
                    | Self::Interrupted
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Failed
            ),
            Self::Paused => matches!(
                next,
                Self::Running | Self::CancelRequested | Self::Cancelled
            ),
            Self::CancelRequested => {
                matches!(next, Self::Cancelled | Self::Interrupted | Self::Failed)
            }
            Self::Interrupted => matches!(
                next,
                Self::Running | Self::Preflighting | Self::Cancelled | Self::Failed
            ),
            Self::Failed | Self::Blocked => {
                matches!(next, Self::Preflighting | Self::Running | Self::Cancelled)
            }
            Self::Cancelled => matches!(next, Self::Preflighting | Self::Running),
            Self::Completed | Self::CompletedWithReview | Self::PartiallyCompleted => {
                // Allowed to re-enter Running on explicit incremental reprocess, or Blocked on source tamper!
                matches!(next, Self::Preflighting | Self::Running | Self::Blocked)
            }
        }
    }

    /// Exit code convention for CLI (`ruhmanga run` / `jobs resume`):
    /// - `0`: `Completed` or `CompletedWithReview`
    /// - `2`: `PartiallyCompleted`
    /// - `3`: `Paused`
    /// - `4`: `Cancelled`
    /// - `1`: `Failed` / `Blocked` / `Interrupted`
    #[must_use]
    pub const fn recommended_exit_code(self) -> u8 {
        match self {
            Self::Completed | Self::CompletedWithReview => 0,
            Self::PartiallyCompleted => 2,
            Self::Paused | Self::PauseRequested => 3,
            Self::Cancelled | Self::CancelRequested => 4,
            _ => 1,
        }
    }
}

/// Input specification for creating or running a pipeline job.
#[derive(Debug, Clone)]
pub struct PipelineRequest {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub config: PipelineConfig,
}

/// Verified identity of a single persisted stage artifact file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageArtifactRef {
    pub name: String,
    /// Relative path inside the job workspace (validated safe against traversal).
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Provenance record distinguishing manually edited artifacts from AI-generated ones (Phase P).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualEditRecord {
    pub edit_id: String,
    pub stage: PipelineStage,
    pub region_id: Option<String>,
    pub description: String,
    pub timestamp_unix_ms: u64,
    pub stale: bool,
    pub stale_reason: Option<String>,
}

/// Persistent checkpoint committed ONLY after artifact generation validation & checksums succeed (Phase L).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub schema_version: u32,
    pub checkpoint_id: String,
    pub generation: u64,
    pub job_id: String,
    pub stage: PipelineStage,
    pub engine_version: String,
    pub stage_version: String,
    pub source_fingerprint: String,
    pub source_file_sha256: String,
    pub effective_configuration_hash: String,
    pub cache_key: String,
    pub input_artifact_hashes: BTreeMap<String, String>,
    pub output_artifacts: Vec<StageArtifactRef>,
    pub model_identity: Option<String>,
    pub model_revision: Option<String>,
    pub font_identity: Option<String>,
    pub completion_status: StageStatus,
    pub review_required_regions: usize,
    pub timestamp_unix_ms: u64,
}

/// Detailed execution metadata for a single stage inside a job (Phase D).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageExecutionRecord {
    pub stage: PipelineStage,
    pub status: StageStatus,
    pub invocation_count: u64,
    pub cache_hit: bool,
    pub cache_key: Option<String>,
    pub active_generation: Option<u64>,
    pub checkpoint_id: Option<String>,
    pub model_identity: Option<String>,
    pub model_revision: Option<String>,
    pub runtime_identity: Option<String>,
    pub requested_device: Option<String>,
    pub effective_provider: Option<String>,
    pub fallback_reason: Option<String>,
    pub start_unix_ms: Option<u64>,
    pub completion_unix_ms: Option<u64>,
    pub duration_ms: f64,
    pub model_load_ms: f64,
    pub checkpoint_write_ms: f64,
    pub warning_count: usize,
    pub error_count: usize,
    pub review_required_regions: usize,
    pub retry_count: usize,
    pub output_verified: bool,
    pub output_artifacts: Vec<StageArtifactRef>,
    pub manual_provenance: bool,
    pub last_error: Option<PipelineErrorRecord>,
}

impl StageExecutionRecord {
    #[must_use]
    pub fn pending(stage: PipelineStage) -> Self {
        Self {
            stage,
            status: StageStatus::Pending,
            invocation_count: 0,
            cache_hit: false,
            cache_key: None,
            active_generation: None,
            checkpoint_id: None,
            model_identity: None,
            model_revision: None,
            runtime_identity: None,
            requested_device: None,
            effective_provider: None,
            fallback_reason: None,
            start_unix_ms: None,
            completion_unix_ms: None,
            duration_ms: 0.0,
            model_load_ms: 0.0,
            checkpoint_write_ms: 0.0,
            warning_count: 0,
            error_count: 0,
            review_required_regions: 0,
            retry_count: 0,
            output_verified: false,
            output_artifacts: Vec::new(),
            manual_provenance: false,
            last_error: None,
        }
    }
}

/// Top-level persistent job manifest (`jobs/<job-id>/job.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobManifest {
    pub schema_version: u32,
    pub job_id: String,
    pub engine_version: String,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    pub source_input_path: PathBuf,
    pub source_local_copy_path: Option<PathBuf>,
    pub target_output_path: PathBuf,
    pub source_file_sha256: String,
    pub source_image_fingerprint: String,
    pub image_width: u32,
    pub image_height: u32,
    pub source_pixel_format: String,
    pub source_file_size_bytes: u64,
    pub effective_configuration_hash: String,
    pub preset: PipelinePreset,
    pub dependency_graph: DependencyGraph,
    pub manual_edits: Vec<ManualEditRecord>,
}

/// Persistent mutable state snapshot (`jobs/<job-id>/state.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobState {
    pub schema_version: u32,
    pub job_id: String,
    pub status: JobStatus,
    pub current_stage: Option<PipelineStage>,
    pub updated_unix_ms: u64,
    pub total_retries: usize,
    pub stages: BTreeMap<PipelineStage, StageExecutionRecord>,
    pub final_output_path: Option<PathBuf>,
    pub final_output_sha256: Option<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<PipelineErrorRecord>,
}

/// Individual preflight readiness check (Phase H).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightCheckItem {
    pub component: String,
    pub required: bool,
    pub ready: bool,
    pub status: String,
    pub detail: String,
    pub remediation: Option<String>,
}

/// Complete preflight report evaluated prior to execution without loading heavy models into VRAM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub schema_version: u32,
    pub ready_to_run: bool,
    pub offline_ready: bool,
    pub requested_device: String,
    pub host_ram_total_bytes: u64,
    pub host_ram_available_bytes: u64,
    pub host_vram_total_bytes: Option<u64>,
    pub host_vram_available_bytes: Option<u64>,
    pub free_disk_space_bytes: Option<u64>,
    pub lama_policy_note: String,
    pub checks: Vec<PreflightCheckItem>,
    pub blocking_issues: Vec<String>,
    pub warnings: Vec<String>,
}

/// Dry-run pipeline execution plan (`ruhmanga pipeline plan --json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelinePlan {
    pub schema_version: u32,
    pub input_path: PathBuf,
    pub image_width: u32,
    pub image_height: u32,
    pub source_file_sha256: String,
    pub effective_configuration_hash: String,
    pub preset: PipelinePreset,
    pub dependency_graph: DependencyGraph,
    pub ordered_stages: Vec<PipelineStage>,
    pub cached_stages: Vec<PipelineStage>,
    pub stages_to_execute: Vec<PipelineStage>,
    pub preflight: PreflightReport,
}

/// Technical final output validation report enforcing ALL 5 mandatory invariants (Phase Y).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinalValidationReport {
    pub schema_version: u32,
    pub passed: bool,
    pub source_image_fingerprint_verified: bool,
    pub original_source_file_unchanged: bool,
    pub final_dimensions_match: bool,
    pub final_format_valid: bool,
    pub region_id_consistency_ok: bool,
    pub invalid_region_mappings: usize,
    pub missing_translation_content_in_committed_layers: usize,
    pub unrendered_cleaned_regions: usize,
    pub outside_allowed_changed_pixels: u64,
    pub protected_pixels_changed: u64,
    pub lossless_pixel_integrity_checked: bool,
    pub final_output_sha256: Option<String>,
    pub issues: Vec<String>,
}

/// Per-region unified status lineage across all stages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineRegionSummary {
    pub detection_id: String,
    pub class_name: String,
    pub parent_bubble_id: Option<String>,
    pub reading_order: Option<usize>,
    pub ocr_status: Option<String>,
    pub translation_status: Option<String>,
    pub cleaning_status: Option<String>,
    pub typesetting_status: Option<String>,
    pub rolled_back: bool,
    pub requires_review: bool,
}

/// Aggregate pipeline statistics (never conflates bubble count with text region count!).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PipelineStatistics {
    pub detected_bubble_regions: usize,
    pub detected_text_regions: usize,
    pub segmented_regions: usize,
    pub recognized_regions: usize,
    pub failed_ocr_regions: usize,
    pub translated_regions: usize,
    pub failed_translation_regions: usize,
    pub cleaned_regions: usize,
    pub failed_cleaning_regions: usize,
    pub rendered_regions: usize,
    pub preserved_regions: usize,
    /// Regions intentionally preserved untouched because they require no translation
    /// (e.g. punctuation-only silence bubbles such as `......`), excluded from unresolved counts.
    #[serde(default)]
    pub intentionally_preserved_regions: usize,
    pub rolled_back_regions: usize,
    pub failed_rendering_regions: usize,
    pub review_required_regions: usize,
    /// Coverage percentage strictly over detected target text regions (never claims undetected text coverage!).
    pub detected_text_coverage_percent: f64,
    pub stage_cache_hits: usize,
    pub stage_executions: usize,
    pub total_retries: usize,
    pub total_wall_ms: f64,
    pub sum_stage_ms: f64,
    pub total_model_load_ms: f64,
    pub total_checkpoint_write_ms: f64,
}

/// Final output summary block inside `PipelineResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineOutputInfo {
    pub path: Option<PathBuf>,
    pub format: PipelineOutputFormat,
    pub width: u32,
    pub height: u32,
    pub sha256: Option<String>,
    pub size_bytes: Option<u64>,
    pub committed: bool,
}

/// Versioned top-level pipeline result manifest (`schema_version = 1`, Phase Z).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineResult {
    pub schema_version: u32,
    pub pipeline_version: String,
    pub job_id: String,
    pub status: JobStatus,
    pub source_language: String,
    pub target_language: String,
    pub preset: PipelinePreset,
    pub source_image_fingerprint: String,
    pub source_file_sha256: String,
    pub effective_configuration_hash: String,
    pub effective_config: PipelineConfig,
    pub statistics: PipelineStatistics,
    pub stages: BTreeMap<PipelineStage, StageExecutionRecord>,
    pub regions: Vec<PipelineRegionSummary>,
    pub validation: Option<FinalValidationReport>,
    pub output: PipelineOutputInfo,
    pub warnings: Vec<String>,
    pub errors: Vec<PipelineErrorRecord>,
    pub known_coverage_note: String,
}

impl PipelineResult {
    pub fn to_pretty_json(&self) -> PipelineResultError<String> {
        serde_json::to_string_pretty(self).map_err(|e| {
            PipelineError::invalid_config(format!("failed to serialize PipelineResult: {e}"))
        })
    }

    pub fn from_json_str(raw: &str) -> PipelineResultError<Self> {
        let parsed: Self = serde_json::from_str(raw).map_err(|e| {
            PipelineError::checkpoint_corrupted(format!("invalid PipelineResult JSON: {e}"))
        })?;
        if parsed.schema_version != PIPELINE_SCHEMA_VERSION {
            return Err(PipelineError::checkpoint_corrupted(format!(
                "unsupported PipelineResult schema_version `{}` (expected {})",
                parsed.schema_version, PIPELINE_SCHEMA_VERSION
            )));
        }
        Ok(parsed)
    }
}

/// Validates that a relative artifact path inside a job/cache directory cannot escape via `..` or root.
pub fn validate_safe_relative_path(rel: &str) -> PipelineResultError<()> {
    if rel.trim().is_empty() {
        return Err(PipelineError::invalid_input(
            "artifact relative path cannot be empty",
        ));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(PipelineError::invalid_input(format!(
            "absolute artifact path `{rel}` is forbidden"
        )));
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PipelineError::invalid_input(format!(
                    "path traversal or root component forbidden in `{rel}`"
                )));
            }
        }
    }
    Ok(())
}
