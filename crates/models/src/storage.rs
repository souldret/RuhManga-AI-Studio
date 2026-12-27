//! Secure local model storage, path containment, status inspection, and verification receipts.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::{ModelError, ModelResult};
use crate::manifest::{ModelFileSpec, ModelManifest, validate_model_id, validate_safe_filename};
use crate::verification::{FileVerificationReport, ModelVerificationReport, verify_model_file};

const RECEIPT_FILENAME: &str = ".verified.json";

/// Local lifecycle state of a registered model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelStatus {
    NotInstalled,
    Downloading,
    Installed,
    VerificationRequired,
    Verified,
    Corrupted,
    Incompatible,
    Unavailable,
}

impl std::fmt::Display for ModelStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self {
            Self::NotInstalled => "NOT INSTALLED",
            Self::Downloading => "DOWNLOADING",
            Self::Installed => "INSTALLED",
            Self::VerificationRequired => "VERIFICATION REQUIRED",
            Self::Verified => "VERIFIED",
            Self::Corrupted => "CORRUPTED",
            Self::Incompatible => "INCOMPATIBLE",
            Self::Unavailable => "UNAVAILABLE",
        };
        f.write_str(label)
    }
}

/// Cached verification receipt tied to file size, modification timestamp, and manifest SHA-256.
///
/// Security boundary: this avoids re-hashing 168+ MB files on every inference call while
/// detecting size/mtime tampering. Explicit `models verify` always performs a fresh streaming
/// SHA-256 hash regardless of any receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct VerificationReceipt {
    schema_version: u32,
    model_id: String,
    revision: String,
    files: Vec<VerifiedFileStamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct VerifiedFileStamp {
    filename: String,
    sha256: String,
    size_bytes: u64,
    modified_unix_secs: u64,
}

/// Manages controlled local model directories and path containment.
#[derive(Debug, Clone)]
pub struct ModelStorage {
    root_dir: PathBuf,
}

impl ModelStorage {
    /// Resolves the model storage directory using:
    /// 1. Explicit `override_dir` (CLI `--models-dir` / config).
    /// 2. `RUHMANGA_MODELS_DIR` environment variable.
    /// 3. Portable workspace `models/` directory if inside a workspace root containing `Cargo.toml`.
    /// 4. OS application local data directory (`%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\models` on Windows).
    pub fn resolve(override_dir: Option<PathBuf>) -> ModelResult<Self> {
        if let Some(dir) = override_dir {
            if dir.as_os_str().is_empty() {
                return Err(ModelError::StorageUnavailable {
                    detail: "explicit models directory path is empty".to_owned(),
                });
            }
            return Ok(Self { root_dir: dir });
        }

        if let Some(env_dir) = std::env::var_os("RUHMANGA_MODELS_DIR")
            && !env_dir.is_empty()
        {
            return Ok(Self {
                root_dir: PathBuf::from(env_dir),
            });
        }

        if let Ok(cwd) = std::env::current_dir() {
            // Walk up ancestors to locate a workspace root (`[workspace]` in Cargo.toml)
            // so running from member crates (e.g. `cargo test -p ruhmanga-detection`)
            // resolves `<workspace_root>/models` and never collides with `crates/models`.
            for ancestor in cwd.ancestors() {
                let cargo_toml = ancestor.join("Cargo.toml");
                if cargo_toml.is_file()
                    && let Ok(text) = std::fs::read_to_string(&cargo_toml)
                    && text.contains("[workspace]")
                {
                    return Ok(Self {
                        root_dir: ancestor.join("models"),
                    });
                }
            }
            let local_models = cwd.join("models");
            if local_models.is_dir() && !local_models.join("Cargo.toml").is_file() {
                return Ok(Self {
                    root_dir: local_models,
                });
            }
        }

        if let Some(proj) = ProjectDirs::from("com", "RuhManga", "RuhMangaAIStudio") {
            return Ok(Self {
                root_dir: proj.data_local_dir().join("models"),
            });
        }

        Err(ModelError::StorageUnavailable {
            detail: "could not determine a writable model storage directory; pass `--models-dir` or set `RUHMANGA_MODELS_DIR`".to_owned(),
        })
    }

    /// Creates a storage manager pinned to an explicit directory path.
    pub fn with_root(root_dir: impl Into<PathBuf>) -> ModelResult<Self> {
        let dir = root_dir.into();
        if dir.as_os_str().is_empty() {
            return Err(ModelError::StorageUnavailable {
                detail: "model storage root cannot be empty".to_owned(),
            });
        }
        Ok(Self { root_dir: dir })
    }

    /// Returns the configured model storage root directory.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Ensures the storage root directory exists and returns its canonical path.
    pub fn ensure_root(&self) -> ModelResult<PathBuf> {
        if !self.root_dir.exists() {
            std::fs::create_dir_all(&self.root_dir)
                .map_err(|err| ModelError::io(&self.root_dir, err))?;
        }
        std::fs::canonicalize(&self.root_dir).map_err(|err| ModelError::io(&self.root_dir, err))
    }

    /// Returns the validated directory path for a model (`<root>/<model_id>`).
    pub fn model_dir(&self, model_id: &str) -> ModelResult<PathBuf> {
        validate_model_id(model_id)?;
        Ok(self.root_dir.join(model_id))
    }

    /// Resolves a single registered file path within `<root>/<model_id>/<filename>`,
    /// verifying that if it exists, canonical resolution does not escape `<root>`.
    pub fn resolve_file_path(&self, model_id: &str, filename: &str) -> ModelResult<PathBuf> {
        validate_model_id(model_id)?;
        validate_safe_filename(filename)?;

        let candidate = self.root_dir.join(model_id).join(filename);
        if candidate.exists() && self.root_dir.exists() {
            let canonical_root = std::fs::canonicalize(&self.root_dir)
                .map_err(|err| ModelError::io(&self.root_dir, err))?;
            let canonical_file =
                std::fs::canonicalize(&candidate).map_err(|err| ModelError::io(&candidate, err))?;
            if !canonical_file.starts_with(&canonical_root) {
                return Err(ModelError::PathTraversal { path: candidate });
            }
        }
        Ok(candidate)
    }

    /// Resolves the primary model file path without downloading anything.
    pub fn primary_model_path(&self, manifest: &ModelManifest) -> ModelResult<PathBuf> {
        let primary = manifest.primary_file()?;
        self.resolve_file_path(&manifest.model_id, &primary.filename)
    }

    /// Inspects quick local status of a model without hashing full files.
    #[must_use]
    pub fn inspect_status(&self, manifest: &ModelManifest) -> ModelStatus {
        let Ok(dir) = self.model_dir(&manifest.model_id) else {
            return ModelStatus::Incompatible;
        };

        // Check for active in-progress partial download marker.
        if dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&dir)
            && entries.filter_map(Result::ok).any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .contains(".ruhmanga_download_part_")
            })
        {
            return ModelStatus::Downloading;
        }

        let mut any_exists = false;
        let mut all_exist = true;
        let mut size_mismatch = false;

        for f in &manifest.files {
            match self.resolve_file_path(&manifest.model_id, &f.filename) {
                Ok(path) if path.is_file() => {
                    any_exists = true;
                    if let Ok(meta) = std::fs::metadata(&path)
                        && meta.len() != f.file_size_bytes
                    {
                        size_mismatch = true;
                    }
                }
                Ok(_) => {
                    all_exist = false;
                }
                Err(_) => return ModelStatus::Corrupted,
            }
        }

        if !any_exists {
            return ModelStatus::NotInstalled;
        }
        if !all_exist || size_mismatch {
            return ModelStatus::Corrupted;
        }
        if self.receipt_matches_disk(manifest) {
            ModelStatus::Verified
        } else {
            ModelStatus::VerificationRequired
        }
    }

    /// Verifies a model (performing full streaming SHA-256 when `force_rehash == true`
    /// or when the cached receipt is absent/stale) and writes a fresh verification receipt.
    pub fn verify_model(
        &self,
        manifest: &ModelManifest,
        force_rehash: bool,
    ) -> ModelResult<ModelVerificationReport> {
        manifest.validate()?;

        if !force_rehash && self.receipt_matches_disk(manifest) {
            let files = manifest
                .files
                .iter()
                .map(|f| FileVerificationReport {
                    filename: f.filename.clone(),
                    expected_size_bytes: f.file_size_bytes,
                    actual_size_bytes: f.file_size_bytes,
                    expected_sha256: f.sha256.to_ascii_lowercase(),
                    actual_sha256: f.sha256.to_ascii_lowercase(),
                    matched: true,
                })
                .collect();
            return Ok(ModelVerificationReport {
                model_id: manifest.model_id.clone(),
                revision: manifest.revision.clone(),
                verified: true,
                from_cache: true,
                files,
            });
        }

        let mut reports = Vec::with_capacity(manifest.files.len());
        let mut stamps = Vec::with_capacity(manifest.files.len());

        for file_spec in &manifest.files {
            let path = self.resolve_file_path(&manifest.model_id, &file_spec.filename)?;
            let rep = verify_model_file(manifest, file_spec, &path)?;
            let modified_unix_secs = file_mtime_secs(&path)?;
            stamps.push(VerifiedFileStamp {
                filename: file_spec.filename.clone(),
                sha256: rep.actual_sha256.clone(),
                size_bytes: rep.actual_size_bytes,
                modified_unix_secs,
            });
            reports.push(rep);
        }

        self.write_receipt(manifest, stamps)?;

        Ok(ModelVerificationReport {
            model_id: manifest.model_id.clone(),
            revision: manifest.revision.clone(),
            verified: true,
            from_cache: false,
            files: reports,
        })
    }

    /// Ensures a model is installed and verified (using receipt cache if valid, else
    /// streaming SHA-256 verification) and returns the verified primary model file path.
    ///
    /// Never triggers any network download.
    pub fn resolve_verified_primary_path(&self, manifest: &ModelManifest) -> ModelResult<PathBuf> {
        let _ = self.verify_model(manifest, false)?;
        self.primary_model_path(manifest)
    }

    /// Ensures ALL files in `manifest` are installed and verified, and returns the safe path
    /// of a specific companion file (e.g. `decoder_model.onnx`, `vocab.txt`, `dict.txt`).
    ///
    /// Never triggers any network download.
    pub fn resolve_verified_file_path(
        &self,
        manifest: &ModelManifest,
        filename: &str,
    ) -> ModelResult<PathBuf> {
        let _ = self.verify_model(manifest, false)?;
        if !manifest.files.iter().any(|f| f.filename == filename) {
            return Err(ModelError::InvalidManifest {
                detail: format!(
                    "manifest `{}` does not declare file `{filename}`",
                    manifest.model_id
                ),
            });
        }
        self.resolve_file_path(&manifest.model_id, filename)
    }

    /// Removes ONLY the manifest-registered files and verification receipt for `manifest`.
    pub fn remove_model(&self, manifest: &ModelManifest) -> ModelResult<()> {
        manifest.validate()?;
        for f in &manifest.files {
            let path = self.resolve_file_path(&manifest.model_id, &f.filename)?;
            if path.is_file() {
                std::fs::remove_file(&path).map_err(|err| ModelError::io(&path, err))?;
            }
        }
        let receipt_path = self.receipt_path(&manifest.model_id)?;
        if receipt_path.is_file() {
            let _ = std::fs::remove_file(&receipt_path);
        }
        Ok(())
    }

    pub(crate) fn write_verified_receipt_for_manifest(
        &self,
        manifest: &ModelManifest,
    ) -> ModelResult<()> {
        let mut stamps = Vec::with_capacity(manifest.files.len());
        for f in &manifest.files {
            let path = self.resolve_file_path(&manifest.model_id, &f.filename)?;
            let meta = std::fs::metadata(&path).map_err(|err| ModelError::io(&path, err))?;
            stamps.push(VerifiedFileStamp {
                filename: f.filename.clone(),
                sha256: f.sha256.to_ascii_lowercase(),
                size_bytes: meta.len(),
                modified_unix_secs: file_mtime_secs(&path)?,
            });
        }
        self.write_receipt(manifest, stamps)
    }

    fn receipt_path(&self, model_id: &str) -> ModelResult<PathBuf> {
        Ok(self.model_dir(model_id)?.join(RECEIPT_FILENAME))
    }

    fn write_receipt(
        &self,
        manifest: &ModelManifest,
        files: Vec<VerifiedFileStamp>,
    ) -> ModelResult<()> {
        let receipt_path = self.receipt_path(&manifest.model_id)?;
        let receipt = VerificationReceipt {
            schema_version: 1,
            model_id: manifest.model_id.clone(),
            revision: manifest.revision.clone(),
            files,
        };
        let json =
            serde_json::to_string_pretty(&receipt).map_err(|err| ModelError::InvalidManifest {
                detail: format!("failed to serialize verification receipt: {err}"),
            })?;
        std::fs::write(&receipt_path, json).map_err(|err| ModelError::io(&receipt_path, err))
    }

    fn receipt_matches_disk(&self, manifest: &ModelManifest) -> bool {
        let Ok(receipt_path) = self.receipt_path(&manifest.model_id) else {
            return false;
        };
        let Ok(raw) = std::fs::read_to_string(&receipt_path) else {
            return false;
        };
        let Ok(receipt) = serde_json::from_str::<VerificationReceipt>(&raw) else {
            return false;
        };
        if receipt.schema_version != 1
            || receipt.model_id != manifest.model_id
            || receipt.revision != manifest.revision
            || receipt.files.len() != manifest.files.len()
        {
            return false;
        }

        for file_spec in &manifest.files {
            if !stamp_matches_file(self, &manifest.model_id, file_spec, &receipt.files) {
                return false;
            }
        }
        true
    }
}

fn stamp_matches_file(
    storage: &ModelStorage,
    model_id: &str,
    spec: &ModelFileSpec,
    stamps: &[VerifiedFileStamp],
) -> bool {
    let Some(stamp) = stamps.iter().find(|s| s.filename == spec.filename) else {
        return false;
    };
    if stamp.size_bytes != spec.file_size_bytes || !stamp.sha256.eq_ignore_ascii_case(&spec.sha256)
    {
        return false;
    }
    let Ok(path) = storage.resolve_file_path(model_id, &spec.filename) else {
        return false;
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != spec.file_size_bytes {
        return false;
    }
    let Ok(mtime) = file_mtime_secs(&path) else {
        return false;
    };
    mtime == stamp.modified_unix_secs
}

fn file_mtime_secs(path: &Path) -> ModelResult<u64> {
    let meta = std::fs::metadata(path).map_err(|err| ModelError::io(path, err))?;
    let modified = meta.modified().map_err(|err| ModelError::io(path, err))?;
    Ok(modified
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0))
}
