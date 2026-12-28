//! `ruhmanga-quality` — Centralized Quality Assurance Engine, AI-Assisted Translation
//! Verification, Visual Defect Detection, Controlled Auto-Correction, and Publication
//! Quality Gates for RuhManga AI Studio (Task 017).
//!
//! Strictly decoupled from frontend frameworks and never loads ONNX Runtime directly.

#![forbid(unsafe_code)]

pub mod cleaner;
pub mod config;
pub mod correction;
pub mod detection;
pub mod engine;
pub mod error;
pub mod gates;
pub mod metrics;
pub mod ocr;
pub mod publication;
pub mod report;
pub mod review;
pub mod rules;
pub mod scoring;
pub mod segmentation;
pub mod semantic;
pub mod store;
pub mod terminology;
pub mod translation;
pub mod types;
pub mod typesetting;

pub use cleaner::{
    CleanerCheckContext, CleanerCheckSummary, CleanerRegionInput, PixelIntegrityMeasurement,
    check_cleaner_regions, render_pixel_diff_heatmap,
};
pub use config::{
    DEFAULT_MAX_AUTO_CORRECTION_ATTEMPTS, QualityConfig, QualityProfile, QualityThresholds,
};
pub use correction::{
    CorrectionApplyResult, CreateCandidateInput, apply_correction_candidate_in_editor,
    count_critical_issues, is_safe_technical_kind, propose_correction_candidate,
    reject_correction_candidate, requires_human_approval,
};
pub use detection::{
    DetectionCheckContext, DetectionRegionInput, check_detection_regions,
    detect_missed_text_candidates,
};
pub use engine::{
    QualityCheckRequest, QualityEventSink, QualitySelfTestCheck, QualitySelfTestReport,
    QualityService, QualityWorkspacePaths, quality_image_fingerprint,
};
pub use error::{QualityError, QualityResult};
pub use gates::{CentralizedPublicationQualityGate, evaluate_publication_gate};
pub use metrics::{
    CerMeasurement, ConfusionMetrics, ConnectedComponent, MaskGroundTruthMetrics, compute_cer,
    compute_mask_ground_truth_metrics, find_connected_components, sample_local_surround_background,
};
pub use ocr::{
    OcrAlternativeInput, OcrCheckContext, OcrCheckSummary, OcrRegionInput, SecondaryOcrPlan,
    check_ocr_regions, classify_text_script, has_suspicious_ocr_repetition,
};
pub use publication::{
    PublicationCheckContext, check_encoded_image_pair, check_publication_package,
    check_publication_plan,
};
pub use report::{
    ReportExportFormat, ReportExportOptions, escape_csv_formula_safe, escape_html,
    export_report_to_file, render_report_string, scrub_sensitive_text,
};
pub use review::{mark_issue_resolved_after_recheck, record_review_decision};
pub use rules::{
    ChangeScope, RULE_CATALOG, RuleDefinition, compute_check_cache_key, find_rule,
    mandatory_rule_ids, rules_affected_by,
};
pub use scoring::compute_quality_index;
pub use segmentation::{
    SegmentationCheckContext, SegmentationCheckSummary, SegmentationRegionInput,
    check_segmentation_regions,
};
pub use semantic::{
    LocalLlamaSemanticEvaluator, SemanticEvalInput, SemanticEvaluationResponse, SemanticEvaluator,
    SemanticEvaluatorAvailability, SemanticIssueItem, build_semantic_verification_messages,
    parse_and_validate_semantic_response, probe_local_semantic_evaluator,
    run_semantic_verification,
};
pub use store::{IssueQueryFilter, PaginatedIssues};
pub use terminology::{TerminologyCheckContext, TerminologyRegionInput, check_series_consistency};
pub use translation::{
    NormalizedNumber, TranslationCheckContext, TranslationRegionInput, check_translation_regions,
    detect_turkish_dotted_i_anomaly, extract_rich_numbers,
};
pub use types::{
    CategoryQualityIndex, CheckExecutionStatus, CorrectionAttempt, CorrectionCandidate,
    CorrectionCandidateStatus, CorrectionEligibility, CorrectionPolicy, EvidenceKind, IssueStatus,
    PageQualityReport, PublicationGateStatus, PublicationQualityGateDecision,
    QUALITY_ENGINE_VERSION, QUALITY_REPORT_SCHEMA_VERSION, QualityCategory, QualityCheckResult,
    QualityEvent, QualityEventKind, QualityEvidence, QualityIndexSummary, QualityIssue,
    QualityIssueId, QualityProfileId, QualityReport, QualityRunRecord, QualityRunStatus,
    QualityScopeKind, QualitySeverity, RegionQualityReport, ReviewDecision, link_root_causes,
};
pub use typesetting::{TypesettingCheckContext, TypesettingLayerInput, check_typesetting_layers};
