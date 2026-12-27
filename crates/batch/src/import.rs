//! Multi-image, folder, ZIP, and CBZ import workflow: scanning, bounded content validation,
//! duplicate detection, editable canonical import plans, and idempotent staging-to-batch commit.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ruhmanga_image::{ImageFormat, ImageLimits, inspect_image_file};
use ruhmanga_memory::{CreateChapterInput, MemoryService};
use ruhmanga_storage::rusqlite::OptionalExtension;
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};

use crate::archive::{extract_archive_images, lowercase_extension};
use crate::config::{
    BatchWorkspacePaths, DuplicateResolution, IMPORT_PLAN_SCHEMA_VERSION, ImportScanRequest,
    PageOrderPolicy, available_disk_space_bytes,
};
use crate::discovery::{DiscoveredUnitSource, discover_sources};
use crate::error::{BatchError, BatchResult};
use crate::ordering::{assign_chronological_orders, chapter_label_cmp, natural_cmp};
use crate::queue::{
    NewBatchChapter, NewBatchEvent, NewBatchPage, NewBatchSpec, append_event, insert_new_batch,
    load_import_manifest, mark_import_manifest_committed, mark_import_manifest_status,
    save_import_manifest,
};
use crate::state::{BatchStatus, GroupingSource, ImportStatus, QueuePriority};
use crate::types::{
    BatchChapterId, BatchId, CommitImportRequest, CommitImportResult, DuplicateCandidate,
    ImportCandidateStatus, ImportChapterCandidate, ImportIssue, ImportIssueKind,
    ImportIssueSeverity, ImportPageCandidate, ImportPlan, ImportPlanEdit, ImportPlanId,
    ImportValidationReport, PageTaskId, SourceFingerprintEntry, UnsupportedImportFile,
    generate_entity_id,
};
use crate::util::{copy_file_atomically, mtime_unix_ms, sha256_file_capped};

const ESTIMATED_INTERMEDIATE_MULTIPLIER: u64 = 3;

/// Scans selected files, folders, and ZIP/CBZ archives and persists an editable canonical `ImportPlan`.
pub fn scan_and_create_import_plan(
    db: &StorageDatabase,
    paths: &BatchWorkspacePaths,
    request: &ImportScanRequest,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<ImportPlan> {
    request.discovery_limits.validate()?;
    request.archive_limits.validate()?;
    paths.ensure_dirs()?;

    let plan_id = ImportPlanId::generate();
    let staging_root = request
        .staging_root
        .clone()
        .unwrap_or_else(|| paths.staging_dir.join(plan_id.as_str()));

    let _ = append_event(
        db,
        &NewBatchEvent {
            batch_id: None,
            chapter_id: None,
            page_id: None,
            pipeline_job_id: None,
            attempt_id: None,
            event_kind: "import_started",
            message: format!(
                "Import scan started for {} input path(s).",
                request.input_paths.len()
            ),
            payload_json: serde_json::json!({ "plan_id": plan_id.as_str() }).to_string(),
        },
    );

    let discovery = discover_sources(
        &request.input_paths,
        request.recursive,
        &request.discovery_limits,
        cancelled,
    )?;

    let mut issues = discovery.issues;
    let unsupported_files: Vec<UnsupportedImportFile> = discovery
        .unsupported_files
        .into_iter()
        .map(|(source, file_name, reason)| UnsupportedImportFile {
            source,
            file_name,
            reason,
        })
        .collect();
    let mut source_fingerprints: Vec<SourceFingerprintEntry> = Vec::new();
    let mut chapters: Vec<ImportChapterCandidate> = Vec::new();
    let mut estimated_extraction_bytes: u64 = 0;
    let mut any_staging_used = false;
    let image_limits = ImageLimits::default();

    for (u_idx, unit) in discovery.units.into_iter().enumerate() {
        if cancelled() {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(BatchError::Cancelled);
        }
        let chapter_key = format!("ch-key-{:04}", u_idx + 1);
        let mut pages: Vec<ImportPageCandidate> = Vec::new();

        match unit.source {
            DiscoveredUnitSource::Folder { mut images } => {
                if request.page_order != PageOrderPolicy::ArchiveOrder {
                    images.sort_by(|a, b| {
                        let na = a.file_name().and_then(|s| s.to_str()).unwrap_or("");
                        let nb = b.file_name().and_then(|s| s.to_str()).unwrap_or("");
                        natural_cmp(na, nb)
                    });
                }
                for img_path in images {
                    if cancelled() {
                        let _ = fs::remove_dir_all(&staging_root);
                        return Err(BatchError::Cancelled);
                    }
                    let display_name = img_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "page.png".to_owned());
                    let cand = validate_image_candidate(
                        &img_path,
                        "image",
                        &img_path.display().to_string(),
                        None,
                        &display_name,
                        &image_limits,
                        &chapter_key,
                        &mut issues,
                    );
                    if cand.status == ImportCandidateStatus::Ready {
                        source_fingerprints.push(SourceFingerprintEntry {
                            path: img_path.display().to_string(),
                            file_name: display_name,
                            size_bytes: cand.file_size_bytes,
                            sha256: cand.sha256.clone(),
                        });
                        estimated_extraction_bytes =
                            estimated_extraction_bytes.saturating_add(cand.file_size_bytes);
                    }
                    pages.push(cand);
                }
            }
            DiscoveredUnitSource::Archive { archive_path, .. } => {
                any_staging_used = true;
                let unit_staging = staging_root.join(&chapter_key);
                match extract_archive_images(
                    &archive_path,
                    &unit_staging,
                    &request.archive_limits,
                    cancelled,
                ) {
                    Ok(extracted) => {
                        source_fingerprints.push(SourceFingerprintEntry {
                            path: archive_path.display().to_string(),
                            file_name: extracted.inspection.file_name.clone(),
                            size_bytes: extracted.inspection.file_size_bytes,
                            sha256: extracted.inspection.sha256.clone(),
                        });
                        if extracted.inspection.nested_archives_ignored > 0 {
                            issues.push(ImportIssue {
                                kind: ImportIssueKind::NestedArchiveIgnored,
                                severity: ImportIssueSeverity::Info,
                                message: format!(
                                    "{} nested archive(s) inside `{}` were skipped by policy.",
                                    extracted.inspection.nested_archives_ignored,
                                    extracted.inspection.file_name
                                ),
                                source: Some(archive_path.display().to_string()),
                                page_candidate_id: None,
                                chapter_key: Some(chapter_key.clone()),
                            });
                        }
                        let mut entries = extracted.entries;
                        if request.page_order != PageOrderPolicy::ArchiveOrder {
                            entries.sort_by(|a, b| natural_cmp(&a.original_name, &b.original_name));
                        }
                        for entry in entries {
                            let staged = PathBuf::from(&entry.extracted_path);
                            let mut cand = validate_image_candidate(
                                &staged,
                                "archive",
                                &archive_path.display().to_string(),
                                Some(entry.original_name.clone()),
                                &entry.display_name,
                                &image_limits,
                                &chapter_key,
                                &mut issues,
                            );
                            cand.sha256 = entry.sha256;
                            cand.file_size_bytes = entry.extracted_bytes;
                            estimated_extraction_bytes =
                                estimated_extraction_bytes.saturating_add(entry.extracted_bytes);
                            pages.push(cand);
                        }
                    }
                    Err(err) => {
                        let _ = fs::remove_dir_all(&staging_root);
                        return Err(err);
                    }
                }
            }
        }

        for (i, p) in pages.iter_mut().enumerate() {
            p.proposed_order = i + 1;
        }
        chapters.push(ImportChapterCandidate {
            chapter_key,
            chapter_label: unit.label,
            proposed_order: u_idx + 1,
            chronological_order: ((u_idx as i64) + 1) * 100,
            grouping_source: unit.grouping_source,
            grouping_ambiguous: unit.grouping_ambiguous,
            existing_chapter_id: None,
            pages,
        });
    }

    // Order chapters deterministically by chronology and assign explicit integer orders.
    chapters.sort_by(|a, b| chapter_label_cmp(&a.chapter_label, &b.chapter_label));
    let labels: Vec<String> = chapters.iter().map(|c| c.chapter_label.clone()).collect();
    let chrono_orders = assign_chronological_orders(&labels);
    for (idx, ch) in chapters.iter_mut().enumerate() {
        ch.proposed_order = idx + 1;
        ch.chronological_order = chrono_orders
            .get(idx)
            .copied()
            .unwrap_or(((idx as i64) + 1) * 100);
    }

    // Detect duplicates across plan candidates AND persisted pages (warning only; never auto-delete).
    let duplicate_candidates =
        detect_duplicates(db, request.series_id.as_deref(), &mut chapters, &mut issues)?;

    let estimated_required_bytes = estimated_extraction_bytes
        .saturating_mul(ESTIMATED_INTERMEDIATE_MULTIPLIER)
        .saturating_add(request.archive_limits.min_free_disk_reserve_bytes);
    let available_disk_bytes = available_disk_space_bytes(&paths.batch_root);
    let disk_sufficient = available_disk_bytes.map(|avail| avail >= estimated_required_bytes);

    let now = now_unix_ms();
    let display_name = chapters
        .first()
        .map(|c| {
            if chapters.len() == 1 {
                c.chapter_label.clone()
            } else {
                format!("{} (+{} bölüm)", c.chapter_label, chapters.len() - 1)
            }
        })
        .unwrap_or_else(|| "Toplu İçe Aktarım".to_owned());

    let mut plan = ImportPlan {
        schema_version: IMPORT_PLAN_SCHEMA_VERSION,
        plan_id,
        revision: 1,
        status: ImportStatus::Draft,
        display_name,
        source_kind: discovery.source_kind,
        source_root: discovery.source_root,
        series_id: request.series_id.clone(),
        created_unix_ms: now,
        updated_unix_ms: now,
        fingerprint: String::new(),
        order_policy: request.page_order,
        chapters,
        unsupported_files,
        issues,
        duplicate_candidates,
        source_fingerprints,
        archive_limits: request.archive_limits.clone(),
        estimated_extraction_bytes,
        estimated_required_bytes,
        available_disk_bytes,
        disk_reserve_bytes: request.archive_limits.min_free_disk_reserve_bytes,
        disk_sufficient,
        staging_dir: if any_staging_used {
            Some(staging_root.display().to_string())
        } else {
            None
        },
        total_chapters: 0,
        total_candidates: 0,
        ready_candidates: 0,
        invalid_candidates: 0,
        unsupported_count: 0,
        duplicate_count: 0,
        ambiguous_chapter_count: 0,
    };
    plan.recompute_summary();
    plan.fingerprint = plan.compute_fingerprint();
    save_import_manifest(db, &plan)?;

    let _ = append_event(
        db,
        &NewBatchEvent {
            batch_id: None,
            chapter_id: None,
            page_id: None,
            pipeline_job_id: None,
            attempt_id: None,
            event_kind: "import_completed",
            message: format!(
                "Import preview ready: {} chapter(s), {} ready page(s).",
                plan.total_chapters, plan.ready_candidates
            ),
            payload_json: serde_json::json!({
                "plan_id": plan.plan_id.as_str(),
                "chapters": plan.total_chapters,
                "pages": plan.ready_candidates,
            })
            .to_string(),
        },
    );

    Ok(plan)
}

#[allow(clippy::too_many_arguments)]
fn validate_image_candidate(
    file_path: &Path,
    source_kind: &str,
    source_origin: &str,
    archive_entry_name: Option<String>,
    display_file_name: &str,
    limits: &ImageLimits,
    chapter_key: &str,
    issues: &mut Vec<ImportIssue>,
) -> ImportPageCandidate {
    let page_candidate_id = generate_entity_id("pgc");
    let source_identity = match &archive_entry_name {
        Some(entry) => format!("{source_origin}!{entry}"),
        None => source_origin.to_owned(),
    };
    let ext = lowercase_extension(display_file_name).unwrap_or_default();
    let modified = mtime_unix_ms(file_path);

    let (sha256, size_bytes) =
        match sha256_file_capped(file_path, Some(limits.max_input_file_bytes)) {
            Ok(pair) => pair,
            Err(err) => {
                issues.push(ImportIssue {
                    kind: ImportIssueKind::InvalidImage,
                    severity: ImportIssueSeverity::Error,
                    message: format!("Image `{display_file_name}` unreadable/oversized: {err}"),
                    source: Some(source_identity.clone()),
                    page_candidate_id: Some(page_candidate_id.clone()),
                    chapter_key: Some(chapter_key.to_owned()),
                });
                return ImportPageCandidate {
                    page_candidate_id,
                    source_identity,
                    display_file_name: display_file_name.to_owned(),
                    source_kind: source_kind.to_owned(),
                    source_origin: source_origin.to_owned(),
                    archive_entry_name,
                    source_path: file_path.display().to_string(),
                    file_size_bytes: 0,
                    width: 0,
                    height: 0,
                    actual_format: "unknown".to_owned(),
                    sha256: String::new(),
                    status: ImportCandidateStatus::Invalid,
                    included: false,
                    proposed_order: 0,
                    duplicate_action: DuplicateResolution::KeepBoth,
                    duplicate_of_page_id: None,
                    duplicate_of_chapter_id: None,
                    duplicate_of_series_id: None,
                    duplicate_of_candidate_id: None,
                    source_modified_unix_ms: modified,
                };
            }
        };

    match inspect_image_file(file_path, limits) {
        Ok(meta) => {
            let actual_format = match meta.format {
                ImageFormat::Png => "png",
                ImageFormat::Jpeg => "jpeg",
                ImageFormat::Webp => "webp",
            };
            let ext_matches = match actual_format {
                "png" => ext == "png",
                "jpeg" => ext == "jpg" || ext == "jpeg",
                "webp" => ext == "webp",
                _ => false,
            };
            if !ext.is_empty() && !ext_matches {
                issues.push(ImportIssue {
                    kind: ImportIssueKind::ExtensionMismatch,
                    severity: ImportIssueSeverity::Warning,
                    message: format!(
                        "`{display_file_name}` has extension `.{ext}` but actual content is `{actual_format}`."
                    ),
                    source: Some(source_identity.clone()),
                    page_candidate_id: Some(page_candidate_id.clone()),
                    chapter_key: Some(chapter_key.to_owned()),
                });
            }
            ImportPageCandidate {
                page_candidate_id,
                source_identity,
                display_file_name: display_file_name.to_owned(),
                source_kind: source_kind.to_owned(),
                source_origin: source_origin.to_owned(),
                archive_entry_name,
                source_path: file_path.display().to_string(),
                file_size_bytes: size_bytes,
                width: meta.width,
                height: meta.height,
                actual_format: actual_format.to_owned(),
                sha256,
                status: ImportCandidateStatus::Ready,
                included: true,
                proposed_order: 0,
                duplicate_action: DuplicateResolution::KeepBoth,
                duplicate_of_page_id: None,
                duplicate_of_chapter_id: None,
                duplicate_of_series_id: None,
                duplicate_of_candidate_id: None,
                source_modified_unix_ms: modified,
            }
        }
        Err(err) => {
            issues.push(ImportIssue {
                kind: ImportIssueKind::InvalidImage,
                severity: ImportIssueSeverity::Error,
                message: format!("Corrupted or unsupported image `{display_file_name}`: {err}"),
                source: Some(source_identity.clone()),
                page_candidate_id: Some(page_candidate_id.clone()),
                chapter_key: Some(chapter_key.to_owned()),
            });
            ImportPageCandidate {
                page_candidate_id,
                source_identity,
                display_file_name: display_file_name.to_owned(),
                source_kind: source_kind.to_owned(),
                source_origin: source_origin.to_owned(),
                archive_entry_name,
                source_path: file_path.display().to_string(),
                file_size_bytes: size_bytes,
                width: 0,
                height: 0,
                actual_format: "invalid".to_owned(),
                sha256,
                status: ImportCandidateStatus::Invalid,
                included: false,
                proposed_order: 0,
                duplicate_action: DuplicateResolution::KeepBoth,
                duplicate_of_page_id: None,
                duplicate_of_chapter_id: None,
                duplicate_of_series_id: None,
                duplicate_of_candidate_id: None,
                source_modified_unix_ms: modified,
            }
        }
    }
}

fn detect_duplicates(
    db: &StorageDatabase,
    series_id: Option<&str>,
    chapters: &mut [ImportChapterCandidate],
    issues: &mut Vec<ImportIssue>,
) -> BatchResult<Vec<DuplicateCandidate>> {
    let mut seen_sha: HashMap<String, String> = HashMap::new();
    let mut duplicates: Vec<DuplicateCandidate> = Vec::new();

    for ch in chapters.iter_mut() {
        for p in &mut ch.pages {
            if p.status != ImportCandidateStatus::Ready || p.sha256.is_empty() {
                continue;
            }
            if let Some(first_cand_id) = seen_sha.get(&p.sha256).cloned() {
                p.duplicate_of_candidate_id = Some(first_cand_id.clone());
                let detail = format!(
                    "`{}` has identical SHA-256 content to earlier candidate `{first_cand_id}`.",
                    p.display_file_name
                );
                duplicates.push(DuplicateCandidate {
                    page_candidate_id: p.page_candidate_id.clone(),
                    chapter_key: ch.chapter_key.clone(),
                    sha256: p.sha256.clone(),
                    existing_page_id: None,
                    existing_chapter_id: None,
                    existing_series_id: None,
                    duplicate_candidate_id: Some(first_cand_id),
                    detail: detail.clone(),
                });
                issues.push(ImportIssue {
                    kind: ImportIssueKind::DuplicateContent,
                    severity: ImportIssueSeverity::Warning,
                    message: detail,
                    source: Some(p.source_identity.clone()),
                    page_candidate_id: Some(p.page_candidate_id.clone()),
                    chapter_key: Some(ch.chapter_key.clone()),
                });
            } else {
                seen_sha.insert(p.sha256.clone(), p.page_candidate_id.clone());
            }

            // Check persisted pages in SQLite (matched by SHA-256, never by filename alone!).
            let existing: Option<(String, String, String)> = db
                .with_conn(|conn| {
                    conn.query_row(
                        "SELECT page_id, chapter_id, series_id FROM pages
                         WHERE source_fingerprint = ?1
                         ORDER BY CASE WHEN series_id = ?2 THEN 0 ELSE 1 END, updated_unix_ms DESC
                         LIMIT 1",
                        ruhmanga_storage::rusqlite::params![p.sha256, series_id.unwrap_or("")],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(StorageError::from_rusqlite)
                })
                .map_err(BatchError::from)?;

            if let Some((pid, cid, sid)) = existing {
                p.duplicate_of_page_id = Some(pid.clone());
                p.duplicate_of_chapter_id = Some(cid.clone());
                p.duplicate_of_series_id = Some(sid.clone());
                let detail = format!(
                    "`{}` matches already imported page `{pid}` (series `{sid}`).",
                    p.display_file_name
                );
                duplicates.push(DuplicateCandidate {
                    page_candidate_id: p.page_candidate_id.clone(),
                    chapter_key: ch.chapter_key.clone(),
                    sha256: p.sha256.clone(),
                    existing_page_id: Some(pid),
                    existing_chapter_id: Some(cid),
                    existing_series_id: Some(sid),
                    duplicate_candidate_id: None,
                    detail: detail.clone(),
                });
                issues.push(ImportIssue {
                    kind: ImportIssueKind::DuplicateExistingPage,
                    severity: ImportIssueSeverity::Warning,
                    message: detail,
                    source: Some(p.source_identity.clone()),
                    page_candidate_id: Some(p.page_candidate_id.clone()),
                    chapter_key: Some(ch.chapter_key.clone()),
                });
            }
        }
    }

    Ok(duplicates)
}

/// Applies one explicit user edit to a canonical `ImportPlan` and increments its revision.
pub fn apply_import_plan_edit(
    db: &StorageDatabase,
    plan_id: &ImportPlanId,
    expected_revision: u64,
    edit: ImportPlanEdit,
) -> BatchResult<ImportPlan> {
    let (mut plan, committed_batch) = load_import_manifest(db, plan_id)?;
    if committed_batch.is_some() || plan.status == ImportStatus::Committed {
        return Err(BatchError::invalid_input(
            "cannot edit an already committed import plan",
        ));
    }
    if plan.revision != expected_revision {
        return Err(BatchError::RevisionConflict {
            expected: expected_revision,
            actual: plan.revision,
        });
    }

    match edit {
        ImportPlanEdit::RemovePage { page_candidate_id } => {
            for ch in &mut plan.chapters {
                ch.pages
                    .retain(|p| p.page_candidate_id != page_candidate_id);
                for (i, p) in ch.pages.iter_mut().enumerate() {
                    p.proposed_order = i + 1;
                }
            }
            plan.chapters.retain(|c| !c.pages.is_empty());
        }
        ImportPlanEdit::RemoveChapter { chapter_key } => {
            plan.chapters.retain(|c| c.chapter_key != chapter_key);
        }
        ImportPlanEdit::ReorderPages {
            chapter_key,
            page_candidate_ids,
        } => {
            let ch = plan
                .chapters
                .iter_mut()
                .find(|c| c.chapter_key == chapter_key)
                .ok_or_else(|| BatchError::not_found("import chapter", &chapter_key))?;
            let mut by_id: HashMap<String, ImportPageCandidate> = ch
                .pages
                .drain(..)
                .map(|p| (p.page_candidate_id.clone(), p))
                .collect();
            let mut next = Vec::new();
            for id in page_candidate_ids {
                if let Some(p) = by_id.remove(&id) {
                    next.push(p);
                }
            }
            let mut rest: Vec<ImportPageCandidate> = by_id.into_values().collect();
            rest.sort_by_key(|p| p.proposed_order);
            next.extend(rest);
            for (i, p) in next.iter_mut().enumerate() {
                p.proposed_order = i + 1;
            }
            ch.pages = next;
            plan.order_policy = PageOrderPolicy::Manual;
        }
        ImportPlanEdit::ReorderChapters { chapter_keys } => {
            let mut by_key: HashMap<String, ImportChapterCandidate> = plan
                .chapters
                .drain(..)
                .map(|c| (c.chapter_key.clone(), c))
                .collect();
            let mut next = Vec::new();
            for key in chapter_keys {
                if let Some(c) = by_key.remove(&key) {
                    next.push(c);
                }
            }
            let mut rest: Vec<ImportChapterCandidate> = by_key.into_values().collect();
            rest.sort_by_key(|c| c.proposed_order);
            next.extend(rest);
            for (i, c) in next.iter_mut().enumerate() {
                c.proposed_order = i + 1;
                c.chronological_order = ((i as i64) + 1) * 100;
            }
            plan.chapters = next;
        }
        ImportPlanEdit::RenameChapter { chapter_key, label } => {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                return Err(BatchError::invalid_input("chapter label cannot be empty"));
            }
            let ch = plan
                .chapters
                .iter_mut()
                .find(|c| c.chapter_key == chapter_key)
                .ok_or_else(|| BatchError::not_found("import chapter", &chapter_key))?;
            ch.chapter_label = trimmed.to_owned();
            ch.grouping_source = GroupingSource::Manual;
        }
        ImportPlanEdit::MergeChapters {
            chapter_keys,
            label,
        } => {
            if chapter_keys.len() < 2 {
                return Err(BatchError::invalid_input(
                    "at least 2 chapters required to merge",
                ));
            }
            let key_set: HashSet<String> = chapter_keys.iter().cloned().collect();
            let mut merged_pages = Vec::new();
            let mut first_key: Option<String> = None;
            let mut first_label: Option<String> = None;
            let mut remaining = Vec::new();
            for ch in plan.chapters.drain(..) {
                if key_set.contains(&ch.chapter_key) {
                    if first_key.is_none() {
                        first_key = Some(ch.chapter_key.clone());
                        first_label = Some(ch.chapter_label.clone());
                    }
                    merged_pages.extend(ch.pages);
                } else {
                    remaining.push(ch);
                }
            }
            let target_key = first_key
                .ok_or_else(|| BatchError::invalid_input("no matching chapters found to merge"))?;
            for (i, p) in merged_pages.iter_mut().enumerate() {
                p.proposed_order = i + 1;
            }
            remaining.push(ImportChapterCandidate {
                chapter_key: target_key,
                chapter_label: label
                    .filter(|s| !s.trim().is_empty())
                    .or(first_label)
                    .unwrap_or_else(|| "Birleştirilmiş Bölüm".to_owned()),
                proposed_order: remaining.len() + 1,
                chronological_order: ((remaining.len() as i64) + 1) * 100,
                grouping_source: GroupingSource::Manual,
                grouping_ambiguous: false,
                existing_chapter_id: None,
                pages: merged_pages,
            });
            plan.chapters = remaining;
        }
        ImportPlanEdit::SplitChapter {
            chapter_key,
            page_candidate_ids,
            new_label,
        } => {
            let move_set: HashSet<String> = page_candidate_ids.into_iter().collect();
            if move_set.is_empty() {
                return Err(BatchError::invalid_input(
                    "select pages to split into new chapter",
                ));
            }
            let ch = plan
                .chapters
                .iter_mut()
                .find(|c| c.chapter_key == chapter_key)
                .ok_or_else(|| BatchError::not_found("import chapter", &chapter_key))?;
            let (mut moved, mut kept): (Vec<_>, Vec<_>) = ch
                .pages
                .drain(..)
                .partition(|p| move_set.contains(&p.page_candidate_id));
            if moved.is_empty() || kept.is_empty() {
                ch.pages = kept.into_iter().chain(moved).collect();
                return Err(BatchError::invalid_input(
                    "split must leave at least one page in both chapters",
                ));
            }
            for (i, p) in kept.iter_mut().enumerate() {
                p.proposed_order = i + 1;
            }
            for (i, p) in moved.iter_mut().enumerate() {
                p.proposed_order = i + 1;
            }
            ch.pages = kept;
            let new_key = generate_entity_id("ch-key");
            plan.chapters.push(ImportChapterCandidate {
                chapter_key: new_key,
                chapter_label: new_label.trim().to_owned(),
                proposed_order: plan.chapters.len() + 1,
                chronological_order: ((plan.chapters.len() as i64) + 1) * 100,
                grouping_source: GroupingSource::Manual,
                grouping_ambiguous: false,
                existing_chapter_id: None,
                pages: moved,
            });
        }
        ImportPlanEdit::MovePage {
            page_candidate_id,
            target_chapter_key,
        } => {
            let mut extracted: Option<ImportPageCandidate> = None;
            for ch in &mut plan.chapters {
                if let Some(pos) = ch
                    .pages
                    .iter()
                    .position(|p| p.page_candidate_id == page_candidate_id)
                {
                    extracted = Some(ch.pages.remove(pos));
                    for (i, p) in ch.pages.iter_mut().enumerate() {
                        p.proposed_order = i + 1;
                    }
                    break;
                }
            }
            let page = extracted
                .ok_or_else(|| BatchError::not_found("import page", &page_candidate_id))?;
            let dst = plan
                .chapters
                .iter_mut()
                .find(|c| c.chapter_key == target_chapter_key)
                .ok_or_else(|| BatchError::not_found("import chapter", &target_chapter_key))?;
            dst.pages.push(page);
            for (i, p) in dst.pages.iter_mut().enumerate() {
                p.proposed_order = i + 1;
            }
        }
        ImportPlanEdit::SetPageIncluded {
            page_candidate_id,
            included,
        } => {
            for ch in &mut plan.chapters {
                if let Some(p) = ch
                    .pages
                    .iter_mut()
                    .find(|p| p.page_candidate_id == page_candidate_id)
                {
                    p.included = included;
                }
            }
        }
        ImportPlanEdit::SetDuplicateAction {
            page_candidate_id,
            action,
        } => {
            for ch in &mut plan.chapters {
                if let Some(p) = ch
                    .pages
                    .iter_mut()
                    .find(|p| p.page_candidate_id == page_candidate_id)
                {
                    p.duplicate_action = action;
                    if action == DuplicateResolution::SkipDuplicate {
                        p.included = false;
                    }
                }
            }
        }
        ImportPlanEdit::AssignExistingChapter {
            chapter_key,
            existing_chapter_id,
        } => {
            let ch = plan
                .chapters
                .iter_mut()
                .find(|c| c.chapter_key == chapter_key)
                .ok_or_else(|| BatchError::not_found("import chapter", &chapter_key))?;
            ch.existing_chapter_id = existing_chapter_id;
            if ch.existing_chapter_id.is_some() {
                ch.grouping_source = GroupingSource::ExistingChapter;
            }
        }
        ImportPlanEdit::SetSeries { series_id } => {
            plan.series_id = series_id;
        }
        ImportPlanEdit::SetAmbiguousAcknowledged {
            chapter_key,
            acknowledged,
        } => {
            if let Some(ch) = plan
                .chapters
                .iter_mut()
                .find(|c| c.chapter_key == chapter_key)
            {
                ch.grouping_ambiguous = !acknowledged;
            }
        }
    }

    for (i, ch) in plan.chapters.iter_mut().enumerate() {
        ch.proposed_order = i + 1;
    }
    plan.revision = plan.revision.saturating_add(1);
    plan.updated_unix_ms = now_unix_ms();
    plan.recompute_summary();
    plan.fingerprint = plan.compute_fingerprint();
    save_import_manifest(db, &plan)?;
    Ok(plan)
}

/// Validates an import plan before commit, including source fingerprint re-verification and disk space.
pub fn validate_import_plan(
    db: &StorageDatabase,
    paths: &BatchWorkspacePaths,
    plan_id: &ImportPlanId,
) -> BatchResult<ImportValidationReport> {
    let (mut plan, _) = load_import_manifest(db, plan_id)?;
    let mut blocking_errors = Vec::new();
    let mut warnings = Vec::new();

    if plan.ready_candidates == 0 {
        blocking_errors.push("İçe aktarılacak geçerli ve seçili sayfa bulunamadı.".to_owned());
    }
    if plan.ambiguous_chapter_count > 0 {
        warnings.push(format!(
            "{} bölüm grubu belirsiz (part_1/part_2 vb.); birleştirme veya onay önerilir.",
            plan.ambiguous_chapter_count
        ));
    }
    if plan.duplicate_count > 0 {
        warnings.push(format!(
            "{} kopya aday tespit edildi; otomatik silme yapılmaz.",
            plan.duplicate_count
        ));
    }

    // Re-verify source file fingerprints so modified input files are caught before commit!
    for fp in &plan.source_fingerprints {
        let p = Path::new(&fp.path);
        match sha256_file_capped(p, None) {
            Ok((sha, size)) => {
                if sha != fp.sha256 || size != fp.size_bytes {
                    blocking_errors.push(format!(
                        "Kaynak dosya önizlemeden sonra değişmiş: `{}`",
                        fp.file_name
                    ));
                }
            }
            Err(_) => {
                blocking_errors.push(format!(
                    "Kaynak dosya artık erişilebilir değil: `{}`",
                    fp.file_name
                ));
            }
        }
    }

    let available_disk_bytes = available_disk_space_bytes(&paths.batch_root);
    if let Some(avail) = available_disk_bytes
        && avail < plan.estimated_required_bytes
    {
        blocking_errors.push(format!(
            "Yetersiz disk alanı: tahmini gerekli {} bayt, kullanılabilir {} bayt.",
            plan.estimated_required_bytes, avail
        ));
    }

    let valid = blocking_errors.is_empty();
    if valid && plan.status == ImportStatus::Draft {
        plan.status = ImportStatus::Validated;
        plan.updated_unix_ms = now_unix_ms();
        let _ = save_import_manifest(db, &plan);
    }

    Ok(ImportValidationReport {
        plan_id: plan.plan_id,
        revision: plan.revision,
        valid,
        blocking_errors,
        warnings,
        chapter_count: plan.chapters.len(),
        selected_page_count: plan.ready_candidates,
        duplicate_count: plan.duplicate_count,
        invalid_count: plan.invalid_candidates,
        ambiguous_chapter_count: plan.ambiguous_chapter_count,
        estimated_required_bytes: plan.estimated_required_bytes,
        available_disk_bytes,
    })
}

/// Idempotently commits an import plan into immutable batch assets + SQLite chapters/pages + persistent batch queue.
pub fn commit_import_plan(
    db: &StorageDatabase,
    memory: &MemoryService,
    paths: &BatchWorkspacePaths,
    request: &CommitImportRequest,
) -> BatchResult<CommitImportResult> {
    request.config.validate()?;
    paths.ensure_dirs()?;

    let (mut plan, existing_batch_id) = load_import_manifest(db, &request.plan_id)?;

    // Idempotency guarantee: retrying an already committed import returns the existing batch without duplicates!
    if let Some(bid) = existing_batch_id
        && plan.status == ImportStatus::Committed
    {
        let existing_chapters = crate::queue::list_batch_chapters(db, &bid)?;
        let existing_pages = crate::queue::list_batch_pages(db, &bid)?;
        return Ok(CommitImportResult {
            import_id: plan.plan_id,
            batch_id: BatchId::from_trusted_db(bid),
            chapter_ids: existing_chapters
                .iter()
                .filter_map(|c| c.chapter_id.clone())
                .collect(),
            batch_chapter_ids: existing_chapters
                .iter()
                .map(|c| c.batch_chapter_id.as_str().to_owned())
                .collect(),
            created_chapter_count: existing_chapters.len(),
            created_page_count: existing_pages.len(),
            skipped_duplicate_count: 0,
            imported_bytes: existing_pages.iter().map(|p| p.source_size_bytes).sum(),
        });
    }

    if plan.revision != request.expected_revision {
        return Err(BatchError::RevisionConflict {
            expected: request.expected_revision,
            actual: plan.revision,
        });
    }

    // Re-verify source file fingerprints before publishing assets!
    for fp in &plan.source_fingerprints {
        let p = Path::new(&fp.path);
        let (sha, size) = sha256_file_capped(p, None).map_err(|_| BatchError::SourceChanged {
            detail: format!("source file `{}` is missing or unreadable", fp.file_name),
        })?;
        if sha != fp.sha256 || size != fp.size_bytes {
            return Err(BatchError::SourceChanged {
                detail: format!(
                    "source file `{}` changed after import preview",
                    fp.file_name
                ),
            });
        }
    }

    if let Some(avail) = available_disk_space_bytes(&paths.batch_root)
        && avail < plan.estimated_required_bytes
    {
        return Err(BatchError::InsufficientDiskSpace {
            path: paths.batch_root.clone(),
            required_bytes: plan.estimated_required_bytes,
            available_bytes: avail,
        });
    }

    let batch_id = BatchId::generate();
    let batch_asset_dir = paths.assets_dir.join(batch_id.as_str());
    fs::create_dir_all(&batch_asset_dir).map_err(|e| BatchError::io(&batch_asset_dir, &e))?;

    let mut new_chapters: Vec<NewBatchChapter> = Vec::new();
    let mut created_chapter_ids: Vec<String> = Vec::new();
    let mut skipped_duplicates = 0usize;
    let mut imported_bytes = 0u64;
    let mut total_pages = 0usize;

    let publish_res: BatchResult<()> = (|| {
        for (c_idx, ch) in plan.chapters.iter().enumerate() {
            let selected_pages: Vec<&ImportPageCandidate> = ch
                .pages
                .iter()
                .filter(|p| {
                    if !p.included || p.status != ImportCandidateStatus::Ready {
                        if p.duplicate_action == DuplicateResolution::SkipDuplicate {
                            skipped_duplicates += 1;
                        }
                        return false;
                    }
                    if p.duplicate_action == DuplicateResolution::SkipDuplicate {
                        skipped_duplicates += 1;
                        return false;
                    }
                    true
                })
                .collect();
            if selected_pages.is_empty() {
                continue;
            }

            // Link or create canonical SQLite chapter when series_id is set.
            let canonical_chapter_id = if let Some(ref sid) = plan.series_id {
                if let Some(ref existing_cid) = ch.existing_chapter_id {
                    Some(existing_cid.clone())
                } else {
                    let existing_list = memory.list_chapters(sid)?;
                    if let Some(found) = existing_list
                        .iter()
                        .find(|ec| ec.chapter_label.eq_ignore_ascii_case(&ch.chapter_label))
                    {
                        Some(found.chapter_id.clone())
                    } else {
                        let created = memory.create_chapter(CreateChapterInput {
                            series_id: sid.clone(),
                            chapter_label: ch.chapter_label.clone(),
                            chapter_title: String::new(),
                            chronological_order: Some(ch.chronological_order),
                            source_language: None,
                        })?;
                        Some(created.chapter_id)
                    }
                }
            } else {
                None
            };
            if let Some(ref cid) = canonical_chapter_id {
                created_chapter_ids.push(cid.clone());
            }

            let batch_chapter_id = BatchChapterId::generate();
            let ch_asset_dir = batch_asset_dir.join(batch_chapter_id.as_str());
            fs::create_dir_all(&ch_asset_dir).map_err(|e| BatchError::io(&ch_asset_dir, &e))?;

            let mut new_pages = Vec::new();
            for (p_idx, p) in selected_pages.iter().enumerate() {
                let task_id = PageTaskId::generate();
                let ext = match p.actual_format.as_str() {
                    "jpeg" => "jpg",
                    "webp" => "webp",
                    _ => "png",
                };
                // Immutable internal asset copy (original file/archive is NEVER mutated!).
                let dest =
                    ch_asset_dir.join(format!("{:05}_{}.{ext}", p_idx + 1, task_id.as_str()));
                let src = Path::new(&p.source_path);
                let copied = copy_file_atomically(src, &dest)?;
                imported_bytes = imported_bytes.saturating_add(copied);

                // If series-bound, ensure a canonical `pages` row exists and retain its stable `page_id`.
                let canonical_page_id = if let (Some(sid), Some(cid)) =
                    (plan.series_id.as_deref(), canonical_chapter_id.as_deref())
                {
                    if p.duplicate_action == DuplicateResolution::ReuseExistingPage
                        && let Some(ref reuse_pid) = p.duplicate_of_page_id
                    {
                        Some(reuse_pid.clone())
                    } else {
                        Some(ensure_canonical_page_row(
                            db,
                            sid,
                            cid,
                            (p_idx as i64) + 1,
                            &p.sha256,
                            &dest.display().to_string(),
                        )?)
                    }
                } else {
                    None
                };

                new_pages.push(NewBatchPage {
                    task_id,
                    page_id: canonical_page_id,
                    page_order: (p_idx as i64) + 1,
                    explicit_order: ((c_idx as i64 + 1) * 100_000) + (p_idx as i64 + 1),
                    priority: QueuePriority::Normal,
                    source_kind: p.source_kind.clone(),
                    source_origin: p.source_origin.clone(),
                    source_staged_path: dest.display().to_string(),
                    source_file_name: p.display_file_name.clone(),
                    source_sha256: p.sha256.clone(),
                    source_size_bytes: copied,
                    image_width: p.width,
                    image_height: p.height,
                    image_format: p.actual_format.clone(),
                    max_attempts: request.config.max_page_attempts as u32,
                });
                total_pages += 1;
            }

            new_chapters.push(NewBatchChapter {
                batch_chapter_id,
                chapter_id: canonical_chapter_id,
                chapter_label: ch.chapter_label.clone(),
                group_label: ch.chapter_key.clone(),
                grouping_source: ch.grouping_source,
                grouping_ambiguous: ch.grouping_ambiguous,
                chronological_order: ch.chronological_order,
                explicit_order: (c_idx as i64) + 1,
                priority: QueuePriority::Normal,
                pages: new_pages,
            });
        }
        Ok(())
    })();

    if let Err(err) = publish_res {
        let _ = fs::remove_dir_all(&batch_asset_dir);
        return Err(err);
    }

    if new_chapters.is_empty() {
        let _ = fs::remove_dir_all(&batch_asset_dir);
        return Err(BatchError::invalid_input(
            "no eligible pages remained to commit into batch",
        ));
    }

    let batch_name = request
        .batch_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| plan.display_name.clone());
    let context_policy_json =
        serde_json::to_string(&request.config.context).map_err(BatchError::serialization)?;
    let pipeline_cfg = ruhmanga_pipeline::PipelineConfig::for_preset(request.config.preset);
    let pipeline_config_json =
        serde_json::to_string(&pipeline_cfg).map_err(BatchError::serialization)?;

    let batch_chapter_ids: Vec<String> = new_chapters
        .iter()
        .map(|c| c.batch_chapter_id.as_str().to_owned())
        .collect();
    let created_chapter_count = new_chapters.len();

    let spec = NewBatchSpec {
        batch_id: batch_id.clone(),
        name: batch_name,
        series_id: plan.series_id.clone(),
        source_import_id: Some(plan.plan_id.as_str().to_owned()),
        status: BatchStatus::Queued,
        config: request.config.clone(),
        pipeline_config_json,
        hardware_profile: format!("{:?}", request.config.hardware_profile).to_lowercase(),
        quality_preset: format!("{:?}", request.config.preset).to_lowercase(),
        context_policy_json,
        priority: QueuePriority::Normal,
        explicit_order: 0,
        chapters: new_chapters,
    };

    if let Err(err) = insert_new_batch(db, &spec) {
        let _ = fs::remove_dir_all(&batch_asset_dir);
        return Err(err);
    }

    plan.status = ImportStatus::Committed;
    plan.updated_unix_ms = now_unix_ms();
    mark_import_manifest_committed(db, &plan.plan_id, &batch_id, &plan)?;

    // Safe cleanup of transient pre-extraction staging dir after immutable assets are committed.
    if let Some(ref st) = plan.staging_dir {
        let _ = fs::remove_dir_all(st);
    }

    let _ = append_event(
        db,
        &NewBatchEvent {
            batch_id: Some(batch_id.as_str().to_owned()),
            chapter_id: None,
            page_id: None,
            pipeline_job_id: None,
            attempt_id: None,
            event_kind: "batch_created",
            message: format!(
                "Batch committed with {created_chapter_count} chapter(s) and {total_pages} page(s)."
            ),
            payload_json: serde_json::json!({
                "import_id": plan.plan_id.as_str(),
                "chapters": created_chapter_count,
                "pages": total_pages,
            })
            .to_string(),
        },
    );

    Ok(CommitImportResult {
        import_id: plan.plan_id,
        batch_id,
        chapter_ids: created_chapter_ids,
        batch_chapter_ids,
        created_chapter_count,
        created_page_count: total_pages,
        skipped_duplicate_count: skipped_duplicates,
        imported_bytes,
    })
}

/// Cancels a draft/validated import plan and removes its transient staging workspace.
pub fn cancel_import_plan(db: &StorageDatabase, plan_id: &ImportPlanId) -> BatchResult<()> {
    let (plan, _) = load_import_manifest(db, plan_id)?;
    if let Some(ref st) = plan.staging_dir {
        let _ = fs::remove_dir_all(st);
    }
    mark_import_manifest_status(db, plan_id, ImportStatus::Cancelled, None)
}

fn ensure_canonical_page_row(
    db: &StorageDatabase,
    series_id: &str,
    chapter_id: &str,
    page_order: i64,
    source_fingerprint: &str,
    source_image_path: &str,
) -> BatchResult<String> {
    let now = now_unix_ms() as i64;
    let page_id = generate_entity_id("pg");
    db.with_transaction_generic::<String, BatchError, _>(|tx| {
        tx.execute(
            "INSERT INTO pages
             (page_id, series_id, chapter_id, page_order, source_fingerprint, source_image_path,
              translation_status, review_status, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 'unreviewed', ?7, ?7)",
            ruhmanga_storage::rusqlite::params![
                page_id,
                series_id,
                chapter_id,
                page_order,
                source_fingerprint,
                source_image_path,
                now,
            ],
        )
        .map_err(StorageError::from_rusqlite)?;
        Ok(page_id)
    })
}
