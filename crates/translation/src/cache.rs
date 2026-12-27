//! Context-sensitive, local file-based translation cache with bounded capacity,
//! atomic persistence, corruption resilience, and strict failure exclusion.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{GenerationSettings, TranslationLanguage, TranslationProfile};
use crate::error::{TranslationError, TranslationResultError};
use crate::types::TokenUsage;

const CACHE_SCHEMA_VERSION: u32 = 1;

/// All factors incorporated into the context-sensitive cache key so identical source phrases
/// in different contexts, glossaries, models, prompts, or profiles never collide.
#[derive(Debug, Clone)]
pub struct CacheKeyInputs<'a> {
    pub source_text: &'a str,
    pub source_language: TranslationLanguage,
    pub target_language: TranslationLanguage,
    pub model_id: &'a str,
    pub model_revision: &'a str,
    pub prompt_version: &'a str,
    pub generation: &'a GenerationSettings,
    pub profile: TranslationProfile,
    pub glossary_identity: Option<&'a str>,
    pub context_signature: &'a str,
    pub editor_model_id: Option<&'a str>,
}

/// Computes a deterministic 64-hex SHA-256 cache key across all semantic & configuration inputs.
#[must_use]
pub fn compute_cache_key(inputs: &CacheKeyInputs<'_>) -> String {
    let mut h = Sha256::new();
    h.update(b"ruhmanga-tr-cache-v1\n");
    h.update(inputs.source_language.as_str().as_bytes());
    h.update(b"\x1f");
    h.update(inputs.target_language.as_str().as_bytes());
    h.update(b"\x1f");
    h.update(inputs.model_id.as_bytes());
    h.update(b"\x1f");
    h.update(inputs.model_revision.as_bytes());
    h.update(b"\x1f");
    h.update(inputs.prompt_version.as_bytes());
    h.update(b"\x1f");
    h.update(inputs.profile.as_str().as_bytes());
    h.update(b"\x1f");
    h.update(format!(
        "t={:.3};p={:.3};k={};rp={:.3};m={};s={:?}",
        inputs.generation.temperature,
        inputs.generation.top_p,
        inputs.generation.top_k,
        inputs.generation.repetition_penalty,
        inputs.generation.max_output_tokens,
        inputs.generation.seed
    ));
    h.update(b"\x1f");
    if let Some(g) = inputs.glossary_identity {
        h.update(g.as_bytes());
    }
    h.update(b"\x1f");
    h.update(inputs.context_signature.as_bytes());
    h.update(b"\x1f");
    if let Some(ed) = inputs.editor_model_id {
        h.update(ed.as_bytes());
    }
    h.update(b"\x1f");
    h.update(inputs.source_text.as_bytes());
    ruhmanga_models::bytes_to_lower_hex(&h.finalize())
}

/// Cached verified translation record (failed, truncated, or review-flagged translations are NEVER stored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedTranslationEntry {
    pub raw_translation: String,
    pub edited_translation: Option<String>,
    pub final_translation: String,
    pub token_usage: TokenUsage,
    pub stored_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheFilePayload {
    schema_version: u32,
    entries: BTreeMap<String, CachedTranslationEntry>,
}

/// Bounded local JSON file-backed translation cache.
///
/// Privacy note: cached entries store translated outputs keyed by SHA-256 hash in the user's
/// local data directory (or explicit override) and can be cleared cleanly with `clear()`.
#[derive(Debug)]
pub struct TranslationCache {
    path: PathBuf,
    max_entries: usize,
    entries: BTreeMap<String, CachedTranslationEntry>,
    dirty: bool,
    pub hits: usize,
    pub misses: usize,
    pub recovered_from_corruption: bool,
}

impl TranslationCache {
    /// Resolves default local cache path (`%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\cache\translation_cache.json`).
    #[must_use]
    pub fn default_cache_path(override_dir: Option<&Path>) -> PathBuf {
        if let Some(dir) = override_dir {
            return dir.join("translation_cache.json");
        }
        if let Some(proj) = directories::ProjectDirs::from("com", "RuhManga", "RuhMangaAIStudio") {
            return proj.cache_dir().join("translation_cache.json");
        }
        std::env::temp_dir().join("ruhmanga_translation_cache.json")
    }

    /// Loads an existing cache file (recovering cleanly to an empty cache if corrupted).
    pub fn load(path: PathBuf, max_entries: usize) -> Self {
        let mut recovered = false;
        let entries = if path.is_file() {
            match std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<CacheFilePayload>(&raw).ok())
            {
                Some(payload) if payload.schema_version == CACHE_SCHEMA_VERSION => payload.entries,
                _ => {
                    recovered = true;
                    BTreeMap::new()
                }
            }
        } else {
            BTreeMap::new()
        };

        Self {
            path,
            max_entries: max_entries.max(16),
            entries,
            dirty: false,
            hits: 0,
            misses: 0,
            recovered_from_corruption: recovered,
        }
    }

    /// Looks up a cached entry by exact context-sensitive SHA-256 key.
    pub fn get(&mut self, key: &str) -> Option<&CachedTranslationEntry> {
        if let Some(entry) = self.entries.get(key) {
            self.hits += 1;
            Some(entry)
        } else {
            self.misses += 1;
            None
        }
    }

    /// Inserts a validated, clean translation into the cache, evicting oldest entries when over cap.
    pub fn insert(&mut self, key: String, mut entry: CachedTranslationEntry) {
        if entry.stored_unix_secs == 0 {
            entry.stored_unix_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
        }
        self.entries.insert(key, entry);
        while self.entries.len() > self.max_entries {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.stored_unix_secs)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            } else {
                break;
            }
        }
        self.dirty = true;
    }

    /// Atomically persists the cache to disk if modified.
    pub fn flush(&mut self) -> TranslationResultError<()> {
        if !self.dirty {
            return Ok(());
        }
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| TranslationError::io(parent, err))?;
        }
        let payload = CacheFilePayload {
            schema_version: CACHE_SCHEMA_VERSION,
            entries: self.entries.clone(),
        };
        let json =
            serde_json::to_string_pretty(&payload).map_err(|err| TranslationError::Cache {
                detail: err.to_string(),
            })?;
        let tmp = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        std::fs::write(&tmp, json.as_bytes()).map_err(|err| TranslationError::io(&tmp, err))?;
        if self.path.exists() {
            let _ = std::fs::remove_file(&self.path);
        }
        std::fs::rename(&tmp, &self.path).map_err(|err| {
            let _ = std::fs::remove_file(&tmp);
            TranslationError::io(&self.path, err)
        })?;
        self.dirty = false;
        Ok(())
    }

    /// Clears all entries in memory and removes the on-disk cache file.
    pub fn clear(&mut self) -> TranslationResultError<()> {
        self.entries.clear();
        self.dirty = false;
        if self.path.exists() {
            std::fs::remove_file(&self.path)
                .map_err(|err| TranslationError::io(&self.path, err))?;
        }
        Ok(())
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}
