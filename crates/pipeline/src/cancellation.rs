//! Thread-safe cooperative cancellation and pause token for `ruhmanga-pipeline` (Phase N).
//!
//! Bridges cleanly to `TranslationEngine::cancellation_handle()` and
//! `CleanerEngine::cancel_handle()` without assuming unsafe forceful native interruption.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Cooperative cancel + pause coordination handle safe to share across UI/CLI & worker threads.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancel_requested: Arc<AtomicBool>,
    pause_requested: Arc<AtomicBool>,
}

impl CancellationToken {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cooperative cancellation at the next safe stage/tile/region/commit boundary.
    pub fn request_cancel(&self) {
        self.cancel_requested.store(true, Ordering::SeqCst);
    }

    /// Requests cooperative pause at the next safe checkpoint boundary (never saves partial stage as complete).
    pub fn request_pause(&self) {
        self.pause_requested.store(true, Ordering::SeqCst);
    }

    /// Clears a pause request before resuming a paused job.
    pub fn clear_pause(&self) {
        self.pause_requested.store(false, Ordering::SeqCst);
    }

    #[must_use]
    pub fn is_cancel_requested(&self) -> bool {
        self.cancel_requested.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn is_pause_requested(&self) -> bool {
        self.pause_requested.load(Ordering::SeqCst)
    }

    /// Returns the raw cancel flag for forwarding into child engines (`TranslationEngine`, `CleanerEngine`).
    #[must_use]
    pub fn raw_cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_requested)
    }

    /// Propagates the current cancel flag into a downstream engine's `Arc<AtomicBool>` flag.
    pub fn sync_to_downstream(&self, downstream_flag: &AtomicBool) {
        if self.is_cancel_requested() {
            downstream_flag.store(true, Ordering::SeqCst);
        }
    }
}
