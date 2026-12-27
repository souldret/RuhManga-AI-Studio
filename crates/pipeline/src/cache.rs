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

/// Persistent local filesystem stage cache store.
#[derive(Debug, Clone)]
pub struct PipelineStageCache {
    root_dir: PathBuf,
}

impl PipelineStageCache {
    #[must_use]
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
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
        Ok(())
    }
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
