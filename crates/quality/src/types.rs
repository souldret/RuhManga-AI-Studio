//! Versioned data structures for the RuhManga AI Studio Quality Assurance Engine (Task 017).
//!
//! Design invariants:
//! - Strictly separates `QualitySeverity` from `EvidenceKind`.
//! - Strictly separates `Passed` from `Unavailable` and `Skipped`.
//! - Never presents AI assessments or heuristic scores as verified ground-truth accuracy.
//! - Uses deterministic stable issue IDs to prevent duplicate issue explosion across rechecks.

use std::collections::BTreeMap;

use ruhmanga_image::PixelRect;
use ruhmanga_storage::sha256_str_hex;
use serde::{Deserialize, Serialize};

pub const QUALITY_REPORT_SCHEMA_VERSION: u32 = 1;
pub const QUALITY_ENGINE_VERSION: &str = "0.17.0";

// ---------------------------------------------------------------------------
// Profiles, severity, evidence, check status, issue status
// ---------------------------------------------------------------------------

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum QualityProfileId {
    Fast,
    #[default]
    Balanced,
    Deep,
}

impl QualityProfileId {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Deep => "deep",
        }
    }

    #[must_use]
    pub const fn display_name_tr(self) -> &'static str {
        match self {
            Self::Fast => "Hızlı Kontrol",
            Self::Balanced => "Dengeli Kontrol",
            Self::Deep => "Derin Kontrol",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fast" | "hizli" | "hızlı" => Some(Self::Fast),
            "balanced" | "dengeli" => Some(Self::Balanced),
            "deep" | "derin" => Some(Self::Deep),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityCategory {
    Detection,
    Segmentation,
    Ocr,
    Translation,
    Terminology,
    Cleaner,
    Typesetting,
    Visual,
    Publication,
    Integrity,
}

impl QualityCategory {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Detection => "detection",
            Self::Segmentation => "segmentation",
            Self::Ocr => "ocr",
            Self::Translation => "translation",
            Self::Terminology => "terminology",
            Self::Cleaner => "cleaner",
            Self::Typesetting => "typesetting",
            Self::Visual => "visual",
            Self::Publication => "publication",
            Self::Integrity => "integrity",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "detection" => Some(Self::Detection),
            "segmentation" => Some(Self::Segmentation),
            "ocr" => Some(Self::Ocr),
            "translation" => Some(Self::Translation),
            "terminology" => Some(Self::Terminology),
            "cleaner" => Some(Self::Cleaner),
            "typesetting" => Some(Self::Typesetting),
            "visual" => Some(Self::Visual),
            "publication" => Some(Self::Publication),
            "integrity" => Some(Self::Integrity),
            _ => None,
        }
    }
}

/// Impact severity (strictly orthogonal to `EvidenceKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualitySeverity {
    Critical,
    Major,
    Minor,
    Information,
}

impl QualitySeverity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Information => "information",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "critical" => Some(Self::Critical),
            "major" => Some(Self::Major),
            "minor" => Some(Self::Minor),
            "information" | "info" => Some(Self::Information),
            _ => None,
        }
    }
}

/// Epistemic certainty of how an issue was detected.
///
/// An AI model's opinion (`ModelAssessment`) MUST NEVER be classified as `DeterministicViolation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    DeterministicViolation,
    MeasuredQualityRisk,
    HeuristicSuspicion,
    ModelAssessment,
    HumanConfirmed,
}

impl EvidenceKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DeterministicViolation => "deterministic_violation",
            Self::MeasuredQualityRisk => "measured_quality_risk",
            Self::HeuristicSuspicion => "heuristic_suspicion",
            Self::ModelAssessment => "model_assessment",
            Self::HumanConfirmed => "human_confirmed",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "deterministic_violation" => Some(Self::DeterministicViolation),
            "measured_quality_risk" => Some(Self::MeasuredQualityRisk),
            "heuristic_suspicion" => Some(Self::HeuristicSuspicion),
            "model_assessment" => Some(Self::ModelAssessment),
            "human_confirmed" => Some(Self::HumanConfirmed),
            _ => None,
        }
    }
}

/// Outcome of executing a single quality check.
///
/// `Unavailable` and `Skipped` are NEVER mapped to `Passed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckExecutionStatus {
    Passed,
    IssueFound,
    NotApplicable,
    Skipped,
    Unavailable,
    Failed,
}

impl CheckExecutionStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::IssueFound => "issue_found",
            Self::NotApplicable => "not_applicable",
            Self::Skipped => "skipped",
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
        }
    }
}

/// Persistent lifecycle state of a detected `QualityIssue`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IssueStatus {
    #[default]
    Open,
    UnderReview,
    CorrectionProposed,
    CorrectionApplied,
    Resolved,
    FalsePositive,
    AcceptedWithWarning,
    Stale,
}

impl IssueStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::UnderReview => "under_review",
            Self::CorrectionProposed => "correction_proposed",
            Self::CorrectionApplied => "correction_applied",
            Self::Resolved => "resolved",
            Self::FalsePositive => "false_positive",
            Self::AcceptedWithWarning => "accepted_with_warning",
            Self::Stale => "stale",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "under_review" => Self::UnderReview,
            "correction_proposed" => Self::CorrectionProposed,
            "correction_applied" => Self::CorrectionApplied,
            "resolved" => Self::Resolved,
            "false_positive" => Self::FalsePositive,
            "accepted_with_warning" => Self::AcceptedWithWarning,
            "stale" => Self::Stale,
            _ => Self::Open,
        }
    }

    #[must_use]
    pub const fn is_active_unresolved(self) -> bool {
        matches!(
            self,
            Self::Open | Self::UnderReview | Self::CorrectionProposed | Self::CorrectionApplied
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionPolicy {
    Disabled,
    #[default]
    SuggestOnly,
    SafeTechnicalCorrections,
    ExplicitlyApprovedCorrections,
}

impl CorrectionPolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::SuggestOnly => "suggest_only",
            Self::SafeTechnicalCorrections => "safe_technical_corrections",
            Self::ExplicitlyApprovedCorrections => "explicitly_approved_corrections",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionEligibility {
    None,
    SafeTechnicalAuto,
    HumanApprovalRequired,
    ManualActionOnly,
}

impl CorrectionEligibility {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SafeTechnicalAuto => "safe_technical_auto",
            Self::HumanApprovalRequired => "human_approval_required",
            Self::ManualActionOnly => "manual_action_only",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "none" => Self::None,
            "safe_technical_auto" => Self::SafeTechnicalAuto,
            "manual_action_only" => Self::ManualActionOnly,
            _ => Self::HumanApprovalRequired,
        }
    }
}

/// Gate verdict deciding whether a chapter/publication may proceed cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PublicationGateStatus {
    Ready,
    ReviewRequired,
    #[default]
    Incomplete,
    Blocked,
}

impl PublicationGateStatus {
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

    /// Exit code convention for `ruhmanga quality verify-gate`:
    /// - `0`: Ready
    /// - `2`: ReviewRequired (technically valid, human review pending)
    /// - `3`: Incomplete
    /// - `4`: Blocked (mandatory/deterministic critical violation)
    #[must_use]
    pub const fn cli_exit_code(self) -> u8 {
        match self {
            Self::Ready => 0,
            Self::ReviewRequired => 2,
            Self::Incomplete => 3,
            Self::Blocked => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityScopeKind {
    Region,
    Page,
    EditorDocument,
    Chapter,
    Batch,
    Publication,
    Recheck,
}

impl QualityScopeKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Region => "region",
            Self::Page => "page",
            Self::EditorDocument => "editor_document",
            Self::Chapter => "chapter",
            Self::Batch => "batch",
            Self::Publication => "publication",
            Self::Recheck => "recheck",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "region" => Self::Region,
            "page" => Self::Page,
            "editor_document" => Self::EditorDocument,
            "chapter" => Self::Chapter,
            "batch" => Self::Batch,
            "publication" => Self::Publication,
            _ => Self::Recheck,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityRunStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl QualityRunStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

// ---------------------------------------------------------------------------
// Stable issue identity & core records
// ---------------------------------------------------------------------------

/// Stable deterministic identifier (`qi-<16-hex>`) derived from rule + target scope so
/// rechecking the same defect updates or re-validates instead of multiplying duplicates.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QualityIssueId(pub String);

impl QualityIssueId {
    #[must_use]
    pub fn compute(
        rule_id: &str,
        scope_anchor: &str,
        region_id: Option<&str>,
        layer_id: Option<&str>,
        discriminator: &str,
    ) -> Self {
        let key = format!(
            "{rule_id}|{scope_anchor}|{}|{}|{discriminator}",
            region_id.unwrap_or("-"),
            layer_id.unwrap_or("-")
        );
        let hex = sha256_str_hex(&key);
        Self(format!("qi-{}", &hex[..16]))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Supporting visual or structured evidence linked to a `QualityIssue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityEvidence {
    pub evidence_id: String,
    pub issue_id: String,
    pub kind: String,
    pub label: String,
    pub asset_path: Option<String>,
    pub mime_type: Option<String>,
    pub document_revision: Option<u64>,
    pub metadata: serde_json::Value,
    pub created_unix_ms: u64,
}

/// Complete quality issue record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityIssue {
    pub issue_id: QualityIssueId,
    pub rule_id: String,
    pub rule_version: String,
    pub category: QualityCategory,
    pub severity: QualitySeverity,
    pub evidence_kind: EvidenceKind,
    pub status: IssueStatus,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub batch_chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub job_id: Option<String>,
    pub publication_id: Option<String>,
    pub region_id: Option<String>,
    pub layer_id: Option<String>,
    pub document_id: Option<String>,
    pub document_revision: Option<u64>,
    pub source_fingerprint: String,
    pub root_cause_issue_id: Option<String>,
    pub affected_rect: Option<PixelRect>,
    pub explanation: String,
    pub technical_evidence: serde_json::Value,
    pub detection_method: String,
    pub confidence: Option<f32>,
    pub confidence_note: Option<String>,
    pub suggested_action: String,
    pub correction_eligibility: CorrectionEligibility,
    /// `true` iff this issue is a deterministic critical technical violation that MUST NOT
    /// be bypassed via `FalsePositive` or `AcceptedWithWarning`.
    pub deterministic_blocking: bool,
    pub evidence_items: Vec<QualityEvidence>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

impl QualityIssue {
    #[must_use]
    pub fn is_mandatory_blocker(&self) -> bool {
        self.deterministic_blocking
            && self.severity == QualitySeverity::Critical
            && self.evidence_kind == EvidenceKind::DeterministicViolation
            && self.status.is_active_unresolved()
    }
}

/// Result of running a single quality rule / check group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityCheckResult {
    pub rule_id: String,
    pub rule_version: String,
    pub category: QualityCategory,
    pub status: CheckExecutionStatus,
    pub mandatory: bool,
    pub deterministic: bool,
    pub cache_hit: bool,
    pub duration_ms: f64,
    pub model_used: Option<String>,
    pub reason: Option<String>,
    pub issue_count: usize,
}

/// Explainable, optional subcategory score (strictly NOT ground-truth accuracy!).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoryQualityIndex {
    pub category: String,
    /// `None` when no checks in this category were executed (NEVER defaults to 100!).
    pub index_0_to_100: Option<f64>,
    pub weight: f64,
    pub checks_executed: usize,
    pub checks_unavailable: usize,
    pub critical_issues: usize,
    pub major_issues: usize,
    pub minor_issues: usize,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityIndexSummary {
    pub overall_index_0_to_100: Option<f64>,
    pub categories: Vec<CategoryQualityIndex>,
    pub formula_description: String,
    pub disclaimer: String,
    pub blocked_by_critical: bool,
}

/// Correction candidate proposed by deterministic logic or local AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionCandidateStatus {
    Proposed,
    Accepted,
    Applied,
    Rejected,
    RolledBack,
    Stale,
}

impl CorrectionCandidateStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
            Self::Applied => "applied",
            Self::Rejected => "rejected",
            Self::RolledBack => "rolled_back",
            Self::Stale => "stale",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "accepted" => Self::Accepted,
            "applied" => Self::Applied,
            "rejected" => Self::Rejected,
            "rolled_back" => Self::RolledBack,
            "stale" => Self::Stale,
            _ => Self::Proposed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrectionCandidate {
    pub candidate_id: String,
    pub issue_id: String,
    pub document_id: Option<String>,
    pub base_revision: Option<u64>,
    pub region_id: Option<String>,
    pub layer_id: Option<String>,
    pub correction_kind: String,
    pub safe_auto_eligible: bool,
    pub original_value: String,
    pub suggested_value: String,
    pub explanation: String,
    pub model_id: Option<String>,
    pub context_snapshot_id: Option<String>,
    pub estimated_impact: String,
    pub validation_passed: bool,
    pub validation_notes: Vec<String>,
    pub status: CorrectionCandidateStatus,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub input_fingerprint: String,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrectionAttempt {
    pub attempt_id: String,
    pub issue_id: String,
    pub candidate_id: Option<String>,
    pub attempt_number: u32,
    pub policy_used: CorrectionPolicy,
    pub outcome: String,
    pub rolled_back: bool,
    pub new_critical_introduced: bool,
    pub before_revision: Option<u64>,
    pub after_revision: Option<u64>,
    pub notes: String,
    pub created_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDecision {
    pub decision_id: String,
    pub issue_id: String,
    pub previous_status: IssueStatus,
    pub new_status: IssueStatus,
    pub decision_kind: String,
    pub note: String,
    pub document_revision: Option<u64>,
    pub reviewer: String,
    pub created_unix_ms: u64,
}

/// Gate evaluation summary attached to a chapter/publication quality report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationQualityGateDecision {
    pub status: PublicationGateStatus,
    pub local_export_allowed: bool,
    /// Quality gate alone NEVER authorizes automatic live website upload!
    pub auto_live_upload_authorized: bool,
    pub mandatory_blockers: Vec<String>,
    pub review_items: Vec<String>,
    pub unavailable_optional_checks: Vec<String>,
    pub summary_tr: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionQualityReport {
    pub region_id: String,
    pub critical_issues: usize,
    pub major_issues: usize,
    pub minor_issues: usize,
    pub info_issues: usize,
    pub root_cause_ids: Vec<String>,
    pub issue_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageQualityReport {
    pub page_id: Option<String>,
    pub job_id: Option<String>,
    pub document_id: Option<String>,
    pub document_revision: Option<u64>,
    pub source_fingerprint: String,
    pub region_count: usize,
    pub critical_issues: usize,
    pub major_issues: usize,
    pub minor_issues: usize,
    pub info_issues: usize,
    pub review_required: bool,
    pub regions: Vec<RegionQualityReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityRunRecord {
    pub run_id: String,
    pub scope_kind: QualityScopeKind,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub batch_chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub job_id: Option<String>,
    pub publication_id: Option<String>,
    pub profile_id: QualityProfileId,
    pub status: QualityRunStatus,
    pub total_rules: usize,
    pub completed_rules: usize,
    pub unavailable_rules: usize,
    pub duration_ms: u64,
    pub error_message: Option<String>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
    pub completed_unix_ms: Option<u64>,
}

/// Unified quality report persisted in SQLite and exported to JSON / CSV / HTML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityReport {
    pub schema_version: u32,
    pub engine_version: String,
    pub report_id: String,
    pub run_id: String,
    pub scope_kind: QualityScopeKind,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub batch_chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub job_id: Option<String>,
    pub publication_id: Option<String>,
    pub document_id: Option<String>,
    pub document_revision: Option<u64>,
    pub profile: QualityProfileId,
    pub input_fingerprints: BTreeMap<String, String>,
    pub page_count: usize,
    pub region_count: usize,
    pub enabled_checks: Vec<String>,
    pub checks: Vec<QualityCheckResult>,
    pub checks_passed: usize,
    pub checks_issue_found: usize,
    pub checks_not_applicable: usize,
    pub checks_skipped: usize,
    pub checks_unavailable: usize,
    pub checks_failed: usize,
    pub rule_versions: BTreeMap<String, String>,
    pub models_used: Vec<String>,
    pub critical_issues: usize,
    pub major_issues: usize,
    pub minor_issues: usize,
    pub info_issues: usize,
    pub open_issues: usize,
    pub resolved_issues: usize,
    pub issues: Vec<QualityIssue>,
    pub pages: Vec<PageQualityReport>,
    pub review_decisions: Vec<ReviewDecision>,
    pub correction_candidates: Vec<CorrectionCandidate>,
    pub correction_attempts: Vec<CorrectionAttempt>,
    pub quality_index: Option<QualityIndexSummary>,
    pub gate: PublicationQualityGateDecision,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub duration_ms: f64,
    pub cache_hits: usize,
    pub created_unix_ms: u64,
}

/// Real-time structured progress events emitted to CLI / Tauri frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityEventKind {
    QualityCheckStarted,
    QualityRuleStarted,
    QualityIssueDetected,
    QualityRuleCompleted,
    QualityCheckUnavailable,
    QualityReportCreated,
    CorrectionCandidateCreated,
    CorrectionApplied,
    CorrectionRejected,
    CorrectionRolledBack,
    IssueResolved,
    QualityGateChanged,
    QualityCheckCompleted,
    QualityCheckFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityEvent {
    pub event_seq: u64,
    pub kind: QualityEventKind,
    pub run_id: String,
    pub job_id: Option<String>,
    pub chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub region_id: Option<String>,
    pub document_revision: Option<u64>,
    pub completed_units: Option<usize>,
    pub total_units: Option<usize>,
    pub indeterminate: bool,
    pub message: String,
    pub timestamp_unix_ms: u64,
}

/// Groups downstream issues under upstream root causes (e.g. failed/empty OCR -> missing
/// translation -> skipped cleaning/typesetting) so a single defect isn't double-counted as
/// independent unrelated root errors.
pub fn link_root_causes(issues: &mut [QualityIssue]) {
    let mut ocr_roots: BTreeMap<String, String> = BTreeMap::new();
    let mut trans_roots: BTreeMap<String, String> = BTreeMap::new();
    let mut seg_roots: BTreeMap<String, String> = BTreeMap::new();

    for iss in issues.iter() {
        let Some(ref rid) = iss.region_id else {
            continue;
        };
        match iss.category {
            QualityCategory::Ocr
                if matches!(
                    iss.rule_id.as_str(),
                    "ocr.missing_result" | "ocr.empty_text" | "ocr.invalid_unicode"
                ) =>
            {
                ocr_roots
                    .entry(rid.clone())
                    .or_insert_with(|| iss.issue_id.as_str().to_owned());
            }
            QualityCategory::Translation
                if matches!(
                    iss.rule_id.as_str(),
                    "translation.missing" | "translation.empty_target"
                ) =>
            {
                trans_roots
                    .entry(rid.clone())
                    .or_insert_with(|| iss.issue_id.as_str().to_owned());
            }
            QualityCategory::Segmentation if iss.rule_id == "segmentation.empty_mask" => {
                seg_roots
                    .entry(rid.clone())
                    .or_insert_with(|| iss.issue_id.as_str().to_owned());
            }
            _ => {}
        }
    }

    for iss in issues.iter_mut() {
        if iss.root_cause_issue_id.is_some() {
            continue;
        }
        let Some(ref rid) = iss.region_id else {
            continue;
        };
        match iss.category {
            QualityCategory::Translation => {
                if let Some(root) = ocr_roots.get(rid)
                    && root != iss.issue_id.as_str()
                {
                    iss.root_cause_issue_id = Some(root.clone());
                }
            }
            QualityCategory::Cleaner => {
                if let Some(root) = seg_roots
                    .get(rid)
                    .or_else(|| trans_roots.get(rid))
                    .or_else(|| ocr_roots.get(rid))
                    && root != iss.issue_id.as_str()
                {
                    iss.root_cause_issue_id = Some(root.clone());
                }
            }
            QualityCategory::Typesetting => {
                if let Some(root) = trans_roots.get(rid).or_else(|| ocr_roots.get(rid))
                    && root != iss.issue_id.as_str()
                {
                    iss.root_cause_issue_id = Some(root.clone());
                }
            }
            _ => {}
        }
    }
}
