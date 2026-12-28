//! Controlled Auto-Correction (Phase AC), AI Correction Candidates (Phase AD),
//! Correction Loop Safety (Phase AE), and Manual Edit Preservation (Phase AF).
//!
//! Hard laws:
//! - Default policy is `SuggestOnly`.
//! - Safe technical corrections NEVER overwrite manual OCR/translation/mask/artwork/watermark edits.
//! - AI translation/OCR/terminology/mask suggestions ALWAYS require explicit human approval.
//! - Stale candidates (`base_revision != current_revision`) are REJECTED cleanly.
//! - Maximum automatic attempts per issue = 2 (configurable up to 5); duplicate requests for
//!   identical input fingerprints are deduplicated.
//! - After applying a correction, affected rules are rechecked; if ANY new Critical issue is
//!   introduced, the transaction is rolled back via Task 013 `EditorService::undo()`!

use ruhmanga_batch::generate_entity_id;
use ruhmanga_editor::{EditorCommand, EditorDocument, EditorService};
use ruhmanga_storage::{StorageDatabase, now_unix_ms, sha256_str_hex};
use serde::{Deserialize, Serialize};

use crate::error::{QualityError, QualityResult};
use crate::store;
use crate::types::{
    CorrectionAttempt, CorrectionCandidate, CorrectionCandidateStatus, CorrectionEligibility,
    CorrectionPolicy, IssueStatus, QualityIssue, QualitySeverity,
};

/// Input for proposing a new correction candidate (deterministic technical or AI-assisted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateCandidateInput {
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
}

/// Lists correction kinds that ALWAYS require explicit human approval (NEVER auto-applied).
#[must_use]
pub fn requires_human_approval(correction_kind: &str) -> bool {
    matches!(
        correction_kind,
        "rewrite_turkish_translation"
            | "replace_manual_ocr"
            | "change_character_name"
            | "change_locked_terminology"
            | "expand_cleaning_mask"
            | "remove_artwork_pixels"
            | "add_unconfirmed_detection"
            | "modify_user_text_layer"
            | "overwrite_approved_translation"
    )
}

/// Lists safe technical correction kinds eligible under `SafeTechnicalCorrections`
/// (ONLY when target region/layer has no manual/locked override!).
#[must_use]
pub fn is_safe_technical_kind(correction_kind: &str) -> bool {
    matches!(
        correction_kind,
        "recalculate_text_layout"
            | "rerender_verified_font"
            | "rebuild_stale_preview"
            | "reencode_publication_image"
            | "rebuild_export_package"
            | "retry_failed_stage"
            | "recalculate_safe_watermark"
            | "rollback_invalid_cleaning_patch"
            | "normalize_turkish_nfc"
    )
}

/// Validates and persists a new `CorrectionCandidate`, preventing duplicate requests for identical inputs.
pub fn propose_correction_candidate(
    db: &StorageDatabase,
    input: CreateCandidateInput,
    current_document_revision: Option<u64>,
) -> QualityResult<CorrectionCandidate> {
    let issue = store::get_issue(db, &input.issue_id)?;
    let input_fp = sha256_str_hex(&format!(
        "{}|{}|{}|{}|{}",
        input.issue_id,
        input.correction_kind,
        input.base_revision.unwrap_or(0),
        input.original_value,
        input.suggested_value
    ));

    // Loop safety (Phase AE): avoid emitting repeated identical candidates for unchanged input!
    let existing = store::list_candidates_for_issue(db, &input.issue_id)?;
    if let Some(dup) = existing.iter().find(|c| {
        c.input_fingerprint == input_fp
            && !c.stale
            && matches!(c.status, CorrectionCandidateStatus::Proposed)
    }) {
        return Ok(dup.clone());
    }

    let mut validation_notes = Vec::new();
    let mut validation_passed = true;

    if input.suggested_value.trim().is_empty() && !is_safe_technical_kind(&input.correction_kind) {
        validation_passed = false;
        validation_notes.push("Suggested value cannot be empty.".to_owned());
    }
    if input.correction_kind == "delete_region_to_hide_error" {
        validation_passed = false;
        validation_notes.push("Deleting a region to hide a quality error is forbidden.".to_owned());
    }

    let (stale, stale_reason) = match (input.base_revision, current_document_revision) {
        (Some(base), Some(cur)) if base != cur => (
            true,
            Some(format!(
                "Belge revizyonu aday üretilirken {base} -> {cur} olarak değişti (stale candidate)."
            )),
        ),
        _ => (false, None),
    };

    let safe_auto = input.safe_auto_eligible
        && is_safe_technical_kind(&input.correction_kind)
        && !requires_human_approval(&input.correction_kind)
        && issue.correction_eligibility == CorrectionEligibility::SafeTechnicalAuto;

    let now = now_unix_ms();
    let candidate = CorrectionCandidate {
        candidate_id: generate_entity_id("qcand"),
        issue_id: input.issue_id.clone(),
        document_id: input.document_id.or_else(|| issue.document_id.clone()),
        base_revision: input.base_revision.or(issue.document_revision),
        region_id: input.region_id.or_else(|| issue.region_id.clone()),
        layer_id: input.layer_id.or_else(|| issue.layer_id.clone()),
        correction_kind: input.correction_kind,
        safe_auto_eligible: safe_auto,
        original_value: input.original_value,
        suggested_value: input.suggested_value,
        explanation: input.explanation,
        model_id: input.model_id,
        context_snapshot_id: input.context_snapshot_id,
        estimated_impact: input.estimated_impact,
        validation_passed,
        validation_notes,
        status: if stale {
            CorrectionCandidateStatus::Stale
        } else {
            CorrectionCandidateStatus::Proposed
        },
        stale,
        stale_reason,
        input_fingerprint: input_fp,
        created_unix_ms: now,
        updated_unix_ms: now,
    };

    store::insert_correction_candidate(db, &candidate)?;
    // Move issue to CorrectionProposed if currently Open/UnderReview.
    if matches!(issue.status, IssueStatus::Open | IssueStatus::UnderReview) && !stale {
        let mut updated = issue;
        updated.status = IssueStatus::CorrectionProposed;
        updated.updated_unix_ms = now;
        store::update_issue_status(db, &updated)?;
    }

    Ok(candidate)
}

/// Checks manual/locked edit protection on an `EditorDocument` before applying a candidate.
fn check_manual_edit_protection(
    doc: &EditorDocument,
    candidate: &CorrectionCandidate,
    explicit_human_approval: bool,
) -> QualityResult<()> {
    if let Some(ref rid) = candidate.region_id
        && let Some(reg) = doc.find_region(rid)
    {
        if reg.translation.locked && !explicit_human_approval {
            return Err(QualityError::ManualEditProtected {
                target: rid.clone(),
                detail: "Bölge çevirisi kilitli; açık kullanıcı onayı olmadan değiştirilemez."
                    .to_owned(),
            });
        }
        if reg.translation.is_manual() && !explicit_human_approval {
            return Err(QualityError::ManualEditProtected {
                target: rid.clone(),
                detail: "Manuel Türkçe çeviri otomatik olarak ezilemez.".to_owned(),
            });
        }
        if reg.ocr.is_manual()
            && candidate.correction_kind == "replace_manual_ocr"
            && !explicit_human_approval
        {
            return Err(QualityError::ManualEditProtected {
                target: rid.clone(),
                detail: "Manuel OCR düzeltmesi otomatik olarak değiştirilemez.".to_owned(),
            });
        }
        if reg.mask.as_ref().is_some_and(|m| m.manual_modified)
            && candidate.correction_kind == "expand_cleaning_mask"
            && !explicit_human_approval
        {
            return Err(QualityError::ManualEditProtected {
                target: rid.clone(),
                detail: "Manuel maske düzenlemesi otomatik olarak değiştirilemez.".to_owned(),
            });
        }
    }
    if let Some(ref lid) = candidate.layer_id
        && let Some(layer) = doc.find_text_layer(lid)
        && (layer.locked || (layer.is_manual && !explicit_human_approval))
    {
        return Err(QualityError::ManualEditProtected {
            target: lid.clone(),
            detail: "Kilitli veya manuel metin katmanı otomatik değiştirilemez.".to_owned(),
        });
    }
    Ok(())
}

/// Outcome of applying a correction candidate through Task 013 `EditorService`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrectionApplyResult {
    pub candidate: CorrectionCandidate,
    pub attempt: CorrectionAttempt,
    pub applied: bool,
    pub rolled_back: bool,
    pub new_document_revision: Option<u64>,
    pub issue_resolved: bool,
}

/// Accepts and applies a correction candidate through Task 013 `EditorService` with:
/// 1. Revision freshness verification (rejects stale candidates!),
/// 2. Manual/locked edit protection,
/// 3. Retry budget enforcement (`max_auto_attempts`),
/// 4. Post-apply validation callback (`recheck_critical_count`) -> automatic Undo rollback if any
///    new Critical violation is introduced!
#[allow(clippy::too_many_arguments)]
pub fn apply_correction_candidate_in_editor<F>(
    db: &StorageDatabase,
    editor: &EditorService,
    candidate_id: &str,
    edited_value: Option<String>,
    policy: CorrectionPolicy,
    explicit_human_approval: bool,
    max_attempts: u32,
    recheck_fn: F,
) -> QualityResult<CorrectionApplyResult>
where
    F: FnOnce(&EditorDocument) -> (usize, bool), // returns (new_critical_count, original_issue_fixed)
{
    let mut candidate = store::get_correction_candidate(db, candidate_id)?;
    let mut issue = store::get_issue(db, &candidate.issue_id)?;

    if policy == CorrectionPolicy::Disabled && !explicit_human_approval {
        return Err(QualityError::invalid_config(
            "correction policy is Disabled",
        ));
    }
    if !explicit_human_approval && !candidate.safe_auto_eligible {
        return Err(QualityError::ManualEditProtected {
            target: candidate.candidate_id.clone(),
            detail: "Bu düzeltme türü açık insan onayı gerektirir.".to_owned(),
        });
    }
    if !candidate.validation_passed {
        return Err(QualityError::CandidateValidationFailed {
            detail: candidate.validation_notes.join("; "),
        });
    }
    if candidate.stale || candidate.status == CorrectionCandidateStatus::Stale {
        return Err(QualityError::StaleCandidate {
            candidate_id: candidate.candidate_id.clone(),
            reason: candidate
                .stale_reason
                .clone()
                .unwrap_or_else(|| "candidate marked stale".to_owned()),
        });
    }

    // Enforce retry budget (Phase AE).
    let prev_attempts = store::count_attempts_for_issue(db, &candidate.issue_id)?;
    if !explicit_human_approval && prev_attempts >= max_attempts {
        return Err(QualityError::RetryBudgetExhausted {
            issue_id: candidate.issue_id.clone(),
            max_attempts,
        });
    }

    let doc_id = candidate
        .document_id
        .as_deref()
        .ok_or_else(|| QualityError::invalid_input("correction candidate has no document_id"))?;
    let snap_before = editor.get_snapshot(doc_id)?;
    let before_rev = snap_before.document.revision;

    // Stale-candidate revision guard (Phase AF): reject if document changed since candidate creation!
    if let Some(base_rev) = candidate.base_revision
        && base_rev != before_rev
    {
        candidate.stale = true;
        candidate.status = CorrectionCandidateStatus::Stale;
        candidate.stale_reason = Some(format!(
            "Belge revizyonu {base_rev} -> {before_rev} olarak değiştiği için eski aday reddedildi."
        ));
        candidate.updated_unix_ms = now_unix_ms();
        store::update_correction_candidate(db, &candidate)?;
        return Err(QualityError::StaleCandidate {
            candidate_id: candidate.candidate_id.clone(),
            reason: candidate
                .stale_reason
                .clone()
                .unwrap_or_else(|| "revision changed".to_owned()),
        });
    }

    // Manual/locked edit protection guard!
    check_manual_edit_protection(&snap_before.document, &candidate, explicit_human_approval)?;

    // Build real Task 013 `EditorCommand` so Undo/Redo history stays 100% integrated!
    let final_value = edited_value.unwrap_or_else(|| candidate.suggested_value.clone());
    let cmd = match candidate.correction_kind.as_str() {
        "rewrite_turkish_translation"
        | "change_character_name"
        | "change_locked_terminology"
        | "normalize_turkish_nfc" => {
            let rid = candidate.region_id.clone().ok_or_else(|| {
                QualityError::invalid_input("translation correction requires region_id")
            })?;
            EditorCommand::UpdateTranslationText {
                region_id: rid,
                translated_text: final_value.clone(),
                profile: None,
            }
        }
        "replace_manual_ocr" => {
            let rid = candidate
                .region_id
                .clone()
                .ok_or_else(|| QualityError::invalid_input("OCR correction requires region_id"))?;
            EditorCommand::UpdateOcrText {
                region_id: rid,
                corrected_text: final_value.clone(),
                language: None,
            }
        }
        "rollback_invalid_cleaning_patch" => {
            let rid = candidate.region_id.clone().ok_or_else(|| {
                QualityError::invalid_input("rollback correction requires region_id")
            })?;
            EditorCommand::RestoreOriginalRegion { region_id: rid }
        }
        "recalculate_text_layout" | "rerender_verified_font" => {
            let lid = candidate
                .layer_id
                .clone()
                .or_else(|| {
                    candidate.region_id.as_deref().and_then(|rid| {
                        snap_before
                            .document
                            .text_layers
                            .iter()
                            .find(|l| l.region_id.as_deref() == Some(rid))
                            .map(|l| l.layer_id.clone())
                    })
                })
                .ok_or_else(|| {
                    QualityError::invalid_input("typesetting correction requires layer_id")
                })?;
            let existing = snap_before
                .document
                .find_text_layer(&lid)
                .ok_or_else(|| QualityError::not_found("text_layer", &lid))?;
            let mut new_style = existing.style.clone();
            if candidate.correction_kind == "rerender_verified_font" {
                new_style.font_family = Some(if final_value.trim().is_empty() {
                    "Noto Sans".to_owned()
                } else {
                    final_value.trim().to_owned()
                });
            }
            EditorCommand::UpdateTextLayer {
                layer_id: lid,
                name: None,
                text: None,
                bounds: None,
                style: Some(new_style),
                // Clear overly large explicit size so Rust layout fitter computes safe non-overflowing fit!
                explicit_font_size_px: Some(None),
                fill_rgb: None,
                opacity: None,
            }
        }
        other => {
            return Err(QualityError::invalid_input(format!(
                "correction_kind `{other}` must be handled manually or by publication pipeline"
            )));
        }
    };

    // Execute transaction in Task 013 EditorService (adds full Undo/Redo entry!).
    let snap_after = editor.apply_command(doc_id, before_rev, cmd, false)?;
    let after_rev = snap_after.document.revision;

    // Recheck affected rules immediately after applying!
    let (new_critical_count, original_fixed) = recheck_fn(&snap_after.document);
    let now = now_unix_ms();

    if new_critical_count > 0 {
        // Loop safety (Phase AE): NEVER accept a correction that introduces a new Critical issue!
        let rolled = editor.undo(doc_id)?;
        candidate.status = CorrectionCandidateStatus::RolledBack;
        candidate.updated_unix_ms = now;
        store::update_correction_candidate(db, &candidate)?;

        let attempt = CorrectionAttempt {
            attempt_id: generate_entity_id("qatt"),
            issue_id: candidate.issue_id.clone(),
            candidate_id: Some(candidate.candidate_id.clone()),
            attempt_number: prev_attempts + 1,
            policy_used: policy,
            outcome: "rolled_back_new_critical_issue".to_owned(),
            rolled_back: true,
            new_critical_introduced: true,
            before_revision: Some(before_rev),
            after_revision: Some(rolled.document.revision),
            notes: format!(
                "Düzeltme sonrası {new_critical_count} yeni kritik hata oluştu; değişiklik Task 013 Undo ile geri alındı."
            ),
            created_unix_ms: now,
        };
        store::insert_correction_attempt(db, &attempt)?;
        return Ok(CorrectionApplyResult {
            candidate,
            attempt,
            applied: false,
            rolled_back: true,
            new_document_revision: Some(rolled.document.revision),
            issue_resolved: false,
        });
    }

    candidate.suggested_value = final_value;
    candidate.status = CorrectionCandidateStatus::Applied;
    candidate.updated_unix_ms = now;
    store::update_correction_candidate(db, &candidate)?;

    // Update issue status: `Resolved` ONLY if recheck confirmed fix, else `CorrectionApplied`!
    issue.status = if original_fixed {
        IssueStatus::Resolved
    } else {
        IssueStatus::CorrectionApplied
    };
    issue.document_revision = Some(after_rev);
    issue.updated_unix_ms = now;
    store::update_issue_status(db, &issue)?;

    let attempt = CorrectionAttempt {
        attempt_id: generate_entity_id("qatt"),
        issue_id: candidate.issue_id.clone(),
        candidate_id: Some(candidate.candidate_id.clone()),
        attempt_number: prev_attempts + 1,
        policy_used: policy,
        outcome: if original_fixed {
            "applied_and_verified_resolved".to_owned()
        } else {
            "applied_pending_full_recheck".to_owned()
        },
        rolled_back: false,
        new_critical_introduced: false,
        before_revision: Some(before_rev),
        after_revision: Some(after_rev),
        notes: "Task 013 edit transaction ile uygulandı (Undo/Redo destekli).".to_owned(),
        created_unix_ms: now,
    };
    store::insert_correction_attempt(db, &attempt)?;

    Ok(CorrectionApplyResult {
        candidate,
        attempt,
        applied: true,
        rolled_back: false,
        new_document_revision: Some(after_rev),
        issue_resolved: original_fixed,
    })
}

/// Rejects a correction candidate without mutating any document or memory entry.
pub fn reject_correction_candidate(
    db: &StorageDatabase,
    candidate_id: &str,
    reason: &str,
) -> QualityResult<CorrectionCandidate> {
    let mut cand = store::get_correction_candidate(db, candidate_id)?;
    cand.status = CorrectionCandidateStatus::Rejected;
    if !reason.trim().is_empty() {
        cand.validation_notes
            .push(format!("Rejected by user: {}", reason.trim()));
    }
    cand.updated_unix_ms = now_unix_ms();
    store::update_correction_candidate(db, &cand)?;
    Ok(cand)
}

/// Counts how many critical issues exist in a slice (helper for rollback check).
#[must_use]
pub fn count_critical_issues(issues: &[QualityIssue]) -> usize {
    issues
        .iter()
        .filter(|i| i.severity == QualitySeverity::Critical && i.status.is_active_unresolved())
        .count()
}
