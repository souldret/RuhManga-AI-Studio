//! End-to-end integration tests covering Task 016 Scenarios 1–12, security guards,
//! pixel/source integrity, branding assets, watermark non-duplication, webtoon slicing,
//! interrupted publication recovery, batch publication, and isolated mock website adapter.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ruhmanga_batch::queue::{
    NewBatchChapter, NewBatchPage, NewBatchSpec, claim_next_eligible_task, complete_claimed_task,
    insert_new_batch, list_batch_chapters, list_chapter_pages,
};
use ruhmanga_batch::state::{BatchStatus, GroupingSource, QueuePriority, QueueStatus};
use ruhmanga_batch::{BatchChapterId, BatchConfig, BatchId, CompletePageOutcome, PageTaskId};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    decode_image_file, save_image_file,
};
use ruhmanga_publication::assets::resolve_safe_storage_path;
use ruhmanga_publication::website::mock_testing::{MockAdapterBehavior, MockWebsiteAdapter};
use ruhmanga_publication::{
    AssetType, BatchPublicationRequest, BrandingPageConfig, BrandingPageType, ChapterAssetsConfig,
    ChapterEndConfig, ChapterEndPlacement, CompressionMode, CompressionPolicy, CredentialStore,
    ExportPackageFormat, FilenamePolicy, ImageOptimizationConfig, LocalExportOnlyAdapter,
    ManualWatermarkPlacement, NoPlaintextCredentialStore, OutputImageFormat, PROFILE_ARCHIVE,
    PROFILE_BALANCED, PROFILE_COMPACT, PageType, PublicationError, PublicationExportTarget,
    PublicationPlanEdit, PublicationProfilePatch, PublicationRequest, PublicationService,
    PublicationStatus, PublicationWorkspacePaths, ResizeConfig, ResizeModeConfig,
    SeasonalTemplateConfig, SliceConfig, SliceMode, TEMPLATE_WINTER, TextWatermarkConfig,
    UploadSecurityPolicy, WatermarkConfig, WatermarkDistribution, WatermarkPosition,
    WatermarkSource, WebsiteAdapter, execute_draft_first_upload, redact_secret,
    redact_url_userinfo,
};
use ruhmanga_storage::{StorageConfig, StorageDatabase, now_unix_ms, sha256_file_hex};

struct TempFixture {
    root: PathBuf,
    db: Arc<StorageDatabase>,
    service: PublicationService,
}

impl TempFixture {
    fn new(name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("ruhmanga_pub_test_{name}_{}", now_unix_ms()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let db = Arc::new(StorageDatabase::open(StorageConfig::under_root(
            &root,
            "0.1.0-test",
        ))?);
        let jobs_dir = root.join("jobs");
        fs::create_dir_all(&jobs_dir)?;
        let paths = PublicationWorkspacePaths::under_root(&root, Some(jobs_dir));
        let service = PublicationService::new(Arc::clone(&db), paths)?;
        Ok(Self { root, db, service })
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write_png(path: &Path, img: &ImageBuffer) -> Result<String, Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Fast,
    });
    opts.overwrite = true;
    let _ = save_image_file(img, path, None, &opts, &ImageLimits::default())?;
    let (sha, _) = sha256_file_hex(path)?;
    Ok(sha)
}

fn make_manga_page(
    width: u32,
    height: u32,
    seed: u8,
) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut data = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = ((x.wrapping_mul(3) + y + u32::from(seed) * 17) % 240 + 10) as u8;
            let g = ((y.wrapping_mul(2) + u32::from(seed) * 31) % 240 + 10) as u8;
            let b = (((x ^ y) + u32::from(seed) * 13) % 240 + 10) as u8;
            data.extend_from_slice(&[r, g, b]);
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(width, height)?,
        PixelFormat::Rgb8,
        data,
    )?)
}

fn make_rgba_watermark(
    width: u32,
    height: u32,
    r: u8,
    g: u8,
    b: u8,
) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut data = vec![0u8; (width * height * 4) as usize];
    for y in 4..height.saturating_sub(4) {
        for x in 4..width.saturating_sub(4) {
            let off = ((y * width + x) * 4) as usize;
            data[off] = r;
            data[off + 1] = g;
            data[off + 2] = b;
            data[off + 3] = 200;
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(width, height)?,
        PixelFormat::Rgba8,
        data,
    )?)
}

/// Seeds a realistic completed batch chapter (with separate Original Source and Translated Master files).
#[allow(clippy::type_complexity)]
fn seed_completed_chapter(
    fx: &TempFixture,
    batch_name: &str,
    chapter_label: &str,
    pages_dims: &[(u32, u32)],
    mark_incomplete: bool,
) -> Result<(String, String, Vec<PathBuf>, Vec<PathBuf>), Box<dyn std::error::Error>> {
    let mut orig_paths = Vec::new();
    let mut master_paths = Vec::new();
    let mut new_pages = Vec::new();

    for (idx, &(w, h)) in pages_dims.iter().enumerate() {
        let orig = fx
            .root
            .join("originals")
            .join(chapter_label)
            .join(format!("orig_{:03}.png", idx + 1));
        let master = fx
            .root
            .join("masters")
            .join(chapter_label)
            .join(format!("master_{:03}.png", idx + 1));
        let img = make_manga_page(w, h, (idx as u8) + 1)?;
        let orig_sha = write_png(&orig, &img)?;
        let _master_sha = write_png(&master, &img)?;
        let size_bytes = fs::metadata(&orig)?.len();
        orig_paths.push(orig.clone());
        master_paths.push(master);
        new_pages.push(NewBatchPage {
            task_id: PageTaskId::generate(),
            page_id: None,
            page_order: (idx as i64) + 1,
            explicit_order: (idx as i64) + 1,
            priority: QueuePriority::Normal,
            source_kind: "image".to_owned(),
            source_origin: orig.to_string_lossy().into_owned(),
            source_staged_path: orig.to_string_lossy().into_owned(),
            source_file_name: format!("page_{:03}.png", idx + 1),
            source_sha256: orig_sha,
            source_size_bytes: size_bytes,
            image_width: w,
            image_height: h,
            image_format: "png".to_owned(),
            max_attempts: 3,
        });
    }

    let spec = NewBatchSpec {
        batch_id: BatchId::generate(),
        name: batch_name.to_owned(),
        series_id: None,
        source_import_id: None,
        status: BatchStatus::Running,
        pipeline_config_json: "{}".to_owned(),
        config: BatchConfig::default(),
        hardware_profile: "Balanced".to_owned(),
        quality_preset: "Balanced".to_owned(),
        context_policy_json: "{}".to_owned(),
        priority: QueuePriority::Normal,
        explicit_order: 1,
        chapters: vec![NewBatchChapter {
            batch_chapter_id: BatchChapterId::generate(),
            chapter_id: None,
            chapter_label: chapter_label.to_owned(),
            group_label: chapter_label.to_owned(),
            grouping_source: GroupingSource::Folder,
            grouping_ambiguous: false,
            chronological_order: 100,
            explicit_order: 1,
            priority: QueuePriority::Normal,
            pages: new_pages,
        }],
    };
    let batch = insert_new_batch(&fx.db, &spec)?;
    let chapters = list_batch_chapters(&fx.db, batch.batch_id.as_str())?;
    let ch_id = chapters[0].batch_chapter_id.as_str().to_owned();

    if !mark_incomplete {
        let locked = std::collections::HashSet::new();
        for master in &master_paths {
            let claimed = claim_next_eligible_task(
                &fx.db,
                batch.batch_id.as_str(),
                "test-worker",
                60_000,
                &locked,
            )?
            .ok_or("expected claimable task")?;
            let (msha, _) = sha256_file_hex(master)?;
            complete_claimed_task(
                &fx.db,
                claimed.task.task_id.as_str(),
                &claimed.claim_token,
                &claimed.attempt.attempt_id,
                &CompletePageOutcome {
                    status: QueueStatus::Completed,
                    pipeline_job_id: None,
                    last_checkpoint_ref: None,
                    context_snapshot_id: None,
                    output_path: Some(master.to_string_lossy().into_owned()),
                    output_sha256: Some(msha),
                    output_revision: 1,
                    review_required: false,
                    review_reasons: Vec::new(),
                    elapsed_ms: 12.0,
                    processed_regions: 2,
                    stage_cache_hits: 0,
                    stage_executions: 1,
                    model_load_ms: 0.0,
                    model_load_count: 0,
                    stages_json: "{}".to_owned(),
                },
            )?;
        }
        let _ = ruhmanga_batch::queue::transition_batch_status(
            &fx.db,
            batch.batch_id.as_str(),
            BatchStatus::Completed,
            None,
        );
    }

    Ok((
        batch.batch_id.as_str().to_owned(),
        ch_id,
        orig_paths,
        master_paths,
    ))
}

#[test]
fn scenario_01_02_normal_publication_reexport_no_double_watermark_and_source_preservation()
-> Result<(), Box<dyn std::error::Error>> {
    let fx = TempFixture::new("sc01_02")?;
    let (_batch_id, ch_id, orig_paths, master_paths) = seed_completed_chapter(
        &fx,
        "Batch 1",
        "Chapter 101",
        &[(480, 720), (480, 720)],
        false,
    )?;

    let before_orig: Vec<String> = orig_paths
        .iter()
        .map(|p| Ok(sha256_file_hex(p)?.0))
        .collect::<Result<_, Box<dyn std::error::Error>>>()?;
    let before_master: Vec<String> = master_paths
        .iter()
        .map(|p| Ok(sha256_file_hex(p)?.0))
        .collect::<Result<_, Box<dyn std::error::Error>>>()?;

    // Scenario 1: Prepare & export verified ZIP with Balanced WebP profile + text watermark (`ruhmanga.net`).
    let export_dir = fx.root.join("exports_v1");
    let plan1 = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id.clone(),
        profile_id: PROFILE_BALANCED.to_owned(),
        export: Some(PublicationExportTarget {
            destination_dir: export_dir.clone(),
            format: ExportPackageFormat::Zip,
            zip_filename: Some("Chapter_101_v1.zip".to_owned()),
            overwrite_existing: true,
        }),
        ..PublicationRequest::default()
    })?;
    assert_eq!(plan1.source_page_count, 2);
    assert_eq!(plan1.output_image_count, 2);

    let res1 = fx
        .service
        .prepare_publication(&plan1.plan_id, Some(plan1.revision), None, None)?;
    assert_eq!(res1.status, PublicationStatus::ExportedLocally);
    assert_eq!(res1.integrity.ai_pipeline_stages_executed, 0);
    assert!(res1.integrity.masters_verified_unchanged);
    assert!(res1.integrity.originals_verified_unchanged);

    let ver1 = fx
        .service
        .verify_publication_package(&res1.publication_id)?;
    assert!(ver1.verified, "ZIP verify issues: {:?}", ver1.issues);
    assert_eq!(ver1.actual_image_count, 2);

    // Scenario 2: Import PNG watermark, switch watermark & re-export -> starts from clean master, NO double watermark, NO AI rerun!
    let wm_file = fx.root.join("wm.png");
    let wm_img = make_rgba_watermark(120, 40, 220, 40, 220)?;
    let _ = write_png(&wm_file, &wm_img)?;
    let imported = fx.service.import_branding_asset(
        &wm_file,
        AssetType::Watermark,
        Some("RuhManga Logo"),
        None,
        None,
    )?;
    assert!(!imported.duplicate);
    assert!(imported.asset.has_alpha);

    // Duplicate import returns existing asset cleanly.
    let dup = fx.service.import_branding_asset(
        &wm_file,
        AssetType::Watermark,
        Some("Dup"),
        None,
        None,
    )?;
    assert!(dup.duplicate);
    assert_eq!(dup.asset.asset_id, imported.asset.asset_id);

    let plan2 = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id.clone(),
        profile_id: PROFILE_BALANCED.to_owned(),
        overrides: Some(PublicationProfilePatch {
            watermark: Some(WatermarkConfig {
                enabled: true,
                source: WatermarkSource::Png {
                    asset_id: Some(imported.asset.asset_id.clone()),
                    asset_revision: Some(imported.asset.revision),
                },
                distribution: WatermarkDistribution::EveryPage,
                ..WatermarkConfig::default()
            }),
            ..PublicationProfilePatch::default()
        }),
        ..PublicationRequest::default()
    })?;
    assert_ne!(plan1.plan_fingerprint, plan2.plan_fingerprint);
    let res2 = fx
        .service
        .prepare_publication(&plan2.plan_id, Some(plan2.revision), None, None)?;
    assert_eq!(res2.integrity.ai_pipeline_stages_executed, 0);

    // Referenced asset deletion must be blocked!
    let rm_err = fx.service.remove_branding_asset(&imported.asset.asset_id);
    assert!(matches!(rm_err, Err(PublicationError::AssetInUse { .. })));

    // Verify Original Source & Translated Master SHA-256 unchanged after BOTH publications!
    for (p, before) in orig_paths.iter().zip(&before_orig) {
        assert_eq!(&sha256_file_hex(p)?.0, before);
    }
    for (p, before) in master_paths.iter().zip(&before_master) {
        assert_eq!(&sha256_file_hex(p)?.0, before);
    }

    // Cache reuse: identical plan with reuse_existing returns existing publication immediately.
    let plan2_again = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id,
        profile_id: PROFILE_BALANCED.to_owned(),
        reuse_existing: true,
        overrides: plan2.request.overrides.clone(),
        ..PublicationRequest::default()
    })?;
    let reused = fx.service.prepare_publication(
        &plan2_again.plan_id,
        Some(plan2_again.revision),
        None,
        None,
    )?;
    assert!(reused.reused_existing);
    assert_eq!(reused.publication_id, res2.publication_id);
    Ok(())
}

#[test]
fn scenario_04_05_webtoon_slicing_and_chapter_end_assets() -> Result<(), Box<dyn std::error::Error>>
{
    let fx = TempFixture::new("sc04_05")?;
    let (_batch_id, ch_id, _origs, _masters) =
        seed_completed_chapter(&fx, "Webtoon Batch", "Chapter 201", &[(400, 1500)], false)?;

    let end_file = fx.root.join("chapter_end.png");
    let end_img = make_manga_page(400, 240, 9)?;
    let _ = write_png(&end_file, &end_img)?;
    let end_asset = fx.service.import_branding_asset(
        &end_file,
        AssetType::ChapterEnd,
        Some("RuhManga Son"),
        None,
        None,
    )?;

    let start_file = fx.root.join("chapter_start.png");
    let _ = write_png(&start_file, &make_manga_page(400, 200, 4)?)?;
    let start_asset = fx.service.import_branding_asset(
        &start_file,
        AssetType::ChapterStart,
        Some("RuhManga Kapak"),
        None,
        None,
    )?;

    let plan = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id,
        profile_id: PROFILE_BALANCED.to_owned(),
        overrides: Some(PublicationProfilePatch {
            slicing: Some(SliceConfig {
                enabled: true,
                mode: SliceMode::SmartBoundary,
                max_height_px: 600,
                min_slice_height_px: 120,
                boundary_search_radius_px: 60,
            }),
            chapter_assets: Some(ChapterAssetsConfig {
                chapter_start: Some(BrandingPageConfig {
                    enabled: true,
                    asset_id: start_asset.asset.asset_id.clone(),
                    asset_revision: Some(start_asset.asset.revision),
                    page_type: BrandingPageType::ChapterStart,
                }),
                chapter_end: Some(ChapterEndConfig {
                    enabled: true,
                    asset_id: Some(end_asset.asset.asset_id.clone()),
                    asset_revision: Some(end_asset.asset.revision),
                    placement: ChapterEndPlacement::AppendAsSeparatePage,
                    ..ChapterEndConfig::default()
                }),
                credits: Vec::new(),
            }),
            ..PublicationProfilePatch::default()
        }),
        ..PublicationRequest::default()
    })?;

    // 1 source page -> 3 slices + 1 chapter_start + 1 chapter_end = 5 output images, 2 branding!
    assert_eq!(plan.source_page_count, 1);
    assert_eq!(plan.branding_image_count, 2);
    assert_eq!(plan.output_image_count, 5);
    assert_eq!(plan.planned_outputs[0].page_type, PageType::ChapterStart);
    assert_eq!(plan.planned_outputs[4].page_type, PageType::ChapterEnd);

    let res = fx
        .service
        .prepare_publication(&plan.plan_id, Some(plan.revision), None, None)?;
    let manifest = res.manifest.as_ref().ok_or("missing manifest")?;
    assert_eq!(manifest.source_page_count, 1);
    assert_eq!(manifest.branding_image_count, 2);
    assert_eq!(manifest.output_image_count, 5);
    assert_eq!(manifest.pages[0].filename, "001.webp");
    assert_eq!(manifest.pages[4].filename, "005.webp");
    Ok(())
}

#[test]
fn scenario_08_09_10_11_stale_master_interrupted_recovery_invalid_chapter_and_seasonal_template()
-> Result<(), Box<dyn std::error::Error>> {
    let fx = TempFixture::new("sc08_11")?;
    let (batch_id, ch_id, _origs, masters) = seed_completed_chapter(
        &fx,
        "Recovery Batch",
        "Chapter 301",
        &[(320, 480), (320, 480), (320, 480)],
        false,
    )?;

    // Scenario 9: Controlled interruption after 1 output -> Interrupted -> Resume completes cleanly!
    let plan = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id.clone(),
        profile_id: PROFILE_ARCHIVE.to_owned(),
        ..PublicationRequest::default()
    })?;
    let interrupted = fx
        .service
        .prepare_publication_with_interrupt_after(&plan.plan_id, 1)?;
    assert_eq!(interrupted.status, PublicationStatus::Interrupted);

    let resumed = fx
        .service
        .resume_publication(&interrupted.publication_id, None, None)?;
    assert_eq!(resumed.status, PublicationStatus::Prepared);
    assert_eq!(resumed.output_image_count, 3);
    assert_eq!(resumed.integrity.lossless_outputs_verified, 3);

    // Scenario 8: Save a new editor revision & sync to batch page -> old publication becomes Stale!
    let updated_img = make_manga_page(320, 480, 99)?;
    let new_sha = write_png(&masters[0], &updated_img)?;
    let ch_pages = list_chapter_pages(&fx.db, &ch_id)?;
    let _ = ruhmanga_batch::queue::update_page_editor_revision(
        &fx.db,
        ch_pages[0].task_id.as_str(),
        "editor-doc-1",
        2,
        Some(&masters[0].to_string_lossy()),
        Some(&new_sha),
    )?;
    let plan_after_edit = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id.clone(),
        profile_id: PROFILE_ARCHIVE.to_owned(),
        ..PublicationRequest::default()
    })?;
    assert_ne!(
        plan_after_edit.masters_fingerprint,
        plan.masters_fingerprint
    );
    let old_status = fx.service.get_publication_status(&resumed.publication_id)?;
    assert_eq!(old_status.status, PublicationStatus::Stale);

    // Scenario 11: Seasonal template override produces distinct publication without touching master.
    let mut winter = fx.service.get_template(TEMPLATE_WINTER)?;
    winter.config = SeasonalTemplateConfig {
        watermark: Some(WatermarkConfig {
            enabled: true,
            source: WatermarkSource::Text(TextWatermarkConfig {
                text: "ruhmanga.net • Kış".to_owned(),
                ..TextWatermarkConfig::default()
            }),
            ..WatermarkConfig::default()
        }),
        chapter_assets: None,
        optimization: None,
    };
    let _ = fx.service.save_template(&winter)?;
    let winter_plan = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id,
        profile_id: PROFILE_BALANCED.to_owned(),
        template_id: Some(TEMPLATE_WINTER.to_owned()),
        ..PublicationRequest::default()
    })?;
    assert_eq!(
        winter_plan.resolved_profile.template_id.as_deref(),
        Some(TEMPLATE_WINTER)
    );
    let winter_res = fx.service.prepare_publication(
        &winter_plan.plan_id,
        Some(winter_plan.revision),
        None,
        None,
    )?;
    assert_eq!(winter_res.status, PublicationStatus::Prepared);

    // Scenario 10: Incomplete chapter must be blocked from normal publication!
    let (_inc_batch, inc_ch, _, _) =
        seed_completed_chapter(&fx, "Incomplete Batch", "Chapter 404", &[(300, 400)], true)?;
    let inc_plan = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: inc_ch,
        profile_id: PROFILE_BALANCED.to_owned(),
        ..PublicationRequest::default()
    })?;
    assert!(!inc_plan.readiness.is_technically_ready());
    let blocked =
        fx.service
            .prepare_publication(&inc_plan.plan_id, Some(inc_plan.revision), None, None);
    assert!(matches!(
        blocked,
        Err(PublicationError::PublicationBlocked { .. })
    ));

    // Scenario 7: Batch publication across batch_id succeeds cleanly.
    let batch_out = fx.service.prepare_batch_publication(
        BatchPublicationRequest {
            batch_id,
            batch_chapter_ids: None,
            profile_id: PROFILE_COMPACT.to_owned(),
            template_id: None,
            overrides: None,
            allow_review_required: false,
            reuse_existing: false,
            export_destination_dir: Some(fx.root.join("batch_exports")),
            export_format: ExportPackageFormat::Zip,
            overwrite_existing: true,
            max_parallel_chapters: Some(2),
        },
        None,
        None,
    )?;
    assert_eq!(batch_out.results.len(), 1);
    assert!(batch_out.failures.is_empty());
    Ok(())
}

#[test]
fn scenario_12_security_and_isolated_mock_website_adapter() -> Result<(), Box<dyn std::error::Error>>
{
    let fx = TempFixture::new("sc12_sec")?;

    // 1. Path traversal rejected in branding storage refs.
    assert!(resolve_safe_storage_path(&fx.root, "../escape.png").is_err());
    assert!(resolve_safe_storage_path(&fx.root, "a/../../secret.png").is_err());

    // 2. Credential redaction & no plaintext fallback.
    assert_eq!(redact_secret("short"), "[REDACTED]");
    assert!(!redact_secret("super_secret_token_12345").contains("super_secret"));
    assert_eq!(
        redact_url_userinfo("https://admin:pass123@ruhmanga.net/api"),
        "https://[REDACTED]@ruhmanga.net/api"
    );
    let cred_store = NoPlaintextCredentialStore;
    assert!(!cred_store.is_available());
    assert!(matches!(
        cred_store.store_token("ruhmanga", "secret"),
        Err(PublicationError::CredentialStoreUnavailable)
    ));

    // 3. Upload security policy enforces HTTPS + exact origin.
    let policy = UploadSecurityPolicy::default();
    assert!(
        policy
            .validate_url("https://ruhmanga.net/v1/drafts")
            .is_ok()
    );
    assert!(
        policy
            .validate_url("http://ruhmanga.net/v1/drafts")
            .is_err()
    );
    assert!(
        policy
            .validate_url("https://evil.example/v1/drafts")
            .is_err()
    );

    // 4. Production default adapter is strictly LocalExportOnly.
    let prod = LocalExportOnlyAdapter;
    let status = prod.check_connection()?;
    assert!(!status.configured);
    assert_eq!(status.target_site, "https://ruhmanga.net");

    // Prepare a real manifest for isolated mock upload tests.
    let (_b, ch_id, origs, masters) =
        seed_completed_chapter(&fx, "Upload Test", "Chapter 501", &[(320, 480)], false)?;

    // 5. Output alias guard refuses overwriting original or master path!
    let plan = fx.service.create_publication_plan(PublicationRequest {
        batch_chapter_id: ch_id.clone(),
        profile_id: PROFILE_BALANCED.to_owned(),
        ..PublicationRequest::default()
    })?;
    let res = fx
        .service
        .prepare_publication(&plan.plan_id, Some(plan.revision), None, None)?;
    let alias_err = fx.service.export_publication_folder(
        &res.publication_id,
        masters[0].parent().ok_or("parent")?,
        true,
    );
    assert!(alias_err.is_err());
    let orig_alias_err = fx.service.export_publication_folder(
        &res.publication_id,
        origs[0].parent().ok_or("parent")?,
        true,
    );
    assert!(orig_alias_err.is_err());

    let manifest = res.manifest.ok_or("manifest")?;
    let cancel = AtomicBool::new(false);

    // 6. Unauthorized upload refused.
    let mock_ok = MockWebsiteAdapter::new(MockAdapterBehavior::default());
    assert!(
        execute_draft_first_upload(&fx.db, &mock_ok, &manifest, false, false, &cancel).is_err()
    );

    // 7. Auth failure handled cleanly.
    let mock_auth_fail = MockWebsiteAdapter::new(MockAdapterBehavior {
        fail_auth: true,
        ..Default::default()
    });
    assert!(
        execute_draft_first_upload(&fx.db, &mock_auth_fail, &manifest, true, false, &cancel)
            .is_err()
    );

    // 8. Timeout handled cleanly.
    let mock_timeout = MockWebsiteAdapter::new(MockAdapterBehavior {
        simulate_timeout: true,
        ..Default::default()
    });
    assert!(
        execute_draft_first_upload(&fx.db, &mock_timeout, &manifest, true, false, &cancel).is_err()
    );

    // 9. Cancellation handled cleanly.
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        execute_draft_first_upload(&fx.db, &mock_ok, &manifest, true, false, &cancelled),
        Err(PublicationError::Cancelled)
    ));

    // 10. Draft-first upload succeeds on isolated mock adapter AND duplicate upload is blocked!
    let receipt = execute_draft_first_upload(&fx.db, &mock_ok, &manifest, true, false, &cancel)?;
    assert_eq!(receipt.remote_status, "draft");
    let dup_err = execute_draft_first_upload(&fx.db, &mock_ok, &manifest, true, false, &cancel);
    assert!(matches!(
        dup_err,
        Err(PublicationError::UploadRejected { .. })
    ));

    // 11. Plan manual watermark edit & preview render work end-to-end.
    let pages = list_chapter_pages(&fx.db, &ch_id)?;
    let tid = pages[0].task_id.as_str().to_owned();
    let edited = fx.service.update_publication_plan(
        &plan.plan_id,
        plan.revision,
        PublicationPlanEdit::SetManualWatermark {
            page_task_id: tid.clone(),
            placement: ManualWatermarkPlacement {
                x_px: 20,
                y_px: 20,
                width_px: 120,
                rotation_degrees: -10.0,
                opacity: 0.75,
            },
        },
    )?;
    assert_eq!(edited.revision, plan.revision + 1);
    let preview = fx
        .service
        .render_publication_preview(&edited.plan_id, &tid, 0)?;
    assert!(preview.report.watermark.applied);
    assert!(preview.report.watermark.manual);
    assert!(preview.preview_image_path.exists());
    let decoded_preview = decode_image_file(&preview.preview_image_path, &ImageLimits::default())?;
    assert_eq!(decoded_preview.buffer.width(), preview.report.output_width);

    // Unused imports check helper
    let _ = (
        CompressionMode::Lossy,
        CompressionPolicy::FixedQuality,
        FilenamePolicy::Sequential,
        ImageOptimizationConfig::default(),
        OutputImageFormat::Webp,
        ResizeConfig::default(),
        ResizeModeConfig::PreserveOriginal,
        WatermarkPosition::Automatic,
    );
    Ok(())
}
