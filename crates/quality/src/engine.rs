//! Central `QualityService` orchestrating unified quality checks across:
//! - `EditorDocument` (Task 013)
//! - Standalone `JobId` (Task 010)
//! - Multi-page `BatchChapter` & `Batch` (Task 015)
//! - `PublicationPlan` & `PublicationRecord` / ZIP packages (Task 016)
//! - Incremental quality rechecking with SQLite cache (Phase AG)
//! - Controlled auto-correction & human review workflow (Phases AC–AF, Z)
//! - Offline self-test (`run_self_test`)

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ruhmanga_batch::{BatchChapterRecord, PageTaskRecord, generate_entity_id};
use ruhmanga_detection::{DetectionClass, compute_image_fingerprint};
use ruhmanga_editor::{EditorDocument, EditorService};
use ruhmanga_image::{
    CropBoundsPolicy, ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, PixelFormat,
    PixelRect, decode_image_file, generate_deterministic_pattern,
};
use ruhmanga_memory::MemoryService;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{DetectedScript, OcrConfidenceKind, OcrLanguage};
use ruhmanga_publication::{PublicationManifest, PublicationService};
use ruhmanga_storage::{StorageDatabase, now_unix_ms, sha256_file_hex, sha256_str_hex};
use ruhmanga_translation::{TranslationLanguage, TranslationProfile};
use ruhmanga_typesetting::{FontManager, StylePreset, TextStyle, TsRect};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cleaner::{CleanerCheckContext, CleanerRegionInput, check_cleaner_regions};
use crate::config::{QualityConfig, QualityProfile};
use crate::correction::{
    CorrectionApplyResult, CreateCandidateInput, apply_correction_candidate_in_editor,
    count_critical_issues, propose_correction_candidate, reject_correction_candidate,
};
use crate::detection::{
    DetectionCheckContext, DetectionRegionInput, check_detection_regions,
    detect_missed_text_candidates,
};
use crate::error::{QualityError, QualityResult};
use crate::gates::{CentralizedPublicationQualityGate, evaluate_publication_gate};
use crate::ocr::{OcrCheckContext, OcrRegionInput, check_ocr_regions};
use crate::publication::{
    PublicationCheckContext, check_publication_package, check_publication_plan,
};
use crate::report::{ReportExportOptions, export_report_to_file};
use crate::review::{mark_issue_resolved_after_recheck, record_review_decision};
use crate::rules::{
    ChangeScope, RULE_CATALOG, compute_check_cache_key, find_rule, rules_affected_by,
};
use crate::scoring::compute_quality_index;
use crate::segmentation::{
    SegmentationCheckContext, SegmentationRegionInput, check_segmentation_regions,
};
use crate::semantic::{
    SemanticEvalInput, SemanticEvaluator, SemanticEvaluatorAvailability,
    probe_local_semantic_evaluator, run_semantic_verification,
};
use crate::store::{self, CachedRulePayload, IssueQueryFilter, PaginatedIssues};
use crate::terminology::{
    TerminologyCheckContext, TerminologyRegionInput, check_series_consistency,
};
use crate::translation::{
    TranslationCheckContext, TranslationRegionInput, check_translation_regions,
};
use crate::types::{
    CheckExecutionStatus, CorrectionCandidate, CorrectionEligibility, CorrectionPolicy,
    EvidenceKind, IssueStatus, PageQualityReport, PublicationGateStatus,
    PublicationQualityGateDecision, QUALITY_ENGINE_VERSION, QUALITY_REPORT_SCHEMA_VERSION,
    QualityCategory, QualityCheckResult, QualityEvent, QualityEventKind, QualityIssue,
    QualityIssueId, QualityProfileId, QualityReport, QualityRunRecord, QualityRunStatus,
    QualityScopeKind, QualitySeverity, RegionQualityReport, ReviewDecision, link_root_causes,
};
use crate::typesetting::{
    TypesettingCheckContext, TypesettingLayerInput, check_typesetting_layers,
};

pub type QualityEventSink = Arc<dyn Fn(QualityEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct QualityWorkspacePaths {
    pub root_dir: PathBuf,
    pub evidence_dir: PathBuf,
    pub reports_dir: PathBuf,
    pub jobs_dir: PathBuf,
}

impl QualityWorkspacePaths {
    #[must_use]
    pub fn under_root(root: &Path, jobs_dir: PathBuf) -> Self {
        let q_root = root.join("quality");
        Self {
            evidence_dir: q_root.join("evidence"),
            reports_dir: q_root.join("reports"),
            root_dir: q_root,
            jobs_dir,
        }
    }

    pub fn ensure_dirs(&self) -> QualityResult<()> {
        for d in [&self.root_dir, &self.evidence_dir, &self.reports_dir] {
            fs::create_dir_all(d).map_err(|e| QualityError::io(d, &e))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityCheckRequest {
    pub scope_kind: QualityScopeKind,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub batch_chapter_id: Option<String>,
    pub page_id: Option<String>,
    pub job_id: Option<String>,
    pub document_id: Option<String>,
    pub publication_id: Option<String>,
    pub region_id: Option<String>,
    #[serde(default)]
    pub config: QualityConfig,
    /// Optional change triggers for incremental rechecking (Phase AG).
    #[serde(default)]
    pub changed_scopes: Vec<ChangeScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualitySelfTestCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualitySelfTestReport {
    pub all_passed: bool,
    pub checks: Vec<QualitySelfTestCheck>,
}

#[derive(Debug, Default)]
struct ActiveRunControls {
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
}

/// Central thread-safe Quality Assurance Service backed by SQLite (`StorageDatabase`),
/// `MemoryService`, `EditorService`, and `PublicationService`.
pub struct QualityService {
    db: Arc<StorageDatabase>,
    memory: Arc<MemoryService>,
    editor: Arc<EditorService>,
    publication: Option<Arc<PublicationService>>,
    paths: QualityWorkspacePaths,
    models_dir: Option<PathBuf>,
    active_runs: Mutex<BTreeMap<String, ActiveRunControls>>,
    event_seq: AtomicU64,
}

impl std::fmt::Debug for QualityService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QualityService")
            .field("root_dir", &self.paths.root_dir)
            .finish()
    }
}

impl QualityService {
    pub fn new(
        db: Arc<StorageDatabase>,
        memory: Arc<MemoryService>,
        editor: Arc<EditorService>,
        publication: Option<Arc<PublicationService>>,
        paths: QualityWorkspacePaths,
        models_dir: Option<PathBuf>,
    ) -> QualityResult<Self> {
        paths.ensure_dirs()?;
        store::sync_rule_catalog(&db)?;
        Ok(Self {
            db,
            memory,
            editor,
            publication,
            paths,
            models_dir,
            active_runs: Mutex::new(BTreeMap::new()),
            event_seq: AtomicU64::new(0),
        })
    }

    #[must_use]
    pub fn db(&self) -> &Arc<StorageDatabase> {
        &self.db
    }

    #[must_use]
    pub fn paths(&self) -> &QualityWorkspacePaths {
        &self.paths
    }

    #[must_use]
    pub fn list_profiles(&self) -> Vec<QualityProfile> {
        QualityProfile::all_builtins()
    }

    pub fn validate_config(&self, cfg: &QualityConfig) -> QualityResult<()> {
        cfg.validate()
    }

    #[must_use]
    pub fn publication_quality_gate(&self) -> CentralizedPublicationQualityGate {
        CentralizedPublicationQualityGate::new(Arc::clone(&self.db))
    }

    #[must_use]
    pub fn probe_semantic_evaluator(
        &self,
        preferred_model_id: Option<&str>,
        translator_model_id: Option<&str>,
    ) -> SemanticEvaluatorAvailability {
        let Ok(registry) = ModelRegistry::load_builtin() else {
            return SemanticEvaluatorAvailability {
                available: false,
                model_id: None,
                reason: "Model registry yüklenemedi.".to_owned(),
            };
        };
        let storage_res = ModelStorage::resolve(self.models_dir.clone());
        let Ok(storage) = storage_res else {
            return SemanticEvaluatorAvailability {
                available: false,
                model_id: None,
                reason: "Model depolama dizinine erişilemedi.".to_owned(),
            };
        };
        probe_local_semantic_evaluator(&registry, &storage, preferred_model_id, translator_model_id)
    }

    // -----------------------------------------------------------------------
    // Cooperative Pause / Cancel controls
    // -----------------------------------------------------------------------

    pub fn request_cancel(&self, run_id: &str) -> QualityResult<()> {
        if let Ok(map) = self.active_runs.lock()
            && let Some(ctrl) = map.get(run_id)
        {
            ctrl.cancel.store(true, Ordering::SeqCst);
            return Ok(());
        }
        Err(QualityError::not_found("active_quality_run", run_id))
    }

    pub fn request_pause(&self, run_id: &str) -> QualityResult<()> {
        if let Ok(map) = self.active_runs.lock()
            && let Some(ctrl) = map.get(run_id)
        {
            ctrl.pause.store(true, Ordering::SeqCst);
            return Ok(());
        }
        Err(QualityError::not_found("active_quality_run", run_id))
    }

    pub fn request_resume(&self, run_id: &str) -> QualityResult<()> {
        if let Ok(map) = self.active_runs.lock()
            && let Some(ctrl) = map.get(run_id)
        {
            ctrl.pause.store(false, Ordering::SeqCst);
            return Ok(());
        }
        Err(QualityError::not_found("active_quality_run", run_id))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_event(
        &self,
        sink: Option<&QualityEventSink>,
        kind: QualityEventKind,
        run_id: &str,
        req: &QualityCheckRequest,
        completed: Option<usize>,
        total: Option<usize>,
        msg: impl Into<String>,
    ) {
        if let Some(cb) = sink {
            let seq = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
            cb(QualityEvent {
                event_seq: seq,
                kind,
                run_id: run_id.to_owned(),
                job_id: req.job_id.clone(),
                chapter_id: req
                    .batch_chapter_id
                    .clone()
                    .or_else(|| req.chapter_id.clone()),
                page_id: req.page_id.clone(),
                region_id: req.region_id.clone(),
                document_revision: None,
                completed_units: completed,
                total_units: total,
                indeterminate: total.is_none(),
                message: msg.into(),
                timestamp_unix_ms: now_unix_ms(),
            });
        }
    }

    // -----------------------------------------------------------------------
    // Core Quality Check Execution
    // -----------------------------------------------------------------------

    /// Executes a quality check for a job, editor document, batch chapter, or publication,
    /// persisting run, report, issues, evidence, and incremental cache entries in SQLite.
    pub fn run_quality_check(
        &self,
        req: QualityCheckRequest,
        semantic_evaluator: Option<&dyn SemanticEvaluator>,
        sink: Option<&QualityEventSink>,
    ) -> QualityResult<QualityReport> {
        req.config.validate()?;
        let started = Instant::now();
        let now = now_unix_ms();
        let run_id = generate_entity_id("qrun");
        let cfg_json = serde_json::to_string(&req.config).map_err(QualityError::serialization)?;
        let cfg_fp = sha256_str_hex(&cfg_json);

        let mut run_rec = QualityRunRecord {
            run_id: run_id.clone(),
            scope_kind: req.scope_kind,
            series_id: req.series_id.clone(),
            chapter_id: req.chapter_id.clone(),
            batch_chapter_id: req.batch_chapter_id.clone(),
            page_id: req.page_id.clone(),
            job_id: req.job_id.clone(),
            publication_id: req.publication_id.clone(),
            profile_id: req.config.profile,
            status: QualityRunStatus::Running,
            total_rules: RULE_CATALOG.len(),
            completed_rules: 0,
            unavailable_rules: 0,
            duration_ms: 0,
            error_message: None,
            created_unix_ms: now,
            updated_unix_ms: now,
            completed_unix_ms: None,
        };
        store::insert_run(&self.db, &run_rec, &cfg_json)?;

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let pause_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut map) = self.active_runs.lock() {
            map.insert(
                run_id.clone(),
                ActiveRunControls {
                    cancel: Arc::clone(&cancel_flag),
                    pause: Arc::clone(&pause_flag),
                },
            );
        }

        self.emit_event(
            sink,
            QualityEventKind::QualityCheckStarted,
            &run_id,
            &req,
            Some(0),
            None,
            format!(
                "Kalite kontrolü başlatıldı ({}).",
                req.config.profile.display_name_tr()
            ),
        );

        let outcome = self.execute_check_inner(
            &run_id,
            &req,
            &cfg_fp,
            semantic_evaluator,
            sink,
            &cancel_flag,
        );

        if let Ok(mut map) = self.active_runs.lock() {
            map.remove(&run_id);
        }

        match outcome {
            Ok(mut report) => {
                report.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
                store::save_report(&self.db, &report)?;
                run_rec.status = QualityRunStatus::Completed;
                run_rec.total_rules = report.checks.len();
                run_rec.completed_rules = report.checks_passed + report.checks_issue_found;
                run_rec.unavailable_rules = report.checks_unavailable;
                run_rec.duration_ms = report.duration_ms.round() as u64;
                run_rec.updated_unix_ms = now_unix_ms();
                run_rec.completed_unix_ms = Some(run_rec.updated_unix_ms);
                store::update_run(&self.db, &run_rec)?;

                self.emit_event(
                    sink,
                    QualityEventKind::QualityReportCreated,
                    &run_id,
                    &req,
                    Some(report.checks.len()),
                    Some(report.checks.len()),
                    format!("Kalite raporu `{}` oluşturuldu.", report.report_id),
                );
                self.emit_event(
                    sink,
                    QualityEventKind::QualityGateChanged,
                    &run_id,
                    &req,
                    Some(report.checks.len()),
                    Some(report.checks.len()),
                    format!("Yayın kapısı durumu: {}", report.gate.status.as_str()),
                );
                self.emit_event(
                    sink,
                    QualityEventKind::QualityCheckCompleted,
                    &run_id,
                    &req,
                    Some(report.checks.len()),
                    Some(report.checks.len()),
                    format!(
                        "Kalite kontrolü tamamlandı (kritik={}, büyük={}, küçük={}).",
                        report.critical_issues, report.major_issues, report.minor_issues
                    ),
                );
                Ok(report)
            }
            Err(err) => {
                run_rec.status = if matches!(err, QualityError::Cancelled) {
                    QualityRunStatus::Cancelled
                } else {
                    QualityRunStatus::Failed
                };
                run_rec.error_message = Some(err.to_string());
                run_rec.duration_ms = started.elapsed().as_millis() as u64;
                run_rec.updated_unix_ms = now_unix_ms();
                let _ = store::update_run(&self.db, &run_rec);
                self.emit_event(
                    sink,
                    QualityEventKind::QualityCheckFailed,
                    &run_id,
                    &req,
                    None,
                    None,
                    format!("Kalite kontrolü durdu: {err}"),
                );
                Err(err)
            }
        }
    }

    fn execute_check_inner(
        &self,
        run_id: &str,
        req: &QualityCheckRequest,
        cfg_fp: &str,
        semantic_evaluator: Option<&dyn SemanticEvaluator>,
        sink: Option<&QualityEventSink>,
        cancel_flag: &AtomicBool,
    ) -> QualityResult<QualityReport> {
        match req.scope_kind {
            QualityScopeKind::Publication => {
                self.check_publication_scope(run_id, req, sink, cancel_flag)
            }
            QualityScopeKind::Chapter | QualityScopeKind::Batch => {
                self.check_chapter_scope(run_id, req, cfg_fp, semantic_evaluator, sink, cancel_flag)
            }
            QualityScopeKind::EditorDocument
            | QualityScopeKind::Page
            | QualityScopeKind::Region
            | QualityScopeKind::Recheck => self.check_document_or_job_scope(
                run_id,
                req,
                cfg_fp,
                semantic_evaluator,
                sink,
                cancel_flag,
            ),
        }
    }

    /// Evaluates an `EditorDocument` (or loads it from a `job_id`) across all stage checkers
    /// with incremental SQLite rule caching (Phase AG).
    pub fn check_editor_document(
        &self,
        doc: &EditorDocument,
        req: &QualityCheckRequest,
        semantic_evaluator: Option<&dyn SemanticEvaluator>,
    ) -> QualityResult<QualityReport> {
        req.config.validate()?;
        let started = Instant::now();
        let run_id = generate_entity_id("qrun");
        let cfg_json = serde_json::to_string(&req.config).map_err(QualityError::serialization)?;
        let cfg_fp = sha256_str_hex(&cfg_json);
        let now = now_unix_ms();

        let mut run_rec = QualityRunRecord {
            run_id: run_id.clone(),
            scope_kind: req.scope_kind,
            series_id: req.series_id.clone(),
            chapter_id: req.chapter_id.clone(),
            batch_chapter_id: req.batch_chapter_id.clone(),
            page_id: req.page_id.clone(),
            job_id: Some(doc.job_id.clone()),
            publication_id: req.publication_id.clone(),
            profile_id: req.config.profile,
            status: QualityRunStatus::Running,
            total_rules: RULE_CATALOG.len(),
            completed_rules: 0,
            unavailable_rules: 0,
            duration_ms: 0,
            error_message: None,
            created_unix_ms: now,
            updated_unix_ms: now,
            completed_unix_ms: None,
        };
        store::insert_run(&self.db, &run_rec, &cfg_json)?;

        let mut report =
            self.evaluate_document_core(&run_id, doc, req, &cfg_fp, semantic_evaluator, None)?;
        report.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        store::save_report(&self.db, &report)?;

        run_rec.status = QualityRunStatus::Completed;
        run_rec.total_rules = report.checks.len();
        run_rec.completed_rules = report.checks_passed + report.checks_issue_found;
        run_rec.unavailable_rules = report.checks_unavailable;
        run_rec.duration_ms = report.duration_ms.round() as u64;
        run_rec.updated_unix_ms = now_unix_ms();
        run_rec.completed_unix_ms = Some(run_rec.updated_unix_ms);
        store::update_run(&self.db, &run_rec)?;

        Ok(report)
    }

    fn check_document_or_job_scope(
        &self,
        run_id: &str,
        req: &QualityCheckRequest,
        cfg_fp: &str,
        semantic_evaluator: Option<&dyn SemanticEvaluator>,
        sink: Option<&QualityEventSink>,
        cancel_flag: &AtomicBool,
    ) -> QualityResult<QualityReport> {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(QualityError::Cancelled);
        }
        let doc = if let Some(ref did) = req.document_id {
            self.editor.get_snapshot(did)?.document
        } else if let Some(ref jid) = req.job_id {
            self.editor.open_from_job(jid, false)?.document
        } else {
            return Err(QualityError::invalid_input(
                "document_id or job_id is required for page/document quality check",
            ));
        };
        self.evaluate_document_core(run_id, &doc, req, cfg_fp, semantic_evaluator, sink)
    }

    fn evaluate_document_core(
        &self,
        run_id: &str,
        doc: &EditorDocument,
        req: &QualityCheckRequest,
        cfg_fp: &str,
        semantic_evaluator: Option<&dyn SemanticEvaluator>,
        sink: Option<&QualityEventSink>,
    ) -> QualityResult<QualityReport> {
        let mut checks: Vec<QualityCheckResult> = Vec::new();
        let mut issues: Vec<QualityIssue> = Vec::new();
        let mut cache_hits = 0usize;
        let mut models_used: Vec<String> = Vec::new();
        let profile = req.config.resolved_profile();

        // Incremental invalidation: determine which rules were explicitly invalidated.
        let invalidated_set = if req.changed_scopes.is_empty() {
            None
        } else {
            Some(rules_affected_by(&req.changed_scopes))
        };

        let mut fingerprints = BTreeMap::new();
        fingerprints.insert("source_sha256".to_owned(), doc.source_file_sha256.clone());
        fingerprints.insert("document_id".to_owned(), doc.document_id.clone());
        fingerprints.insert("document_revision".to_owned(), doc.revision.to_string());

        let scope_anchor = doc.document_id.as_str();
        let limits = ImageLimits::default();

        // --- 1. Mandatory Source Identity Check ---
        let t0 = Instant::now();
        let mut src_issues = Vec::new();
        let decoded_source: Option<ImageBuffer> = if doc.source_image_path.exists() {
            if let Ok((live_sha, _)) = sha256_file_hex(&doc.source_image_path)
                && !doc.source_file_sha256.is_empty()
                && live_sha != doc.source_file_sha256
            {
                src_issues.push(QualityIssue {
                    issue_id: QualityIssueId::compute(
                        "integrity.source_identity",
                        scope_anchor,
                        None,
                        None,
                        "source_sha256_mismatch",
                    ),
                    rule_id: "integrity.source_identity".to_owned(),
                    rule_version: "1.0.0".to_owned(),
                    category: QualityCategory::Integrity,
                    severity: QualitySeverity::Critical,
                    evidence_kind: EvidenceKind::DeterministicViolation,
                    status: IssueStatus::Open,
                    series_id: req.series_id.clone(),
                    chapter_id: req.chapter_id.clone(),
                    batch_chapter_id: req.batch_chapter_id.clone(),
                    page_id: req.page_id.clone(),
                    job_id: Some(doc.job_id.clone()),
                    publication_id: None,
                    region_id: None,
                    layer_id: None,
                    document_id: Some(doc.document_id.clone()),
                    document_revision: Some(doc.revision),
                    source_fingerprint: doc.source_file_sha256.clone(),
                    root_cause_issue_id: None,
                    affected_rect: None,
                    explanation:
                        "Orijinal kaynak görselin SHA-256 özeti kaydedilen kimlikle uyuşmuyor."
                            .to_owned(),
                    technical_evidence: json!({
                        "expected_sha256": doc.source_file_sha256,
                        "actual_sha256": live_sha
                    }),
                    detection_method: "sha256_file_integrity".to_owned(),
                    confidence: None,
                    confidence_note: None,
                    suggested_action: "Orijinal kaynak dosyanın değiştirilmediğini doğrulayın."
                        .to_owned(),
                    correction_eligibility: CorrectionEligibility::ManualActionOnly,
                    deterministic_blocking: true,
                    evidence_items: Vec::new(),
                    created_unix_ms: now_unix_ms(),
                    updated_unix_ms: now_unix_ms(),
                });
            }
            decode_image_file(&doc.source_image_path, &limits)
                .ok()
                .map(|d| d.buffer)
        } else {
            src_issues.push(QualityIssue {
                issue_id: QualityIssueId::compute(
                    "integrity.source_identity",
                    scope_anchor,
                    None,
                    None,
                    "source_file_missing",
                ),
                rule_id: "integrity.source_identity".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Integrity,
                severity: QualitySeverity::Critical,
                evidence_kind: EvidenceKind::DeterministicViolation,
                status: IssueStatus::Open,
                series_id: req.series_id.clone(),
                chapter_id: req.chapter_id.clone(),
                batch_chapter_id: req.batch_chapter_id.clone(),
                page_id: req.page_id.clone(),
                job_id: Some(doc.job_id.clone()),
                publication_id: None,
                region_id: None,
                layer_id: None,
                document_id: Some(doc.document_id.clone()),
                document_revision: Some(doc.revision),
                source_fingerprint: doc.source_file_sha256.clone(),
                root_cause_issue_id: None,
                affected_rect: None,
                explanation: "Orijinal kaynak görsel diskte bulunamadı.".to_owned(),
                technical_evidence: json!({ "missing": true }),
                detection_method: "sha256_file_integrity".to_owned(),
                confidence: None,
                confidence_note: None,
                suggested_action: "Orijinal kaynak görsel dosyasını geri yükleyin.".to_owned(),
                correction_eligibility: CorrectionEligibility::ManualActionOnly,
                deterministic_blocking: true,
                evidence_items: Vec::new(),
                created_unix_ms: now_unix_ms(),
                updated_unix_ms: now_unix_ms(),
            });
            None
        };
        checks.push(QualityCheckResult {
            rule_id: "integrity.source_identity".to_owned(),
            rule_version: "1.0.0".to_owned(),
            category: QualityCategory::Integrity,
            status: if src_issues.is_empty() {
                CheckExecutionStatus::Passed
            } else {
                CheckExecutionStatus::IssueFound
            },
            mandatory: true,
            deterministic: true,
            cache_hit: false,
            duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
            model_used: None,
            reason: None,
            issue_count: src_issues.len(),
        });
        issues.extend(src_issues);

        // Filter regions if checking a single region.
        let filtered_regions: Vec<&ruhmanga_editor::EditableRegion> = doc
            .regions
            .iter()
            .filter(|r| {
                req.region_id
                    .as_deref()
                    .is_none_or(|target| target == r.region_id)
            })
            .collect();

        // Helper for cached rule execution (Phase AG).
        let can_use_cache_for = |rule_id: &str| -> bool {
            if !req.config.use_cache {
                return false;
            }
            match &invalidated_set {
                Some(inv) => !inv.contains(rule_id),
                None => true,
            }
        };

        // --- 2. Detection Quality & Missed Text Candidates ---
        let det_rule_group = "detection.invalid_bbox";
        let det_cache_key = compute_check_cache_key(
            det_rule_group,
            "1.0.0",
            &doc.source_file_sha256,
            Some(doc.revision),
            cfg_fp,
            None,
            None,
        );
        let det_inputs: Vec<DetectionRegionInput> = filtered_regions
            .iter()
            .map(|r| DetectionRegionInput {
                region_id: r.region_id.clone(),
                class: r.class,
                bbox: r.bbox,
                confidence: None,
                parent_bubble_id: r.parent_bubble_id.clone(),
                reading_order: r.reading_order,
                tile_origin_y: None,
                excluded: r.excluded,
            })
            .collect();

        if can_use_cache_for(det_rule_group)
            && let Ok(Some(cached)) = store::get_cached_rule(&self.db, &det_cache_key)
        {
            cache_hits += 1;
            let mut chk = cached.check;
            chk.cache_hit = true;
            checks.push(chk);
            issues.extend(cached.issues);
        } else {
            let td = Instant::now();
            let det_ctx = DetectionCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                image_width: doc.image_width,
                image_height: doc.image_height,
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
                tile_seam_ys: &[],
            };
            let mut det_iss = check_detection_regions(&det_ctx, &det_inputs, &req.config);
            if let Some(ref src_img) = decoded_source {
                det_iss.extend(detect_missed_text_candidates(
                    &det_ctx,
                    src_img,
                    &det_inputs,
                    &req.config,
                ));
            }
            let chk = QualityCheckResult {
                rule_id: det_rule_group.to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Detection,
                status: if det_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: td.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: det_iss.len(),
            };
            if req.config.use_cache {
                let _ = store::put_cached_rule(
                    &self.db,
                    &det_cache_key,
                    det_rule_group,
                    "1.0.0",
                    &doc.source_file_sha256,
                    Some(doc.revision),
                    &CachedRulePayload {
                        check: chk.clone(),
                        issues: det_iss.clone(),
                    },
                );
            }
            checks.push(chk);
            issues.extend(det_iss);
        }

        // --- 3. OCR Quality Assessment ---
        let ocr_rule_group = "ocr.missing_result";
        let ocr_cache_key = compute_check_cache_key(
            ocr_rule_group,
            "1.0.0",
            &doc.source_file_sha256,
            Some(doc.revision),
            cfg_fp,
            None,
            None,
        );
        if can_use_cache_for(ocr_rule_group)
            && let Ok(Some(cached)) = store::get_cached_rule(&self.db, &ocr_cache_key)
        {
            cache_hits += 1;
            let mut chk = cached.check;
            chk.cache_hit = true;
            checks.push(chk);
            issues.extend(cached.issues);
        } else {
            let to = Instant::now();
            let ocr_inputs: Vec<OcrRegionInput> = filtered_regions
                .iter()
                .filter(|r| r.class != DetectionClass::Bubble)
                .map(|r| {
                    if let Some(ref mid) = r.ocr.model_id
                        && !models_used.contains(mid)
                    {
                        models_used.push(mid.clone());
                    }
                    OcrRegionInput {
                        region_id: r.region_id.clone(),
                        rect: PixelRect::from_edges(
                            r.bbox.x1.floor().max(0.0) as u32,
                            r.bbox.y1.floor().max(0.0) as u32,
                            r.bbox.x2.ceil().min(f64::from(doc.image_width)) as u32,
                            r.bbox.y2.ceil().min(f64::from(doc.image_height)) as u32,
                        )
                        .ok(),
                        ocr_present: true,
                        raw_text: r.ocr.raw_ai_text.clone(),
                        normalized_text: r.ocr.effective_text().to_owned(),
                        manual_corrected: r.ocr.is_manual(),
                        requested_language: r.ocr.language,
                        effective_language: r.ocr.language,
                        detected_script: DetectedScript::Unknown,
                        model_id: r.ocr.model_id.clone(),
                        confidence: r.ocr.confidence,
                        confidence_kind: if r.ocr.confidence.is_some() {
                            OcrConfidenceKind::CtcNonBlankMeanProbability
                        } else {
                            OcrConfidenceKind::Unavailable
                        },
                        truncated: r.ocr.review_reasons.iter().any(|s| s.contains("trunc")),
                        token_limit_reached: false,
                        excluded: r.excluded,
                        alternatives: Vec::new(),
                        ground_truth_reference: None,
                    }
                })
                .collect();

            let ocr_ctx = OcrCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
            };
            let ocr_sum = check_ocr_regions(&ocr_ctx, &ocr_inputs, &req.config);
            let chk = QualityCheckResult {
                rule_id: ocr_rule_group.to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Ocr,
                status: if ocr_sum.issues.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: to.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: ocr_sum.issues.len(),
            };
            if req.config.use_cache {
                let _ = store::put_cached_rule(
                    &self.db,
                    &ocr_cache_key,
                    ocr_rule_group,
                    "1.0.0",
                    &doc.source_file_sha256,
                    Some(doc.revision),
                    &CachedRulePayload {
                        check: chk.clone(),
                        issues: ocr_sum.issues.clone(),
                    },
                );
            }
            checks.push(chk);
            issues.extend(ocr_sum.issues);
        }

        // --- 4. Translation Completeness, Numbers, Placeholders, Hallucination & Turkish Checks ---
        let tr_rule_group = "translation.missing";
        let tr_cache_key = compute_check_cache_key(
            tr_rule_group,
            "1.0.0",
            &doc.source_file_sha256,
            Some(doc.revision),
            cfg_fp,
            None,
            None,
        );
        let tr_inputs: Vec<TranslationRegionInput> = filtered_regions
            .iter()
            .filter(|r| r.class != DetectionClass::Bubble)
            .map(|r| {
                if let Some(ref mid) = r.translation.model_id
                    && !models_used.contains(mid)
                {
                    models_used.push(mid.clone());
                }
                TranslationRegionInput {
                    region_id: r.region_id.clone(),
                    mapped_source_region_id: Some(r.region_id.clone()),
                    assigned_page_id: req.page_id.clone(),
                    rect: PixelRect::from_edges(
                        r.bbox.x1.floor().max(0.0) as u32,
                        r.bbox.y1.floor().max(0.0) as u32,
                        r.bbox.x2.ceil().min(f64::from(doc.image_width)) as u32,
                        r.bbox.y2.ceil().min(f64::from(doc.image_height)) as u32,
                    )
                    .ok(),
                    class: r.class,
                    source_text: r.ocr.effective_text().to_owned(),
                    translated_text: r.translation.effective_text().map(str::to_owned),
                    source_language: ocr_lang_to_translation_lang(r.ocr.language),
                    profile: r.translation.profile,
                    finish_reason: None,
                    manual_edited: r.translation.is_manual(),
                    locked: r.translation.locked,
                    approved: r.translation.approved,
                    intentionally_preserved: false,
                    excluded: r.excluded,
                    source_ocr_flagged: !r.ocr.review_reasons.is_empty(),
                    model_id: r.translation.model_id.clone(),
                }
            })
            .collect();

        if can_use_cache_for(tr_rule_group)
            && let Ok(Some(cached)) = store::get_cached_rule(&self.db, &tr_cache_key)
        {
            cache_hits += 1;
            let mut chk = cached.check;
            chk.cache_hit = true;
            checks.push(chk);
            issues.extend(cached.issues);
        } else {
            let tt = Instant::now();
            let tr_ctx = TranslationCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                expected_page_id: req.page_id.as_deref(),
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
            };
            let tr_iss = check_translation_regions(&tr_ctx, &tr_inputs, &req.config);
            let chk = QualityCheckResult {
                rule_id: tr_rule_group.to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Translation,
                status: if tr_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: tt.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: tr_iss.len(),
            };
            if req.config.use_cache {
                let _ = store::put_cached_rule(
                    &self.db,
                    &tr_cache_key,
                    tr_rule_group,
                    "1.0.0",
                    &doc.source_file_sha256,
                    Some(doc.revision),
                    &CachedRulePayload {
                        check: chk.clone(),
                        issues: tr_iss.clone(),
                    },
                );
            }
            checks.push(chk);
            issues.extend(tr_iss);
        }

        // --- 5. Series Terminology & Character Consistency (Task 014) ---
        let term_t = Instant::now();
        if req.series_id.is_some() {
            let term_inputs: Vec<TerminologyRegionInput> = tr_inputs
                .iter()
                .filter_map(|u| {
                    u.translated_text.as_ref().map(|t| TerminologyRegionInput {
                        region_id: u.region_id.clone(),
                        rect: u.rect,
                        source_text: u.source_text.clone(),
                        translated_text: t.clone(),
                        manual_locked: u.locked,
                        excluded: u.excluded,
                    })
                })
                .collect();
            let term_ctx = TerminologyCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                chapter_order: None,
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
                context_snapshot_id: None,
            };
            let term_iss =
                check_series_consistency(&self.memory, &term_ctx, &term_inputs, &req.config)?;
            checks.push(QualityCheckResult {
                rule_id: "terminology.locked_glossary".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Terminology,
                status: if term_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: term_t.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: term_iss.len(),
            });
            issues.extend(term_iss);
        } else {
            checks.push(QualityCheckResult {
                rule_id: "terminology.locked_glossary".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Terminology,
                status: CheckExecutionStatus::NotApplicable,
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: term_t.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: Some("Belge bir seriye bağlı değil; seri sözlüğü uygulanmadı.".to_owned()),
                issue_count: 0,
            });
        }

        // --- 6. AI-Assisted Semantic Verification (Phase M) ---
        let sem_t = Instant::now();
        if profile.enable_semantic_verification
            && !req
                .config
                .is_rule_disabled("translation.semantic_verification")
        {
            let sem_inputs: Vec<SemanticEvalInput> = tr_inputs
                .iter()
                .filter_map(|u| {
                    let tgt = u.translated_text.as_ref()?;
                    if u.source_text.trim().is_empty() || tgt.trim().is_empty() {
                        return None;
                    }
                    Some(SemanticEvalInput {
                        region_id: u.region_id.clone(),
                        rect: u.rect,
                        source_language: format!("{:?}", u.source_language),
                        source_text: u.source_text.clone(),
                        turkish_translation: tgt.clone(),
                        translator_model_id: u.model_id.clone(),
                        glossary_hints: Vec::new(),
                    })
                })
                .collect();
            let (sem_status, sem_model, sem_iss, sem_note) = run_semantic_verification(
                semantic_evaluator,
                scope_anchor,
                &doc.source_file_sha256,
                req.series_id.as_deref(),
                req.chapter_id.as_deref(),
                req.batch_chapter_id.as_deref(),
                req.page_id.as_deref(),
                Some(doc.job_id.as_str()),
                Some(doc.document_id.as_str()),
                Some(doc.revision),
                &sem_inputs,
                profile.max_semantic_regions_per_page,
            );
            if sem_status == CheckExecutionStatus::Unavailable {
                self.emit_event(
                    sink,
                    QualityEventKind::QualityCheckUnavailable,
                    run_id,
                    req,
                    None,
                    None,
                    sem_note.clone(),
                );
            }
            if let Some(ref m) = sem_model
                && !models_used.contains(m)
            {
                models_used.push(m.clone());
            }
            checks.push(QualityCheckResult {
                rule_id: "translation.semantic_verification".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Translation,
                status: sem_status,
                mandatory: false,
                deterministic: false,
                cache_hit: false,
                duration_ms: sem_t.elapsed().as_secs_f64() * 1000.0,
                model_used: sem_model,
                reason: Some(sem_note),
                issue_count: sem_iss.len(),
            });
            issues.extend(sem_iss);
        } else {
            checks.push(QualityCheckResult {
                rule_id: "translation.semantic_verification".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Translation,
                status: CheckExecutionStatus::Skipped,
                mandatory: false,
                deterministic: false,
                cache_hit: false,
                duration_ms: 0.0,
                model_used: None,
                reason: Some("Aktif profilde anlamsal doğrulama kapalı.".to_owned()),
                issue_count: 0,
            });
        }

        // --- 7. Segmentation & Cleaner Checks on EditorDocument assets ---
        let seg_t = Instant::now();
        let job_editor_dir = self.paths.jobs_dir.join(&doc.job_id).join("editor");
        let mut seg_loaded: Vec<(String, PixelRect, MaskBuffer, Option<MaskBuffer>, bool)> =
            Vec::new();
        for r in &filtered_regions {
            if let Some(ref ms) = r.mask
                && let Some(ref eff_rel) = ms.effective_asset
            {
                let eff_path = job_editor_dir.join(eff_rel);
                if let Ok(img) = decode_image_file(&eff_path, &limits)
                    && let Ok(mb) = image_to_mask_buffer(&img.buffer)
                {
                    let prot = ms.protected_asset.as_deref().and_then(|pr| {
                        decode_image_file(&job_editor_dir.join(pr), &limits)
                            .ok()
                            .and_then(|pi| image_to_mask_buffer(&pi.buffer).ok())
                    });
                    if let Ok(rect) =
                        PixelRect::from_edges(ms.rect.x0, ms.rect.y0, ms.rect.x1, ms.rect.y1)
                    {
                        seg_loaded.push((r.region_id.clone(), rect, mb, prot, ms.manual_modified));
                    }
                }
            }
        }
        if !seg_loaded.is_empty() {
            let seg_inputs: Vec<SegmentationRegionInput<'_>> = seg_loaded
                .iter()
                .map(|(rid, rect, mb, prot, manual)| SegmentationRegionInput {
                    region_id: rid.clone(),
                    region_rect: *rect,
                    mask_origin: (rect.x0(), rect.y0()),
                    mask: Some(mb),
                    protected_mask: prot.as_ref(),
                    raw_pixel_count: None,
                    manual_modified: *manual,
                    excluded: false,
                    is_short_punctuation_or_single_char: false,
                    ground_truth_mask: None,
                })
                .collect();
            let seg_ctx = SegmentationCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                image_width: doc.image_width,
                image_height: doc.image_height,
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
            };
            let seg_sum = check_segmentation_regions(&seg_ctx, &seg_inputs, &req.config);
            checks.push(QualityCheckResult {
                rule_id: "segmentation.mask_alignment".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Segmentation,
                status: if seg_sum.issues.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: seg_t.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: seg_sum.issues.len(),
            });
            issues.extend(seg_sum.issues);
        } else {
            checks.push(QualityCheckResult {
                rule_id: "segmentation.mask_alignment".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Segmentation,
                status: CheckExecutionStatus::NotApplicable,
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: seg_t.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: Some(
                    "Dokümanda disk tabanlı segmentasyon maske dosyası bulunmadı.".to_owned(),
                ),
                issue_count: 0,
            });
        }

        // Cleaner checks on real editor cleaning patches!
        let cln_t = Instant::now();
        struct LoadedCleanerPatch {
            region_id: String,
            patch_id: String,
            rect: PixelRect,
            orig_crop: ImageBuffer,
            cleaned_crop: ImageBuffer,
            mask: MaskBuffer,
            has_turkish: bool,
            restored_original: bool,
        }
        let mut cleaner_loaded: Vec<LoadedCleanerPatch> = Vec::new();
        if let Some(ref src_img) = decoded_source {
            for p in &doc.cleaning_patches {
                if !p.enabled || p.restored_original {
                    continue;
                }
                if req
                    .region_id
                    .as_deref()
                    .is_some_and(|target| target != p.region_id)
                {
                    continue;
                }
                let cln_path = job_editor_dir.join(&p.cleaned_asset);
                let mask_path = job_editor_dir.join(&p.mask_asset);
                if let (Ok(cln_img), Ok(mask_img), Ok(rect)) = (
                    decode_image_file(&cln_path, &limits),
                    decode_image_file(&mask_path, &limits),
                    PixelRect::from_edges(p.rect.x0, p.rect.y0, p.rect.x1, p.rect.y1),
                ) && let (Ok(orig_crop), Ok(mb)) = (
                    src_img.crop(rect, CropBoundsPolicy::Clamped),
                    image_to_mask_buffer(&mask_img.buffer),
                ) {
                    let has_turkish = doc.text_layers.iter().any(|l| {
                        l.visible
                            && l.region_id.as_deref() == Some(p.region_id.as_str())
                            && !l.text.trim().is_empty()
                    });
                    cleaner_loaded.push(LoadedCleanerPatch {
                        region_id: p.region_id.clone(),
                        patch_id: p.patch_id.clone(),
                        rect,
                        orig_crop,
                        cleaned_crop: cln_img.buffer,
                        mask: mb,
                        has_turkish,
                        restored_original: p.restored_original,
                    });
                }
            }
        }
        if !cleaner_loaded.is_empty() {
            let cln_inputs: Vec<CleanerRegionInput<'_>> = cleaner_loaded
                .iter()
                .map(|item| CleanerRegionInput {
                    region_id: item.region_id.clone(),
                    patch_id: Some(item.patch_id.clone()),
                    rect: item.rect,
                    original_crop: &item.orig_crop,
                    cleaned_crop: &item.cleaned_crop,
                    effective_mask: &item.mask,
                    protected_mask: None,
                    has_rendered_turkish_layer: item.has_turkish,
                    intentionally_preserved: false,
                    restored_original: item.restored_original,
                    patch_committed: true,
                    manual_mode: false,
                })
                .collect();
            let cln_ctx = CleanerCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
                evidence_dir: Some(&self.paths.evidence_dir),
            };
            let cln_sum = check_cleaner_regions(&cln_ctx, &cln_inputs, &req.config)?;
            checks.push(QualityCheckResult {
                rule_id: "cleaner.pixel_integrity".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Cleaner,
                status: if cln_sum.issues.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: cln_t.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: cln_sum.issues.len(),
            });
            issues.extend(cln_sum.issues);
        } else {
            checks.push(QualityCheckResult {
                rule_id: "cleaner.pixel_integrity".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Cleaner,
                status: CheckExecutionStatus::NotApplicable,
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: cln_t.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: Some("Aktif temizleme yaması bulunmadı.".to_owned()),
                issue_count: 0,
            });
        }

        // --- 8. Typesetting Quality & Local Contrast Checks ---
        let ts_rule_group = "typesetting.overflow_and_clipping";
        let ts_cache_key = compute_check_cache_key(
            ts_rule_group,
            "1.0.0",
            &doc.source_file_sha256,
            Some(doc.revision),
            cfg_fp,
            None,
            None,
        );
        if can_use_cache_for(ts_rule_group)
            && let Ok(Some(cached)) = store::get_cached_rule(&self.db, &ts_cache_key)
        {
            cache_hits += 1;
            let mut chk = cached.check;
            chk.cache_hit = true;
            checks.push(chk);
            issues.extend(cached.issues);
        } else {
            let tts = Instant::now();
            let required_rids: Vec<String> = doc
                .cleaning_patches
                .iter()
                .filter(|p| p.enabled && !p.restored_original)
                .map(|p| p.region_id.clone())
                .collect();
            let ts_layers: Vec<TypesettingLayerInput> = doc
                .text_layers
                .iter()
                .filter(|l| {
                    req.region_id
                        .as_deref()
                        .is_none_or(|target| l.region_id.as_deref() == Some(target))
                })
                .map(|l| TypesettingLayerInput {
                    layer_id: l.layer_id.clone(),
                    region_id: l.region_id.clone(),
                    text: l.text.clone(),
                    bounds: l.bounds,
                    rendered_rect: l.rendered_rect,
                    style: l.style.clone(),
                    explicit_font_size_px: l.explicit_font_size_px,
                    fill_rgb: l.fill_rgb,
                    opacity: l.opacity,
                    visible: l.visible,
                    is_manual: l.is_manual,
                    overflow_detected: l.overflow_detected,
                    missing_glyphs: l.missing_glyphs,
                    fallback_used: l.fallback_used,
                    resolved_font_family: l.resolved_font_family.clone(),
                })
                .collect();
            let ts_ctx = TypesettingCheckContext {
                scope_anchor,
                source_fingerprint: &doc.source_file_sha256,
                image_width: doc.image_width,
                image_height: doc.image_height,
                series_id: req.series_id.as_deref(),
                chapter_id: req.chapter_id.as_deref(),
                batch_chapter_id: req.batch_chapter_id.as_deref(),
                page_id: req.page_id.as_deref(),
                job_id: Some(doc.job_id.as_str()),
                document_id: Some(doc.document_id.as_str()),
                document_revision: Some(doc.revision),
                cleaned_canvas: decoded_source.as_ref(),
                protected_rects: &[],
                required_rendered_region_ids: &required_rids,
            };
            let ts_iss = check_typesetting_layers(&ts_ctx, &ts_layers, None, &req.config);
            let chk = QualityCheckResult {
                rule_id: ts_rule_group.to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Typesetting,
                status: if ts_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: tts.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: ts_iss.len(),
            };
            if req.config.use_cache {
                let _ = store::put_cached_rule(
                    &self.db,
                    &ts_cache_key,
                    ts_rule_group,
                    "1.0.0",
                    &doc.source_file_sha256,
                    Some(doc.revision),
                    &CachedRulePayload {
                        check: chk.clone(),
                        issues: ts_iss.clone(),
                    },
                );
            }
            checks.push(chk);
            issues.extend(ts_iss);
        }

        link_root_causes(&mut issues);

        // Build per-region summary.
        let mut by_region: BTreeMap<String, RegionQualityReport> = BTreeMap::new();
        for iss in &issues {
            if let Some(ref rid) = iss.region_id {
                let entry = by_region
                    .entry(rid.clone())
                    .or_insert_with(|| RegionQualityReport {
                        region_id: rid.clone(),
                        critical_issues: 0,
                        major_issues: 0,
                        minor_issues: 0,
                        info_issues: 0,
                        root_cause_ids: Vec::new(),
                        issue_ids: Vec::new(),
                    });
                match iss.severity {
                    QualitySeverity::Critical => entry.critical_issues += 1,
                    QualitySeverity::Major => entry.major_issues += 1,
                    QualitySeverity::Minor => entry.minor_issues += 1,
                    QualitySeverity::Information => entry.info_issues += 1,
                }
                entry.issue_ids.push(iss.issue_id.as_str().to_owned());
                if let Some(ref root) = iss.root_cause_issue_id
                    && !entry.root_cause_ids.contains(root)
                {
                    entry.root_cause_ids.push(root.clone());
                }
            }
        }

        let page_report = PageQualityReport {
            page_id: req.page_id.clone(),
            job_id: Some(doc.job_id.clone()),
            document_id: Some(doc.document_id.clone()),
            document_revision: Some(doc.revision),
            source_fingerprint: doc.source_file_sha256.clone(),
            region_count: filtered_regions.len(),
            critical_issues: count_by_sev(&issues, QualitySeverity::Critical),
            major_issues: count_by_sev(&issues, QualitySeverity::Major),
            minor_issues: count_by_sev(&issues, QualitySeverity::Minor),
            info_issues: count_by_sev(&issues, QualitySeverity::Information),
            review_required: issues.iter().any(|i| i.status.is_active_unresolved()),
            regions: by_region.into_values().collect(),
        };

        Ok(assemble_report(
            run_id,
            req,
            Some(doc.document_id.clone()),
            Some(doc.revision),
            fingerprints,
            1,
            filtered_regions.len(),
            checks,
            issues,
            vec![page_report],
            models_used,
            cache_hits,
            false,
        ))
    }

    /// Evaluates an entire `BatchChapter` (Task 015) page-by-page without loading all full-res
    /// page buffers simultaneously into RAM, plus optional latest publication verification!
    fn check_chapter_scope(
        &self,
        run_id: &str,
        req: &QualityCheckRequest,
        cfg_fp: &str,
        semantic_evaluator: Option<&dyn SemanticEvaluator>,
        sink: Option<&QualityEventSink>,
        cancel_flag: &AtomicBool,
    ) -> QualityResult<QualityReport> {
        let bch_id = req
            .batch_chapter_id
            .as_deref()
            .or(req.chapter_id.as_deref())
            .ok_or_else(|| {
                QualityError::invalid_input("batch_chapter_id or chapter_id required")
            })?;

        let chapter: BatchChapterRecord =
            ruhmanga_batch::queue::get_batch_chapter(&self.db, bch_id)?;
        let pages: Vec<PageTaskRecord> =
            ruhmanga_batch::queue::list_chapter_pages(&self.db, chapter.batch_chapter_id.as_str())?;
        let batch_info = ruhmanga_batch::queue::get_batch(&self.db, chapter.batch_id.as_str()).ok();
        let series_id = req
            .series_id
            .clone()
            .or_else(|| batch_info.and_then(|b| b.series_id));

        let mut all_checks = Vec::new();
        let mut all_issues = Vec::new();
        let mut page_reports = Vec::new();
        let mut all_models = Vec::new();
        let mut total_regions = 0usize;
        let mut total_cache_hits = 0usize;
        let mut fingerprints = BTreeMap::new();
        let mut chapter_incomplete = pages.is_empty();
        let mut missing_pages = 0usize;

        for (idx, p) in pages.iter().enumerate() {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(QualityError::Cancelled);
            }
            self.emit_event(
                sink,
                QualityEventKind::QualityRuleStarted,
                run_id,
                req,
                Some(idx),
                Some(pages.len()),
                format!(
                    "Sayfa {}/{} denetleniyor ({})...",
                    idx + 1,
                    pages.len(),
                    p.source_file_name
                ),
            );

            // Check translated master exists on disk.
            let master_missing = p
                .output_path
                .as_deref()
                .is_none_or(|s| s.trim().is_empty() || !Path::new(s).exists());
            if master_missing {
                chapter_incomplete = true;
                missing_pages += 1;
                all_issues.push(QualityIssue {
                    issue_id: QualityIssueId::compute(
                        "publication.chapter_completeness",
                        chapter.batch_chapter_id.as_str(),
                        Some(p.task_id.as_str()),
                        None,
                        "missing_translated_master",
                    ),
                    rule_id: "publication.chapter_completeness".to_owned(),
                    rule_version: "1.0.0".to_owned(),
                    category: QualityCategory::Publication,
                    severity: QualitySeverity::Critical,
                    evidence_kind: EvidenceKind::DeterministicViolation,
                    status: IssueStatus::Open,
                    series_id: series_id.clone(),
                    chapter_id: chapter.chapter_id.clone(),
                    batch_chapter_id: Some(chapter.batch_chapter_id.as_str().to_owned()),
                    page_id: p
                        .page_id
                        .clone()
                        .or_else(|| Some(p.task_id.as_str().to_owned())),
                    job_id: p.pipeline_job_id.clone(),
                    publication_id: None,
                    region_id: None,
                    layer_id: None,
                    document_id: p.editor_document_id.clone(),
                    document_revision: p.editor_revision.map(|v| v.max(0) as u64),
                    source_fingerprint: p.source_sha256.clone(),
                    root_cause_issue_id: None,
                    affected_rect: None,
                    explanation: format!(
                        "Sayfa `{}` (sıra={}) için çevrilmiş master görseli diskte eksik.",
                        p.source_file_name, p.page_order
                    ),
                    technical_evidence: json!({
                        "task_id": p.task_id.as_str(),
                        "page_order": p.page_order,
                        "output_path": p.output_path
                    }),
                    detection_method: "chapter_master_completeness_verifier".to_owned(),
                    confidence: None,
                    confidence_note: None,
                    suggested_action: "Eksik sayfayı çeviri kuyruğunda yeniden işleyin.".to_owned(),
                    correction_eligibility: CorrectionEligibility::ManualActionOnly,
                    deterministic_blocking: true,
                    evidence_items: Vec::new(),
                    created_unix_ms: now_unix_ms(),
                    updated_unix_ms: now_unix_ms(),
                });
            }

            // If this page has a pipeline job or editor document, inspect it thoroughly and release buffer immediately!
            if let Some(ref jid) = p.pipeline_job_id
                && let Ok(snap) = self.editor.open_from_job(jid, false)
            {
                let mut page_req = req.clone();
                page_req.series_id = series_id.clone();
                page_req.chapter_id = chapter.chapter_id.clone();
                page_req.batch_chapter_id = Some(chapter.batch_chapter_id.as_str().to_owned());
                page_req.page_id = p
                    .page_id
                    .clone()
                    .or_else(|| Some(p.task_id.as_str().to_owned()));
                page_req.job_id = Some(jid.clone());
                let rep = self.evaluate_document_core(
                    run_id,
                    &snap.document,
                    &page_req,
                    cfg_fp,
                    semantic_evaluator,
                    sink,
                )?;
                total_regions += rep.region_count;
                total_cache_hits += rep.cache_hits;
                all_checks.extend(rep.checks);
                all_issues.extend(rep.issues);
                page_reports.extend(rep.pages);
                for m in rep.models_used {
                    if !all_models.contains(&m) {
                        all_models.push(m);
                    }
                }
            } else {
                page_reports.push(PageQualityReport {
                    page_id: p
                        .page_id
                        .clone()
                        .or_else(|| Some(p.task_id.as_str().to_owned())),
                    job_id: p.pipeline_job_id.clone(),
                    document_id: p.editor_document_id.clone(),
                    document_revision: p.editor_revision.map(|v| v.max(0) as u64),
                    source_fingerprint: p.source_sha256.clone(),
                    region_count: 0,
                    critical_issues: usize::from(master_missing),
                    major_issues: 0,
                    minor_issues: 0,
                    info_issues: 0,
                    review_required: master_missing || p.review_required,
                    regions: Vec::new(),
                });
            }
        }

        all_checks.push(QualityCheckResult {
            rule_id: "publication.chapter_completeness".to_owned(),
            rule_version: "1.0.0".to_owned(),
            category: QualityCategory::Publication,
            status: if missing_pages == 0 && !pages.is_empty() {
                CheckExecutionStatus::Passed
            } else {
                CheckExecutionStatus::IssueFound
            },
            mandatory: true,
            deterministic: true,
            cache_hit: false,
            duration_ms: 0.5,
            model_used: None,
            reason: (missing_pages > 0)
                .then(|| format!("{missing_pages} eksik sayfa tespit edildi")),
            issue_count: missing_pages,
        });

        // Also check latest publication record for this chapter if PublicationService is available!
        if let Some(ref pub_svc) = self.publication
            && let Ok(hist) =
                pub_svc.list_publication_history(Some(chapter.batch_chapter_id.as_str()), None, 1)
            && let Some(latest) = hist.first()
            && let Ok(rec) = pub_svc.get_publication_status(&latest.publication_id)
            && let Some(ref mpath) = rec.manifest_path
            && let Ok(mbytes) = fs::read_to_string(mpath)
            && let Ok(manifest) = serde_json::from_str::<PublicationManifest>(&mbytes)
        {
            let live_hashes: Vec<(String, String)> = pages
                .iter()
                .filter_map(|p| {
                    p.output_path.as_deref().and_then(|op| {
                        sha256_file_hex(Path::new(op))
                            .ok()
                            .map(|(h, _)| (p.task_id.as_str().to_owned(), h))
                    })
                })
                .collect();
            let pctx = PublicationCheckContext {
                scope_anchor: &rec.publication_id,
                series_id: series_id.as_deref(),
                chapter_id: chapter.chapter_id.as_deref(),
                batch_chapter_id: Some(chapter.batch_chapter_id.as_str()),
                publication_id: Some(&rec.publication_id),
                expected_translated_page_count: Some(pages.len()),
                live_master_hashes: &live_hashes,
            };
            let pub_iss = check_publication_package(
                &pctx,
                &manifest,
                Some(&rec),
                rec.output_dir.as_deref().map(Path::new),
                rec.output_zip.as_deref().map(Path::new),
                &req.config,
            );
            all_checks.push(QualityCheckResult {
                rule_id: "publication.archive_and_manifest".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Publication,
                status: if pub_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: 1.0,
                model_used: None,
                reason: None,
                issue_count: pub_iss.len(),
            });
            all_issues.extend(pub_iss);
            fingerprints.insert("publication".to_owned(), rec.output_checksum.clone());
        }

        fingerprints.insert(
            "batch_chapter_id".to_owned(),
            chapter.batch_chapter_id.as_str().to_owned(),
        );
        fingerprints.insert("page_count".to_owned(), pages.len().to_string());

        let mut chapter_req = req.clone();
        chapter_req.series_id = series_id;
        chapter_req.chapter_id = chapter.chapter_id.clone();
        chapter_req.batch_chapter_id = Some(chapter.batch_chapter_id.as_str().to_owned());

        Ok(assemble_report(
            run_id,
            &chapter_req,
            None,
            None,
            fingerprints,
            pages.len(),
            total_regions,
            all_checks,
            all_issues,
            page_reports,
            all_models,
            total_cache_hits,
            chapter_incomplete,
        ))
    }

    /// Evaluates a persisted `PublicationRecord` (Task 016) directly!
    fn check_publication_scope(
        &self,
        run_id: &str,
        req: &QualityCheckRequest,
        _sink: Option<&QualityEventSink>,
        cancel_flag: &AtomicBool,
    ) -> QualityResult<QualityReport> {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(QualityError::Cancelled);
        }
        let pub_svc = self.publication.as_ref().ok_or_else(|| {
            QualityError::invalid_config("PublicationService not attached to QualityService")
        })?;
        let pub_id = req
            .publication_id
            .as_deref()
            .ok_or_else(|| QualityError::invalid_input("publication_id is required"))?;
        let rec = pub_svc.get_publication_status(pub_id)?;
        let pages = ruhmanga_batch::queue::list_chapter_pages(&self.db, &rec.batch_chapter_id)
            .unwrap_or_default();

        let live_hashes: Vec<(String, String)> = pages
            .iter()
            .filter_map(|p| {
                p.output_path.as_deref().and_then(|op| {
                    sha256_file_hex(Path::new(op))
                        .ok()
                        .map(|(h, _)| (p.task_id.as_str().to_owned(), h))
                })
            })
            .collect();

        let pctx = PublicationCheckContext {
            scope_anchor: &rec.publication_id,
            series_id: rec.series_id.as_deref(),
            chapter_id: rec.chapter_id.as_deref(),
            batch_chapter_id: Some(&rec.batch_chapter_id),
            publication_id: Some(&rec.publication_id),
            expected_translated_page_count: (!pages.is_empty()).then_some(pages.len()),
            live_master_hashes: &live_hashes,
        };

        let mut issues = Vec::new();
        let mut checks = Vec::new();
        let t0 = Instant::now();

        if let Ok(plan) = pub_svc.get_publication_plan(&rec.plan_id) {
            let plan_iss = check_publication_plan(&pctx, &plan, &req.config);
            checks.push(QualityCheckResult {
                rule_id: "publication.slice_coverage".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Publication,
                status: if plan_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: plan_iss.len(),
            });
            issues.extend(plan_iss);
        }

        let t1 = Instant::now();
        if let Some(ref mpath) = rec.manifest_path
            && let Ok(mbytes) = fs::read_to_string(mpath)
            && let Ok(manifest) = serde_json::from_str::<PublicationManifest>(&mbytes)
        {
            let pkg_iss = check_publication_package(
                &pctx,
                &manifest,
                Some(&rec),
                rec.output_dir.as_deref().map(Path::new),
                rec.output_zip.as_deref().map(Path::new),
                &req.config,
            );
            checks.push(QualityCheckResult {
                rule_id: "publication.archive_and_manifest".to_owned(),
                rule_version: "1.0.0".to_owned(),
                category: QualityCategory::Publication,
                status: if pkg_iss.is_empty() {
                    CheckExecutionStatus::Passed
                } else {
                    CheckExecutionStatus::IssueFound
                },
                mandatory: true,
                deterministic: true,
                cache_hit: false,
                duration_ms: t1.elapsed().as_secs_f64() * 1000.0,
                model_used: None,
                reason: None,
                issue_count: pkg_iss.len(),
            });
            issues.extend(pkg_iss);
        }

        let mut fps = BTreeMap::new();
        fps.insert("publication".to_owned(), rec.output_checksum.clone());
        fps.insert("plan_fingerprint".to_owned(), rec.plan_fingerprint.clone());

        Ok(assemble_report(
            run_id,
            req,
            None,
            None,
            fps,
            rec.source_page_count,
            0,
            checks,
            issues,
            Vec::new(),
            Vec::new(),
            0,
            false,
        ))
    }

    // -----------------------------------------------------------------------
    // Query, Review, Recheck, Candidates, Gate, Export API
    // -----------------------------------------------------------------------

    pub fn get_run(&self, run_id: &str) -> QualityResult<QualityRunRecord> {
        store::get_run(&self.db, run_id)
    }

    pub fn get_report(&self, report_id: &str) -> QualityResult<QualityReport> {
        store::get_report(&self.db, report_id)
    }

    pub fn get_latest_chapter_report(
        &self,
        batch_chapter_id: &str,
    ) -> QualityResult<Option<QualityReport>> {
        store::get_latest_report_for_chapter(&self.db, batch_chapter_id)
    }

    pub fn get_latest_job_report(&self, job_id: &str) -> QualityResult<Option<QualityReport>> {
        store::get_latest_report_for_job(&self.db, job_id)
    }

    pub fn get_latest_publication_report(
        &self,
        publication_id: &str,
    ) -> QualityResult<Option<QualityReport>> {
        store::get_latest_report_for_publication(&self.db, publication_id)
    }

    pub fn list_issues(&self, filter: &IssueQueryFilter) -> QualityResult<PaginatedIssues> {
        store::list_issues(&self.db, filter)
    }

    pub fn get_issue(&self, issue_id: &str) -> QualityResult<QualityIssue> {
        store::get_issue(&self.db, issue_id)
    }

    pub fn get_issue_evidence(
        &self,
        issue_id: &str,
    ) -> QualityResult<Vec<crate::types::QualityEvidence>> {
        store::list_evidence_for_issue(&self.db, issue_id)
    }

    pub fn create_correction_candidate(
        &self,
        input: CreateCandidateInput,
    ) -> QualityResult<CorrectionCandidate> {
        let cur_rev = input
            .document_id
            .as_deref()
            .and_then(|did| self.editor.get_snapshot(did).ok())
            .map(|s| s.document.revision);
        propose_correction_candidate(&self.db, input, cur_rev)
    }

    pub fn accept_correction_candidate(
        &self,
        candidate_id: &str,
        edited_value: Option<String>,
        policy: CorrectionPolicy,
        explicit_human_approval: bool,
    ) -> QualityResult<CorrectionApplyResult> {
        let cand = store::get_correction_candidate(&self.db, candidate_id)?;
        let issue = store::get_issue(&self.db, &cand.issue_id)?;
        let issue_id_str = issue.issue_id.as_str().to_owned();
        let req_cfg = QualityConfig::default();

        apply_correction_candidate_in_editor(
            &self.db,
            &self.editor,
            candidate_id,
            edited_value,
            policy,
            explicit_human_approval,
            req_cfg.max_auto_correction_attempts,
            |updated_doc| {
                let req = QualityCheckRequest {
                    scope_kind: QualityScopeKind::Recheck,
                    series_id: issue.series_id.clone(),
                    chapter_id: issue.chapter_id.clone(),
                    batch_chapter_id: issue.batch_chapter_id.clone(),
                    page_id: issue.page_id.clone(),
                    job_id: Some(updated_doc.job_id.clone()),
                    document_id: Some(updated_doc.document_id.clone()),
                    publication_id: None,
                    region_id: issue.region_id.clone(),
                    config: QualityConfig {
                        use_cache: false,
                        ..QualityConfig::for_profile(QualityProfileId::Fast)
                    },
                    changed_scopes: vec![
                        ChangeScope::TranslationChanged,
                        ChangeScope::TextLayoutChanged,
                        ChangeScope::CleanerChanged,
                    ],
                };
                match self.evaluate_document_core(
                    "recheck-inline",
                    updated_doc,
                    &req,
                    "recheck",
                    None,
                    None,
                ) {
                    Ok(rep) => {
                        let still_present = rep.issues.iter().any(|i| {
                            i.issue_id.as_str() == issue_id_str || i.rule_id == issue.rule_id
                        });
                        let new_crit = rep
                            .issues
                            .iter()
                            .filter(|i| {
                                i.severity == QualitySeverity::Critical
                                    && i.issue_id.as_str() != issue_id_str
                                    && i.rule_id != issue.rule_id
                            })
                            .count();
                        (new_crit, !still_present)
                    }
                    Err(_) => (0, false),
                }
            },
        )
    }

    pub fn reject_correction_candidate(
        &self,
        candidate_id: &str,
        reason: &str,
    ) -> QualityResult<CorrectionCandidate> {
        reject_correction_candidate(&self.db, candidate_id, reason)
    }

    pub fn apply_safe_corrections(
        &self,
        report_id: &str,
    ) -> QualityResult<Vec<CorrectionApplyResult>> {
        let report = store::get_report(&self.db, report_id)?;
        let mut results = Vec::new();
        for cand in report.correction_candidates {
            if cand.safe_auto_eligible
                && !cand.stale
                && cand.status == crate::types::CorrectionCandidateStatus::Proposed
                && let Ok(res) = self.accept_correction_candidate(
                    &cand.candidate_id,
                    None,
                    CorrectionPolicy::SafeTechnicalCorrections,
                    false,
                )
            {
                results.push(res);
            }
        }
        Ok(results)
    }

    pub fn mark_issue_reviewed(
        &self,
        issue_id: &str,
        accepted_with_warning: bool,
        note: &str,
    ) -> QualityResult<(QualityIssue, ReviewDecision)> {
        let target = if accepted_with_warning {
            IssueStatus::AcceptedWithWarning
        } else {
            IssueStatus::UnderReview
        };
        record_review_decision(&self.db, issue_id, target, note, None)
    }

    pub fn mark_issue_false_positive(
        &self,
        issue_id: &str,
        note: &str,
    ) -> QualityResult<(QualityIssue, ReviewDecision)> {
        record_review_decision(&self.db, issue_id, IssueStatus::FalsePositive, note, None)
    }

    /// Rechecks a single issue (incrementally invalidating ONLY its rule's cache) and marks it
    /// `Resolved` if the defect no longer reproduces!
    pub fn recheck_issue(&self, issue_id: &str) -> QualityResult<QualityIssue> {
        let issue = store::get_issue(&self.db, issue_id)?;
        store::invalidate_cache_for_rules(&self.db, &[issue.rule_id.as_str()])?;

        if let Some(ref did) = issue.document_id
            && let Ok(snap) = self.editor.get_snapshot(did)
        {
            let req = QualityCheckRequest {
                scope_kind: QualityScopeKind::Recheck,
                series_id: issue.series_id.clone(),
                chapter_id: issue.chapter_id.clone(),
                batch_chapter_id: issue.batch_chapter_id.clone(),
                page_id: issue.page_id.clone(),
                job_id: issue.job_id.clone(),
                document_id: Some(did.clone()),
                publication_id: None,
                region_id: issue.region_id.clone(),
                config: QualityConfig {
                    use_cache: false,
                    ..QualityConfig::for_profile(QualityProfileId::Balanced)
                },
                changed_scopes: find_rule(&issue.rule_id)
                    .map(|r| r.dependencies.to_vec())
                    .unwrap_or_else(|| vec![ChangeScope::UnknownChange]),
            };
            let rep = self.check_editor_document(&snap.document, &req, None)?;
            let still_present = rep.issues.iter().any(|i| i.issue_id.as_str() == issue_id);
            if !still_present {
                let (resolved, _) = mark_issue_resolved_after_recheck(
                    &self.db,
                    issue_id,
                    "Hedefli yeniden kontrol sonrası sorun giderildi.",
                )?;
                return Ok(resolved);
            }
        }
        store::get_issue(&self.db, issue_id)
    }

    pub fn notify_document_revision_changed(
        &self,
        document_id: &str,
        new_revision: u64,
        changes: &[ChangeScope],
    ) -> QualityResult<usize> {
        let affected: Vec<&str> = rules_affected_by(changes).into_iter().collect();
        let _ = store::invalidate_cache_for_rules(&self.db, &affected);
        store::mark_document_reports_stale(
            &self.db,
            document_id,
            new_revision,
            "Editör belgesi güncellendiği için önceki kalite raporu eskidi.",
        )
    }

    pub fn get_publication_quality_gate(
        &self,
        batch_chapter_id: &str,
    ) -> QualityResult<PublicationQualityGateDecision> {
        if let Some(report) = store::get_latest_report_for_chapter(&self.db, batch_chapter_id)? {
            let mut gate = report.gate;
            if report.stale {
                gate.status = PublicationGateStatus::Blocked;
                gate.local_export_allowed = false;
                gate.mandatory_blockers.push(format!(
                    "Kalite raporu `{}` güncel değil (stale); yeniden kontrol gerekli.",
                    report.report_id
                ));
            }
            return Ok(gate);
        }
        Ok(PublicationQualityGateDecision {
            status: PublicationGateStatus::Incomplete,
            local_export_allowed: false,
            auto_live_upload_authorized: false,
            mandatory_blockers: Vec::new(),
            review_items: vec!["Bu bölüm için henüz kalite kontrolü çalıştırılmadı.".to_owned()],
            unavailable_optional_checks: Vec::new(),
            summary_tr: "Kalite kontrol raporu henüz oluşturulmadı.".to_owned(),
        })
    }

    pub fn export_report(
        &self,
        report_id: &str,
        destination: &Path,
        options: &ReportExportOptions,
    ) -> QualityResult<u64> {
        let report = store::get_report(&self.db, report_id)?;
        export_report_to_file(&report, destination, options)
    }

    /// Runs a comprehensive offline self-test of the Quality Assurance Engine
    /// (zero AI model downloads, zero external network calls).
    pub fn run_self_test(&self) -> QualityResult<QualitySelfTestReport> {
        let mut checks = Vec::new();
        let cfg = QualityConfig::for_profile(QualityProfileId::Balanced);

        // 1. Mandatory rule cannot be disabled.
        let mut bad_cfg = cfg.clone();
        bad_cfg
            .disabled_rules
            .push("cleaner.pixel_integrity".to_owned());
        let mandatory_blocked = matches!(
            bad_cfg.validate(),
            Err(QualityError::MandatoryRuleCannotBeDisabled { .. })
        );
        checks.push(QualitySelfTestCheck {
            name: "mandatory_rules_immutable".to_owned(),
            passed: mandatory_blocked,
            detail: "Mandatory pixel integrity rule cannot be disabled in any profile.".to_owned(),
        });

        // 2. Number preservation catches +25 -> +52 while accepting Turkish %80.
        let tr_ctx = TranslationCheckContext {
            scope_anchor: "selftest-tr",
            source_fingerprint: "fp-selftest",
            expected_page_id: Some("p1"),
            series_id: None,
            chapter_id: None,
            batch_chapter_id: None,
            page_id: Some("p1"),
            job_id: None,
            document_id: None,
            document_revision: Some(1),
        };
        let tr_issues = check_translation_regions(
            &tr_ctx,
            &[TranslationRegionInput {
                region_id: "r1".to_owned(),
                mapped_source_region_id: Some("r1".to_owned()),
                assigned_page_id: Some("p1".to_owned()),
                rect: None,
                class: DetectionClass::TextInBubble,
                source_text: "Level 150 Strength +25 Success Rate 80%".to_owned(),
                translated_text: Some("Seviye 150 Güç +52 Başarı Oranı %80".to_owned()),
                source_language: TranslationLanguage::English,
                profile: TranslationProfile::System,
                finish_reason: Some("stop".to_owned()),
                manual_edited: false,
                locked: false,
                approved: false,
                intentionally_preserved: false,
                excluded: false,
                source_ocr_flagged: false,
                model_id: None,
            }],
            &cfg,
        );
        let caught_25 = tr_issues.iter().any(|i| {
            i.rule_id == "translation.number_preservation" && i.explanation.contains("+25")
        });
        let accepted_80 = !tr_issues.iter().any(|i| {
            i.rule_id == "translation.number_preservation" && i.explanation.contains("80%")
        });
        checks.push(QualitySelfTestCheck {
            name: "number_preservation_and_turkish_percent".to_owned(),
            passed: caught_25 && accepted_80,
            detail: format!("caught_+25_mismatch={caught_25}, accepted_%80={accepted_80}"),
        });

        // 3. Cleaner pixel integrity detects 1px outside-mask unauthorized modification.
        let orig = generate_deterministic_pattern(ImageSize::new(32, 32)?, PixelFormat::Rgb8)?;
        let mut cln = orig.clone();
        cln.as_bytes_mut()[0] = cln.as_bytes()[0].wrapping_add(50);
        let mask = MaskBuffer::zeros(ImageSize::new(32, 32)?, MaskKind::Binary)?;
        let cln_ctx = CleanerCheckContext {
            scope_anchor: "selftest-cln",
            source_fingerprint: "fp-selftest",
            series_id: None,
            chapter_id: None,
            batch_chapter_id: None,
            page_id: None,
            job_id: None,
            document_id: None,
            document_revision: None,
            evidence_dir: None,
        };
        let cln_sum = check_cleaner_regions(
            &cln_ctx,
            &[CleanerRegionInput {
                region_id: "r1".to_owned(),
                patch_id: Some("p1".to_owned()),
                rect: PixelRect::from_xywh(0, 0, 32, 32)?,
                original_crop: &orig,
                cleaned_crop: &cln,
                effective_mask: &mask,
                protected_mask: None,
                has_rendered_turkish_layer: true,
                intentionally_preserved: false,
                restored_original: false,
                patch_committed: true,
                manual_mode: false,
            }],
            &cfg,
        )?;
        let caught_outside = cln_sum
            .issues
            .iter()
            .any(|i| i.rule_id == "cleaner.pixel_integrity" && i.is_mandatory_blocker());
        checks.push(QualitySelfTestCheck {
            name: "cleaner_exact_pixel_integrity".to_owned(),
            passed: caught_outside,
            detail: format!("outside_1px_blocked={caught_outside}"),
        });

        // 4. Typesetting overflow detection via real Rust Cosmic Text.
        let mut fm = FontManager::initialize(None, false).map_err(|e| {
            QualityError::invalid_config(format!("failed to initialize FontManager: {e}"))
        })?;
        let ts_ctx = TypesettingCheckContext {
            scope_anchor: "selftest-ts",
            source_fingerprint: "fp-selftest",
            image_width: 200,
            image_height: 200,
            series_id: None,
            chapter_id: None,
            batch_chapter_id: None,
            page_id: None,
            job_id: None,
            document_id: None,
            document_revision: None,
            cleaned_canvas: None,
            protected_rects: &[],
            required_rendered_region_ids: &[],
        };
        let ts_issues = check_typesetting_layers(
            &ts_ctx,
            &[TypesettingLayerInput {
                layer_id: "l1".to_owned(),
                region_id: Some("r1".to_owned()),
                text: "Bu çok uzun bir Türkçe konuşma metnidir ve küçük bir konuşma kutusunun kesinlikle dışına taşacaktır.".to_owned(),
                bounds: TsRect { x0: 10, y0: 10, x1: 60, y1: 35 },
                rendered_rect: None,
                style: TextStyle::for_preset(StylePreset::default()),
                explicit_font_size_px: Some(24.0),
                fill_rgb: [0, 0, 0],
                opacity: 1.0,
                visible: true,
                is_manual: false,
                overflow_detected: false,
                missing_glyphs: 0,
                fallback_used: false,
                resolved_font_family: None,
            }],
            Some(&mut fm),
            &cfg,
        );
        let caught_overflow = ts_issues
            .iter()
            .any(|i| i.rule_id == "typesetting.overflow_and_clipping");
        checks.push(QualitySelfTestCheck {
            name: "rust_typesetting_overflow".to_owned(),
            passed: caught_overflow,
            detail: format!("overflow_detected={caught_overflow}"),
        });

        // 5. Incremental dependency graph (FontChanged MUST NOT invalidate OCR or Translation!).
        let font_rules = rules_affected_by(&[ChangeScope::FontChanged]);
        let inc_ok = font_rules.contains("typesetting.overflow_and_clipping")
            && font_rules.contains("typesetting.font_coverage")
            && !font_rules.contains("ocr.missing_result")
            && !font_rules.contains("translation.missing");
        checks.push(QualitySelfTestCheck {
            name: "incremental_recheck_dependency_graph".to_owned(),
            passed: inc_ok,
            detail: format!("font_changed_rules={}", font_rules.len()),
        });

        // 6. Unavailable semantic check is NEVER reported as Passed.
        let (sem_status, _, _, _) = run_semantic_verification(
            None,
            "selftest",
            "fp",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            &[],
            4,
        );
        let sem_honest = sem_status == CheckExecutionStatus::Unavailable;
        checks.push(QualitySelfTestCheck {
            name: "unavailable_check_never_passed".to_owned(),
            passed: sem_honest,
            detail: format!("semantic_status={:?}", sem_status),
        });

        let all_passed = checks.iter().all(|c| c.passed);
        Ok(QualitySelfTestReport { all_passed, checks })
    }
}

#[allow(clippy::too_many_arguments)]
fn assemble_report(
    run_id: &str,
    req: &QualityCheckRequest,
    document_id: Option<String>,
    document_revision: Option<u64>,
    input_fingerprints: BTreeMap<String, String>,
    page_count: usize,
    region_count: usize,
    checks: Vec<QualityCheckResult>,
    issues: Vec<QualityIssue>,
    pages: Vec<PageQualityReport>,
    models_used: Vec<String>,
    cache_hits: usize,
    chapter_incomplete: bool,
) -> QualityReport {
    let mut enabled_checks = Vec::new();
    let mut rule_versions = BTreeMap::new();
    let mut checks_passed = 0usize;
    let mut checks_issue_found = 0usize;
    let mut checks_not_applicable = 0usize;
    let mut checks_skipped = 0usize;
    let mut checks_unavailable = 0usize;
    let mut checks_failed = 0usize;

    for c in &checks {
        if !enabled_checks.contains(&c.rule_id) {
            enabled_checks.push(c.rule_id.clone());
        }
        rule_versions.insert(c.rule_id.clone(), c.rule_version.clone());
        match c.status {
            CheckExecutionStatus::Passed => checks_passed += 1,
            CheckExecutionStatus::IssueFound => checks_issue_found += 1,
            CheckExecutionStatus::NotApplicable => checks_not_applicable += 1,
            CheckExecutionStatus::Skipped => checks_skipped += 1,
            CheckExecutionStatus::Unavailable => checks_unavailable += 1,
            CheckExecutionStatus::Failed => checks_failed += 1,
        }
    }

    let critical_issues = count_critical_issues(&issues);
    let major_issues = count_by_sev(&issues, QualitySeverity::Major);
    let minor_issues = count_by_sev(&issues, QualitySeverity::Minor);
    let info_issues = count_by_sev(&issues, QualitySeverity::Information);
    let open_issues = issues
        .iter()
        .filter(|i| i.status.is_active_unresolved())
        .count();
    let resolved_issues = issues
        .iter()
        .filter(|i| i.status == IssueStatus::Resolved)
        .count();

    let gate = evaluate_publication_gate(&checks, &issues, chapter_incomplete);
    let quality_index = if req.config.compute_quality_index {
        Some(compute_quality_index(&checks, &issues, region_count))
    } else {
        None
    };

    QualityReport {
        schema_version: QUALITY_REPORT_SCHEMA_VERSION,
        engine_version: QUALITY_ENGINE_VERSION.to_owned(),
        report_id: generate_entity_id("qrep"),
        run_id: run_id.to_owned(),
        scope_kind: req.scope_kind,
        series_id: req.series_id.clone(),
        chapter_id: req.chapter_id.clone(),
        batch_chapter_id: req.batch_chapter_id.clone(),
        page_id: req.page_id.clone(),
        job_id: req.job_id.clone(),
        publication_id: req.publication_id.clone(),
        document_id,
        document_revision,
        profile: req.config.profile,
        input_fingerprints,
        page_count,
        region_count,
        enabled_checks,
        checks,
        checks_passed,
        checks_issue_found,
        checks_not_applicable,
        checks_skipped,
        checks_unavailable,
        checks_failed,
        rule_versions,
        models_used,
        critical_issues,
        major_issues,
        minor_issues,
        info_issues,
        open_issues,
        resolved_issues,
        issues,
        pages,
        review_decisions: Vec::new(),
        correction_candidates: Vec::new(),
        correction_attempts: Vec::new(),
        quality_index,
        gate,
        stale: false,
        stale_reason: None,
        duration_ms: 0.0,
        cache_hits,
        created_unix_ms: now_unix_ms(),
    }
}

fn count_by_sev(issues: &[QualityIssue], sev: QualitySeverity) -> usize {
    issues
        .iter()
        .filter(|i| i.severity == sev && i.status.is_active_unresolved())
        .count()
}

fn ocr_lang_to_translation_lang(lang: OcrLanguage) -> TranslationLanguage {
    match lang {
        OcrLanguage::Japanese => TranslationLanguage::Japanese,
        OcrLanguage::Korean => TranslationLanguage::Korean,
        OcrLanguage::ChineseSimplified => TranslationLanguage::ChineseSimplified,
        OcrLanguage::ChineseTraditional => TranslationLanguage::ChineseTraditional,
        OcrLanguage::English => TranslationLanguage::English,
        OcrLanguage::Auto => TranslationLanguage::Auto,
    }
}

fn image_to_mask_buffer(img: &ImageBuffer) -> QualityResult<MaskBuffer> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let bpp = usize::from(img.format().channels());
    let bytes = img.as_bytes();
    let mut out = vec![0u8; w * h];
    for (i, dst) in out.iter_mut().enumerate() {
        let base = i * bpp;
        let v = bytes[base];
        *dst = if v >= 128 { 255 } else { 0 };
    }
    Ok(MaskBuffer::from_raw(img.size(), MaskKind::Binary, out)?)
}

/// Computes a deterministic image fingerprint helper re-exported for tests/benchmarks.
#[must_use]
pub fn quality_image_fingerprint(img: &ImageBuffer) -> String {
    compute_image_fingerprint(img)
}
