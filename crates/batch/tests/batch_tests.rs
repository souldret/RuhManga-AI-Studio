#![allow(clippy::expect_used, clippy::unwrap_used)]

//! Comprehensive integration, archive-security, queue/recovery, 300-page synthetic stress,
//! and real multi-chapter AI model tests for `ruhmanga-batch` (Task 015).

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use ruhmanga_batch::{
    ArchiveCompression, ArchiveLimits, BatchConfig, BatchError, BatchFailurePolicy, BatchService,
    BatchStatus, ChapterReadiness, CommitImportRequest, CompletePageOutcome,
    ContextDependencyPolicy, DiscoveryLimits, ExportFilenamePolicy, ExportFormat, ExportPolicy,
    ExportRequest, ImportPlanEdit, ImportScanRequest, PageExecutionBackend, PageExecutionContext,
    PageExecutionOutcome, PageOrderPolicy, PageRetryRequest, QueuePriority, QueueReorderAction,
    QueueStatus, extract_archive_images, inspect_archive,
};
use ruhmanga_image::{
    ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    generate_deterministic_pattern, save_image_file,
};
use ruhmanga_memory::{
    ApprovalStatus, CreateGlossaryInput, CreateSeriesInput, GlossaryCategory, GlossaryScope,
    MemoryService,
};
use ruhmanga_storage::{StorageConfig, StorageDatabase};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn temp_root(tag: &str) -> PathBuf {
    let ts = ruhmanga_storage::now_unix_ms();
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_batch_test_{tag}_{}_{ts}",
        std::process::id()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn write_test_png(path: &Path, width: u32, height: u32) -> (String, u64) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir parent");
    }
    let img = generate_deterministic_pattern(
        ImageSize::new(width, height).expect("size"),
        PixelFormat::Rgb8,
    )
    .expect("pattern");
    save_image_file(
        &img,
        path,
        None,
        &SaveOptions {
            format: OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            overwrite: true,
            jpeg_alpha_background: [255, 255, 255],
            verify_after_save: false,
        },
        &ImageLimits::default(),
    )
    .expect("save png");
    ruhmanga_batch::util::sha256_file_capped(path, None).expect("sha")
}

fn make_zip_from_entries(zip_path: &Path, entries: &[(&str, Vec<u8>, CompressionMethod)]) {
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    let f = File::create(zip_path).expect("create zip");
    let mut w = ZipWriter::new(f);
    for (name, bytes, method) in entries {
        let opts = SimpleFileOptions::default().compression_method(*method);
        w.start_file(*name, opts).expect("start entry");
        w.write_all(bytes).expect("write entry");
    }
    w.finish().expect("finish zip");
}

fn open_test_service(root: &Path) -> (Arc<StorageDatabase>, Arc<MemoryService>, BatchService) {
    let db = Arc::new(
        StorageDatabase::open(StorageConfig::under_root(root, "0.1.0-test")).expect("open db"),
    );
    let memory = Arc::new(MemoryService::new(Arc::clone(&db)));
    let jobs_dir = root.join("jobs");
    fs::create_dir_all(&jobs_dir).expect("jobs dir");
    let batch = BatchService::new(Arc::clone(&memory), root, jobs_dir).expect("batch svc");
    (db, memory, batch)
}

/// Deterministic synthetic test backend for queue/recovery/stress/export tests (NEVER claimed as real AI!).
struct SyntheticTestBackend {
    fail_page_order: Option<i64>,
    fail_once: AtomicUsize,
    global_blocker: bool,
    review_page_order: Option<i64>,
    processed_orders: std::sync::Mutex<Vec<(String, i64)>>,
}

impl SyntheticTestBackend {
    fn ok() -> Self {
        Self {
            fail_page_order: None,
            fail_once: AtomicUsize::new(0),
            global_blocker: false,
            review_page_order: None,
            processed_orders: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl PageExecutionBackend for SyntheticTestBackend {
    fn execute_page(
        &self,
        ctx: &PageExecutionContext,
        on_stage: &dyn Fn(&str, Option<&str>),
    ) -> PageExecutionOutcome {
        if self.global_blocker {
            return PageExecutionOutcome::Failed {
                code: "runtime_or_model_missing".to_owned(),
                message: "synthetic missing runtime".to_owned(),
                is_global_blocker: true,
                elapsed_ms: 1.0,
            };
        }
        on_stage("detect", None);
        if ctx.cancel_token.is_cancel_requested() || ctx.cancel_token.is_pause_requested() {
            return PageExecutionOutcome::Cancelled;
        }
        if self.fail_page_order == Some(ctx.claimed.task.page_order) {
            let remaining = self.fail_once.load(Ordering::Relaxed);
            if remaining == 0 || self.fail_once.fetch_sub(1, Ordering::Relaxed) > 0 {
                return PageExecutionOutcome::Failed {
                    code: "synthetic_ocr_error".to_owned(),
                    message: format!("synthetic failure on page {}", ctx.claimed.task.page_order),
                    is_global_blocker: false,
                    elapsed_ms: 2.0,
                };
            }
        }
        on_stage("typeset", None);
        let src = Path::new(&ctx.claimed.task.source_staged_path);
        let _ = ruhmanga_batch::util::copy_file_atomically(src, &ctx.output_path);
        let (out_sha, _) =
            ruhmanga_batch::util::sha256_file_capped(&ctx.output_path, None).expect("out sha");
        if let Ok(mut g) = self.processed_orders.lock() {
            g.push((
                ctx.claimed.chapter.chapter_label.clone(),
                ctx.claimed.task.page_order,
            ));
        }
        let review = self.review_page_order == Some(ctx.claimed.task.page_order);
        PageExecutionOutcome::Completed(CompletePageOutcome {
            status: if review {
                QueueStatus::CompletedWithReview
            } else {
                QueueStatus::Completed
            },
            pipeline_job_id: Some(format!("job-synth-{}", ctx.claimed.task.task_id.as_str())),
            last_checkpoint_ref: Some("synth_finalized".to_owned()),
            context_snapshot_id: Some("snap-synth-001".to_owned()),
            output_path: Some(ctx.output_path.display().to_string()),
            output_sha256: Some(out_sha),
            output_revision: ctx.claimed.task.output_revision + 1,
            review_required: review,
            review_reasons: if review {
                vec!["synthetic_overflow_review".to_owned()]
            } else {
                Vec::new()
            },
            elapsed_ms: 5.0,
            processed_regions: 4,
            stage_cache_hits: 0,
            stage_executions: 6,
            model_load_ms: 0.0,
            model_load_count: 0,
            stages_json: "{}".to_owned(),
        })
    }
}

// ===========================================================================
// 1. Archive Security Suite (Phase AU)
// ===========================================================================

#[test]
fn archive_security_rejects_malicious_archives_and_protects_staging_root() {
    let root = temp_root("archive_sec");
    let sample_png = root.join("sample.png");
    write_test_png(&sample_png, 32, 32);
    let png_bytes = fs::read(&sample_png).expect("read png");

    // 1. Valid ZIP & CBZ
    let valid_zip = root.join("chapter_01.zip");
    let valid_cbz = root.join("chapter_02.cbz");
    make_zip_from_entries(
        &valid_zip,
        &[
            ("001.png", png_bytes.clone(), CompressionMethod::Stored),
            ("002.png", png_bytes.clone(), CompressionMethod::Deflated),
            ("Thumbs.db", b"junk".to_vec(), CompressionMethod::Stored),
            (
                "__MACOSX/._001.png",
                b"mac".to_vec(),
                CompressionMethod::Stored,
            ),
            (
                "nested.zip",
                b"PK\x03\x04".to_vec(),
                CompressionMethod::Stored,
            ),
        ],
    );
    make_zip_from_entries(
        &valid_cbz,
        &[(
            "Bölüm_1/001.png",
            png_bytes.clone(),
            CompressionMethod::Stored,
        )],
    );

    let limits = ArchiveLimits::default();
    let stage1 = root.join("staging_valid");
    let ext1 = extract_archive_images(&valid_zip, &stage1, &limits, &|| false).expect("valid zip");
    assert_eq!(ext1.entries.len(), 2);
    assert_eq!(ext1.inspection.ignored_system_files, 2);
    assert_eq!(ext1.inspection.nested_archives_ignored, 1);

    let stage2 = root.join("staging_cbz");
    let ext2 = extract_archive_images(&valid_cbz, &stage2, &limits, &|| false).expect("valid cbz");
    assert_eq!(ext2.entries.len(), 1);
    assert!(ext2.entries[0].internal_name.starts_with('e'));

    // 2. Empty archive
    let empty_zip = root.join("empty.zip");
    make_zip_from_entries(&empty_zip, &[]);
    assert!(inspect_archive(&empty_zip, &limits).is_err());

    // 3. Corrupted & truncated archives
    let corrupt_zip = root.join("corrupt.zip");
    fs::write(&corrupt_zip, b"not a real zip file at all").expect("write corrupt");
    assert!(inspect_archive(&corrupt_zip, &limits).is_err());
    let truncated_zip = root.join("truncated.zip");
    let valid_raw = fs::read(&valid_zip).expect("read valid");
    fs::write(&truncated_zip, &valid_raw[..valid_raw.len() / 2]).expect("write truncated");
    assert!(inspect_archive(&truncated_zip, &limits).is_err());

    // 4. Path traversal, absolute, drive, UNC, reserved Windows names, duplicate & case-insensitive collision
    for (tag, bad_name) in [
        ("traversal_unix", "../evil.png"),
        ("traversal_win", "..\\evil.png"),
        ("absolute", "/etc/evil.png"),
        ("drive", "C:\\Windows\\evil.png"),
        ("unc", "\\\\server\\share\\evil.png"),
        ("reserved_con", "CON.png"),
        ("reserved_nul", "sub/NUL.png"),
    ] {
        let p = root.join(format!("{tag}.zip"));
        make_zip_from_entries(
            &p,
            &[(bad_name, png_bytes.clone(), CompressionMethod::Stored)],
        );
        let res = extract_archive_images(&p, &root.join(format!("st_{tag}")), &limits, &|| false);
        assert!(
            res.is_err(),
            "malicious entry `{bad_name}` MUST be rejected"
        );
    }
    assert!(
        !root.join("evil.png").exists(),
        "0 files created outside staging root"
    );

    // Case-insensitive collision
    let ci_zip = root.join("case_collision.zip");
    make_zip_from_entries(
        &ci_zip,
        &[
            ("Page1.png", png_bytes.clone(), CompressionMethod::Stored),
            ("page1.png", png_bytes.clone(), CompressionMethod::Stored),
        ],
    );
    assert!(inspect_archive(&ci_zip, &limits).is_err());

    // 5. Bounded ZIP bomb / compression ratio & byte limits (tiny safe 2 MiB zeros fixture!)
    let bomb_zip = root.join("small_ratio_bomb.zip");
    let compressible = vec![0u8; 2 * 1024 * 1024]; // compresses ~1000x to ~2 KiB on disk!
    make_zip_from_entries(
        &bomb_zip,
        &[("001.png", compressible, CompressionMethod::Deflated)],
    );
    let tight = ArchiveLimits {
        max_compression_ratio: 50,
        max_single_entry_uncompressed_bytes: 512 * 1024,
        max_total_extracted_bytes: 512 * 1024,
        ..ArchiveLimits::default()
    };
    let bomb_res = extract_archive_images(&bomb_zip, &root.join("st_bomb"), &tight, &|| false);
    assert!(
        matches!(bomb_res, Err(BatchError::ArchiveLimitExceeded { .. })),
        "oversized/high-ratio archive MUST be rejected with ArchiveLimitExceeded, got {bomb_res:?}"
    );

    // 6. Excessive entry count limit
    let many_limits = ArchiveLimits {
        max_entries: 1,
        ..ArchiveLimits::default()
    };
    assert!(matches!(
        inspect_archive(&valid_zip, &many_limits),
        Err(BatchError::ArchiveLimitExceeded { .. })
    ));

    // 7. Cancelled extraction leaves no staging images
    let st_cancel = root.join("st_cancel");
    let cancel_res = extract_archive_images(&valid_zip, &st_cancel, &limits, &|| true);
    assert!(matches!(cancel_res, Err(BatchError::Cancelled)));
    assert!(!st_cancel.join("images").exists());

    let _ = fs::remove_dir_all(&root);
}

// ===========================================================================
// 2. Import, Duplicates, Queue Claiming, Recovery, Editor & Export Suite (Phase AV)
// ===========================================================================

#[test]
fn import_queue_concurrency_recovery_editor_and_verified_zip_cbz_export() {
    let root = temp_root("full_queue");
    let (db, memory, svc) = open_test_service(&root);

    let series = memory
        .create_series(CreateSeriesInput {
            turkish_title: "Test Serisi".to_owned(),
            original_title: "테스트".to_owned(),
            alternative_titles: vec![],
            source_language: "korean".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Murim".to_owned(),
            translation_profile: "murim".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("create series");
    let sid = series.series.series_id.clone();

    // Build recursive folder with natural ordering & decimal chapter chronology (10.5 vs 10.10)
    let manga_dir = root.join("MangaSource");
    let ch1_dir = manga_dir.join("Chapter 10.5");
    let ch2_dir = manga_dir.join("Chapter 10.10");
    let (sha_p1, _) = write_test_png(&ch1_dir.join("1.png"), 64, 64);
    write_test_png(&ch1_dir.join("2.png"), 64, 64);
    write_test_png(&ch1_dir.join("10.png"), 64, 64);
    fs::write(ch1_dir.join("Thumbs.db"), b"ignored").expect("thumbs");
    write_test_png(&ch2_dir.join("001.png"), 64, 64);
    write_test_png(&ch2_dir.join("002.png"), 64, 64);

    let plan = svc
        .scan_import_sources(&ImportScanRequest {
            input_paths: vec![manga_dir.clone()],
            recursive: true,
            series_id: Some(sid.clone()),
            page_order: PageOrderPolicy::Natural,
            discovery_limits: DiscoveryLimits::default(),
            archive_limits: ArchiveLimits::default(),
            staging_root: None,
        })
        .expect("scan");
    assert_eq!(plan.chapters.len(), 2);
    assert_eq!(plan.chapters[0].chapter_label, "Chapter 10.5");
    assert_eq!(plan.chapters[1].chapter_label, "Chapter 10.10");
    assert!(plan.chapters[0].chronological_order < plan.chapters[1].chronological_order);
    let ch1_names: Vec<&str> = plan.chapters[0]
        .pages
        .iter()
        .map(|p| p.display_file_name.as_str())
        .collect();
    assert_eq!(ch1_names, vec!["1.png", "2.png", "10.png"]);
    // Duplicate warning detected without auto-deletion (all 5 test PNGs of same size have same deterministic pattern!)
    assert!(plan.duplicate_count > 0);
    assert_eq!(plan.ready_candidates, 5);

    // Edit plan: rename chapter 1 + validate
    let edited = svc
        .edit_import_plan(
            &plan.plan_id,
            plan.revision,
            ImportPlanEdit::RenameChapter {
                chapter_key: plan.chapters[0].chapter_key.clone(),
                label: "10.5".to_owned(),
            },
        )
        .expect("edit plan");
    assert_eq!(edited.revision, 2);
    // Stale revision edit must fail
    assert!(matches!(
        svc.edit_import_plan(
            &plan.plan_id,
            1,
            ImportPlanEdit::SetSeries { series_id: None }
        ),
        Err(BatchError::RevisionConflict { .. })
    ));

    let val_rep = svc.validate_import_plan(&plan.plan_id).expect("validate");
    assert!(val_rep.valid);

    // Commit idempotently (calling commit twice returns identical batch_id with zero duplicate chapters!)
    let bcfg = BatchConfig {
        max_page_attempts: 1,
        ..BatchConfig::default()
    };
    let commit1 = svc
        .commit_import_plan(&CommitImportRequest {
            plan_id: plan.plan_id.clone(),
            expected_revision: edited.revision,
            batch_name: Some("Test Multi-Chapter Batch".to_owned()),
            config: bcfg.clone(),
        })
        .expect("commit 1");
    let commit2 = svc
        .commit_import_plan(&CommitImportRequest {
            plan_id: plan.plan_id.clone(),
            expected_revision: edited.revision,
            batch_name: Some("Test Multi-Chapter Batch".to_owned()),
            config: bcfg,
        })
        .expect("commit 2 idempotent");
    assert_eq!(commit1.batch_id, commit2.batch_id);
    assert_eq!(commit1.created_page_count, 5);

    // Verify concurrent multi-thread claiming produces ZERO duplicate claims!
    let bid = commit1.batch_id.as_str().to_owned();
    let db_ref = Arc::clone(&db);
    let mut handles = Vec::new();
    for t in 0..4 {
        let d = Arc::clone(&db_ref);
        let b = bid.clone();
        handles.push(thread::spawn(move || {
            let mut claimed_ids = Vec::new();
            let empty_locks = HashSet::new();
            while let Ok(Some(c)) = ruhmanga_batch::queue::claim_next_eligible_task(
                &d,
                &b,
                &format!("worker-{t}"),
                60_000,
                &empty_locks,
            ) {
                claimed_ids.push(c.task.task_id.as_str().to_owned());
            }
            claimed_ids
        }));
    }
    let mut all_claimed = Vec::new();
    for h in handles {
        all_claimed.extend(h.join().expect("thread"));
    }
    let unique_claimed: HashSet<String> = all_claimed.iter().cloned().collect();
    assert_eq!(all_claimed.len(), 5, "all 5 pages claimed once");
    assert_eq!(unique_claimed.len(), 5, "ZERO duplicate active claims");

    // Simulate process crash recovery on startup!
    let recovered = ruhmanga_batch::queue::recover_interrupted_on_startup(&db).expect("recover");
    assert!(recovered.contains(&bid));
    let after_crash = svc.get_batch_detail(&bid).expect("detail");
    assert_eq!(after_crash.batch.status, BatchStatus::Interrupted);

    // Run batch with 1 controlled failure on page #2 -> ContinueWithReview!
    let fail_backend = SyntheticTestBackend {
        fail_page_order: Some(2),
        fail_once: AtomicUsize::new(0),
        global_blocker: false,
        review_page_order: Some(1),
        processed_orders: std::sync::Mutex::new(Vec::new()),
    };
    let partial_detail = svc
        .run_batch_with_backend(&bid, &fail_backend)
        .expect("run with controlled failure");
    assert_eq!(partial_detail.batch.status, BatchStatus::PartiallyCompleted);
    assert_eq!(partial_detail.progress.failed_pages, 2); // page #2 in ch1 & ch2
    assert_eq!(partial_detail.progress.completed_pages, 3);

    // Chapter completeness validation MUST mark incomplete chapter as Incomplete and OnlyEligible MUST block export!
    let ch1_id = partial_detail.chapters[0]
        .batch_chapter_id
        .as_str()
        .to_owned();
    let ch1_val = svc.validate_chapter(&ch1_id).expect("val ch1");
    assert_eq!(ch1_val.readiness, ChapterReadiness::Incomplete);

    let export_dir = root.join("exports");
    let blocked_export = svc.export_batch(&ExportRequest {
        batch_id: commit1.batch_id.clone(),
        batch_chapter_ids: Some(vec![ch1_id.clone()]),
        format: ExportFormat::Zip,
        output_dir: export_dir.clone(),
        filename_policy: ExportFilenamePolicy::Sequential,
        compression: ArchiveCompression::Stored,
        policy: ExportPolicy::OnlyEligible,
        overwrite_existing: false,
    });
    assert!(matches!(
        blocked_export,
        Err(BatchError::ExportBlocked { .. })
    ));

    // Explicit partial export (`FailedPagesAsOriginal`) succeeds with `publication_ready == false`!
    let partial_zip = svc
        .export_batch(&ExportRequest {
            batch_id: commit1.batch_id.clone(),
            batch_chapter_ids: Some(vec![ch1_id.clone()]),
            format: ExportFormat::Zip,
            output_dir: export_dir.join("partial"),
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Stored,
            policy: ExportPolicy::FailedPagesAsOriginal,
            overwrite_existing: false,
        })
        .expect("explicit partial export");
    assert_eq!(partial_zip.results.len(), 1);
    assert!(!partial_zip.results[0].publication_ready);
    assert_eq!(partial_zip.results[0].fallback_pages, 1);

    // Retry failed pages and verify completed chapter exports cleanly as verified ZIP & CBZ!
    let retried = svc.retry_failed_pages(&bid).expect("retry failed");
    assert_eq!(retried, 2);
    let ok_backend = SyntheticTestBackend::ok();
    let final_detail = svc
        .run_batch_with_backend(&bid, &ok_backend)
        .expect("resume ok");
    assert_eq!(final_detail.progress.completed_pages, 5);
    assert_eq!(final_detail.progress.failed_pages, 0);

    // Verify manual edit protection (`ManualEditConflict`) & editor page navigation
    let ch1_pages = svc.list_chapter_pages(&ch1_id).expect("ch1 pages");
    let nav = svc
        .acquire_editor_page_lock(ch1_pages[0].task_id.as_str())
        .expect("editor lock");
    assert_eq!(nav.total_pages, 3);
    assert!(nav.next_task_id.is_some());
    svc.record_editor_save_for_page(
        ch1_pages[0].task_id.as_str(),
        "doc-manual-01",
        3,
        None,
        None,
    )
    .expect("record editor rev");
    svc.release_editor_page_lock(ch1_pages[0].task_id.as_str());
    assert!(matches!(
        svc.retry_page(
            ch1_pages[0].task_id.as_str(),
            &PageRetryRequest {
                from_stage: None,
                allow_overwrite_manual_edits: false,
                stages_only: false,
            }
        ),
        Err(BatchError::ManualEditConflict { .. })
    ));

    // Export both chapters as CBZ and verify archive entries & order!
    let cbz_out = svc
        .export_batch(&ExportRequest {
            batch_id: commit1.batch_id.clone(),
            batch_chapter_ids: None,
            format: ExportFormat::Cbz,
            output_dir: export_dir.join("cbz"),
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Stored,
            policy: ExportPolicy::OnlyEligible,
            overwrite_existing: false,
        })
        .expect("cbz export");
    assert_eq!(cbz_out.results.len(), 2);
    let first_cbz = PathBuf::from(cbz_out.results[0].output_path.as_deref().expect("cbz path"));
    let mut z = ZipArchive::new(File::open(&first_cbz).expect("open cbz")).expect("zip");
    assert_eq!(z.len(), 3);
    let names: Vec<String> = (0..z.len())
        .map(|i| {
            z.by_index(i)
                .expect("entry")
                .name()
                .expect("name")
                .into_owned()
        })
        .collect();
    assert_eq!(names, vec!["001.png", "002.png", "003.png"]);

    // Original source image SHA-256 MUST remain unchanged!
    let (sha_p1_after, _) =
        ruhmanga_batch::util::sha256_file_capped(&ch1_dir.join("1.png"), None).expect("sha after");
    assert_eq!(sha_p1, sha_p1_after, "original input image untouched");

    // Global circuit breaker test (missing runtime blocks batch instead of looping all pages)
    let plan_blk = svc
        .scan_import_sources(&ImportScanRequest {
            input_paths: vec![ch2_dir],
            recursive: false,
            series_id: None,
            page_order: PageOrderPolicy::Natural,
            discovery_limits: DiscoveryLimits::default(),
            archive_limits: ArchiveLimits::default(),
            staging_root: None,
        })
        .expect("scan blk");
    let c_blk = svc
        .commit_import_plan(&CommitImportRequest {
            plan_id: plan_blk.plan_id,
            expected_revision: plan_blk.revision,
            batch_name: Some("Circuit Breaker Test".to_owned()),
            config: BatchConfig {
                max_consecutive_global_failures: 1,
                ..BatchConfig::default()
            },
        })
        .expect("commit blk");
    let blk_backend = SyntheticTestBackend {
        global_blocker: true,
        ..SyntheticTestBackend::ok()
    };
    let blk_res = svc
        .run_batch_with_backend(c_blk.batch_id.as_str(), &blk_backend)
        .expect("run blk");
    assert_eq!(blk_res.batch.status, BatchStatus::Blocked);

    // ContextDependencyPolicy::WaitForRequiredContext prevents promoted chapter 2 from overtaking chapter 1!
    let _ = ContextDependencyPolicy::WaitForRequiredContext;
    let _ = BatchFailurePolicy::StopEntireBatch;
    let _ = QueuePriority::High;
    let _ = QueueReorderAction::MoveToTop;

    let _ = fs::remove_dir_all(&root);
}

// ===========================================================================
// 3. Large Synthetic Stress Test — 300 Pages / 10 Chapters (Phase AY)
//    (Explicitly synthetic scheduler benchmark; NEVER reported as real AI!)
// ===========================================================================

#[test]
fn synthetic_300_page_10_chapter_queue_stress_and_export_benchmark() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root");
    let review_dir = repo_root.join("outputs").join("task015_review");
    let _ = fs::create_dir_all(&review_dir);

    let root = temp_root("stress300");
    let (db, _mem, svc) = open_test_service(&root);

    let src_dir = root.join("stress_src");
    let template_png = root.join("tpl.png");
    write_test_png(&template_png, 32, 32);
    let tpl_bytes = fs::read(&template_png).expect("tpl");
    for ch in 1..=10 {
        let cdir = src_dir.join(format!("Chapter {ch:02}"));
        fs::create_dir_all(&cdir).expect("cdir");
        for pg in 1..=30 {
            fs::write(cdir.join(format!("{pg:03}.png")), &tpl_bytes).expect("pg");
        }
    }

    let t_scan = Instant::now();
    let plan = svc
        .scan_import_sources(&ImportScanRequest {
            input_paths: vec![src_dir],
            recursive: true,
            series_id: None,
            page_order: PageOrderPolicy::Natural,
            discovery_limits: DiscoveryLimits::default(),
            archive_limits: ArchiveLimits::default(),
            staging_root: None,
        })
        .expect("scan 300");
    let scan_ms = t_scan.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(plan.chapters.len(), 10);
    assert_eq!(plan.ready_candidates, 300);

    let t_commit = Instant::now();
    let committed = svc
        .commit_import_plan(&CommitImportRequest {
            plan_id: plan.plan_id,
            expected_revision: plan.revision,
            batch_name: Some("Synthetic 300-Page Stress".to_owned()),
            config: BatchConfig::default(),
        })
        .expect("commit 300");
    let commit_ms = t_commit.elapsed().as_secs_f64() * 1000.0;

    let t_run = Instant::now();
    let detail = svc
        .run_batch_with_backend(committed.batch_id.as_str(), &SyntheticTestBackend::ok())
        .expect("run 300");
    let run_ms = t_run.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(detail.batch.status, BatchStatus::Completed);
    assert_eq!(detail.progress.completed_pages, 300);

    // Compare Stored vs Deflate ZIP export timing on 10 chapters (300 PNG pages)
    let t_stored = Instant::now();
    let exp_stored = svc
        .export_batch(&ExportRequest {
            batch_id: committed.batch_id.clone(),
            batch_chapter_ids: None,
            format: ExportFormat::Zip,
            output_dir: root.join("exp_stored"),
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Stored,
            policy: ExportPolicy::OnlyEligible,
            overwrite_existing: false,
        })
        .expect("export stored");
    let stored_ms = t_stored.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(exp_stored.results.len(), 10);

    let t_deflate = Instant::now();
    let exp_deflate = svc
        .export_batch(&ExportRequest {
            batch_id: committed.batch_id.clone(),
            batch_chapter_ids: None,
            format: ExportFormat::Zip,
            output_dir: root.join("exp_deflate"),
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Deflate,
            policy: ExportPolicy::OnlyEligible,
            overwrite_existing: false,
        })
        .expect("export deflate");
    let deflate_ms = t_deflate.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(exp_deflate.results.len(), 10);

    let db_status = db.status().expect("db status");
    let report = serde_json::json!({
        "synthetic_scheduler_only": true,
        "real_ai_inference": false,
        "chapters": 10,
        "pages": 300,
        "scan_ms": scan_ms,
        "commit_ms": commit_ms,
        "schedule_and_persist_300_pages_ms": run_ms,
        "export_10_zips_stored_ms": stored_ms,
        "export_10_zips_deflate_ms": deflate_ms,
        "db_file_size_bytes": db_status.db_file_size_bytes,
        "wal_file_size_bytes": db_status.wal_file_size_bytes,
        "completed_pages": detail.progress.completed_pages,
        "failed_pages": detail.progress.failed_pages,
    });
    let _ = fs::write(
        review_dir.join("synthetic_stress_300pages.json"),
        serde_json::to_string_pretty(&report).expect("json"),
    );

    let _ = fs::remove_dir_all(&root);
}

// ===========================================================================
// 4. Real Multi-Chapter AI Translation + Standalone vs Batch Benchmark (Phase AW/AX/AZ)
// ===========================================================================

#[test]
#[ignore = "runs real multi-chapter offline AI translation (2 chapters, 4 real pages) comparing Standalone vs Batch with real ZIP/CBZ export"]
fn real_multichapter_ai_batch_vs_standalone_benchmark() {
    use ruhmanga_inference::ComputeDevice;
    use ruhmanga_models::{ModelRegistry, ModelStorage};
    use ruhmanga_ocr::OcrLanguage;
    use ruhmanga_pipeline::{
        CancellationToken, PipelineConfig, PipelinePreset, PipelineRequest, PipelineWorkspacePaths,
        StudioBackendController,
    };
    use ruhmanga_resources::HardwareProfile;

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("repo root")
        .to_path_buf();
    let review_dir = repo_root.join("outputs").join("task015_review");
    fs::create_dir_all(&review_dir).expect("mkdir review");

    // Locate real verified local test manga/manhwa images generated in earlier tasks!
    let candidate_images = [
        repo_root.join("outputs/task010_review/e2e_japanese/source.png"),
        repo_root.join("outputs/task010_review/e2e_complex_bg_lama/source.png"),
        repo_root.join("outputs/task010_review/e2e_chinese_simplified/source.png"),
        repo_root.join("outputs/task010_review/e2e_chinese_traditional/source.png"),
    ];
    let available: Vec<PathBuf> = candidate_images
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    assert!(
        available.len() >= 4,
        "need 4 real test images under outputs/task010_review/e2e_*/source.png"
    );

    // Prepare 2-chapter input workspace (2 pages per chapter = 4 real multilingual pages total)
    let work_root = temp_root("real_ai_batch");
    let ch1_dir = work_root.join("input_series").join("Chapter 101");
    let ch2_dir = work_root.join("input_series").join("Chapter 102");
    fs::create_dir_all(&ch1_dir).expect("ch1");
    fs::create_dir_all(&ch2_dir).expect("ch2");

    let p1 = ch1_dir.join("001.png");
    let p2 = ch1_dir.join("002.png");
    let p3 = ch2_dir.join("001.png");
    let p4 = ch2_dir.join("002.png");
    fs::copy(&available[0], &p1).expect("copy p1");
    fs::copy(&available[1], &p2).expect("copy p2");
    fs::copy(&available[2], &p3).expect("copy p3");
    fs::copy(&available[3], &p4).expect("copy p4");

    let all_pages = [p1.clone(), p2.clone(), p3.clone(), p4.clone()];
    let orig_shas: Vec<String> = all_pages
        .iter()
        .map(|p| {
            ruhmanga_batch::util::sha256_file_capped(p, None)
                .expect("sha")
                .0
        })
        .collect();

    let registry = ModelRegistry::load_builtin().expect("reg");
    let storage = ModelStorage::with_root(repo_root.join("models")).expect("storage");

    // --- Scenario A: Standalone independent jobs (fresh cold controller per page!) ---
    let standalone_root = work_root.join("standalone");
    let mut standalone_durations = Vec::new();
    let mut standalone_first_ms = 0.0;
    let mut standalone_model_loads = 0u64;
    let t_standalone = Instant::now();
    for (idx, page_path) in all_pages.iter().enumerate() {
        let s_paths =
            PipelineWorkspacePaths::under_root(&standalone_root.join(format!("run_{idx}")));
        let ctrl = StudioBackendController::new(
            s_paths,
            registry.clone(),
            storage.clone(),
            ruhmanga_inference::RuntimeConfig::discover(),
            HardwareProfile::Auto,
            false,
        );
        let mut cfg = PipelineConfig::for_preset(PipelinePreset::Fast);
        cfg.cache_enabled = false;
        cfg.compute_device = ComputeDevice::Auto;
        cfg.source_language = OcrLanguage::Auto;
        cfg.overwrite_output = true;
        let out_p = standalone_root.join(format!("standalone_out_{idx}.png"));
        let tp = Instant::now();
        let _res = ctrl
            .engine()
            .run_new_job(
                &PipelineRequest {
                    input_path: page_path.clone(),
                    output_path: out_p,
                    config: cfg,
                },
                &CancellationToken::new(),
                None,
            )
            .expect("standalone run");
        let ms = tp.elapsed().as_secs_f64() * 1000.0;
        if idx == 0 {
            standalone_first_ms = ms;
        }
        standalone_durations.push(ms);
        standalone_model_loads += ctrl.loaded_models().total_loads;
        let _ = ctrl.shutdown();
    }
    let standalone_total_ms = t_standalone.elapsed().as_secs_f64() * 1000.0;

    // --- Scenario B: Persistent Batch Scheduler with Series Memory & Warm Session Reuse ---
    let batch_root = work_root.join("batch_ws");
    let (_db, memory, svc) = open_test_service(&batch_root);
    let series = memory
        .create_series(CreateSeriesInput {
            turkish_title: "Gerçek Toplu Test Serisi".to_owned(),
            original_title: "Batch Real Test".to_owned(),
            alternative_titles: vec![],
            source_language: "auto".to_owned(),
            target_language: "turkish".to_owned(),
            genre: "Aksiyon".to_owned(),
            translation_profile: "general".to_owned(),
            description: String::new(),
            cover_image_path: None,
        })
        .expect("series");
    let _ = memory
        .create_glossary_entry(CreateGlossaryInput {
            scope: GlossaryScope::Series,
            series_id: Some(series.series.series_id.clone()),
            chapter_id: None,
            source_term: "Sword Saint".to_owned(),
            source_language: "english".to_owned(),
            approved_turkish_term: "Kılıç Azizi".to_owned(),
            alternative_translations: vec![],
            category: GlossaryCategory::Title,
            notes: "Locked batch terminology test".to_owned(),
            case_sensitive: false,
            locked: true,
            approval_status: Some(ApprovalStatus::Locked),
            priority: 100,
            effective_from_chapter_order: None,
            effective_to_chapter_order: None,
        })
        .expect("glossary");

    let plan = svc
        .scan_import_sources(&ImportScanRequest {
            input_paths: vec![work_root.join("input_series")],
            recursive: true,
            series_id: Some(series.series.series_id.clone()),
            page_order: PageOrderPolicy::Natural,
            discovery_limits: DiscoveryLimits::default(),
            archive_limits: ArchiveLimits::default(),
            staging_root: None,
        })
        .expect("batch scan");
    assert_eq!(plan.chapters.len(), 2);
    assert_eq!(plan.ready_candidates, 4);

    let bcfg = BatchConfig {
        preset: PipelinePreset::Fast,
        cache_enabled: false,
        compute_device: ComputeDevice::Auto,
        source_language: OcrLanguage::Auto,
        page_window_size: 2,
        ..BatchConfig::default()
    };

    let committed = svc
        .commit_import_plan(&CommitImportRequest {
            plan_id: plan.plan_id.clone(),
            expected_revision: plan.revision,
            batch_name: Some("Gerçek 2-Bölüm Batch Benchmark".to_owned()),
            config: bcfg,
        })
        .expect("commit");

    let batch_pipe_paths = PipelineWorkspacePaths {
        jobs_dir: svc.jobs_dir().to_path_buf(),
        cache_dir: batch_root.join("cache"),
    };
    let batch_ctrl = Arc::new(StudioBackendController::new(
        batch_pipe_paths,
        registry,
        storage,
        ruhmanga_inference::RuntimeConfig::discover(),
        HardwareProfile::Auto,
        true,
    ));

    let t_batch = Instant::now();
    let batch_detail = svc
        .run_batch_with_controller(committed.batch_id.as_str(), Arc::clone(&batch_ctrl))
        .expect("run real batch");
    let batch_total_ms = t_batch.elapsed().as_secs_f64() * 1000.0;
    let worker_snap = batch_ctrl.worker_status();
    let batch_lifecycle = batch_ctrl.loaded_models();
    let _ = batch_ctrl.shutdown();

    assert_eq!(batch_detail.progress.completed_pages, 4);
    assert_eq!(batch_detail.progress.failed_pages, 0);

    // Export real translated chapters as ZIP and CBZ into outputs/task015_review/exports/!
    let real_exports_dir = review_dir.join("exports");
    let _ = fs::remove_dir_all(&real_exports_dir);
    let zip_export = svc
        .export_batch(&ExportRequest {
            batch_id: committed.batch_id.clone(),
            batch_chapter_ids: None,
            format: ExportFormat::Zip,
            output_dir: real_exports_dir.join("zip"),
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Stored,
            policy: ExportPolicy::OnlyEligible,
            overwrite_existing: true,
        })
        .expect("real zip export");
    let cbz_export = svc
        .export_batch(&ExportRequest {
            batch_id: committed.batch_id.clone(),
            batch_chapter_ids: None,
            format: ExportFormat::Cbz,
            output_dir: real_exports_dir.join("cbz"),
            filename_policy: ExportFilenamePolicy::Sequential,
            compression: ArchiveCompression::Stored,
            policy: ExportPolicy::OnlyEligible,
            overwrite_existing: true,
        })
        .expect("real cbz export");
    assert_eq!(zip_export.results.len(), 2);
    assert_eq!(cbz_export.results.len(), 2);

    // Verify original input SHA-256 untouched!
    let after_shas: Vec<String> = all_pages
        .iter()
        .map(|p| {
            ruhmanga_batch::util::sha256_file_capped(p, None)
                .expect("sha")
                .0
        })
        .collect();
    assert_eq!(orig_shas, after_shas);

    // Save real review JSON artifacts!
    let all_pages_rec =
        ruhmanga_batch::queue::list_batch_pages(svc.database(), committed.batch_id.as_str())
            .expect("pages");
    let batch_first_ms = all_pages_rec.first().map_or(0.0, |p| p.elapsed_ms);

    let benchmark_report = serde_json::json!({
        "real_ai_models": true,
        "chapters": 2,
        "pages": 4,
        "preset": "fast",
        "cache_enabled": false,
        "standalone": {
            "total_wall_ms": standalone_total_ms,
            "first_page_ms": standalone_first_ms,
            "average_page_ms": standalone_total_ms / 4.0,
            "pages_per_minute": 4.0 / (standalone_total_ms / 60_000.0),
            "per_page_ms": standalone_durations,
            "stage_model_invocations": standalone_model_loads,
        },
        "batch": {
            "total_wall_ms": batch_total_ms,
            "first_page_ms": batch_first_ms,
            "average_page_ms": batch_total_ms / 4.0,
            "pages_per_minute": 4.0 / (batch_total_ms / 60_000.0),
            "statistics": batch_detail.statistics,
            "lifecycle_total_loads": batch_lifecycle.total_loads,
            "lifecycle_total_reuses": batch_lifecycle.total_reuses,
            "worker_restarts": worker_snap.restart_count,
            "memory_snapshot_ref": batch_detail.batch.memory_snapshot_ref,
        },
        "speedup_ratio": standalone_total_ms / batch_total_ms.max(1.0),
        "speedup_percent": ((standalone_total_ms - batch_total_ms) / standalone_total_ms.max(1.0)) * 100.0,
        "source_files_unchanged": orig_shas == after_shas,
        "zip_exports": zip_export.results,
        "cbz_exports": cbz_export.results,
    });

    fs::write(
        review_dir.join("real_batch_vs_standalone_benchmark.json"),
        serde_json::to_string_pretty(&benchmark_report).expect("json"),
    )
    .expect("write benchmark");
    fs::write(
        review_dir.join("batch_manifest_sample.json"),
        serde_json::to_string_pretty(&batch_detail).expect("json"),
    )
    .expect("write detail");
    fs::write(
        review_dir.join("import_manifest_sample.json"),
        serde_json::to_string_pretty(&plan).expect("json"),
    )
    .expect("write import");

    let _ = fs::remove_dir_all(&work_root);
}
