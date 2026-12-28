//! Typed Tauri 2 IPC bridge for the Centralized Quality Assurance Engine (`ruhmanga-quality`, Task 017).
//!
//! Security & integrity boundaries:
//! - All command inputs are validated strictly in Rust (zero generic filesystem/SQL/process access).
//! - Deterministic Critical violations can NEVER be bypassed via `FalsePositive` or `AcceptedWithWarning`.
//! - Visual evidence PNGs are served safely through `PreviewService` (`ruhmanga-preview://`).
//! - Quality checks run asynchronously on background threads emitting structured `quality://event`
//!   and `quality://finished` events so the UI remains responsive.

use std::path::PathBuf;
use std::sync::Arc;

use ruhmanga_quality::{
    CorrectionApplyResult, CorrectionCandidate, CorrectionPolicy, CreateCandidateInput,
    IssueQueryFilter, PaginatedIssues, PublicationQualityGateDecision, QualityCheckRequest,
    QualityConfig, QualityError, QualityEvent, QualityEventSink, QualityEvidence, QualityIssue,
    QualityProfile, QualityReport, QualityRunRecord, ReportExportFormat, ReportExportOptions,
    ReviewDecision, SemanticEvaluatorAvailability,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::error::{DesktopError, DesktopResult};
use crate::preview::{DEFAULT_PREVIEW_MAX_EDGE, PreviewDescriptor};
use crate::state::DesktopAppState;

impl DesktopError {
    #[must_use]
    pub fn from_quality(err: &QualityError) -> Self {
        let (code, message, action) = match err {
            QualityError::MandatoryRuleCannotBeDisabled { .. } => (
                "mandatory_rule_locked",
                "Zorunlu bütünlük, bölge eşleştirme ve piksel koruma kuralları kapatılamaz.",
                "Zorunlu kuralları devre dışı bırakma listesinden çıkarın.",
            ),
            QualityError::DeterministicBypassForbidden { .. } => (
                "deterministic_bypass_forbidden",
                "Kesin kritik teknik ihlaller Yanlış Pozitif veya Uyarılı Onay ile kapatılamaz.",
                "Hatanın kök nedenini editörde düzeltip yeniden kontrol çalıştırın.",
            ),
            QualityError::ManualEditProtected { .. } => (
                "manual_edit_protected",
                "Kilitli veya manuel kullanıcı düzenlemesi otomatik olarak değiştirilemez.",
                "Değişikliği açık kullanıcı onayıyla veya editör içinden yapın.",
            ),
            QualityError::StaleCandidate { .. } => (
                "stale_candidate",
                "Düzeltme adayı eski bir belge revizyonuna ait olduğu için reddedildi.",
                "Güncel belge revizyonu üzerinde yeni bir kontrol veya aday oluşturun.",
            ),
            QualityError::RetryBudgetExhausted { .. } => (
                "retry_budget_exhausted",
                "Bu sorun için otomatik düzeltme deneme sınırı doldu.",
                "Sorunu editörde manuel olarak inceleyin.",
            ),
            QualityError::NotFound { .. } => (
                "not_found",
                "İstenen kalite raporu, çalışma, sorun veya düzeltme adayı bulunamadı.",
                "Listeyi yenileyip tekrar deneyin.",
            ),
            QualityError::InvalidConfig { .. } | QualityError::InvalidInput { .. } => (
                "invalid_input",
                "Kalite kontrol yapılandırması veya giriş parametresi geçersiz.",
                "Profil, eşik ve hedef kimlik değerlerini kontrol edin.",
            ),
            QualityError::Cancelled => (
                "cancelled",
                "Kalite kontrol işlemi iptal edildi.",
                "İsterseniz kontrolü yeniden başlatabilirsiniz.",
            ),
            _ => (
                "quality_error",
                "Kalite kontrol motorunda bir hata oluştu.",
                "Teknik ayrıntıları ve sistem tanılama ekranını kontrol edin.",
            ),
        };
        Self::new(
            code,
            message,
            Some(err.to_string()),
            true,
            Some(action.to_owned()),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityFinishedEvent {
    pub run_id: Option<String>,
    pub success: bool,
    pub cancelled: bool,
    pub report: Option<QualityReport>,
    pub error: Option<DesktopError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopQualityEvidenceItem {
    pub evidence: QualityEvidence,
    pub preview: Option<PreviewDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopQualityExportResult {
    pub report_id: String,
    pub destination_path: PathBuf,
    pub format: String,
    pub bytes_written: u64,
}

#[tauri::command]
pub fn get_quality_profiles(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<Vec<QualityProfile>> {
    Ok(state.quality.list_profiles())
}

#[tauri::command]
pub fn get_semantic_evaluator_status(
    state: State<'_, Arc<DesktopAppState>>,
    preferred_model_id: Option<String>,
) -> DesktopResult<SemanticEvaluatorAvailability> {
    Ok(state
        .quality
        .probe_semantic_evaluator(preferred_model_id.as_deref(), None))
}

#[tauri::command]
pub fn validate_quality_config(
    state: State<'_, Arc<DesktopAppState>>,
    config: QualityConfig,
) -> DesktopResult<bool> {
    state
        .quality
        .validate_config(&config)
        .map_err(|e| DesktopError::from_quality(&e))?;
    Ok(true)
}

#[tauri::command]
pub fn start_quality_check(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    request: QualityCheckRequest,
) -> DesktopResult<QualityReport> {
    let app_for_evt = app.clone();
    let sink: QualityEventSink = Arc::new(move |evt: QualityEvent| {
        let _ = app_for_evt.emit("quality://event", &evt);
    });
    match state.quality.run_quality_check(request, None, Some(&sink)) {
        Ok(report) => {
            let _ = app.emit(
                "quality://finished",
                &QualityFinishedEvent {
                    run_id: Some(report.run_id.clone()),
                    success: true,
                    cancelled: false,
                    report: Some(report.clone()),
                    error: None,
                },
            );
            Ok(report)
        }
        Err(err) => {
            let derr = DesktopError::from_quality(&err);
            let _ = app.emit(
                "quality://finished",
                &QualityFinishedEvent {
                    run_id: None,
                    success: false,
                    cancelled: matches!(err, QualityError::Cancelled),
                    report: None,
                    error: Some(derr.clone()),
                },
            );
            Err(derr)
        }
    }
}

#[tauri::command]
pub fn cancel_quality_check(
    state: State<'_, Arc<DesktopAppState>>,
    run_id: String,
) -> DesktopResult<()> {
    state
        .quality
        .request_cancel(&run_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn pause_quality_check(
    state: State<'_, Arc<DesktopAppState>>,
    run_id: String,
) -> DesktopResult<()> {
    state
        .quality
        .request_pause(&run_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn resume_quality_check(
    state: State<'_, Arc<DesktopAppState>>,
    run_id: String,
) -> DesktopResult<()> {
    state
        .quality
        .request_resume(&run_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_quality_run(
    state: State<'_, Arc<DesktopAppState>>,
    run_id: String,
) -> DesktopResult<QualityRunRecord> {
    state
        .quality
        .get_run(&run_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_quality_report(
    state: State<'_, Arc<DesktopAppState>>,
    report_id: String,
) -> DesktopResult<QualityReport> {
    state
        .quality
        .get_report(&report_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn list_quality_issues(
    state: State<'_, Arc<DesktopAppState>>,
    filter: IssueQueryFilter,
) -> DesktopResult<PaginatedIssues> {
    state
        .quality
        .list_issues(&filter)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_quality_issue(
    state: State<'_, Arc<DesktopAppState>>,
    issue_id: String,
) -> DesktopResult<QualityIssue> {
    state
        .quality
        .get_issue(&issue_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_quality_evidence(
    state: State<'_, Arc<DesktopAppState>>,
    issue_id: String,
) -> DesktopResult<Vec<DesktopQualityEvidenceItem>> {
    let items = state
        .quality
        .get_issue_evidence(&issue_id)
        .map_err(|e| DesktopError::from_quality(&e))?;
    let mut out = Vec::with_capacity(items.len());
    for ev in items {
        let preview = ev.asset_path.as_deref().and_then(|p| {
            let path = PathBuf::from(p);
            if path.exists() {
                state
                    .preview
                    .register_image_file_preview(&path, DEFAULT_PREVIEW_MAX_EDGE, "qev")
                    .ok()
            } else {
                None
            }
        });
        out.push(DesktopQualityEvidenceItem {
            evidence: ev,
            preview,
        });
    }
    Ok(out)
}

#[tauri::command]
pub fn create_correction_candidate(
    state: State<'_, Arc<DesktopAppState>>,
    input: CreateCandidateInput,
) -> DesktopResult<CorrectionCandidate> {
    state
        .quality
        .create_correction_candidate(input)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn accept_correction_candidate(
    state: State<'_, Arc<DesktopAppState>>,
    candidate_id: String,
    edited_value: Option<String>,
    policy: Option<CorrectionPolicy>,
    explicit_human_approval: Option<bool>,
) -> DesktopResult<CorrectionApplyResult> {
    state
        .quality
        .accept_correction_candidate(
            &candidate_id,
            edited_value,
            policy.unwrap_or(CorrectionPolicy::ExplicitlyApprovedCorrections),
            explicit_human_approval.unwrap_or(true),
        )
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn reject_correction_candidate(
    state: State<'_, Arc<DesktopAppState>>,
    candidate_id: String,
    reason: Option<String>,
) -> DesktopResult<CorrectionCandidate> {
    state
        .quality
        .reject_correction_candidate(&candidate_id, reason.as_deref().unwrap_or(""))
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn apply_safe_corrections(
    state: State<'_, Arc<DesktopAppState>>,
    report_id: String,
) -> DesktopResult<Vec<CorrectionApplyResult>> {
    state
        .quality
        .apply_safe_corrections(&report_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn mark_issue_reviewed(
    state: State<'_, Arc<DesktopAppState>>,
    issue_id: String,
    accepted_with_warning: bool,
    note: Option<String>,
) -> DesktopResult<(QualityIssue, ReviewDecision)> {
    state
        .quality
        .mark_issue_reviewed(
            &issue_id,
            accepted_with_warning,
            note.as_deref().unwrap_or(""),
        )
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn mark_issue_false_positive(
    state: State<'_, Arc<DesktopAppState>>,
    issue_id: String,
    note: Option<String>,
) -> DesktopResult<(QualityIssue, ReviewDecision)> {
    state
        .quality
        .mark_issue_false_positive(&issue_id, note.as_deref().unwrap_or(""))
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn recheck_quality_issue(
    state: State<'_, Arc<DesktopAppState>>,
    issue_id: String,
) -> DesktopResult<QualityIssue> {
    state
        .quality
        .recheck_issue(&issue_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_page_quality_status(
    state: State<'_, Arc<DesktopAppState>>,
    job_id: String,
) -> DesktopResult<Option<QualityReport>> {
    state
        .quality
        .get_latest_job_report(&job_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_chapter_quality_status(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
) -> DesktopResult<Option<QualityReport>> {
    state
        .quality
        .get_latest_chapter_report(&batch_chapter_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn get_publication_quality_gate(
    state: State<'_, Arc<DesktopAppState>>,
    batch_chapter_id: String,
) -> DesktopResult<PublicationQualityGateDecision> {
    state
        .quality
        .get_publication_quality_gate(&batch_chapter_id)
        .map_err(|e| DesktopError::from_quality(&e))
}

#[tauri::command]
pub fn export_quality_report(
    state: State<'_, Arc<DesktopAppState>>,
    report_id: String,
    destination_path: String,
    format: String,
    overwrite: Option<bool>,
) -> DesktopResult<DesktopQualityExportResult> {
    let fmt = ReportExportFormat::parse(&format).ok_or_else(|| {
        DesktopError::invalid_input(
            "Desteklenmeyen rapor formatı (json, csv veya html seçin).",
            format!("invalid format `{format}`"),
        )
    })?;
    let dest = PathBuf::from(&destination_path);
    let bytes = state
        .quality
        .export_report(
            &report_id,
            &dest,
            &ReportExportOptions {
                format: fmt,
                include_dialogue_snippets: false,
                overwrite: overwrite.unwrap_or(false),
            },
        )
        .map_err(|e| DesktopError::from_quality(&e))?;
    Ok(DesktopQualityExportResult {
        report_id,
        destination_path: dest,
        format,
        bytes_written: bytes,
    })
}
