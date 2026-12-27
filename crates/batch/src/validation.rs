//! Chapter completeness validation, batch review aggregation, and editor page navigation.

use std::collections::HashSet;
use std::path::Path;

use ruhmanga_image::{ImageLimits, inspect_image_file};
use ruhmanga_storage::{StorageDatabase, now_unix_ms};
use serde::{Deserialize, Serialize};

use crate::error::BatchResult;
use crate::queue::{
    get_batch_chapter, list_batch_chapters, list_batch_pages, list_chapter_pages,
    update_chapter_readiness,
};
use crate::state::{ChapterReadiness, PageExportEligibility, QueueStatus};
use crate::types::{
    BatchChapterId, BatchId, BatchReviewItem, ChapterValidationReport, PageTaskId, PageTaskRecord,
    PageValidationRecord,
};
use crate::util::sha256_file_capped;

/// Page-level navigation context for opening and stepping through a chapter inside Task 013 Editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterEditorNavigation {
    pub batch_id: BatchId,
    pub batch_chapter_id: BatchChapterId,
    pub chapter_label: String,
    pub current_task_id: PageTaskId,
    pub current_page_order: i64,
    pub total_pages: usize,
    pub previous_task_id: Option<PageTaskId>,
    pub next_task_id: Option<PageTaskId>,
    pub previous_review_task_id: Option<PageTaskId>,
    pub next_review_task_id: Option<PageTaskId>,
    pub pages: Vec<ChapterNavigationEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterNavigationEntry {
    pub task_id: PageTaskId,
    pub page_id: Option<String>,
    pub page_order: i64,
    pub file_name: String,
    pub status: QueueStatus,
    pub review_required: bool,
    pub pipeline_job_id: Option<String>,
    pub editor_document_id: Option<String>,
}

/// Validates every page of a chapter against source fingerprints, output checksums, dimensions,
/// and editor revision freshness before export.
pub fn validate_chapter_completeness(
    db: &StorageDatabase,
    batch_chapter_id: &str,
    jobs_dir: Option<&Path>,
) -> BatchResult<ChapterValidationReport> {
    let chapter = get_batch_chapter(db, batch_chapter_id)?;
    let pages = list_chapter_pages(db, batch_chapter_id)?;
    let image_limits = ImageLimits::default();

    let mut page_reports = Vec::with_capacity(pages.len());
    let mut issues = Vec::new();
    let mut seen_orders = HashSet::new();
    let mut eligible_pages = 0usize;
    let mut review_required_pages = 0usize;
    let mut failed_pages = 0usize;
    let mut missing_pages = 0usize;

    if pages.is_empty() {
        issues.push("Bölümde hiç sayfa kaydı yok.".to_owned());
    }

    for page in &pages {
        let mut page_reasons = Vec::new();
        if !seen_orders.insert(page.page_order) {
            let msg = format!("Çift sayfa sırası tespit edildi: #{}", page.page_order);
            page_reasons.push(msg.clone());
            issues.push(msg);
        }

        // Verify staged immutable source still exists and matches SHA-256.
        let src_path = Path::new(&page.source_staged_path);
        let source_ok = match sha256_file_capped(src_path, None) {
            Ok((sha, _)) if sha == page.source_sha256 => true,
            Ok(_) => {
                page_reasons.push("Kaynak görsel SHA-256 parmak izi uyuşmuyor.".to_owned());
                false
            }
            Err(_) => {
                page_reasons.push("Kaynak görsel dosyası eksik.".to_owned());
                false
            }
        };

        // Check if Task 013 editor saved a newer revision on disk that hasn't been composed yet.
        let mut effective_output_path = page.output_path.clone();
        let mut effective_output_sha = page.output_sha256.clone();
        let mut editor_stale = false;
        if let (Some(jdir), Some(job_id)) = (jobs_dir, page.pipeline_job_id.as_deref()) {
            let editor_dir = jdir.join(job_id).join("editor");
            let doc_json = editor_dir.join("document.json");
            if doc_json.is_file()
                && let Ok(raw) = std::fs::read_to_string(&doc_json)
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            {
                let disk_rev = val.get("revision").and_then(serde_json::Value::as_i64);
                let dirty = val
                    .get("dirty")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if dirty {
                    editor_stale = true;
                    page_reasons.push(
                        "Editörde kaydedilmemiş değişiklikler var; dışa aktarmadan önce kaydedin."
                            .to_owned(),
                    );
                }
                if let (Some(d_rev), Some(recorded_rev)) = (disk_rev, page.editor_revision)
                    && d_rev > recorded_rev
                {
                    editor_stale = true;
                    page_reasons.push(format!(
                        "Editör revizyonu güncel değil (disk rev {d_rev}, kayıtlı rev {recorded_rev})."
                    ));
                }
                let editor_rendered = editor_dir.join("composed_latest.png");
                if editor_rendered.is_file() {
                    effective_output_path = Some(editor_rendered.display().to_string());
                    if let Ok((sha, _)) = sha256_file_capped(&editor_rendered, None) {
                        effective_output_sha = Some(sha);
                    }
                }
            }
        }

        let mut out_width = None;
        let mut out_height = None;
        let eligibility = if !source_ok {
            failed_pages += 1;
            PageExportEligibility::Invalid
        } else if matches!(
            page.status,
            QueueStatus::Failed | QueueStatus::Blocked | QueueStatus::Cancelled
        ) {
            failed_pages += 1;
            if let Some(ref err) = page.last_error {
                page_reasons.push(err.clone());
            }
            PageExportEligibility::Failed
        } else if !page.status.is_success() {
            missing_pages += 1;
            page_reasons.push(format!(
                "Sayfa henüz tamamlanmadı (durum: {}).",
                page.status.as_str()
            ));
            PageExportEligibility::MissingOutput
        } else if editor_stale {
            PageExportEligibility::Stale
        } else {
            match effective_output_path.as_deref() {
                None => {
                    missing_pages += 1;
                    page_reasons.push("Final çıktı dosya yolu kayıtlı değil.".to_owned());
                    PageExportEligibility::MissingOutput
                }
                Some(out_p) => {
                    let path = Path::new(out_p);
                    if !path.is_file() {
                        missing_pages += 1;
                        page_reasons.push("Final çıktı dosyası diskte bulunamadı.".to_owned());
                        PageExportEligibility::MissingOutput
                    } else {
                        match (
                            sha256_file_capped(path, None),
                            inspect_image_file(path, &image_limits),
                        ) {
                            (Ok((actual_sha, _)), Ok(meta)) => {
                                out_width = Some(meta.width);
                                out_height = Some(meta.height);
                                let dims_ok = meta.width == page.image_width
                                    && meta.height == page.image_height;
                                let sha_ok = effective_output_sha
                                    .as_deref()
                                    .is_none_or(|exp| exp == actual_sha);
                                if !dims_ok {
                                    failed_pages += 1;
                                    page_reasons.push(format!(
                                        "Çıktı boyutu ({}x{}) kaynakla ({}x{}) eşleşmiyor.",
                                        meta.width,
                                        meta.height,
                                        page.image_width,
                                        page.image_height
                                    ));
                                    PageExportEligibility::Invalid
                                } else if !sha_ok {
                                    failed_pages += 1;
                                    page_reasons.push(
                                        "Çıktı görsel SHA-256 doğrulaması başarısız.".to_owned(),
                                    );
                                    PageExportEligibility::Invalid
                                } else if page.review_required {
                                    eligible_pages += 1;
                                    review_required_pages += 1;
                                    page_reasons.extend(page.review_reasons.iter().cloned());
                                    PageExportEligibility::EligibleWithReview
                                } else {
                                    eligible_pages += 1;
                                    PageExportEligibility::Eligible
                                }
                            }
                            _ => {
                                failed_pages += 1;
                                page_reasons
                                    .push("Çıktı görseli bozuk veya okunamıyor.".to_owned());
                                PageExportEligibility::Invalid
                            }
                        }
                    }
                }
            }
        };

        page_reports.push(PageValidationRecord {
            task_id: page.task_id.clone(),
            page_id: page.page_id.clone(),
            page_order: page.page_order,
            status: page.status,
            eligibility,
            reasons: page_reasons,
            pipeline_job_id: page.pipeline_job_id.clone(),
            output_path: effective_output_path,
            output_sha256: effective_output_sha,
            output_width: out_width,
            output_height: out_height,
            editor_document_id: page.editor_document_id.clone(),
            editor_revision: page.editor_revision,
            review_required: page.review_required,
        });
    }

    let expected_pages = chapter.page_count.max(pages.len());
    let actual_pages = pages.len();
    let any_invalid = page_reports
        .iter()
        .any(|p| p.eligibility == PageExportEligibility::Invalid);
    let any_stale = page_reports
        .iter()
        .any(|p| p.eligibility == PageExportEligibility::Stale);

    let readiness = if expected_pages == 0 || actual_pages < expected_pages {
        issues.push(format!(
            "Beklenen sayfa sayısı ({expected_pages}) ile mevcut sayfa sayısı ({actual_pages}) eşleşmiyor."
        ));
        ChapterReadiness::Incomplete
    } else if any_invalid {
        ChapterReadiness::Blocked
    } else if failed_pages > 0 || missing_pages > 0 || any_stale {
        ChapterReadiness::Incomplete
    } else if review_required_pages > 0 {
        ChapterReadiness::ReviewRequired
    } else {
        ChapterReadiness::Ready
    };

    let _ = update_chapter_readiness(db, batch_chapter_id, readiness, None);

    Ok(ChapterValidationReport {
        batch_id: chapter.batch_id,
        batch_chapter_id: chapter.batch_chapter_id,
        chapter_id: chapter.chapter_id,
        chapter_label: chapter.chapter_label,
        readiness,
        expected_pages,
        actual_pages,
        eligible_pages,
        review_required_pages,
        failed_pages,
        missing_pages,
        pages: page_reports,
        issues,
        validated_unix_ms: now_unix_ms(),
    })
}

/// Aggregates all failed, blocked, or review-required pages across a batch for the Review Panel.
pub fn collect_batch_review_items(
    db: &StorageDatabase,
    batch_id: &str,
) -> BatchResult<Vec<BatchReviewItem>> {
    let chapters = list_batch_chapters(db, batch_id)?;
    let pages = list_batch_pages(db, batch_id)?;
    let chapter_labels: std::collections::HashMap<String, String> = chapters
        .into_iter()
        .map(|c| (c.batch_chapter_id.as_str().to_owned(), c.chapter_label))
        .collect();

    let mut out = Vec::new();
    for p in pages {
        let technical_valid = p.status.is_success() && p.output_path.is_some();
        if !p.review_required && technical_valid {
            continue;
        }
        if matches!(
            p.status,
            QueueStatus::Queued | QueueStatus::Running | QueueStatus::Paused
        ) {
            continue;
        }
        let chapter_label = chapter_labels
            .get(p.batch_chapter_id.as_str())
            .cloned()
            .unwrap_or_else(|| p.batch_chapter_id.as_str().to_owned());

        let (error_category, reason, suggested_action) = if !technical_valid {
            let cat = p
                .last_error_code
                .clone()
                .unwrap_or_else(|| format!("page_{}", p.status.as_str()));
            let rsn = p
                .last_error
                .clone()
                .unwrap_or_else(|| format!("Sayfa durumu: {}", p.status.as_str()));
            (
                cat,
                rsn,
                "Sayfayı yeniden deneyin veya görsel editörde inceleyin.".to_owned(),
            )
        } else {
            let rsn = if p.review_reasons.is_empty() {
                "İnceleme gerektiren bölge tespit edildi.".to_owned()
            } else {
                p.review_reasons.join("; ")
            };
            (
                "review_required".to_owned(),
                rsn,
                "Görsel editörde ilgili sayfayı açıp çeviri/dizgiyi kontrol edin.".to_owned(),
            )
        };

        out.push(BatchReviewItem {
            batch_id: p.batch_id.clone(),
            batch_chapter_id: p.batch_chapter_id.clone(),
            chapter_id: p.chapter_id.clone(),
            chapter_label,
            task_id: p.task_id.clone(),
            page_id: p.page_id.clone(),
            page_order: p.page_order,
            pipeline_job_id: p.pipeline_job_id.clone(),
            region_id: None,
            error_category,
            reason,
            relevant_artifact: p.output_path.clone().or(Some(p.source_staged_path.clone())),
            suggested_action,
            human_acknowledged: p.review_acknowledged,
            technical_valid,
        });
    }
    Ok(out)
}

/// Computes Previous/Next and Previous-Review/Next-Review editor navigation for a chapter page.
pub fn build_chapter_editor_navigation(
    db: &StorageDatabase,
    task: &PageTaskRecord,
) -> BatchResult<ChapterEditorNavigation> {
    let chapter = get_batch_chapter(db, task.batch_chapter_id.as_str())?;
    let pages = list_chapter_pages(db, task.batch_chapter_id.as_str())?;
    let pos = pages
        .iter()
        .position(|p| p.task_id == task.task_id)
        .unwrap_or(0);

    let previous_task_id = pos
        .checked_sub(1)
        .and_then(|i| pages.get(i))
        .map(|p| p.task_id.clone());
    let next_task_id = pages.get(pos + 1).map(|p| p.task_id.clone());
    let previous_review_task_id = pages[..pos]
        .iter()
        .rev()
        .find(|p| {
            p.review_required || matches!(p.status, QueueStatus::Failed | QueueStatus::Blocked)
        })
        .map(|p| p.task_id.clone());
    let next_review_task_id = pages
        .get(pos + 1..)
        .and_then(|slice| {
            slice.iter().find(|p| {
                p.review_required || matches!(p.status, QueueStatus::Failed | QueueStatus::Blocked)
            })
        })
        .map(|p| p.task_id.clone());

    let nav_entries = pages
        .iter()
        .map(|p| ChapterNavigationEntry {
            task_id: p.task_id.clone(),
            page_id: p.page_id.clone(),
            page_order: p.page_order,
            file_name: p.source_file_name.clone(),
            status: p.status,
            review_required: p.review_required,
            pipeline_job_id: p.pipeline_job_id.clone(),
            editor_document_id: p.editor_document_id.clone(),
        })
        .collect();

    Ok(ChapterEditorNavigation {
        batch_id: chapter.batch_id,
        batch_chapter_id: chapter.batch_chapter_id,
        chapter_label: chapter.chapter_label,
        current_task_id: task.task_id.clone(),
        current_page_order: task.page_order,
        total_pages: pages.len(),
        previous_task_id,
        next_task_id,
        previous_review_task_id,
        next_review_task_id,
        pages: nav_entries,
    })
}
