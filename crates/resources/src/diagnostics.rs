//! Frontend-agnostic performance diagnostics snapshot and bounded resource event queue
//! designed for future Tauri desktop UI subscription.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::budget::{MemoryPressureLevel, ResourceBudget};
use crate::lifecycle::LifecycleStatistics;
use crate::scheduler::SchedulerSnapshot;
use crate::telemetry::{TelemetrySample, current_unix_ms};

/// Structured resource, model lifecycle, and worker supervision event types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceEventKind {
    ResourceReserved,
    ResourceReleased,
    ModelLoaded,
    ModelEvicted,
    MemoryPressureChanged,
    BatchSizeAdjusted,
    TileSizeAdjusted,
    WorkerStarted,
    WorkerReady,
    WorkerCrashed,
    WorkerRestarted,
    WorkerStopped,
    DeviceFallback,
    OutOfMemoryRecovered,
    TelemetryUpdated,
}

/// One structured resource/worker event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceEvent {
    pub sequence: u64,
    pub timestamp_unix_ms: u64,
    pub kind: ResourceEventKind,
    pub job_id: Option<String>,
    pub stage: Option<String>,
    pub message: String,
    pub critical: bool,
}

/// Bounded resource event ring buffer that coalesces repeated `TelemetryUpdated` samples
/// so continuous monitoring never drops critical crash/checkpoint/OOM events.
#[derive(Debug, Clone)]
pub struct ResourceEventQueue {
    inner: Arc<Mutex<ResourceEventQueueInner>>,
}

#[derive(Debug)]
struct ResourceEventQueueInner {
    capacity: usize,
    next_seq: u64,
    events: VecDeque<ResourceEvent>,
}

impl ResourceEventQueue {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ResourceEventQueueInner {
                capacity: capacity.max(16),
                next_seq: 1,
                events: VecDeque::new(),
            })),
        }
    }

    pub fn push(
        &self,
        kind: ResourceEventKind,
        job_id: Option<String>,
        stage: Option<String>,
        message: impl Into<String>,
    ) {
        let critical = matches!(
            kind,
            ResourceEventKind::WorkerCrashed
                | ResourceEventKind::WorkerRestarted
                | ResourceEventKind::DeviceFallback
                | ResourceEventKind::OutOfMemoryRecovered
                | ResourceEventKind::MemoryPressureChanged
        );
        if let Ok(mut guard) = self.inner.lock() {
            let seq = guard.next_seq;
            guard.next_seq += 1;
            if kind == ResourceEventKind::TelemetryUpdated
                && let Some(pos) = guard
                    .events
                    .iter()
                    .rposition(|e| e.kind == ResourceEventKind::TelemetryUpdated)
            {
                let _ = guard.events.remove(pos);
            }
            if guard.events.len() >= guard.capacity {
                // Evict oldest non-critical event first so critical crash/OOM events survive!
                if let Some(pos) = guard.events.iter().position(|e| !e.critical) {
                    let _ = guard.events.remove(pos);
                } else {
                    let _ = guard.events.pop_front();
                }
            }
            guard.events.push_back(ResourceEvent {
                sequence: seq,
                timestamp_unix_ms: current_unix_ms(),
                kind,
                job_id,
                stage,
                message: message.into(),
                critical,
            });
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> Vec<ResourceEvent> {
        self.inner
            .lock()
            .map(|g| g.events.iter().cloned().collect())
            .unwrap_or_default()
    }
}

/// Unified GUI-ready performance and resource diagnostics snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerformanceDiagnosticsSnapshot {
    pub timestamp_unix_ms: u64,
    pub current_job_id: Option<String>,
    pub current_stage: Option<String>,
    pub active_model: Option<String>,
    pub active_worker_pid: Option<u32>,
    pub active_worker_state: String,
    pub requested_device: String,
    pub actual_device: Option<String>,
    pub memory_pressure: MemoryPressureLevel,
    pub telemetry: TelemetrySample,
    pub budget: ResourceBudget,
    pub scheduler: SchedulerSnapshot,
    pub model_lifecycle: LifecycleStatistics,
    pub current_tile_size: Option<(u32, u32)>,
    pub current_batch_size: Option<usize>,
    pub translation_context_size: Option<u32>,
    pub worker_restart_count: u64,
    pub oom_recovery_count: u64,
}
