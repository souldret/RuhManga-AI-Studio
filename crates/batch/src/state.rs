//! Persistent batch/chapter/page state machines with backend-enforced transitions.

use serde::{Deserialize, Serialize};

use crate::error::{BatchError, BatchResult};

/// High-level lifecycle of one persistent batch job (mirrors `PipelineStatus` semantics).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    #[default]
    Draft,
    Ready,
    Queued,
    Running,
    PauseRequested,
    Paused,
    CancelRequested,
    Cancelled,
    Interrupted,
    Completed,
    CompletedWithReview,
    PartiallyCompleted,
    Failed,
    Blocked,
}

impl BatchStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Ready => "ready",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::PauseRequested => "pause_requested",
            Self::Paused => "paused",
            Self::CancelRequested => "cancel_requested",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Completed => "completed",
            Self::CompletedWithReview => "completed_with_review",
            Self::PartiallyCompleted => "partially_completed",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "draft" => Self::Draft,
            "ready" => Self::Ready,
            "queued" => Self::Queued,
            "running" => Self::Running,
            "pause_requested" => Self::PauseRequested,
            "paused" => Self::Paused,
            "cancel_requested" => Self::CancelRequested,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "completed" => Self::Completed,
            "completed_with_review" => Self::CompletedWithReview,
            "partially_completed" => Self::PartiallyCompleted,
            "failed" => Self::Failed,
            "blocked" => Self::Blocked,
            _ => Self::Draft,
        }
    }

    /// Backend-authoritative legal transition matrix.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        if matches!((self, next), (a, b) if a as u8 == b as u8) {
            return true;
        }
        match self {
            Self::Draft => matches!(next, Self::Ready | Self::Cancelled | Self::Failed),
            Self::Ready | Self::Paused | Self::Interrupted => matches!(
                next,
                Self::Queued
                    | Self::Running
                    | Self::PauseRequested
                    | Self::Paused
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Blocked
                    | Self::Failed
            ),
            Self::Queued => matches!(
                next,
                Self::Running
                    | Self::PauseRequested
                    | Self::Paused
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Interrupted
                    | Self::Blocked
                    | Self::Failed
            ),
            Self::Running => matches!(
                next,
                Self::PauseRequested
                    | Self::Paused
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Interrupted
                    | Self::Completed
                    | Self::CompletedWithReview
                    | Self::PartiallyCompleted
                    | Self::Failed
                    | Self::Blocked
                    | Self::Ready
                    | Self::Queued
            ),
            Self::PauseRequested => matches!(
                next,
                Self::Paused
                    | Self::Running
                    | Self::Interrupted
                    | Self::CancelRequested
                    | Self::Cancelled
                    | Self::Failed
                    | Self::Blocked
            ),
            Self::CancelRequested => {
                matches!(next, Self::Cancelled | Self::Interrupted | Self::Failed)
            }
            Self::Completed | Self::CompletedWithReview | Self::PartiallyCompleted => {
                matches!(
                    next,
                    Self::Running | Self::Queued | Self::Ready | Self::Blocked | Self::Failed
                )
            }
            Self::Failed | Self::Blocked | Self::Cancelled => {
                matches!(
                    next,
                    Self::Ready | Self::Queued | Self::Running | Self::Cancelled
                )
            }
        }
    }

    /// Validates and returns `next`, or fails with `InvalidStateTransition`.
    pub fn transition(self, next: Self, batch_id: &str) -> BatchResult<Self> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(BatchError::InvalidStateTransition {
                entity: "batch".to_owned(),
                id: batch_id.to_owned(),
                from: self.as_str().to_owned(),
                to: next.as_str().to_owned(),
            })
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::CompletedWithReview
                | Self::PartiallyCompleted
                | Self::Cancelled
                | Self::Failed
                | Self::Blocked
        )
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Running | Self::PauseRequested | Self::CancelRequested
        )
    }
}

/// Chapter processing status derived from its page tasks (never marked completed if any page is incomplete).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChapterStatus {
    #[default]
    Pending,
    Queued,
    Running,
    Paused,
    Interrupted,
    Completed,
    CompletedWithReview,
    PartiallyCompleted,
    Failed,
    Cancelled,
    Blocked,
}

impl ChapterStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Interrupted => "interrupted",
            Self::Completed => "completed",
            Self::CompletedWithReview => "completed_with_review",
            Self::PartiallyCompleted => "partially_completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "pending" => Self::Pending,
            "queued" => Self::Queued,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "interrupted" => Self::Interrupted,
            "completed" => Self::Completed,
            "completed_with_review" => Self::CompletedWithReview,
            "partially_completed" => Self::PartiallyCompleted,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "blocked" => Self::Blocked,
            _ => Self::Pending,
        }
    }
}

/// Persistent page task queue status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QueueStatus {
    #[default]
    Queued,
    Running,
    Paused,
    Completed,
    CompletedWithReview,
    Failed,
    Cancelled,
    Interrupted,
    Blocked,
}

impl QueueStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::CompletedWithReview => "completed_with_review",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "completed_with_review" => Self::CompletedWithReview,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "blocked" => Self::Blocked,
            _ => Self::Queued,
        }
    }

    #[must_use]
    pub const fn is_success(self) -> bool {
        matches!(self, Self::Completed | Self::CompletedWithReview)
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::CompletedWithReview
                | Self::Failed
                | Self::Cancelled
                | Self::Blocked
        )
    }

    #[must_use]
    pub const fn is_active_claim(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// Queue priority class; higher `rank()` is scheduled first at safe boundaries.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum QueuePriority {
    Low,
    #[default]
    Normal,
    High,
    Critical,
}

impl QueuePriority {
    #[must_use]
    pub const fn rank(self) -> i64 {
        match self {
            Self::Low => 0,
            Self::Normal => 1,
            Self::High => 2,
            Self::Critical => 3,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "high" => Self::High,
            "critical" | "urgent" => Self::Critical,
            _ => Self::Normal,
        }
    }

    #[must_use]
    pub const fn from_rank(rank: i64) -> Self {
        match rank {
            i64::MIN..=0 => Self::Low,
            1 => Self::Normal,
            2 => Self::High,
            _ => Self::Critical,
        }
    }
}

/// Processing mode genuinely supported by the batch scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BatchProcessingMode {
    /// Run each page through the full pipeline one by one, reusing warm model sessions.
    PageByPage,
    /// Process bounded chronological page windows, reusing compatible model sessions within
    /// the window and committing each verified page independently.
    Hybrid,
    /// Selected automatically: `Hybrid` when `page_window_size > 1`, otherwise `PageByPage`.
    #[default]
    Auto,
    /// Reserved for future full stage-by-stage chapter orchestration; explicitly rejected when
    /// requested so it is never presented as a working mode.
    StageByStage,
}

/// Batch-level failure handling policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BatchFailurePolicy {
    /// Stop claiming new pages and mark batch failed; completed pages are preserved.
    StopEntireBatch,
    /// Stop the current chapter after a page failure; continue other chapters.
    StopCurrentChapter,
    /// Mark failed page, preserve completed pages, continue independent pages/chapters.
    #[default]
    ContinueWithReview,
}

/// Context dependency behavior when queue priority promotes a later chapter ahead of earlier ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContextDependencyPolicy {
    /// Wait until earlier same-series chapters in this batch complete before starting later ones.
    WaitForRequiredContext,
    /// Use the frozen approved batch memory snapshot; safe against future-chapter leakage and
    /// allows priority reordering of chapters.
    #[default]
    UseApprovedSnapshot,
    /// Use the frozen approved snapshot with an explicitly reduced policy (glossary + characters
    /// only; no TM/summaries/facts injection) for promoted chapters.
    ReducedContext,
}

/// Batch memory snapshot consistency policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemorySnapshotPolicy {
    /// Freeze an immutable SQLite copy of series memory at batch start; later user edits apply
    /// to the next batch/chapter snapshot only.
    #[default]
    FrozenChapterSnapshot,
}

/// Whether a chapter's outputs are technically publishable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChapterReadiness {
    Ready,
    ReviewRequired,
    #[default]
    Incomplete,
    Blocked,
}

impl ChapterReadiness {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::ReviewRequired => "review_required",
            Self::Incomplete => "incomplete",
            Self::Blocked => "blocked",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "ready" => Self::Ready,
            "review_required" => Self::ReviewRequired,
            "blocked" => Self::Blocked,
            _ => Self::Incomplete,
        }
    }
}

/// Per-page export eligibility derived from real validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageExportEligibility {
    Eligible,
    EligibleWithReview,
    MissingOutput,
    Failed,
    Stale,
    Invalid,
}

impl PageExportEligibility {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::EligibleWithReview => "eligible_with_review",
            Self::MissingOutput => "missing_output",
            Self::Failed => "failed",
            Self::Stale => "stale",
            Self::Invalid => "invalid",
        }
    }

    #[must_use]
    pub const fn is_technically_exportable(self) -> bool {
        matches!(self, Self::Eligible | Self::EligibleWithReview)
    }
}

/// Import manifest lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportStatus {
    #[default]
    Draft,
    Validated,
    Committed,
    Cancelled,
    Failed,
}

impl ImportStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Validated => "validated",
            Self::Committed => "committed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "validated" => Self::Validated,
            "committed" => Self::Committed,
            "cancelled" => Self::Cancelled,
            "failed" => Self::Failed,
            _ => Self::Draft,
        }
    }
}

/// Chapter grouping source in import plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GroupingSource {
    #[default]
    Auto,
    Folder,
    Archive,
    SelectedImages,
    Manual,
    ExistingChapter,
}

impl GroupingSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Folder => "folder",
            Self::Archive => "archive",
            Self::SelectedImages => "selected_images",
            Self::Manual => "manual",
            Self::ExistingChapter => "existing_chapter",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "folder" => Self::Folder,
            "archive" => Self::Archive,
            "selected_images" => Self::SelectedImages,
            "manual" => Self::Manual,
            "existing_chapter" => Self::ExistingChapter,
            _ => Self::Auto,
        }
    }
}
