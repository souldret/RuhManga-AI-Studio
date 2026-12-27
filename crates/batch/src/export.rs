//! Verified Chapter Folder, ZIP, and CBZ Export with re-open integrity verification,
//! explicit partial-export policies, and versioned Task 016-ready `ExportManifest`s.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use ruhmanga_storage::{StorageDatabase, now_unix_ms};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::config::{
    ArchiveCompression, EXPORT_MANIFEST_SCHEMA_VERSION, ExportFilenamePolicy, ExportFormat,
    ExportPolicy, available_disk_space_bytes,
};
use crate::error::{BatchError, BatchResult};
use crate::ordering::sanitize_label_for_filename;
use crate::queue::{
    NewBatchEvent, append_event, get_batch, list_batch_chapters, list_chapter_pages,
    save_export_manifest, update_chapter_readiness,
};
use crate::state::{ChapterReadiness, PageExportEligibility};
use crate::types::{
    BatchExportOutcome, ChapterValidationReport, ExportBlockedChapter, ExportId, ExportManifest,
    ExportManifestPage, ExportPlan, ExportPlannedChapter, ExportRequest, ExportResultRecord,
    PageTaskRecord, PageValidationRecord,
};
use crate::util::{
    copy_file_atomically, is_inside_directory, sha256_file_capped, temp_sibling,
    write_bytes_atomically,
};
use crate::validation::validate_chapter_completeness;

/// Produces a dry-run export plan without writing any files.
pub fn plan_chapter_export(
    db: &StorageDatabase,
    request: &ExportRequest,
    jobs_dir: Option<&Path>,
) -> BatchResult<ExportPlan> {
    let _batch = get_batch(db, request.batch_id.as_str())?;
    let all_chapters = list_batch_chapters(db, request.batch_id.as_str())?;
    let selected_ids: Option<HashSet<&str>> = request
        .batch_chapter_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect());

    let mut planned = Vec::new();
    let mut blocked = Vec::new();
    let mut estimated_total_bytes = 0u64;

    for ch in all_chapters {
        if let Some(ref set) = selected_ids
            && !set.contains(ch.batch_chapter_id.as_str())
            && ch
                .chapter_id
                .as_deref()
                .is_none_or(|cid| !set.contains(cid))
        {
            continue;
        }
        let report = validate_chapter_completeness(db, ch.batch_chapter_id.as_str(), jobs_dir)?;
        let pages = list_chapter_pages(db, ch.batch_chapter_id.as_str())?;
        let target_base = sanitize_label_for_filename(
            &ch.chapter_label,
            &format!("Chapter_{}", ch.explicit_order),
        );
        let target_name = match request.format {
            ExportFormat::Folder => target_base,
            ExportFormat::Zip => format!("{target_base}.zip"),
            ExportFormat::Cbz => format!("{target_base}.cbz"),
        };

        let is_fully_eligible = matches!(
            report.readiness,
            ChapterReadiness::Ready | ChapterReadiness::ReviewRequired
        );
        if !is_fully_eligible && request.policy == ExportPolicy::OnlyEligible {
            blocked.push(ExportBlockedChapter {
                batch_chapter_id: ch.batch_chapter_id,
                chapter_label: ch.chapter_label,
                readiness: report.readiness,
                reasons: if report.issues.is_empty() {
                    vec![format!(
                        "Bölüm eksik/hatalı ({} başarılı, {} başarısız, {} eksik).",
                        report.eligible_pages, report.failed_pages, report.missing_pages
                    )]
                } else {
                    report.issues
                },
            });
            continue;
        }

        let fallback_pages = if request.policy == ExportPolicy::FailedPagesAsOriginal {
            report
                .pages
                .iter()
                .filter(|p| !p.eligibility.is_technically_exportable())
                .count()
        } else {
            0
        };
        let exportable_pages = report.eligible_pages + fallback_pages;
        if exportable_pages == 0 {
            blocked.push(ExportBlockedChapter {
                batch_chapter_id: ch.batch_chapter_id,
                chapter_label: ch.chapter_label,
                readiness: report.readiness,
                reasons: vec!["Dışa aktarılabilir sayfa bulunamadı.".to_owned()],
            });
            continue;
        }

        let ch_bytes: u64 = pages
            .iter()
            .filter_map(|p| {
                p.output_path
                    .as_deref()
                    .and_then(|o| fs::metadata(o).ok())
                    .map(|m| m.len())
                    .or(Some(p.source_size_bytes))
            })
            .sum();
        estimated_total_bytes = estimated_total_bytes.saturating_add(ch_bytes);

        let partial = !is_fully_eligible;
        planned.push(ExportPlannedChapter {
            batch_chapter_id: ch.batch_chapter_id,
            chapter_label: ch.chapter_label,
            target_name,
            readiness: report.readiness,
            expected_pages: report.expected_pages,
            exportable_pages,
            fallback_pages,
            partial,
            publication_ready: !partial && report.readiness == ChapterReadiness::Ready,
        });
    }

    Ok(ExportPlan {
        batch_id: request.batch_id.clone(),
        format: request.format,
        output_dir: request.output_dir.display().to_string(),
        chapters: planned,
        blocked_chapters: blocked,
        estimated_total_bytes,
    })
}

/// Exports eligible (or explicitly partial-policy) chapters as Folder, ZIP, or CBZ with
/// full post-write archive re-open verification and versioned `ExportManifest`.
pub fn export_batch_chapters(
    db: &StorageDatabase,
    request: &ExportRequest,
    jobs_dir: Option<&Path>,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<BatchExportOutcome> {
    let batch = get_batch(db, request.batch_id.as_str())?;
    let all_chapters = list_batch_chapters(db, request.batch_id.as_str())?;
    let selected_ids: Option<HashSet<&str>> = request
        .batch_chapter_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect());

    fs::create_dir_all(&request.output_dir).map_err(|e| BatchError::io(&request.output_dir, &e))?;

    let _ = append_event(
        db,
        &NewBatchEvent {
            batch_id: Some(batch.batch_id.as_str().to_owned()),
            chapter_id: None,
            page_id: None,
            pipeline_job_id: None,
            attempt_id: None,
            event_kind: "export_started",
            message: format!("Export started ({}).", request.format.as_str()),
            payload_json: serde_json::json!({
                "format": request.format.as_str(),
                "policy": request.policy.as_str(),
            })
            .to_string(),
        },
    );

    let mut results = Vec::new();
    let mut blocked_chapters = Vec::new();

    for ch in all_chapters {
        if cancelled() {
            return Err(BatchError::Cancelled);
        }
        if let Some(ref set) = selected_ids
            && !set.contains(ch.batch_chapter_id.as_str())
            && ch
                .chapter_id
                .as_deref()
                .is_none_or(|cid| !set.contains(cid))
        {
            continue;
        }

        let report = validate_chapter_completeness(db, ch.batch_chapter_id.as_str(), jobs_dir)?;
        let pages = list_chapter_pages(db, ch.batch_chapter_id.as_str())?;

        // Ensure output_dir NEVER points at or inside any original source directory!
        for p in &pages {
            let orig = Path::new(&p.source_origin);
            let orig_dir = orig.parent().unwrap_or(orig);
            if request.output_dir == orig_dir || is_inside_directory(&request.output_dir, orig_dir)
            {
                return Err(BatchError::ExportBlocked {
                    detail: format!(
                        "export destination `{}` overlaps original input location `{}`",
                        request.output_dir.display(),
                        orig_dir.display()
                    ),
                });
            }
        }

        let is_fully_eligible = matches!(
            report.readiness,
            ChapterReadiness::Ready | ChapterReadiness::ReviewRequired
        );
        if !is_fully_eligible && request.policy == ExportPolicy::OnlyEligible {
            blocked_chapters.push(ExportBlockedChapter {
                batch_chapter_id: ch.batch_chapter_id,
                chapter_label: ch.chapter_label,
                readiness: report.readiness,
                reasons: if report.issues.is_empty() {
                    vec![format!(
                        "Eksik veya hatalı sayfalar var (başarılı {}, başarısız {}, eksik {}).",
                        report.eligible_pages, report.failed_pages, report.missing_pages
                    )]
                } else {
                    report.issues
                },
            });
            continue;
        }

        // Disk space check before writing this chapter.
        let est_bytes: u64 = pages
            .iter()
            .map(|p| p.source_size_bytes.saturating_mul(2))
            .sum();
        if let Some(avail) = available_disk_space_bytes(&request.output_dir)
            && avail < est_bytes.saturating_add(64 * 1024 * 1024)
        {
            return Err(BatchError::InsufficientDiskSpace {
                path: request.output_dir.clone(),
                required_bytes: est_bytes.saturating_add(64 * 1024 * 1024),
                available_bytes: avail,
            });
        }

        let exported = export_single_chapter(
            db,
            &batch.series_id,
            ch.batch_chapter_id.as_str(),
            &ch.chapter_id,
            &ch.chapter_label,
            ch.explicit_order,
            &report,
            &pages,
            request,
            cancelled,
        )?;
        let _ = update_chapter_readiness(
            db,
            ch.batch_chapter_id.as_str(),
            report.readiness,
            Some("exported"),
        );
        results.push(exported);
    }

    if results.is_empty() && !blocked_chapters.is_empty() {
        return Err(BatchError::ExportBlocked {
            detail: format!(
                "{} chapter(s) blocked by export policy `{}`",
                blocked_chapters.len(),
                request.policy.as_str()
            ),
        });
    }

    let _ = append_event(
        db,
        &NewBatchEvent {
            batch_id: Some(batch.batch_id.as_str().to_owned()),
            chapter_id: None,
            page_id: None,
            pipeline_job_id: None,
            attempt_id: None,
            event_kind: "export_completed",
            message: format!("Exported {} chapter(s) cleanly.", results.len()),
            payload_json: serde_json::json!({
                "exported": results.len(),
                "blocked": blocked_chapters.len(),
            })
            .to_string(),
        },
    );

    Ok(BatchExportOutcome {
        batch_id: request.batch_id.clone(),
        results,
        blocked_chapters,
    })
}

#[allow(clippy::too_many_arguments)]
fn export_single_chapter(
    db: &StorageDatabase,
    series_id: &Option<String>,
    _batch_chapter_id: &str,
    chapter_id: &Option<String>,
    chapter_label: &str,
    explicit_order: i64,
    report: &ChapterValidationReport,
    pages: &[PageTaskRecord],
    request: &ExportRequest,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<ExportResultRecord> {
    let export_id = ExportId::generate();
    let safe_chapter_name =
        sanitize_label_for_filename(chapter_label, &format!("Chapter_{explicit_order}"));
    let digit_width = pages.len().to_string().len().max(3);

    // Build deterministic ordered export list and detect filename collisions BEFORE writing!
    let mut plan_items: Vec<(String, PathBuf, ExportManifestPage)> = Vec::new();
    let mut used_names_lower: HashSet<String> = HashSet::new();
    let mut missing_pages = Vec::new();
    let mut failed_refs = Vec::new();
    let mut review_refs = Vec::new();
    let mut translated_count = 0usize;
    let mut fallback_count = 0usize;

    for (idx, p) in pages.iter().enumerate() {
        let val: Option<&PageValidationRecord> =
            report.pages.iter().find(|v| v.task_id == p.task_id);
        let eligibility = val
            .map(|v| v.eligibility)
            .unwrap_or(PageExportEligibility::MissingOutput);
        if p.review_required {
            review_refs.push(
                p.page_id
                    .clone()
                    .unwrap_or_else(|| p.task_id.as_str().to_owned()),
            );
        }

        let (src_to_export, page_status, is_valid) = if eligibility.is_technically_exportable() {
            let out_path = val
                .and_then(|v| v.output_path.as_deref())
                .or(p.output_path.as_deref())
                .ok_or_else(|| BatchError::ExportBlocked {
                    detail: format!("page {} missing output path", p.task_id),
                })?;
            translated_count += 1;
            (PathBuf::from(out_path), "translated".to_owned(), true)
        } else {
            failed_refs.push(
                p.page_id
                    .clone()
                    .unwrap_or_else(|| p.task_id.as_str().to_owned()),
            );
            match request.policy {
                ExportPolicy::OnlyEligible => {
                    return Err(BatchError::ExportBlocked {
                        detail: format!(
                            "page #{} ({}) is not exportable under OnlyEligible policy",
                            p.page_order, p.task_id
                        ),
                    });
                }
                ExportPolicy::SuccessfulPagesOnly => {
                    missing_pages.push(p.page_order);
                    continue;
                }
                ExportPolicy::FailedPagesAsOriginal => {
                    fallback_count += 1;
                    (
                        PathBuf::from(&p.source_staged_path),
                        "original_fallback".to_owned(),
                        false,
                    )
                }
            }
        };

        let ext = src_to_export
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp"))
            .unwrap_or_else(|| "png".to_owned());

        let filename = derive_export_filename(
            &request.filename_policy,
            idx + 1,
            digit_width,
            &p.source_file_name,
            &ext,
        );
        let lower_name = filename.to_ascii_lowercase();
        if !used_names_lower.insert(lower_name) {
            return Err(BatchError::ExportBlocked {
                detail: format!("filename collision in chapter export: `{filename}`"),
            });
        }

        let (out_sha, _) = sha256_file_capped(&src_to_export, None)?;
        let manifest_page = ExportManifestPage {
            page_id: p.page_id.clone(),
            task_id: p.task_id.as_str().to_owned(),
            order: p.page_order,
            filename: filename.clone(),
            status: page_status,
            source_fingerprint: p.source_sha256.clone(),
            output_sha256: Some(out_sha),
            source_revision: p.editor_revision.unwrap_or(p.output_revision),
            source_sha256: p.source_sha256.clone(),
            width: val.and_then(|v| v.output_width).or(Some(p.image_width)),
            height: val.and_then(|v| v.output_height).or(Some(p.image_height)),
            review_required: p.review_required,
            editor_document_revision: p.editor_revision,
            technical_valid: is_valid,
        };
        plan_items.push((filename, src_to_export, manifest_page));
    }

    if plan_items.is_empty() {
        return Err(BatchError::ExportBlocked {
            detail: format!("chapter `{chapter_label}` produced zero exportable pages"),
        });
    }

    let (output_path, manifest_path, archive_sha256) = match request.format {
        ExportFormat::Folder => {
            let folder_dest = request.output_dir.join(&safe_chapter_name);
            if folder_dest.exists() && !request.overwrite_existing {
                return Err(BatchError::DestinationExists { path: folder_dest });
            }
            fs::create_dir_all(&folder_dest).map_err(|e| BatchError::io(&folder_dest, &e))?;
            for (name, src, _) in &plan_items {
                if cancelled() {
                    return Err(BatchError::Cancelled);
                }
                let dest_file = folder_dest.join(name);
                if dest_file.exists() && !request.overwrite_existing {
                    return Err(BatchError::DestinationExists { path: dest_file });
                }
                copy_file_atomically(src, &dest_file)?;
            }
            let manifest_file = request
                .output_dir
                .join(format!("{safe_chapter_name}.export-manifest.json"));
            (folder_dest, manifest_file, None)
        }
        ExportFormat::Zip | ExportFormat::Cbz => {
            let ext = request.format.as_str();
            let archive_dest = request
                .output_dir
                .join(format!("{safe_chapter_name}.{ext}"));
            if archive_dest.exists() && !request.overwrite_existing {
                return Err(BatchError::DestinationExists { path: archive_dest });
            }
            let sha = write_and_verify_archive(
                &archive_dest,
                &plan_items,
                request.compression,
                request.overwrite_existing,
                cancelled,
            )?;
            let manifest_file = request
                .output_dir
                .join(format!("{safe_chapter_name}.{ext}.export-manifest.json"));
            (archive_dest, manifest_file, Some(sha))
        }
    };

    let partial = fallback_count > 0 || !missing_pages.is_empty();
    let status = if partial {
        "partial".to_owned()
    } else if !review_refs.is_empty() {
        "completed_with_review".to_owned()
    } else {
        "completed".to_owned()
    };
    let publication_ready = !partial && report.readiness == ChapterReadiness::Ready;

    let manifest = ExportManifest {
        schema_version: EXPORT_MANIFEST_SCHEMA_VERSION,
        export_id,
        batch_id: request.batch_id.clone(),
        series_id: series_id.clone(),
        chapter_id: chapter_id.clone(),
        chapter_label: chapter_label.to_owned(),
        status,
        format: request.format,
        policy: request.policy,
        filename_policy: request.filename_policy.clone(),
        compression: request.compression,
        expected_pages: report.expected_pages,
        exported_pages: plan_items.len(),
        translated_pages: translated_count,
        original_fallback_pages: fallback_count,
        missing_pages,
        failed_page_references: failed_refs,
        review_required_page_references: review_refs,
        pages: plan_items.into_iter().map(|(_, _, mp)| mp).collect(),
        output_path: output_path.display().to_string(),
        manifest_path: manifest_path.display().to_string(),
        archive_sha256,
        publication_ready,
        export_configuration: request.clone(),
        created_unix_ms: now_unix_ms(),
    };

    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(BatchError::serialization)?;
    write_bytes_atomically(&manifest_path, &manifest_bytes)?;
    save_export_manifest(db, &manifest)
}

fn derive_export_filename(
    policy: &ExportFilenamePolicy,
    seq_index: usize,
    digit_width: usize,
    original_name: &str,
    ext: &str,
) -> String {
    match policy {
        ExportFilenamePolicy::Sequential => format!("{seq_index:0digit_width$}.{ext}"),
        ExportFilenamePolicy::CustomPrefix { prefix } => {
            let safe_prefix = sanitize_label_for_filename(prefix, "page");
            format!("{safe_prefix}_{seq_index:0digit_width$}.{ext}")
        }
        ExportFilenamePolicy::OriginalFilename => {
            let stem = Path::new(original_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("page");
            let safe_stem =
                sanitize_label_for_filename(stem, &format!("{seq_index:0digit_width$}"));
            format!("{safe_stem}.{ext}")
        }
    }
}

/// Writes a clean ZIP/CBZ (containing ONLY ordered manga images, zero internal logs),
/// then re-opens it to verify entry count, exact names, exact order, CRC32, and SHA-256
/// before atomic publication to `dest`.
fn write_and_verify_archive(
    dest: &Path,
    items: &[(String, PathBuf, ExportManifestPage)],
    compression: ArchiveCompression,
    overwrite_existing: bool,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<String> {
    let tmp = temp_sibling(dest, "zip");
    let method = match compression {
        ArchiveCompression::Stored => CompressionMethod::Stored,
        ArchiveCompression::Deflate => CompressionMethod::Deflated,
    };

    let write_res: BatchResult<()> = (|| {
        let out_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| BatchError::io(&tmp, &e))?;
        let mut writer = ZipWriter::new(out_file);
        let options = SimpleFileOptions::default().compression_method(method);
        let mut buf = [0u8; 64 * 1024];

        for (entry_name, src_path, _) in items {
            if cancelled() {
                return Err(BatchError::Cancelled);
            }
            writer.start_file(entry_name, options)?;
            let mut src = File::open(src_path).map_err(|e| BatchError::io(src_path, &e))?;
            loop {
                let n = src
                    .read(&mut buf)
                    .map_err(|e| BatchError::io(src_path, &e))?;
                if n == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..n])
                    .map_err(|e| BatchError::io(&tmp, &e))?;
            }
        }
        let finished = writer.finish()?;
        finished.sync_all().map_err(|e| BatchError::io(&tmp, &e))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    // Mandatory post-write re-open verification (entry count, exact order, exact names, CRC32 & byte SHA-256)!
    let verify_res: BatchResult<String> = (|| {
        let verify_file = File::open(&tmp).map_err(|e| BatchError::io(&tmp, &e))?;
        let mut archive = ZipArchive::new(verify_file)?;
        if archive.len() != items.len() {
            return Err(BatchError::ExportBlocked {
                detail: format!(
                    "archive verification failed: expected {} entries, found {}",
                    items.len(),
                    archive.len()
                ),
            });
        }
        let mut buf = [0u8; 64 * 1024];
        for (idx, (expected_name, _, manifest_page)) in items.iter().enumerate() {
            let mut entry = archive.by_index(idx)?;
            let actual_name = entry.name()?;
            if actual_name.as_ref() != expected_name.as_str() {
                return Err(BatchError::ExportBlocked {
                    detail: format!(
                        "archive entry order mismatch at index {idx}: expected `{expected_name}`, got `{actual_name}`",
                    ),
                });
            }
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            loop {
                let n = entry.read(&mut buf).map_err(|e| BatchError::io(&tmp, &e))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let actual_sha = crate::util::bytes_to_hex(&hasher.finalize());
            if manifest_page.output_sha256.as_deref() != Some(actual_sha.as_str()) {
                return Err(BatchError::ExportBlocked {
                    detail: format!(
                        "archive entry `{expected_name}` checksum mismatch after re-read"
                    ),
                });
            }
        }
        let (archive_sha, _) = sha256_file_capped(&tmp, None)?;
        Ok(archive_sha)
    })();

    let archive_sha = match verify_res {
        Ok(sha) => sha,
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    };

    if dest.exists() {
        if overwrite_existing {
            fs::remove_file(dest).map_err(|e| BatchError::io(dest, &e))?;
        } else {
            let _ = fs::remove_file(&tmp);
            return Err(BatchError::DestinationExists {
                path: dest.to_path_buf(),
            });
        }
    }
    fs::rename(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        BatchError::io(dest, &e)
    })?;
    Ok(archive_sha)
}
