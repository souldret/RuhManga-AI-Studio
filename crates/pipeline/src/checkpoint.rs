//! Generation-scoped persistent checkpoints, SHA-256 artifact verification, safe
//! temp-file + commit-marker publication on Windows, corrupted-checkpoint recovery,
//! and PID-tracked job file locking without killing foreign processes (Phases L, M).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{PipelineError, PipelineResultError};
use crate::progress::now_unix_ms;
use crate::stage::PipelineStage;
use crate::types::{
    CheckpointRecord, JobManifest, JobState, PIPELINE_SCHEMA_VERSION, StageArtifactRef,
    validate_safe_relative_path,
};

/// Metadata stored inside `jobs/<job-id>/job.lock` to prevent concurrent writers safely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobLockInfo {
    pub job_id: String,
    pub pid: u32,
    pub acquired_unix_ms: u64,
    pub stale_after_ms: u64,
}

/// RAII exclusive writer lock for a single job workspace.
///
/// Uses atomic `OpenOptions::create_new(true)` so two concurrent writers cannot acquire the same job.
/// Never kills foreign OS processes; recovers only demonstrably stale locks (expired TTL and dead PID).
#[derive(Debug)]
pub struct JobLockGuard {
    lock_path: PathBuf,
    info: JobLockInfo,
}

impl JobLockGuard {
    pub const DEFAULT_STALE_TTL_MS: u64 = 15 * 60 * 1000; // 15 minutes

    /// Acquires the exclusive writer lock for `job_dir`, rejecting concurrent live writers cleanly.
    pub fn acquire(job_dir: &Path, job_id: &str, stale_ttl_ms: u64) -> PipelineResultError<Self> {
        fs::create_dir_all(job_dir).map_err(|e| PipelineError::from_io(job_dir, &e))?;
        let lock_path = job_dir.join("job.lock");

        let info = JobLockInfo {
            job_id: job_id.to_owned(),
            pid: std::process::id(),
            acquired_unix_ms: now_unix_ms(),
            stale_after_ms: stale_ttl_ms.max(100),
        };

        for attempt in 0..2 {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let payload = serde_json::to_vec_pretty(&info).map_err(|e| {
                        PipelineError::invalid_config(format!("serialize lock failed: {e}"))
                    })?;
                    f.write_all(&payload)
                        .and_then(|()| f.sync_all())
                        .map_err(|e| PipelineError::from_io(&lock_path, &e))?;
                    return Ok(Self { lock_path, info });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if attempt == 0 && is_lock_demonstrably_stale(&lock_path) {
                        // Safe stale-lock cleanup (never touches any OS process!).
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    let existing_detail = fs::read_to_string(&lock_path)
                        .unwrap_or_else(|_| "unreadable lock".to_owned());
                    return Err(PipelineError::job_conflict(
                        job_id,
                        format!(
                            "job `{job_id}` is already locked by an active writer ({existing_detail})"
                        ),
                    ));
                }
                Err(err) => return Err(PipelineError::from_io(&lock_path, &err)),
            }
        }

        Err(PipelineError::job_conflict(
            job_id,
            format!("failed to acquire exclusive lock for job `{job_id}`"),
        ))
    }

    #[must_use]
    pub fn info(&self) -> &JobLockInfo {
        &self.info
    }
}

impl Drop for JobLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

/// Checks whether an existing `job.lock` is demonstrably stale (expired age AND not our live process).
fn is_lock_demonstrably_stale(lock_path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(lock_path) else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<JobLockInfo>(&raw) else {
        // Corrupted empty/garbage lock file older than 5s can be recovered safely.
        return fs::metadata(lock_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d.as_secs() >= 5);
    };
    let now = now_unix_ms();
    let age_ms = now.saturating_sub(info.acquired_unix_ms);
    if age_ms <= info.stale_after_ms {
        return false;
    }
    // Never treat our own live process PID as stale.
    info.pid != std::process::id()
}

/// Streaming SHA-256 of any local file (never loads giant files into RAM).
pub fn sha256_file(path: &Path) -> PipelineResultError<(String, u64)> {
    let f = File::open(path).map_err(|e| PipelineError::from_io(path, &e))?;
    let mut reader = BufReader::new(f);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| PipelineError::from_io(path, &e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok((hex, total))
}

/// Safe write-temp + sync_all + replace helper for JSON manifests & state files on Windows.
///
/// Note on Windows durability: `File::sync_all` flushes file data to the OS/filesystem cache;
/// directory entry rename durability still depends on NTFS journaling and storage write-cache policy.
pub fn write_bytes_atomically(dest: &Path, bytes: &[u8]) -> PipelineResultError<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| PipelineError::from_io(parent, &e))?;
    }
    let fname = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact");
    let tmp = dest.with_file_name(format!(".{fname}.tmp-{}", now_unix_ms()));
    {
        let mut f = File::create(&tmp).map_err(|e| PipelineError::from_io(&tmp, &e))?;
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| PipelineError::from_io(&tmp, &e))?;
    }

    // Windows safe replacement: rename directly if dest missing, else backup -> rename -> cleanup.
    if !dest.exists() {
        fs::rename(&tmp, dest).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            PipelineError::from_io(dest, &e)
        })?;
        return Ok(());
    }

    let backup = dest.with_file_name(format!(".{fname}.bak-{}", now_unix_ms()));
    let _ = fs::remove_file(&backup);
    fs::rename(dest, &backup).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        PipelineError::from_io(dest, &e)
    })?;
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::rename(&backup, dest);
        let _ = fs::remove_file(&tmp);
        return Err(PipelineError::from_io(dest, &err));
    }
    let _ = fs::remove_file(&backup);
    Ok(())
}

/// Persists `job.json` safely.
pub fn save_job_manifest(job_dir: &Path, manifest: &JobManifest) -> PipelineResultError<()> {
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|e| PipelineError::invalid_config(format!("serialize JobManifest failed: {e}")))?;
    write_bytes_atomically(&job_dir.join("job.json"), &bytes)
}

/// Loads and validates `job.json`.
pub fn load_job_manifest(job_dir: &Path) -> PipelineResultError<JobManifest> {
    let path = job_dir.join("job.json");
    let raw = fs::read_to_string(&path).map_err(|e| PipelineError::from_io(&path, &e))?;
    let parsed: JobManifest = serde_json::from_str(&raw).map_err(|e| {
        PipelineError::checkpoint_corrupted(format!("corrupted job.json `{}`: {e}", path.display()))
    })?;
    if parsed.schema_version != PIPELINE_SCHEMA_VERSION {
        return Err(PipelineError::checkpoint_corrupted(format!(
            "unsupported job.json schema_version `{}`",
            parsed.schema_version
        )));
    }
    Ok(parsed)
}

/// Persists `state.json` safely.
pub fn save_job_state(job_dir: &Path, state: &JobState) -> PipelineResultError<()> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| PipelineError::invalid_config(format!("serialize JobState failed: {e}")))?;
    write_bytes_atomically(&job_dir.join("state.json"), &bytes)
}

/// Loads and validates `state.json`.
pub fn load_job_state(job_dir: &Path) -> PipelineResultError<JobState> {
    let path = job_dir.join("state.json");
    let raw = fs::read_to_string(&path).map_err(|e| PipelineError::from_io(&path, &e))?;
    let parsed: JobState = serde_json::from_str(&raw).map_err(|e| {
        PipelineError::checkpoint_corrupted(format!(
            "corrupted state.json `{}`: {e}",
            path.display()
        ))
    })?;
    if parsed.schema_version != PIPELINE_SCHEMA_VERSION {
        return Err(PipelineError::checkpoint_corrupted(format!(
            "unsupported state.json schema_version `{}`",
            parsed.schema_version
        )));
    }
    Ok(parsed)
}

/// Returns the generation directory for a stage (`artifacts/<stage>/gen-<N>/`).
#[must_use]
pub fn stage_generation_dir(job_dir: &Path, stage: PipelineStage, generation: u64) -> PathBuf {
    job_dir
        .join("artifacts")
        .join(stage.as_str())
        .join(format!("gen-{generation:04}"))
}

/// Returns the checkpoint file path for a specific stage generation (`checkpoints/<stage>-gen-<N>.json`).
#[must_use]
pub fn stage_checkpoint_path(job_dir: &Path, stage: PipelineStage, generation: u64) -> PathBuf {
    job_dir
        .join("checkpoints")
        .join(format!("{}-gen-{generation:04}.json", stage.as_str()))
}

/// Computes `StageArtifactRef` records for every file recursively inside `gen_dir` (relative to `job_dir`).
pub fn collect_generation_artifacts(
    job_dir: &Path,
    gen_dir: &Path,
) -> PipelineResultError<Vec<StageArtifactRef>> {
    let mut files = Vec::new();
    collect_files_recursive(gen_dir, &mut files)?;
    files.sort();

    let mut refs = Vec::with_capacity(files.len());
    for full in files {
        // Skip temporary staging files (`.tmp-*`).
        if full
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
        {
            continue;
        }
        let rel = full
            .strip_prefix(job_dir)
            .map_err(|e| PipelineError::invalid_input(format!("artifact outside job_dir: {e}")))?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        validate_safe_relative_path(&rel_str)?;
        let (sha, size_bytes) = sha256_file(&full)?;
        let name = full
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("artifact")
            .to_owned();
        refs.push(StageArtifactRef {
            name,
            relative_path: rel_str,
            sha256: sha,
            size_bytes,
        });
    }
    Ok(refs)
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> PipelineResultError<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(|e| PipelineError::from_io(dir, &e))? {
        let entry = entry.map_err(|e| PipelineError::from_io(dir, &e))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// Commits a stage checkpoint atomically AFTER all generation artifacts are written & hashed:
/// 1. Writes `gen-<N>/commit.json` marker.
/// 2. Writes `checkpoints/<stage>-gen-<N>.json`.
/// 3. Updates `checkpoints/<stage>-latest.json` pointer.
pub fn commit_stage_checkpoint(
    job_dir: &Path,
    record: &CheckpointRecord,
) -> PipelineResultError<()> {
    let gen_dir = stage_generation_dir(job_dir, record.stage, record.generation);
    let commit_marker = gen_dir.join("commit.json");
    let marker_payload = serde_json::json!({
        "schema_version": PIPELINE_SCHEMA_VERSION,
        "checkpoint_id": record.checkpoint_id,
        "generation": record.generation,
        "stage": record.stage,
        "timestamp_unix_ms": record.timestamp_unix_ms,
        "artifact_count": record.output_artifacts.len(),
    });
    let marker_bytes = serde_json::to_vec_pretty(&marker_payload).map_err(|e| {
        PipelineError::invalid_config(format!("serialize commit marker failed: {e}"))
    })?;
    write_bytes_atomically(&commit_marker, &marker_bytes)?;

    let cp_bytes = serde_json::to_vec_pretty(record).map_err(|e| {
        PipelineError::invalid_config(format!("serialize CheckpointRecord failed: {e}"))
    })?;
    write_bytes_atomically(
        &stage_checkpoint_path(job_dir, record.stage, record.generation),
        &cp_bytes,
    )?;
    write_bytes_atomically(
        &job_dir
            .join("checkpoints")
            .join(format!("{}-latest.json", record.stage.as_str())),
        &cp_bytes,
    )?;
    Ok(())
}

/// Verifies a checkpoint's schema, source fingerprint, commit marker, and EVERY artifact SHA-256!
///
/// Rejects incomplete generations (missing `commit.json`), tampered files, missing files,
/// path traversal, and mismatched source fingerprints.
pub fn verify_stage_checkpoint(
    job_dir: &Path,
    cp: &CheckpointRecord,
    expected_source_fingerprint: &str,
    expected_source_file_sha256: &str,
) -> PipelineResultError<()> {
    if cp.schema_version != PIPELINE_SCHEMA_VERSION {
        return Err(PipelineError::checkpoint_corrupted(format!(
            "unsupported checkpoint schema_version `{}` for stage `{}`",
            cp.schema_version, cp.stage
        )));
    }
    if cp.source_fingerprint != expected_source_fingerprint
        || cp.source_file_sha256 != expected_source_file_sha256
    {
        return Err(PipelineError::source_mismatch(format!(
            "checkpoint `{}` source fingerprint does not match active source image",
            cp.checkpoint_id
        )));
    }

    let gen_dir = stage_generation_dir(job_dir, cp.stage, cp.generation);
    let commit_marker = gen_dir.join("commit.json");
    if !commit_marker.is_file() {
        return Err(PipelineError::checkpoint_corrupted(format!(
            "incomplete artifact generation for stage `{}` gen-{:04}: missing commit.json",
            cp.stage, cp.generation
        )));
    }

    let canon_job = fs::canonicalize(job_dir).map_err(|e| PipelineError::from_io(job_dir, &e))?;
    for art in &cp.output_artifacts {
        validate_safe_relative_path(&art.relative_path)?;
        let full = job_dir.join(&art.relative_path);
        if !full.is_file() {
            return Err(PipelineError::checkpoint_corrupted(format!(
                "checkpoint `{}` missing artifact `{}`",
                cp.checkpoint_id, art.relative_path
            )));
        }
        let canon_full = fs::canonicalize(&full).map_err(|e| PipelineError::from_io(&full, &e))?;
        if !canon_full.starts_with(&canon_job) {
            return Err(PipelineError::checkpoint_corrupted(format!(
                "artifact `{}` escapes job workspace",
                art.relative_path
            )));
        }
        let (actual_sha, actual_size) = sha256_file(&canon_full)?;
        if actual_sha != art.sha256 || actual_size != art.size_bytes {
            return Err(PipelineError::checkpoint_corrupted(format!(
                "checksum mismatch on artifact `{}` (expected {} / {} B, got {} / {} B)",
                art.relative_path, art.sha256, art.size_bytes, actual_sha, actual_size
            )));
        }
    }

    Ok(())
}

/// Loads the newest **verified** checkpoint for `stage`, automatically falling back to an earlier
/// valid generation if the newest checkpoint or its generation artifacts were corrupted/interrupted!
pub fn load_latest_valid_checkpoint(
    job_dir: &Path,
    stage: PipelineStage,
    expected_source_fingerprint: &str,
    expected_source_file_sha256: &str,
) -> Option<(CheckpointRecord, Option<String>)> {
    let cp_dir = job_dir.join("checkpoints");
    if !cp_dir.is_dir() {
        return None;
    }
    let prefix = format!("{}-gen-", stage.as_str());
    let mut candidates: Vec<(u64, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&cp_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.starts_with(&prefix)
                && name.ends_with(".json")
            {
                let num_part = &name[prefix.len()..name.len() - 5];
                if let Ok(gen_num) = num_part.parse::<u64>() {
                    candidates.push((gen_num, path));
                }
            }
        }
    }
    // Check newest generation first, falling back to older valid generations cleanly!
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));

    let mut corruption_note: Option<String> = None;
    for (idx, (gen_num, path)) in candidates.into_iter().enumerate() {
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                if idx == 0 {
                    corruption_note = Some(format!(
                        "newest checkpoint gen-{gen_num:04} unreadable ({e}); checking previous generation"
                    ));
                }
                continue;
            }
        };
        let cp: CheckpointRecord = match serde_json::from_str(&raw) {
            Ok(c) => c,
            Err(e) => {
                if idx == 0 {
                    corruption_note = Some(format!(
                        "newest checkpoint gen-{gen_num:04} JSON corrupted ({e}); checking previous generation"
                    ));
                }
                continue;
            }
        };
        match verify_stage_checkpoint(
            job_dir,
            &cp,
            expected_source_fingerprint,
            expected_source_file_sha256,
        ) {
            Ok(()) => return Some((cp, corruption_note)),
            Err(e) => {
                if idx == 0 {
                    corruption_note = Some(format!(
                        "newest checkpoint gen-{gen_num:04} failed verification ({e}); checking previous generation"
                    ));
                }
            }
        }
    }
    None
}

/// Computes the next unused generation number for `stage` inside `job_dir`.
#[must_use]
pub fn next_stage_generation(job_dir: &Path, stage: PipelineStage) -> u64 {
    let dir = job_dir.join("artifacts").join(stage.as_str());
    let mut max_gen = 0u64;
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && let Some(num_str) = name.strip_prefix("gen-")
                && let Ok(n) = num_str.parse::<u64>()
            {
                max_gen = max_gen.max(n);
            }
        }
    }
    max_gen + 1
}

/// Computes a deterministic hash map of `{relative_path -> sha256}` from artifact refs.
#[must_use]
pub fn artifact_hash_map(refs: &[StageArtifactRef]) -> BTreeMap<String, String> {
    refs.iter()
        .map(|a| (a.relative_path.clone(), a.sha256.clone()))
        .collect()
}
