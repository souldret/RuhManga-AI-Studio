//! Revisioned non-destructive editor storage, content-addressed PNG assets (`assets/<sha256>.png`),
//! atomic autosave persistence, SHA-256 verification, and previous-generation crash recovery.
//!
//! Security & Isolation:
//! - Persists strictly under `<jobs_dir>/<job_id>/editor/`, NEVER overwriting verified pipeline
//!   stage checkpoints or artifacts under `<jobs_dir>/<job_id>/artifacts/`.
//! - Every asset path is validated against `..`, separators, and root escapes.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use ruhmanga_image::{
    ImageBuffer, ImageLimits, OutputFormat, PngCompression, decode_image_file,
    encode_image_to_bytes,
};
use ruhmanga_pipeline::{sha256_file, write_bytes_atomically};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::document::{EDITOR_DOCUMENT_SCHEMA_VERSION, EditorDocument};
use crate::error::{EditorError, EditorResult};
use crate::history::EditorHistory;

/// Summary of editor storage recovery on open/reopen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub recovered: bool,
    pub loaded_revision: u64,
    pub fallback_used: bool,
    pub verified_assets: usize,
    pub warning: Option<String>,
}

/// Manages content-addressed assets and atomic revisioned snapshots for ONE editor document.
#[derive(Debug, Clone)]
pub struct EditorWorkspace {
    pub root_dir: PathBuf,
}

impl EditorWorkspace {
    #[must_use]
    pub fn for_job_dir(job_dir: &Path) -> Self {
        Self {
            root_dir: job_dir.join("editor"),
        }
    }

    pub fn ensure_dirs(&self) -> EditorResult<()> {
        for sub in [
            self.root_dir.clone(),
            self.root_dir.join("assets"),
            self.root_dir.join("revisions"),
        ] {
            fs::create_dir_all(&sub).map_err(|e| EditorError::io(&sub, e))?;
        }
        Ok(())
    }

    /// Validates a relative asset path (`assets/<sha256>.png`) against traversal escapes.
    pub fn resolve_safe_asset(&self, rel: &str) -> EditorResult<PathBuf> {
        let trimmed = rel.trim();
        if trimmed.is_empty() || Path::new(trimmed).is_absolute() {
            return Err(EditorError::SecurityRejected {
                detail: format!("invalid editor asset path `{rel}`"),
            });
        }
        for comp in Path::new(trimmed).components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(EditorError::SecurityRejected {
                        detail: format!("path traversal rejected in editor asset `{rel}`"),
                    });
                }
            }
        }
        Ok(self.root_dir.join(trimmed))
    }

    /// Encodes `buffer` as lossless PNG and stores it under content-addressed `assets/<sha256>.png`.
    /// Returns the relative path (`assets/<sha256>.png`).
    pub fn store_png_asset(&self, buffer: &ImageBuffer) -> EditorResult<String> {
        self.ensure_dirs()?;
        let bytes = encode_image_to_bytes(
            buffer,
            OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            [255, 255, 255],
        )
        .map_err(|e| EditorError::CorruptedAsset {
            asset: "png_encode".to_owned(),
            detail: e.to_string(),
        })?;
        self.store_raw_png_bytes(&bytes)
    }

    /// Stores raw PNG bytes under `assets/<sha256>.png` atomically (deduplicated by content hash!).
    pub fn store_raw_png_bytes(&self, bytes: &[u8]) -> EditorResult<String> {
        self.ensure_dirs()?;
        let hash = sha256_hex_bytes(bytes);
        let rel = format!("assets/{hash}.png");
        let dst = self.resolve_safe_asset(&rel)?;
        if !dst.is_file() {
            write_bytes_atomically(&dst, bytes).map_err(|e| EditorError::CorruptedAsset {
                asset: rel.clone(),
                detail: e.to_string(),
            })?;
        }
        Ok(rel)
    }

    /// Copies an existing PNG file into content-addressed `assets/<sha256>.png`.
    pub fn import_existing_png_file(&self, src: &Path) -> EditorResult<String> {
        let bytes = fs::read(src).map_err(|e| EditorError::io(src, e))?;
        self.store_raw_png_bytes(&bytes)
    }

    /// Loads & verifies SHA-256 of a content-addressed PNG asset into an `ImageBuffer`.
    pub fn load_verified_png_asset(&self, rel: &str) -> EditorResult<ImageBuffer> {
        let abs = self.resolve_safe_asset(rel)?;
        if !abs.is_file() {
            return Err(EditorError::CorruptedAsset {
                asset: rel.to_owned(),
                detail: "asset file missing on disk".to_owned(),
            });
        }
        // Verify filename SHA-256 matches actual file bytes on disk!
        if let Some(stem) = abs.file_stem().and_then(|s| s.to_str())
            && stem.len() == 64
            && stem.chars().all(|c| c.is_ascii_hexdigit())
        {
            let (actual_sha, _) = sha256_file(&abs).map_err(|e| EditorError::CorruptedAsset {
                asset: rel.to_owned(),
                detail: e.to_string(),
            })?;
            if !actual_sha.eq_ignore_ascii_case(stem) {
                return Err(EditorError::CorruptedAsset {
                    asset: rel.to_owned(),
                    detail: format!("asset SHA-256 mismatch: expected {stem}, got {actual_sha}"),
                });
            }
        }
        let decoded = decode_image_file(&abs, &ImageLimits::default()).map_err(|e| {
            EditorError::CorruptedAsset {
                asset: rel.to_owned(),
                detail: e.to_string(),
            }
        })?;
        Ok(decoded.buffer)
    }

    /// Atomically persists `document.json`, a revision snapshot `revisions/rev-XXXX.json`, and `history.json`.
    pub fn save_atomic(
        &self,
        doc: &mut EditorDocument,
        history: &EditorHistory,
    ) -> EditorResult<()> {
        self.ensure_dirs()?;
        self.verify_all_referenced_assets(doc)?;

        let prev_saved = doc.saved_revision;
        let prev_dirty = doc.dirty;
        doc.saved_revision = doc.revision;
        doc.dirty = false;

        let doc_bytes = serde_json::to_vec_pretty(doc).map_err(|e| {
            doc.saved_revision = prev_saved;
            doc.dirty = prev_dirty;
            EditorError::ValidationFailed {
                detail: format!("serialize editor document: {e}"),
            }
        })?;
        let hist_bytes = serde_json::to_vec_pretty(history).map_err(|e| {
            doc.saved_revision = prev_saved;
            doc.dirty = prev_dirty;
            EditorError::ValidationFailed {
                detail: format!("serialize editor history: {e}"),
            }
        })?;

        let rev_path = self
            .root_dir
            .join("revisions")
            .join(format!("rev-{:06}.json", doc.revision));
        let main_path = self.root_dir.join("document.json");
        let hist_path = self.root_dir.join("history.json");

        if let Err(err) = write_bytes_atomically(&rev_path, &doc_bytes)
            .and_then(|()| write_bytes_atomically(&main_path, &doc_bytes))
            .and_then(|()| write_bytes_atomically(&hist_path, &hist_bytes))
        {
            doc.saved_revision = prev_saved;
            doc.dirty = prev_dirty;
            return Err(EditorError::ValidationFailed {
                detail: format!("atomic editor save failed: {err}"),
            });
        }

        // Prune very old revision snapshots (keep last 20 generations for fast crash fallback).
        self.prune_old_revision_files(20);
        Ok(())
    }

    /// Loads saved `document.json` + `history.json`, verifying source SHA-256 and ALL asset checksums.
    /// If `document.json` is corrupted or references a missing/tampered asset, automatically falls
    /// back to the newest valid snapshot in `revisions/rev-*.json`!
    pub fn load_with_recovery(
        &self,
    ) -> EditorResult<Option<(EditorDocument, EditorHistory, RecoveryReport)>> {
        let main_path = self.root_dir.join("document.json");
        if !main_path.is_file() && !self.root_dir.join("revisions").is_dir() {
            return Ok(None);
        }

        let history = self.load_history_best_effort();
        if main_path.is_file() {
            match self.try_load_and_verify_doc(&main_path) {
                Ok((doc, verified_assets)) => {
                    return Ok(Some((
                        doc.clone(),
                        history,
                        RecoveryReport {
                            recovered: true,
                            loaded_revision: doc.revision,
                            fallback_used: false,
                            verified_assets,
                            warning: None,
                        },
                    )));
                }
                Err(primary_err) => {
                    // Attempt fallback to newest valid previous revision!
                    if let Some((doc, verified_assets)) = self.try_recover_from_revisions() {
                        return Ok(Some((
                            doc.clone(),
                            history,
                            RecoveryReport {
                                recovered: true,
                                loaded_revision: doc.revision,
                                fallback_used: true,
                                verified_assets,
                                warning: Some(format!(
                                    "Güncel editör kaydı bozuktu ({primary_err}); önceki geçerli revizyona (rev {}) dönüldü.",
                                    doc.revision
                                )),
                            },
                        )));
                    }
                    return Err(primary_err);
                }
            }
        }

        if let Some((doc, verified_assets)) = self.try_recover_from_revisions() {
            return Ok(Some((
                doc.clone(),
                history,
                RecoveryReport {
                    recovered: true,
                    loaded_revision: doc.revision,
                    fallback_used: true,
                    verified_assets,
                    warning: Some(format!(
                        "Ana editör dosyası eksikti; önceki geçerli revizyondan (rev {}) kurtarıldı.",
                        doc.revision
                    )),
                },
            )));
        }

        Ok(None)
    }

    /// Removes ONLY unreferenced assets (NEVER deletes anything referenced by document OR undo/redo!).
    pub fn gc_unreferenced_assets(&self, doc: &EditorDocument, history: &EditorHistory) -> usize {
        let assets_dir = self.root_dir.join("assets");
        if !assets_dir.is_dir() {
            return 0;
        }
        let mut keep: BTreeSet<String> = doc.referenced_assets().into_iter().collect();
        keep.extend(history.all_referenced_assets());
        let mut removed = 0usize;
        if let Ok(entries) = fs::read_dir(&assets_dir) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().to_string();
                let rel = format!("assets/{name}");
                if !keep.contains(&rel) && fs::remove_file(entry.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }

    fn verify_all_referenced_assets(&self, doc: &EditorDocument) -> EditorResult<usize> {
        let unique: BTreeSet<String> = doc.referenced_assets().into_iter().collect();
        for rel in &unique {
            let abs = self.resolve_safe_asset(rel)?;
            if !abs.is_file() {
                return Err(EditorError::CorruptedAsset {
                    asset: rel.clone(),
                    detail: "referenced editor asset does not exist".to_owned(),
                });
            }
            if let Some(stem) = abs.file_stem().and_then(|s| s.to_str())
                && stem.len() == 64
                && stem.chars().all(|c| c.is_ascii_hexdigit())
            {
                let (actual_sha, _) =
                    sha256_file(&abs).map_err(|e| EditorError::CorruptedAsset {
                        asset: rel.clone(),
                        detail: e.to_string(),
                    })?;
                if !actual_sha.eq_ignore_ascii_case(stem) {
                    return Err(EditorError::CorruptedAsset {
                        asset: rel.clone(),
                        detail: format!("checksum mismatch (expected {stem}, got {actual_sha})"),
                    });
                }
            }
        }
        Ok(unique.len())
    }

    fn try_load_and_verify_doc(&self, path: &Path) -> EditorResult<(EditorDocument, usize)> {
        let raw = fs::read_to_string(path).map_err(|e| EditorError::io(path, e))?;
        let doc: EditorDocument =
            serde_json::from_str(&raw).map_err(|e| EditorError::CorruptedAsset {
                asset: path.display().to_string(),
                detail: format!("invalid editor JSON: {e}"),
            })?;
        if doc.schema_version != EDITOR_DOCUMENT_SCHEMA_VERSION {
            return Err(EditorError::CorruptedAsset {
                asset: path.display().to_string(),
                detail: format!("unsupported editor schema_version {}", doc.schema_version),
            });
        }
        // Verify immutable original source file SHA-256!
        if !doc.source_image_path.is_file() {
            return Err(EditorError::SourceMismatch {
                detail: format!(
                    "source image `{}` is missing",
                    doc.source_image_path.display()
                ),
            });
        }
        let (actual_src_sha, _) =
            sha256_file(&doc.source_image_path).map_err(|e| EditorError::SourceMismatch {
                detail: e.to_string(),
            })?;
        if actual_src_sha != doc.source_file_sha256 {
            return Err(EditorError::SourceMismatch {
                detail: format!(
                    "source image SHA-256 changed (expected {}, got {actual_src_sha})",
                    doc.source_file_sha256
                ),
            });
        }
        let verified_assets = self.verify_all_referenced_assets(&doc)?;
        Ok((doc, verified_assets))
    }

    fn try_recover_from_revisions(&self) -> Option<(EditorDocument, usize)> {
        let rev_dir = self.root_dir.join("revisions");
        let mut files: Vec<PathBuf> = fs::read_dir(rev_dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        files.sort();
        files.reverse();
        for f in files {
            if let Ok(ok) = self.try_load_and_verify_doc(&f) {
                return Some(ok);
            }
        }
        None
    }

    fn load_history_best_effort(&self) -> EditorHistory {
        let p = self.root_dir.join("history.json");
        fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<EditorHistory>(&s).ok())
            .unwrap_or_default()
    }

    fn prune_old_revision_files(&self, keep_latest: usize) {
        let rev_dir = self.root_dir.join("revisions");
        let Ok(entries) = fs::read_dir(rev_dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        files.sort();
        if files.len() > keep_latest {
            for old in &files[..(files.len() - keep_latest)] {
                let _ = fs::remove_file(old);
            }
        }
    }
}

#[must_use]
pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
