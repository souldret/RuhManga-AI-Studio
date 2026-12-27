//! Structured pipeline event system, bounded event buffer, JSONL emission,
//! and honest measurement-based ETA estimation (Phases R & S).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::stage::PipelineStage;

/// Structured event categories for CLI progress, JSONL streaming, and future Tauri GUI subscriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineEventKind {
    JobCreated,
    PreflightStarted,
    PreflightCompleted,
    JobStarted,
    StageStarted,
    StageProgress,
    RegionStarted,
    RegionCompleted,
    TileCompleted,
    StageCompleted,
    StageCacheHit,
    StageInvalidated,
    Warning,
    RetryScheduled,
    ModelLoading,
    ModelLoaded,
    ModelUnloaded,
    DeviceFallback,
    CheckpointSaved,
    JobPauseRequested,
    JobPaused,
    JobResumed,
    JobCancelRequested,
    JobCancelled,
    JobInterrupted,
    JobCompleted,
    JobFailed,
}

/// Honest measurement-based ETA payload (`available = false` when insufficient warm data exists).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EtaEstimate {
    pub available: bool,
    pub remaining_seconds: Option<f64>,
    pub basis: String,
}

impl EtaEstimate {
    #[must_use]
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            remaining_seconds: None,
            basis: reason.into(),
        }
    }

    #[must_use]
    pub fn measured(seconds: f64, basis: impl Into<String>) -> Self {
        Self {
            available: true,
            remaining_seconds: Some(seconds.max(0.0)),
            basis: basis.into(),
        }
    }
}

/// Single structured pipeline progress/lifecycle event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineEvent {
    pub event_id: u64,
    pub job_id: String,
    pub timestamp_unix_ms: u64,
    pub stage: Option<PipelineStage>,
    pub event_type: PipelineEventKind,
    pub completed_units: Option<u64>,
    pub total_units: Option<u64>,
    /// Advisory estimated overall progress `[0.0, 1.0]` when stage weights apply (never fabricated).
    pub estimated_progress_ratio: Option<f32>,
    pub progress_is_estimate: bool,
    pub region_id: Option<String>,
    pub tile_index: Option<usize>,
    pub eta: Option<EtaEstimate>,
    pub message: String,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

/// Measurement-based ETA tracker that separates model init time from warm unit processing
/// and refuses to extrapolate from `< 2` warm samples.
#[derive(Debug, Clone, Default)]
pub struct EtaEstimator {
    warm_unit_durations_ms: Vec<f64>,
}

impl EtaEstimator {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a warm work-unit duration (never pass cold model initialization latency here).
    pub fn record_warm_unit_ms(&mut self, duration_ms: f64) {
        if duration_ms.is_finite() && duration_ms >= 0.0 {
            self.warm_unit_durations_ms.push(duration_ms);
        }
    }

    /// Computes ETA only when at least 2 warm samples exist and `remaining_units` is known.
    #[must_use]
    pub fn estimate_remaining(&self, remaining_units: Option<u64>) -> EtaEstimate {
        let Some(rem) = remaining_units else {
            return EtaEstimate::unavailable("total work units not yet known");
        };
        if rem == 0 {
            return EtaEstimate::measured(0.0, "stage work units complete");
        }
        if self.warm_unit_durations_ms.len() < 2 {
            return EtaEstimate::unavailable(
                "insufficient warm samples (<2); refusing to extrapolate from cold/single sample",
            );
        }
        let sum: f64 = self.warm_unit_durations_ms.iter().sum();
        let mean_ms = sum / (self.warm_unit_durations_ms.len() as f64);
        let remaining_secs = (mean_ms * (rem as f64)) / 1000.0;
        EtaEstimate::measured(
            remaining_secs,
            format!(
                "measured mean {:.1} ms/unit across {} warm sample(s)",
                mean_ms,
                self.warm_unit_durations_ms.len()
            ),
        )
    }

    #[must_use]
    pub fn mean_unit_ms(&self) -> Option<f64> {
        if self.warm_unit_durations_ms.is_empty() {
            return None;
        }
        let sum: f64 = self.warm_unit_durations_ms.iter().sum();
        Some(sum / (self.warm_unit_durations_ms.len() as f64))
    }
}

type EventCallback = Arc<dyn Fn(&PipelineEvent) + Send + Sync>;

/// Thread-safe bounded event sink with optional live callback (for CLI JSONL or future Tauri IPC).
pub struct EventBus {
    next_id: AtomicU64,
    max_retained: usize,
    retained: Mutex<VecDeque<PipelineEvent>>,
    high_water_progress: Mutex<f32>,
    callback: Option<EventCallback>,
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBus")
            .field("max_retained", &self.max_retained)
            .field("next_id", &self.next_id.load(Ordering::Relaxed))
            .finish()
    }
}

impl EventBus {
    #[must_use]
    pub fn new(max_retained: usize) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            max_retained: max_retained.max(16),
            retained: Mutex::new(VecDeque::new()),
            high_water_progress: Mutex::new(0.0),
            callback: None,
        }
    }

    #[must_use]
    pub fn with_callback<F>(mut self, cb: F) -> Self
    where
        F: Fn(&PipelineEvent) + Send + Sync + 'static,
    {
        self.callback = Some(Arc::new(cb));
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit(
        &self,
        job_id: &str,
        stage: Option<PipelineStage>,
        event_type: PipelineEventKind,
        completed_units: Option<u64>,
        total_units: Option<u64>,
        raw_progress: Option<f32>,
        region_id: Option<String>,
        tile_index: Option<usize>,
        eta: Option<EtaEstimate>,
        message: impl Into<String>,
        metadata: serde_json::Map<String, serde_json::Value>,
    ) -> PipelineEvent {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let ts = now_unix_ms();

        // Prevent progress from jumping backwards unexpectedly except on explicit retry/invalidation.
        let monotonic_progress = raw_progress.map(|p| {
            let clamped = p.clamp(0.0, 1.0);
            if matches!(
                event_type,
                PipelineEventKind::RetryScheduled | PipelineEventKind::StageInvalidated
            ) {
                if let Ok(mut hw) = self.high_water_progress.lock() {
                    *hw = clamped;
                }
                clamped
            } else if let Ok(mut hw) = self.high_water_progress.lock() {
                if clamped > *hw {
                    *hw = clamped;
                }
                *hw
            } else {
                clamped
            }
        });

        let evt = PipelineEvent {
            event_id: id,
            job_id: job_id.to_owned(),
            timestamp_unix_ms: ts,
            stage,
            event_type,
            completed_units,
            total_units,
            estimated_progress_ratio: monotonic_progress,
            progress_is_estimate: monotonic_progress.is_some(),
            region_id,
            tile_index,
            eta,
            message: message.into(),
            metadata,
        };

        if let Some(ref cb) = self.callback {
            cb(&evt);
        }
        if let Ok(mut q) = self.retained.lock() {
            if q.len() >= self.max_retained {
                q.pop_front();
            }
            q.push_back(evt.clone());
        }
        evt
    }

    #[must_use]
    pub fn snapshot(&self) -> Vec<PipelineEvent> {
        self.retained
            .lock()
            .map_or_else(|_| Vec::new(), |q| q.iter().cloned().collect())
    }
}

#[must_use]
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
