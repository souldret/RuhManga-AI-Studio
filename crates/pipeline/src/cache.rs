//! Persistent stage-level cache with dependency-specific canonical SHA-256 cache keys,
//! artifact integrity verification on hit, failed-result exclusion, and review preservation (Phase O).
//!
//! Architectural distinction:
//! - `TranslationCache` (Task 007) caches individual translated text strings across different pages.
//! - `PipelineStageCache` (Task 010) caches verified stage artifact bundles (e.g. DetectionResult,
//!   SegmentationResult + masks, OcrResult, TranslationResult, CleanerResult + patches, TypesettingResult)
//!   strictly scoped to each stage's real upstream dependencies!

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::checkpoint::{sha256_file, write_bytes_atomically};
use crate::config::sha256_hex;
use crate::error::{PipelineError, PipelineResultError};
use crate::progress::now_unix_ms;
use crate::stage::{PipelineStage, StageStatus};
use crate::types::{PIPELINE_SCHEMA_VERSION, StageArtifactRef, validate_safe_relative_path};

/// Dependency-specific canonical inputs hashed into a stage's cache key.
///
/// Every stage fills ONLY the fields that actually influence its output:
/// - Font change updates `font_identity` ONLY on `Typeset`, NEVER invalidating `Detect`/`Segment`/`Recognize`/`Translate`/`Clean`!
/// - Glossary/prompt/context changes update ONLY `Translate` (and downstream via `input_artifact_hashes`)!
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageCacheKeyInputs {
    pub schema_version: u32,
    pub stage: PipelineStage,
    pub stage_impl_version: String,
    pub engine_version: String,
    pub source_image_fingerprint: String,
    pub stage_config_json: String,
    pub input_artifact_hashes: BTreeMap<String, String>,
    pub model_identity: Option<String>,
    pub model_revision: Option<String>,
    pub model_sha256: Option<String>,
    pub runtime_compat: Option<String>,
    pub prompt_version: Option<String>,
    pub glossary_sha256: Option<String>,
    pub context_fingerprint: Option<String>,
    pub font_identity: Option<String>,
}

impl StageCacheKeyInputs {
    /// Computes deterministic 64-char SHA-256 cache key via canonical JSON serialization.
    pub fn compute_key(&self) -> PipelineResultError<String> {
        let bytes = serde_json::to_vec(self).map_err(|e| {
            PipelineError::invalid_config(format!("serialize cache key failed: {e}"))
        })?;
        Ok(sha256_hex(&bytes))
    }
}

/// Stored stage cache entry (`cache/<stage>/<cache_key>/entry.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageCacheEntry {
    pub schema_version: u32,
    pub cache_key: String,
    pub stage: PipelineStage,
    pub source_image_fingerprint: String,
    pub created_unix_ms: u64,
    pub completion_status: StageStatus,
    pub review_required_regions: usize,
    pub model_identity: Option<String>,
    pub model_revision: Option<String>,
    pub font_identity: Option<String>,
    /// Files stored inside `cache/<stage>/<cache_key>/files/` with relative paths inside `files/`.
    pub artifacts: Vec<StageArtifactRef>,
}

/// Default bounded retention policy for the persistent pipeline stage cache (Task 018).
///
/// Stage cache entries are fully regenerable artifacts; user jobs, checkpoints and outputs are
/// stored separately and are NEVER touched by cache retention.
pub const DEFAULT_STAGE_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
pub const DEFAULT_STAGE_CACHE_MAX_AGE_DAYS: u64 = 30;

/// Bounded disk retention policy for `PipelineStageCache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageCacheRetentionPolicy {
    /// Maximum total bytes across all cache stage entries before oldest entries are evicted.
    pub max_total_bytes: u64,
    /// Maximum age of a cache entry; `0` disables age-based expiry.
    pub max_age_days: u64,
}

impl Default for StageCacheRetentionPolicy {
    fn default() -> Self {
        Self {
            max_total_bytes: DEFAULT_STAGE_CACHE_MAX_BYTES,
            max_age_days: DEFAULT_STAGE_CACHE_MAX_AGE_DAYS,
        }
    }
}

/// Minimal metadata needed for retention decisions (kept separate from full entry validation).
#[derive(Debug, Deserialize)]
struct CacheEntryRetentionMeta {
    created_unix_ms: u64,
}

struct RetentionCandidate {
    path: PathBuf,
    created_unix_ms: u64,
    size_bytes: u64,
    protected: bool,
}

/// Persistent local filesystem stage cache store with bounded disk retention.
#[derive(Debug, Clone)]
pub struct PipelineStageCache {
    root_dir: PathBuf,
    retention: StageCacheRetentionPolicy,
}

impl PipelineStageCache {
    #[must_use]
    pub fn new(root_dir: PathBuf) -> Self {
        Self {
            root_dir,
            retention: StageCacheRetentionPolicy::default(),
        }
    }

    /// Creates a stage cache with an explicit bounded retention policy.
    #[must_use]
    pub fn with_retention(root_dir: PathBuf, retention: StageCacheRetentionPolicy) -> Self {
        Self {
            root_dir,
            retention,
        }
    }

    #[must_use]
    pub fn retention_policy(&self) -> StageCacheRetentionPolicy {
        self.retention
    }

    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn entry_dir(&self, stage: PipelineStage, cache_key: &str) -> PathBuf {
        self.root_dir.join(stage.as_str()).join(cache_key)
    }

    /// Looks up `cache_key` for `stage`, verifying EVERY cached artifact file's SHA-256 before
    /// returning a hit! Corrupted or incomplete entries return `Ok(None)` (forcing clean recompute).
    pub fn lookup_verified(
        &self,
        stage: PipelineStage,
        cache_key: &str,
        expected_source_fingerprint: &str,
    ) -> PipelineResultError<Option<(StageCacheEntry, PathBuf)>> {
        let dir = self.entry_dir(stage, cache_key);
        let entry_path = dir.join("entry.json");
        if !entry_path.is_file() {
            return Ok(None);
        }
        let raw = match fs::read_to_string(&entry_path) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };
        let entry: StageCacheEntry = match serde_json::from_str(&raw) {
            Ok(e) => e,
            Err(_) => return Ok(None),
        };
        if entry.schema_version != PIPELINE_SCHEMA_VERSION
            || entry.cache_key != cache_key
            || entry.stage != stage
            || entry.source_image_fingerprint != expected_source_fingerprint
            || !entry.completion_status.is_usable()
        {
            return Ok(None);
        }

        let files_dir = dir.join("files");
        let Ok(canon_files) = fs::canonicalize(&files_dir) else {
            return Ok(None);
        };
        for art in &entry.artifacts {
            if validate_safe_relative_path(&art.relative_path).is_err() {
                return Ok(None);
            }
            let full = files_dir.join(&art.relative_path);
            let Ok(canon_full) = fs::canonicalize(&full) else {
                return Ok(None);
            };
            if !canon_full.starts_with(&canon_files) {
                return Ok(None);
            }
            let Ok((actual_sha, actual_size)) = sha256_file(&canon_full) else {
                return Ok(None);
            };
            if actual_sha != art.sha256 || actual_size != art.size_bytes {
                // Corrupted cache entry -> never accept as hit!
                return Ok(None);
            }
        }

        Ok(Some((entry, files_dir)))
    }

    /// Materializes a verified cache hit into `dest_gen_dir` (preserving directory structure).
    pub fn restore_hit_to_generation(
        entry: &StageCacheEntry,
        cache_files_dir: &Path,
        dest_gen_dir: &Path,
    ) -> PipelineResultError<()> {
        fs::create_dir_all(dest_gen_dir).map_err(|e| PipelineError::from_io(dest_gen_dir, &e))?;
        for art in &entry.artifacts {
            validate_safe_relative_path(&art.relative_path)?;
            let src = cache_files_dir.join(&art.relative_path);
            let dst = dest_gen_dir.join(&art.relative_path);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| PipelineError::from_io(parent, &e))?;
            }
            fs::copy(&src, &dst).map_err(|e| PipelineError::from_io(&dst, &e))?;
        }
        Ok(())
    }

    /// Stores a **completed** stage generation's artifacts into the cache (NEVER caches failed outputs!).
    #[allow(clippy::too_many_arguments)]
    pub fn store_from_generation(
        &self,
        stage: PipelineStage,
        cache_key: &str,
        source_image_fingerprint: &str,
        completion_status: StageStatus,
        review_required_regions: usize,
        model_identity: Option<String>,
        model_revision: Option<String>,
        font_identity: Option<String>,
        src_gen_dir: &Path,
    ) -> PipelineResultError<()> {
        if !completion_status.is_usable() {
            // Strict rule: failed/cancelled/interrupted stage outputs are NEVER cached!
            return Ok(());
        }
        let dir = self.entry_dir(stage, cache_key);
        let files_dir = dir.join("files");
        fs::create_dir_all(&files_dir).map_err(|e| PipelineError::from_io(&files_dir, &e))?;

        let mut artifacts = Vec::new();
        copy_gen_files_recursive(src_gen_dir, src_gen_dir, &files_dir, &mut artifacts)?;
        artifacts.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));

        let entry = StageCacheEntry {
            schema_version: PIPELINE_SCHEMA_VERSION,
            cache_key: cache_key.to_owned(),
            stage,
            source_image_fingerprint: source_image_fingerprint.to_owned(),
            created_unix_ms: now_unix_ms(),
            completion_status,
            review_required_regions,
            model_identity,
            model_revision,
            font_identity,
            artifacts,
        };
        let bytes = serde_json::to_vec_pretty(&entry).map_err(|e| {
            PipelineError::invalid_config(format!("serialize StageCacheEntry failed: {e}"))
        })?;
        write_bytes_atomically(&dir.join("entry.json"), &bytes)?;
        // Bounded retention: best-effort eviction of oldest/expired regenerable cache entries.
        match self.prune_to_retention(Some((stage, cache_key))) {
            Ok(removed) if removed > 0 => {
                warn!(
                    removed_entries = removed,
                    max_total_bytes = self.retention.max_total_bytes,
                    "evicted old pipeline stage cache entries to stay within retention budget"
                );
            }
            Ok(_) => {}
            Err(err) => {
                warn!(error = %err, "pipeline stage cache retention prune failed (non-fatal)");
            }
        }
        Ok(())
    }

    /// Evicts expired entries and oldest entries until total cache size is within the configured
    /// budget. Only recognized cache entries (`<root>/<stage>/<key>/entry.json`) are removed;
    /// the entry identified by `protect` is never evicted. Returns number of removed entries.
    pub fn prune_to_retention(
        &self,
        protect: Option<(PipelineStage, &str)>,
    ) -> PipelineResultError<usize> {
        let now_ms = now_unix_ms();
        let age_cutoff_ms = if self.retention.max_age_days > 0 {
            Some(
                self.retention
                    .max_age_days
                    .saturating_mul(24)
                    .saturating_mul(60)
                    .saturating_mul(60)
                    .saturating_mul(1000),
            )
        } else {
            None
        };

        let mut candidates: Vec<RetentionCandidate> = Vec::new();
        let Ok(stage_dirs) = fs::read_dir(&self.root_dir) else {
            return Ok(0);
        };
        for stage_entry in stage_dirs.flatten() {
            let stage_path = stage_entry.path();
            let Ok(stage_meta) = fs::symlink_metadata(&stage_path) else {
                continue;
            };
            if !stage_meta.file_type().is_dir() {
                continue;
            }
            let stage_name = stage_entry.file_name().to_string_lossy().into_owned();
            let Ok(key_dirs) = fs::read_dir(&stage_path) else {
                continue;
            };
            for key_entry in key_dirs.flatten() {
                let key_path = key_entry.path();
                let Ok(key_meta) = fs::symlink_metadata(&key_path) else {
                    continue;
                };
                if !key_meta.file_type().is_dir() {
                    continue;
                }
                let entry_json = key_path.join("entry.json");
                let Ok(raw) = fs::read_to_string(&entry_json) else {
                    continue;
                };
                let Ok(meta) = serde_json::from_str::<CacheEntryRetentionMeta>(&raw) else {
                    continue;
                };
                let key_name = key_entry.file_name().to_string_lossy().into_owned();
                let protected = protect.is_some_and(|(p_stage, p_key)| {
                    p_stage.as_str() == stage_name && p_key == key_name
                });
                let size_bytes = dir_size_bytes(&key_path);
                candidates.push(RetentionCandidate {
                    path: key_path,
                    created_unix_ms: meta.created_unix_ms,
                    size_bytes,
                    protected,
                });
            }
        }

        let mut removed = 0usize;
        let mut total_bytes: u64 = candidates.iter().map(|c| c.size_bytes).sum();

        // 1) Age-based expiry (never evicts the entry that was just written).
        if let Some(max_age_ms) = age_cutoff_ms {
            for cand in &candidates {
                if cand.protected {
                    continue;
                }
                let expired = now_ms.saturating_sub(cand.created_unix_ms) > max_age_ms;
                if expired && fs::remove_dir_all(&cand.path).is_ok() {
                    total_bytes = total_bytes.saturating_sub(cand.size_bytes);
                    removed += 1;
                }
            }
        }

        // 2) Size-based eviction of oldest surviving entries until total <= max_total_bytes.
        if self.retention.max_total_bytes > 0 && total_bytes > self.retention.max_total_bytes {
            let mut survivors: Vec<&RetentionCandidate> =
                candidates.iter().filter(|c| c.path.is_dir()).collect();
            survivors.sort_by(|a, b| {
                a.created_unix_ms
                    .cmp(&b.created_unix_ms)
                    .then_with(|| a.path.cmp(&b.path))
            });
            for cand in survivors {
                if total_bytes <= self.retention.max_total_bytes {
                    break;
                }
                if cand.protected {
                    continue;
                }
                if fs::remove_dir_all(&cand.path).is_ok() {
                    total_bytes = total_bytes.saturating_sub(cand.size_bytes);
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    /// Total size in bytes of all entries currently stored under this cache root.
    #[must_use]
    pub fn total_size_bytes(&self) -> u64 {
        let Ok(stage_dirs) = fs::read_dir(&self.root_dir) else {
            return 0;
        };
        let mut total = 0u64;
        for stage_entry in stage_dirs.flatten() {
            let stage_path = stage_entry.path();
            let Ok(meta) = fs::symlink_metadata(&stage_path) else {
                continue;
            };
            if !meta.file_type().is_dir() {
                continue;
            }
            let Ok(key_dirs) = fs::read_dir(&stage_path) else {
                continue;
            };
            for key_entry in key_dirs.flatten() {
                let key_path = key_entry.path();
                if key_path.join("entry.json").is_file() {
                    total = total.saturating_add(dir_size_bytes(&key_path));
                }
            }
        }
        total
    }
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            total = total.saturating_add(dir_size_bytes(&path));
        } else if meta.file_type().is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

fn copy_gen_files_recursive(
    root: &Path,
    cur: &Path,
    dst_root: &Path,
    out: &mut Vec<StageArtifactRef>,
) -> PipelineResultError<()> {
    if !cur.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(cur).map_err(|e| PipelineError::from_io(cur, &e))? {
        let entry = entry.map_err(|e| PipelineError::from_io(cur, &e))?;
        let path = entry.path();
        if path.is_dir() {
            copy_gen_files_recursive(root, &path, dst_root, out)?;
        } else if path.is_file() {
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if fname.starts_with('.') || fname == "commit.json" {
                continue;
            }
            let rel = path.strip_prefix(root).map_err(|e| {
                PipelineError::invalid_input(format!("cache copy relative path error: {e}"))
            })?;
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            validate_safe_relative_path(&rel_str)?;
            let dst = dst_root.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| PipelineError::from_io(parent, &e))?;
            }
            fs::copy(&path, &dst).map_err(|e| PipelineError::from_io(&dst, &e))?;
            let (sha, size) = sha256_file(&dst)?;
            out.push(StageArtifactRef {
                name: fname.to_owned(),
                relative_path: rel_str,
                sha256: sha,
                size_bytes: size,
            });
        }
    }
    Ok(())
}
