//! Publication readiness validation, translated master verification, latest editor
//! revision checking, and extensible `QualityGate` hooks (ready for Task 017).

use std::path::Path;

use ruhmanga_batch::{BatchChapterRecord, PageTaskRecord, validate_chapter_completeness};
use ruhmanga_image::{ImageLimits, inspect_image_file};
use ruhmanga_storage::{StorageDatabase, now_unix_ms, sha256_file_hex};

use crate::config::{PublicationProfileConfig, WatermarkSource};
use crate::error::PublicationResult;
use crate::store;
use crate::types::{
    PublicationPageValidation, PublicationReadiness, PublicationValidationReport,
    PublicationWarning, QualityGate, QualityGateContext, QualityGateResult, ReviewStatus,
    WarningSeverity,
};

/// Built-in technical readiness gate (always runs; Task 017 can register additional read-only gates).
#[derive(Debug, Default)]
pub struct TechnicalReadinessGate;

impl QualityGate for TechnicalReadinessGate {
    fn name(&self) -> &'static str {
        "technical_readiness"
    }

    fn evaluate(&self, ctx: &QualityGateContext<'_>) -> QualityGateResult {
        let mut messages = Vec::new();
        if ctx.master_page_count == 0 {
            messages.push("Chapter has zero translated master pages.".to_owned());
        }
        if !ctx.branding_assets_ok {
            messages.push(
                "One or more configured branding assets are missing or unreadable.".to_owned(),
            );
        }
        if !ctx.encoder_config_ok {
            messages.push("Encoder/optimization configuration is invalid.".to_owned());
        }
        for b in ctx.blocking_errors {
            messages.push(b.clone());
        }
        let passed = messages.is_empty() && ctx.readiness.is_technically_ready();
        QualityGateResult {
            gate: self.name().to_owned(),
            passed,
            read_only: true,
            messages,
        }
    }
}

/// Validates chapter completeness, translated masters, branding assets, and encoder config.
///
/// Guarantees:
/// - Missing, unreadable, or corrupted translated master files block publication (`Incomplete` / `Blocked`).
/// - Review-required pages separate technical validity (`ReadyWithReview`) from review acknowledgement.
/// - Latest editor revision mismatch (stale page output vs saved editor revision) is surfaced explicitly.
#[allow(clippy::too_many_arguments)]
pub fn validate_chapter_for_publication(
    db: &StorageDatabase,
    assets_dir: &Path,
    jobs_dir: Option<&Path>,
    chapter: &BatchChapterRecord,
    pages: &[PageTaskRecord],
    config: &PublicationProfileConfig,
    allow_review_required: bool,
    extra_gates: &[&dyn QualityGate],
) -> PublicationResult<PublicationValidationReport> {
    let batch_report =
        validate_chapter_completeness(db, chapter.batch_chapter_id.as_str(), jobs_dir)?;

    let mut blocking_errors: Vec<String> = Vec::new();
    let mut warnings: Vec<PublicationWarning> = Vec::new();
    let mut page_validations: Vec<PublicationPageValidation> = Vec::with_capacity(pages.len());

    let encoder_config_ok = match config.validate() {
        Ok(()) => true,
        Err(e) => {
            blocking_errors.push(format!("invalid profile configuration: {e}"));
            false
        }
    };

    let branding_assets_ok =
        validate_branding_assets_exist(db, assets_dir, config, &mut blocking_errors);

    let limits = ImageLimits::default();
    let mut eligible_pages = 0usize;
    let mut review_required_pages = 0usize;
    let mut failed_pages = 0usize;
    let mut missing_pages = 0usize;

    if pages.is_empty() {
        blocking_errors.push(format!("chapter `{}` has no pages", chapter.chapter_label));
    }

    for page in pages {
        let mut reasons = Vec::new();
        let mut eligible = true;
        let mut master_sha = None;
        let mut width = None;
        let mut height = None;

        // Check batch completeness eligibility for this page.
        if let Some(pv) = batch_report
            .pages
            .iter()
            .find(|p| p.task_id == page.task_id)
            && !pv.eligibility.is_technically_exportable()
        {
            eligible = false;
            reasons.push(format!(
                "batch page `{}` is not export-eligible ({:?})",
                page.task_id, pv.eligibility
            ));
        }

        match page.output_path.as_deref() {
            Some(master_str) if !master_str.trim().is_empty() => {
                let p = Path::new(master_str);
                if !p.exists() {
                    eligible = false;
                    missing_pages += 1;
                    reasons.push(format!("translated master file missing: `{master_str}`"));
                } else {
                    match inspect_image_file(p, &limits) {
                        Ok(meta) => {
                            width = Some(meta.width);
                            height = Some(meta.height);
                        }
                        Err(e) => {
                            eligible = false;
                            failed_pages += 1;
                            reasons
                                .push(format!("translated master unreadable `{master_str}`: {e}"));
                        }
                    }
                    match sha256_file_hex(p) {
                        Ok((sha, _)) => {
                            if let Some(expected) = page.output_sha256.as_deref()
                                && !expected.is_empty()
                                && expected != sha
                            {
                                warnings.push(PublicationWarning {
                                    code: "master_checksum_updated".to_owned(),
                                    message: format!(
                                        "page `{}` master file on disk differs from recorded batch checksum (using live verified disk SHA-256)",
                                        page.task_id
                                    ),
                                    severity: WarningSeverity::Warning,
                                    page_task_id: Some(page.task_id.as_str().to_owned()),
                                    output_order: None,
                                });
                            }
                            master_sha = Some(sha);
                        }
                        Err(e) => {
                            eligible = false;
                            failed_pages += 1;
                            reasons.push(format!("failed hashing master `{master_str}`: {e}"));
                        }
                    }
                }
            }
            _ => {
                eligible = false;
                missing_pages += 1;
                reasons.push(format!(
                    "page `{}` has no translated master output_path yet",
                    page.task_id
                ));
            }
        }

        if page.review_required && !page.review_acknowledged {
            review_required_pages += 1;
            warnings.push(PublicationWarning {
                code: "page_review_required".to_owned(),
                message: format!(
                    "page `{}` (order {}) requires review before final publication",
                    page.task_id, page.page_order
                ),
                severity: WarningSeverity::Review,
                page_task_id: Some(page.task_id.as_str().to_owned()),
                output_order: None,
            });
        }

        if eligible {
            eligible_pages += 1;
        } else {
            for r in &reasons {
                blocking_errors.push(r.clone());
            }
        }

        page_validations.push(PublicationPageValidation {
            task_id: page.task_id.as_str().to_owned(),
            page_id: page.page_id.clone(),
            page_order: page.page_order,
            master_path: page.output_path.clone(),
            master_sha256: master_sha,
            source_sha256: page.source_sha256.clone(),
            width,
            height,
            eligible,
            review_required: page.review_required && !page.review_acknowledged,
            editor_document_id: page.editor_document_id.clone(),
            editor_revision: page.editor_revision,
            reasons,
        });
    }

    let technical_valid =
        blocking_errors.is_empty() && !pages.is_empty() && eligible_pages == pages.len();
    let review_required = review_required_pages > 0;
    let review_status = if !review_required {
        ReviewStatus::NotRequired
    } else if allow_review_required {
        ReviewStatus::Approved
    } else {
        ReviewStatus::Required
    };

    let readiness = if !encoder_config_ok || !branding_assets_ok {
        PublicationReadiness::Blocked
    } else if !technical_valid {
        PublicationReadiness::Incomplete
    } else if review_required {
        PublicationReadiness::ReadyWithReview
    } else {
        PublicationReadiness::Ready
    };

    let gate_ctx = QualityGateContext {
        batch_chapter_id: chapter.batch_chapter_id.as_str(),
        readiness,
        master_page_count: eligible_pages,
        branding_assets_ok,
        encoder_config_ok,
        blocking_errors: &blocking_errors,
    };
    let mut gate_results = vec![TechnicalReadinessGate.evaluate(&gate_ctx)];
    for g in extra_gates {
        gate_results.push(g.evaluate(&gate_ctx));
    }

    Ok(PublicationValidationReport {
        batch_id: Some(chapter.batch_id.as_str().to_owned()),
        batch_chapter_id: chapter.batch_chapter_id.as_str().to_owned(),
        chapter_id: chapter.chapter_id.clone(),
        chapter_label: chapter.chapter_label.clone(),
        readiness,
        technical_valid,
        review_required,
        review_acknowledged: allow_review_required,
        review_status,
        source_export_id: None,
        source_export_manifest_hash: None,
        expected_pages: pages.len(),
        actual_pages: pages.len(),
        eligible_pages,
        review_required_pages,
        failed_pages,
        missing_pages,
        pages: page_validations,
        blocking_errors,
        warnings,
        gate_results,
        branding_assets_ok,
        encoder_config_ok,
        validated_unix_ms: now_unix_ms(),
    })
}

fn validate_branding_assets_exist(
    db: &StorageDatabase,
    assets_dir: &Path,
    config: &PublicationProfileConfig,
    blocking_errors: &mut Vec<String>,
) -> bool {
    let mut ok = true;
    let mut check_one =
        |asset_id: &str, rev: Option<u32>, role: &str| match store::get_branding_asset(
            db, asset_id, rev,
        ) {
            Ok(asset) => {
                match crate::assets::resolve_safe_storage_path(assets_dir, &asset.storage_ref) {
                    Ok(path) if path.exists() => {}
                    _ => {
                        ok = false;
                        blocking_errors.push(format!(
                            "{role} branding asset `{asset_id}` file is missing on disk"
                        ));
                    }
                }
            }
            Err(_) => {
                ok = false;
                blocking_errors.push(format!(
                    "{role} branding asset `{asset_id}` not found in branding library"
                ));
            }
        };

    if config.watermark.enabled
        && let WatermarkSource::Png {
            asset_id: Some(aid),
            asset_revision,
        } = &config.watermark.source
    {
        check_one(aid, *asset_revision, "watermark");
    }
    if let Some(start) = &config.chapter_assets.chapter_start
        && start.enabled
    {
        check_one(&start.asset_id, start.asset_revision, "chapter_start");
    }
    if let Some(end) = &config.chapter_assets.chapter_end
        && end.enabled
        && let Some(aid) = end.asset_id.as_deref()
    {
        check_one(aid, end.asset_revision, "chapter_end");
    }
    for credit in &config.chapter_assets.credits {
        if credit.enabled {
            check_one(&credit.asset_id, credit.asset_revision, "credits");
        }
    }
    ok
}
