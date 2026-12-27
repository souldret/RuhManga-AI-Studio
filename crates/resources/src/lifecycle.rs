//! Central model lifecycle state machine, session identity tracking, active-request
//! eviction protection, and cost/stage-aware eviction planning.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::telemetry::current_unix_ms;

/// Lifecycle state of a tracked AI model session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLifecycleState {
    NotLoaded,
    Loading,
    Ready,
    InUse,
    Idle,
    EvictionRequested,
    Unloading,
    Failed,
}

/// Complete session identity key ensuring compatible reuse and preventing cross-revision reuse.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelSessionKey {
    pub model_id: String,
    pub model_revision: String,
    pub model_hash: String,
    pub runtime_version: String,
    pub execution_provider: String,
    pub gpu_identity: Option<String>,
    pub options_fingerprint: String,
}

impl ModelSessionKey {
    #[must_use]
    pub fn canonical_id(&self) -> String {
        format!(
            "{}@{}:{}:{}:{}",
            self.model_id,
            &self.model_revision[..self.model_revision.len().min(12)],
            self.execution_provider,
            self.gpu_identity.as_deref().unwrap_or("cpu"),
            self.options_fingerprint
        )
    }
}

/// Tracked metadata for one loaded model session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedModelEntry {
    pub key: ModelSessionKey,
    pub stage_name: String,
    pub state: ModelLifecycleState,
    pub estimated_memory_bytes: u64,
    pub measured_load_ms: f64,
    pub active_requests: usize,
    pub total_uses: u64,
    pub loaded_unix_ms: u64,
    pub last_used_unix_ms: u64,
    pub worker_generation: u64,
}

/// Aggregate lifecycle statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleStatistics {
    pub resident_count: usize,
    pub total_resident_estimated_bytes: u64,
    pub total_loads: u64,
    pub total_reuses: u64,
    pub total_evictions: u64,
    pub total_failed_loads: u64,
    pub entries: Vec<LoadedModelEntry>,
}

#[derive(Debug, Default)]
struct LifecycleInner {
    entries: HashMap<String, LoadedModelEntry>,
    total_loads: u64,
    total_reuses: u64,
    total_evictions: u64,
    total_failed_loads: u64,
}

/// Thread-safe tracker coordinating lazy loading, session reuse, active-request eviction
/// protection, and cost/stage-aware eviction candidate selection.
#[derive(Debug, Clone, Default)]
pub struct ModelLifecycleManager {
    inner: Arc<Mutex<LifecycleInner>>,
}

impl ModelLifecycleManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks a model session as starting to load (or reuses an existing compatible Ready/Idle entry).
    /// Returns `true` if a compatible resident session was reused without reloading!
    #[must_use]
    pub fn acquire_or_begin_load(
        &self,
        key: ModelSessionKey,
        stage_name: &str,
        estimated_memory_bytes: u64,
        worker_generation: u64,
    ) -> bool {
        let cid = key.canonical_id();
        let now = current_unix_ms();
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        if let Some(entry) = guard.entries.get_mut(&cid)
            && matches!(
                entry.state,
                ModelLifecycleState::Ready | ModelLifecycleState::Idle | ModelLifecycleState::InUse
            )
            && entry.worker_generation == worker_generation
        {
            entry.active_requests += 1;
            entry.total_uses += 1;
            entry.last_used_unix_ms = now;
            entry.state = ModelLifecycleState::InUse;
            guard.total_reuses += 1;
            return true;
        }
        guard.entries.insert(
            cid,
            LoadedModelEntry {
                key,
                stage_name: stage_name.to_owned(),
                state: ModelLifecycleState::Loading,
                estimated_memory_bytes,
                measured_load_ms: 0.0,
                active_requests: 1,
                total_uses: 1,
                loaded_unix_ms: now,
                last_used_unix_ms: now,
                worker_generation,
            },
        );
        false
    }

    /// Records completion of a freshly loaded model session.
    pub fn mark_loaded(&self, key: &ModelSessionKey, load_ms: f64) {
        let cid = key.canonical_id();
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(entry) = guard.entries.get_mut(&cid) {
                entry.measured_load_ms = load_ms;
                entry.state = if entry.active_requests > 0 {
                    ModelLifecycleState::InUse
                } else {
                    ModelLifecycleState::Ready
                };
            }
            guard.total_loads += 1;
        }
    }

    /// Marks a failed model load so it never remains stuck in `Loading`.
    pub fn mark_load_failed(&self, key: &ModelSessionKey) {
        let cid = key.canonical_id();
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(entry) = guard.entries.get_mut(&cid) {
                entry.active_requests = entry.active_requests.saturating_sub(1);
                entry.state = ModelLifecycleState::Failed;
            }
            guard.total_failed_loads += 1;
        }
    }

    /// Releases an active inference reference, transitioning the session to `Idle` when unused.
    pub fn release_use(&self, key: &ModelSessionKey) {
        let cid = key.canonical_id();
        let now = current_unix_ms();
        if let Ok(mut guard) = self.inner.lock()
            && let Some(entry) = guard.entries.get_mut(&cid)
        {
            entry.active_requests = entry.active_requests.saturating_sub(1);
            entry.last_used_unix_ms = now;
            if entry.active_requests == 0 && entry.state == ModelLifecycleState::InUse {
                entry.state = ModelLifecycleState::Idle;
            }
        }
    }

    /// Selects idle eviction candidates avoiding active (`active_requests > 0`) models and
    /// weighing memory footprint, load cost, recency, and next scheduled stage.
    #[must_use]
    pub fn select_eviction_candidates(
        &self,
        bytes_needed: u64,
        next_stage: Option<&str>,
    ) -> Vec<ModelSessionKey> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let mut idle: Vec<&LoadedModelEntry> = guard
            .entries
            .values()
            .filter(|e| {
                e.active_requests == 0
                    && matches!(
                        e.state,
                        ModelLifecycleState::Idle | ModelLifecycleState::Ready
                    )
            })
            .collect();

        // Sort eviction priority:
        // 1. Never evict the model matching `next_stage` first
        // 2. Prefer freeing larger footprints with lower reload cost and older last_used timestamps
        idle.sort_by(|a, b| {
            let a_next = next_stage.is_some_and(|s| a.stage_name == s);
            let b_next = next_stage.is_some_and(|s| b.stage_name == s);
            a_next
                .cmp(&b_next)
                .then_with(|| a.last_used_unix_ms.cmp(&b.last_used_unix_ms))
                .then_with(|| b.estimated_memory_bytes.cmp(&a.estimated_memory_bytes))
        });

        let mut selected = Vec::new();
        let mut freed = 0u64;
        for e in idle {
            selected.push(e.key.clone());
            freed = freed.saturating_add(e.estimated_memory_bytes);
            if freed >= bytes_needed {
                break;
            }
        }
        selected
    }

    /// Marks an idle session evicted. Refuses to evict a session with `active_requests > 0`!
    #[must_use]
    pub fn mark_evicted(&self, key: &ModelSessionKey) -> bool {
        let cid = key.canonical_id();
        if let Ok(mut guard) = self.inner.lock()
            && let Some(entry) = guard.entries.get(&cid)
            && entry.active_requests == 0
        {
            guard.entries.remove(&cid);
            guard.total_evictions += 1;
            return true;
        }
        false
    }

    /// Invalidates all entries owned by a crashed or recycled worker generation.
    pub fn clear_worker_generation(&self, worker_generation: u64) -> usize {
        if let Ok(mut guard) = self.inner.lock() {
            let before = guard.entries.len();
            guard
                .entries
                .retain(|_, v| v.worker_generation != worker_generation);
            return before.saturating_sub(guard.entries.len());
        }
        0
    }

    /// Total estimated memory of idle evictable sessions.
    #[must_use]
    pub fn idle_evictable_bytes(&self) -> u64 {
        self.inner
            .lock()
            .map(|g| {
                g.entries
                    .values()
                    .filter(|e| {
                        e.active_requests == 0
                            && matches!(
                                e.state,
                                ModelLifecycleState::Idle | ModelLifecycleState::Ready
                            )
                    })
                    .map(|e| e.estimated_memory_bytes)
                    .sum()
            })
            .unwrap_or(0)
    }

    #[must_use]
    pub fn statistics(&self) -> LifecycleStatistics {
        match self.inner.lock() {
            Ok(g) => {
                let entries: Vec<LoadedModelEntry> = g.entries.values().cloned().collect();
                let bytes = entries.iter().map(|e| e.estimated_memory_bytes).sum();
                LifecycleStatistics {
                    resident_count: entries.len(),
                    total_resident_estimated_bytes: bytes,
                    total_loads: g.total_loads,
                    total_reuses: g.total_reuses,
                    total_evictions: g.total_evictions,
                    total_failed_loads: g.total_failed_loads,
                    entries,
                }
            }
            Err(_) => LifecycleStatistics {
                resident_count: 0,
                total_resident_estimated_bytes: 0,
                total_loads: 0,
                total_reuses: 0,
                total_evictions: 0,
                total_failed_loads: 0,
                entries: Vec::new(),
            },
        }
    }
}
