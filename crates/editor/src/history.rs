//! Bounded revisioned command history supporting deterministic Undo/Redo,
//! redo-branch invalidation, memory budgeting, and referenced-asset preservation.
//!
//! Because all mask/cleaning/artwork/text pixel buffers live as compact content-addressed
//! region-local PNG assets on disk (`assets/<sha256>.png`), storing structured document
//! before/after snapshots in history uses only a few KiB per transaction — ZERO full-page
//! uncompressed RGBA copies in RAM!

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::document::EditorDocument;
use crate::error::{EditorError, EditorResult};

pub const DEFAULT_MAX_HISTORY_ENTRIES: usize = 100;
pub const DEFAULT_HISTORY_MEMORY_BUDGET_BYTES: usize = 32 * 1024 * 1024; // 32 MiB JSON cap

/// Lightweight summary returned to the frontend history panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntrySummary {
    pub entry_id: String,
    pub label: String,
    pub command_kind: String,
    pub before_revision: u64,
    pub after_revision: u64,
    pub timestamp_unix_ms: u64,
    pub estimated_bytes: usize,
}

/// Complete persisted undo/redo transaction entry (stores compact JSON snapshots referencing
/// immutable content-addressed region-local PNG assets — never full-page bitmaps!).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub entry_id: String,
    pub label: String,
    pub command_kind: String,
    pub before_revision: u64,
    pub after_revision: u64,
    pub timestamp_unix_ms: u64,
    pub before_snapshot_json: String,
    pub after_snapshot_json: String,
    pub referenced_assets: Vec<String>,
}

impl HistoryEntry {
    #[must_use]
    pub fn estimated_bytes(&self) -> usize {
        self.before_snapshot_json.len()
            + self.after_snapshot_json.len()
            + self.label.len()
            + self.entry_id.len()
    }

    #[must_use]
    pub fn summary(&self) -> HistoryEntrySummary {
        HistoryEntrySummary {
            entry_id: self.entry_id.clone(),
            label: self.label.clone(),
            command_kind: self.command_kind.clone(),
            before_revision: self.before_revision,
            after_revision: self.after_revision,
            timestamp_unix_ms: self.timestamp_unix_ms,
            estimated_bytes: self.estimated_bytes(),
        }
    }
}

/// Persisted bounded Undo/Redo stack (`history.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorHistory {
    pub schema_version: u32,
    pub max_entries: usize,
    pub memory_budget_bytes: usize,
    pub undo_stack: Vec<HistoryEntry>,
    pub redo_stack: Vec<HistoryEntry>,
    pub compacted_count: u64,
}

impl Default for EditorHistory {
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_HISTORY_ENTRIES,
            DEFAULT_HISTORY_MEMORY_BUDGET_BYTES,
        )
    }
}

impl EditorHistory {
    #[must_use]
    pub fn new(max_entries: usize, memory_budget_bytes: usize) -> Self {
        Self {
            schema_version: 1,
            max_entries: max_entries.max(5),
            memory_budget_bytes: memory_budget_bytes.max(64 * 1024),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            compacted_count: 0,
        }
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    #[must_use]
    pub fn total_memory_bytes(&self) -> usize {
        let u: usize = self
            .undo_stack
            .iter()
            .map(HistoryEntry::estimated_bytes)
            .sum();
        let r: usize = self
            .redo_stack
            .iter()
            .map(HistoryEntry::estimated_bytes)
            .sum();
        u + r
    }

    /// Records a committed transaction, clears the redo branch, and enforces entry + byte caps.
    pub fn record_transaction(
        &mut self,
        command_kind: impl Into<String>,
        label: impl Into<String>,
        before: &EditorDocument,
        after: &EditorDocument,
        timestamp_unix_ms: u64,
    ) -> EditorResult<()> {
        let before_json =
            serde_json::to_string(before).map_err(|e| EditorError::ValidationFailed {
                detail: format!("serialize before snapshot: {e}"),
            })?;
        let after_json =
            serde_json::to_string(after).map_err(|e| EditorError::ValidationFailed {
                detail: format!("serialize after snapshot: {e}"),
            })?;

        let mut assets: BTreeSet<String> = before.referenced_assets().into_iter().collect();
        assets.extend(after.referenced_assets());

        // Any new committed edit invalidates the redo branch cleanly!
        self.redo_stack.clear();

        self.undo_stack.push(HistoryEntry {
            entry_id: format!("hist-{}-{timestamp_unix_ms}", after.revision),
            label: label.into(),
            command_kind: command_kind.into(),
            before_revision: before.revision,
            after_revision: after.revision,
            timestamp_unix_ms,
            before_snapshot_json: before_json,
            after_snapshot_json: after_json,
            referenced_assets: assets.into_iter().collect(),
        });

        self.enforce_budgets();
        Ok(())
    }

    /// Undoes the latest transaction without re-running AI inference, advancing document revision
    /// monotonically while restoring the exact pre-transaction state & asset references.
    pub fn undo(&mut self, current_revision: u64) -> EditorResult<(EditorDocument, String)> {
        let entry = self
            .undo_stack
            .pop()
            .ok_or_else(|| EditorError::HistoryUnavailable {
                detail: "no undoable transactions available".to_owned(),
            })?;
        let mut restored: EditorDocument = serde_json::from_str(&entry.before_snapshot_json)
            .map_err(|e| EditorError::CorruptedAsset {
                asset: entry.entry_id.clone(),
                detail: format!("corrupted undo snapshot: {e}"),
            })?;
        restored.revision = current_revision.saturating_add(1);
        restored.dirty = true;
        let label = entry.label.clone();
        self.redo_stack.push(entry);
        Ok((restored, label))
    }

    /// Redoes the latest undone transaction without re-running AI inference.
    pub fn redo(&mut self, current_revision: u64) -> EditorResult<(EditorDocument, String)> {
        let entry = self
            .redo_stack
            .pop()
            .ok_or_else(|| EditorError::HistoryUnavailable {
                detail: "no redoable transactions available".to_owned(),
            })?;
        let mut restored: EditorDocument = serde_json::from_str(&entry.after_snapshot_json)
            .map_err(|e| EditorError::CorruptedAsset {
                asset: entry.entry_id.clone(),
                detail: format!("corrupted redo snapshot: {e}"),
            })?;
        restored.revision = current_revision.saturating_add(1);
        restored.dirty = true;
        let label = entry.label.clone();
        self.undo_stack.push(entry);
        Ok((restored, label))
    }

    /// Returns all asset paths referenced by any undo or redo entry (must NEVER be deleted!).
    #[must_use]
    pub fn all_referenced_assets(&self) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for e in self.undo_stack.iter().chain(self.redo_stack.iter()) {
            for a in &e.referenced_assets {
                set.insert(a.clone());
            }
        }
        set
    }

    #[must_use]
    pub fn summaries(&self) -> (Vec<HistoryEntrySummary>, Vec<HistoryEntrySummary>) {
        (
            self.undo_stack.iter().map(HistoryEntry::summary).collect(),
            self.redo_stack.iter().map(HistoryEntry::summary).collect(),
        )
    }

    fn enforce_budgets(&mut self) {
        while self.undo_stack.len() > self.max_entries {
            self.undo_stack.remove(0);
            self.compacted_count = self.compacted_count.saturating_add(1);
        }
        while self.undo_stack.len() > 1 && self.total_memory_bytes() > self.memory_budget_bytes {
            self.undo_stack.remove(0);
            self.compacted_count = self.compacted_count.saturating_add(1);
        }
    }
}
