//! Release-mode benchmark and real chapter publication artifact generator for Task 016
//! (Phases AX, AY, AZ).
//!
//! Run with:
//! `cargo run --release -p ruhmanga-publication --example task016_benchmark`

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ruhmanga_batch::queue::{
    NewBatchChapter, NewBatchPage, NewBatchSpec, claim_next_eligible_task, complete_claimed_task,
    insert_new_batch, list_batch_chapters,
};
use ruhmanga_batch::state::{BatchStatus, GroupingSource, QueuePriority, QueueStatus};
use ruhmanga_batch::{BatchChapterId, BatchConfig, BatchId, CompletePageOutcome, PageTaskId};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, PixelRect, PngCompression,
    SaveOptions, decode_image_file, save_image_file,
};
use ruhmanga_publication::optimization::optimize_image;
use ruhmanga_publication::slicing::{extract_slice_buffer, plan_slices, verify_slice_coverage};
use ruhmanga_publication::{
    AssetType, ChapterAssetsConfig, ChapterEndConfig, ChapterEndPlacement, CompressionMode,
    CompressionPolicy, CoordinateTransform, ExportPackageFormat, ImageOptimizationConfig,
    OutputImageFormat, PROFILE_BALANCED, PngEffort, PublicationExportTarget,
    PublicationProfilePatch, PublicationRequest, PublicationService, PublicationWorkspacePaths,
    SliceConfig, SliceMode,
};
use ruhmanga_storage::{StorageConfig, StorageDatabase, sha256_file_hex};
use serde::Serialize;

#[derive(Serialize)]
struct FormatRow {
    category: String,
    format_label: String,
    quality: Option<u8>,
    width: u32,
    height: u32,
    input_png_bytes: u64,
    output_bytes: u64,
    reduction_pct: f64,
    encode_ms: f64,
    decode_ms: f64,
    full_psnr_db: f64,
    full_ssim: f64,
    lossless_exact: Option<bool>,
}

#[derive(Serialize)]
struct StressRow {
    scenario: String,
    pages: usize,
    width: u32,
    height: u32,
    total_output_bytes: u64,
    total_ms: f64,
    ms_per_page: f64,
    slice_count: usize,
    ai_models_initialized: u32,
}

#[derive(Serialize)]
struct RealChapterRow {
    chapter: String,
    source_pages: usize,
    output_images: usize,
    branding_images: usize,
    master_total_bytes: u64,
    final_total_bytes: u64,
    zip_bytes: u64,
    size_reduction_pct: f64,
    duration_ms: u64,
    zip_verified: bool,
    masters_unchanged: bool,
    originals_unchanged: bool,
    ai_stages_executed: u32,
    zip_path: String,
    manifest_path: String,
}

#[derive(Serialize)]
struct BenchmarkBundle {
    format_comparison: Vec<FormatRow>,
    stress_tests: Vec<StressRow>,
    real_chapters: Vec<RealChapterRow>,
}

fn make_bw_manga(w: u32, h: u32) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut data = vec![245u8; (w * h * 3) as usize];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 3) as usize;
            let border = x < 24 || x >= w - 24 || y < 24 || y >= h - 24 || (y % 300 < 6);
            let screentone = x > w / 2 && y > h / 3 && ((x + y) % 4 == 0);
            let v = if border {
                18
            } else if screentone {
                110
            } else {
                248
            };
            data[off] = v;
            data[off + 1] = v;
            data[off + 2] = v;
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, h)?,
        PixelFormat::Rgb8,
        data,
    )?)
}

fn make_color_manhwa(w: u32, h: u32) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    let mut state: u64 = 0x1234_5678_9ABC_DEF0;
    for y in 0..h {
        for x in 0..w {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let n = ((state >> 58) as i16) - 32;
            let r = (((x * 220) / w.max(1)) as i16 + n / 3 + 20).clamp(0, 255) as u8;
            let g = (((y * 200) / h.max(1)) as i16 - n / 4 + 30).clamp(0, 255) as u8;
            let b = ((((x + y) * 180) / (w + h).max(1)) as i16 + 40).clamp(0, 255) as u8;
            data.extend_from_slice(&[r, g, b]);
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, h)?,
        PixelFormat::Rgb8,
        data,
    )?)
}

fn make_gradient_bg(w: u32, h: u32) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let r = ((x * 255) / w.max(1)) as u8;
            let g = ((y * 255) / h.max(1)) as u8;
            let b = (255 - ((y * 200) / h.max(1))) as u8;
            data.extend_from_slice(&[r, g, b]);
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, h)?,
        PixelFormat::Rgb8,
        data,
    )?)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_root = PathBuf::from("outputs").join("task016_review");
    fs::create_dir_all(&out_root)?;
    let limits = ImageLimits::default();

    // 1. Format & Quality Comparison Matrix across Real Master + B&W Manga + Colored Manhwa + Gradient
    let real_ch101_p1 =
        PathBuf::from("outputs/task015_review/real_translated_pages/Chapter_101/001.png");
    let mut samples: Vec<(String, ImageBuffer)> = Vec::new();
    if real_ch101_p1.exists() {
        let dec = decode_image_file(&real_ch101_p1, &limits)?;
        samples.push(("Real Translated Master (Ch101 p001)".to_owned(), dec.buffer));
    }
    samples.push((
        "B&W Manga + Screentone (1080x1600)".to_owned(),
        make_bw_manga(1080, 1600)?,
    ));
    samples.push((
        "Colored Manhwa Artwork (1080x1600)".to_owned(),
        make_color_manhwa(1080, 1600)?,
    ));
    samples.push((
        "Smooth Gradient (1080x1600)".to_owned(),
        make_gradient_bg(1080, 1600)?,
    ));

    let configs: Vec<(&str, ImageOptimizationConfig)> = vec![
        (
            "PNG (Default)",
            ImageOptimizationConfig {
                format: OutputImageFormat::Png,
                mode: CompressionMode::Lossless,
                policy: CompressionPolicy::FixedQuality,
                png_effort: PngEffort::Default,
                ..Default::default()
            },
        ),
        (
            "Optimized PNG (Best)",
            ImageOptimizationConfig {
                format: OutputImageFormat::Png,
                mode: CompressionMode::Lossless,
                policy: CompressionPolicy::FixedQuality,
                png_effort: PngEffort::Best,
                ..Default::default()
            },
        ),
        (
            "Lossless WebP",
            ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossless,
                policy: CompressionPolicy::FixedQuality,
                ..Default::default()
            },
        ),
        (
            "WebP q75",
            ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 75,
                min_quality: 75,
                ..Default::default()
            },
        ),
        (
            "WebP q80",
            ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 80,
                min_quality: 80,
                ..Default::default()
            },
        ),
        (
            "WebP q85",
            ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 85,
                min_quality: 85,
                ..Default::default()
            },
        ),
        (
            "WebP q90",
            ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 90,
                min_quality: 90,
                ..Default::default()
            },
        ),
        (
            "WebP q95",
            ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 95,
                min_quality: 95,
                ..Default::default()
            },
        ),
        (
            "JPEG q85",
            ImageOptimizationConfig {
                format: OutputImageFormat::Jpeg,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 85,
                min_quality: 85,
                ..Default::default()
            },
        ),
    ];

    let mut format_rows = Vec::new();
    for (cat, img) in &samples {
        let base_png = optimize_image(img, &configs[0].1, &[], &limits)?;
        let base_bytes = base_png.bytes.len() as u64;
        for (label, cfg) in &configs {
            let opt = optimize_image(img, cfg, &[], &limits)?;
            let out_bytes = opt.bytes.len() as u64;
            let red = ((base_bytes as f64 - out_bytes as f64) / base_bytes.max(1) as f64) * 100.0;
            format_rows.push(FormatRow {
                category: cat.clone(),
                format_label: (*label).to_owned(),
                quality: opt.encoding.quality,
                width: img.width(),
                height: img.height(),
                input_png_bytes: base_bytes,
                output_bytes: out_bytes,
                reduction_pct: red,
                encode_ms: opt.encoding.encode_ms,
                decode_ms: opt.encoding.decode_verify_ms,
                full_psnr_db: opt.quality.full_psnr_db,
                full_ssim: opt.quality.full_ssim,
                lossless_exact: opt.quality.lossless_exact,
            });
        }
    }

    // 2. Stress Tests: 10, 30, 100, 300 pages + 1080x50000 long webtoon slicing & WebP encoding
    let mut stress_rows = Vec::new();
    let stress_page = make_color_manhwa(800, 1200)?;
    let stress_cfg = ImageOptimizationConfig {
        format: OutputImageFormat::Webp,
        mode: CompressionMode::Lossy,
        policy: CompressionPolicy::FixedQuality,
        quality: 85,
        min_quality: 85,
        ..Default::default()
    };
    for count in [10usize, 30, 100, 300] {
        let t0 = Instant::now();
        let mut total_bytes = 0u64;
        for _ in 0..count {
            let opt = optimize_image(&stress_page, &stress_cfg, &[], &limits)?;
            total_bytes += opt.bytes.len() as u64;
        }
        let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
        stress_rows.push(StressRow {
            scenario: format!("Chapter Stress ({count} pages @ 800x1200 WebP q85)"),
            pages: count,
            width: 800,
            height: 1200,
            total_output_bytes: total_bytes,
            total_ms: elapsed,
            ms_per_page: elapsed / count as f64,
            slice_count: count,
            ai_models_initialized: 0,
        });
    }

    // Long Webtoon 1080x50000 EncoderAware Slicing + Full WebP q85 Encode
    {
        let t0 = Instant::now();
        let long_img = make_bw_manga(1080, 50_000)?;
        let slice_cfg = SliceConfig {
            enabled: true,
            mode: SliceMode::EncoderAware,
            max_height_px: 12_500,
            min_slice_height_px: 128,
            boundary_search_radius_px: 180,
        };
        let plans = plan_slices(
            1080,
            50_000,
            &slice_cfg,
            OutputImageFormat::Webp,
            &[],
            None,
            Some(&long_img),
            CoordinateTransform::identity(),
        )?;
        verify_slice_coverage(1080, 50_000, &plans)?;
        let mut total_bytes = 0u64;
        for p in &plans {
            let buf = extract_slice_buffer(&long_img, p)?;
            let opt = optimize_image(&buf, &stress_cfg, &[], &limits)?;
            total_bytes += opt.bytes.len() as u64;
        }
        let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
        stress_rows.push(StressRow {
            scenario: "Long Webtoon 1080x50000 EncoderAware Slice + WebP q85".to_owned(),
            pages: 1,
            width: 1080,
            height: 50_000,
            total_output_bytes: total_bytes,
            total_ms: elapsed,
            ms_per_page: elapsed,
            slice_count: plans.len(),
            ai_models_initialized: 0,
        });
    }

    // 3. Real Chapter Publication on Task 015 Verified Translated Masters (`Chapter_101` & `Chapter_102`)
    let work_dir = out_root.join("runtime_workspace");
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir)?;
    let db = Arc::new(StorageDatabase::open(StorageConfig::under_root(
        &work_dir, "0.1.0",
    ))?);
    let svc = PublicationService::new(
        Arc::clone(&db),
        PublicationWorkspacePaths::under_root(&work_dir, None),
    )?;

    // Create a clean real chapter-end PNG branding asset for review artifacts
    let end_asset_src = out_root.join("chapter_end_asset.png");
    let end_buf = make_gradient_bg(600, 220)?;
    let mut png_opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Best,
    });
    png_opts.overwrite = true;
    let _ = save_image_file(&end_buf, &end_asset_src, None, &png_opts, &limits)?;
    let imported_end = svc.import_branding_asset(
        &end_asset_src,
        AssetType::ChapterEnd,
        Some("RuhManga Bölüm Sonu"),
        None,
        None,
    )?;

    let mut real_chapters = Vec::new();
    for (ch_idx, ch_dir_name) in ["Chapter_101", "Chapter_102"].iter().enumerate() {
        let src_dir =
            PathBuf::from("outputs/task015_review/real_translated_pages").join(ch_dir_name);
        if !src_dir.exists() {
            continue;
        }
        let mut page_files: Vec<PathBuf> = fs::read_dir(&src_dir)?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_file())
            .collect();
        page_files.sort();
        if page_files.is_empty() {
            continue;
        }

        let mut new_pages = Vec::new();
        for (i, pf) in page_files.iter().enumerate() {
            let (sha, size) = sha256_file_hex(pf)?;
            let dec = decode_image_file(pf, &limits)?;
            new_pages.push(NewBatchPage {
                task_id: PageTaskId::generate(),
                page_id: None,
                page_order: (i as i64) + 1,
                explicit_order: (i as i64) + 1,
                priority: QueuePriority::Normal,
                source_kind: "image".to_owned(),
                source_origin: pf.to_string_lossy().into_owned(),
                source_staged_path: pf.to_string_lossy().into_owned(),
                source_file_name: pf
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("page.png")
                    .to_owned(),
                source_sha256: sha,
                source_size_bytes: size,
                image_width: dec.buffer.width(),
                image_height: dec.buffer.height(),
                image_format: "png".to_owned(),
                max_attempts: 3,
            });
        }
        let batch = insert_new_batch(
            &db,
            &NewBatchSpec {
                batch_id: BatchId::generate(),
                name: format!("Real Review {ch_dir_name}"),
                series_id: None,
                source_import_id: None,
                status: BatchStatus::Running,
                config: BatchConfig::default(),
                pipeline_config_json: "{}".to_owned(),
                hardware_profile: "Balanced".to_owned(),
                quality_preset: "Balanced".to_owned(),
                context_policy_json: "{}".to_owned(),
                priority: QueuePriority::Normal,
                explicit_order: (ch_idx as i64) + 1,
                chapters: vec![NewBatchChapter {
                    batch_chapter_id: BatchChapterId::generate(),
                    chapter_id: None,
                    chapter_label: ch_dir_name.replace('_', " "),
                    group_label: (*ch_dir_name).to_owned(),
                    grouping_source: GroupingSource::Folder,
                    grouping_ambiguous: false,
                    chronological_order: ((ch_idx as i64) + 1) * 100,
                    explicit_order: (ch_idx as i64) + 1,
                    priority: QueuePriority::Normal,
                    pages: new_pages,
                }],
            },
        )?;
        let locked = std::collections::HashSet::new();
        for pf in &page_files {
            let claimed =
                claim_next_eligible_task(&db, batch.batch_id.as_str(), "bench", 60_000, &locked)?
                    .ok_or("claim")?;
            let (sha, _) = sha256_file_hex(pf)?;
            complete_claimed_task(
                &db,
                claimed.task.task_id.as_str(),
                &claimed.claim_token,
                &claimed.attempt.attempt_id,
                &CompletePageOutcome {
                    status: QueueStatus::Completed,
                    pipeline_job_id: None,
                    last_checkpoint_ref: None,
                    context_snapshot_id: None,
                    output_path: Some(pf.to_string_lossy().into_owned()),
                    output_sha256: Some(sha),
                    output_revision: 1,
                    review_required: false,
                    review_reasons: Vec::new(),
                    elapsed_ms: 1.0,
                    processed_regions: 1,
                    stage_cache_hits: 0,
                    stage_executions: 1,
                    model_load_ms: 0.0,
                    model_load_count: 0,
                    stages_json: "{}".to_owned(),
                },
            )?;
        }
        let chs = list_batch_chapters(&db, batch.batch_id.as_str())?;
        let bch_id = chs[0].batch_chapter_id.as_str().to_owned();

        let export_dir = out_root.join("real_publications");
        let plan = svc.create_publication_plan(PublicationRequest {
            batch_chapter_id: bch_id,
            profile_id: PROFILE_BALANCED.to_owned(),
            overrides: Some(PublicationProfilePatch {
                chapter_assets: Some(ChapterAssetsConfig {
                    chapter_start: None,
                    chapter_end: Some(ChapterEndConfig {
                        enabled: true,
                        asset_id: Some(imported_end.asset.asset_id.clone()),
                        asset_revision: Some(imported_end.asset.revision),
                        placement: ChapterEndPlacement::AppendAsSeparatePage,
                        ..ChapterEndConfig::default()
                    }),
                    credits: Vec::new(),
                }),
                ..PublicationProfilePatch::default()
            }),
            export: Some(PublicationExportTarget {
                destination_dir: export_dir,
                format: ExportPackageFormat::FolderAndZip,
                zip_filename: Some(format!("RuhManga_{ch_dir_name}.zip")),
                overwrite_existing: true,
            }),
            ..PublicationRequest::default()
        })?;
        let res = svc.prepare_publication(&plan.plan_id, Some(plan.revision), None, None)?;
        let ver = svc.verify_publication_package(&res.publication_id)?;

        // Save verification report & integrity report as review artifacts
        fs::write(
            out_root.join(format!("{ch_dir_name}_archive_verification.json")),
            serde_json::to_vec_pretty(&ver)?,
        )?;
        fs::write(
            out_root.join(format!("{ch_dir_name}_pixel_integrity.json")),
            serde_json::to_vec_pretty(&res.integrity)?,
        )?;

        let zip_path = res.output_zip.clone().unwrap_or_default();
        let zip_bytes = if Path::new(&zip_path).exists() {
            fs::metadata(&zip_path)?.len()
        } else {
            0
        };
        let red_pct = if res.master_total_bytes > 0 {
            ((res.master_total_bytes as f64 - res.final_total_bytes as f64)
                / res.master_total_bytes as f64)
                * 100.0
        } else {
            0.0
        };
        real_chapters.push(RealChapterRow {
            chapter: (*ch_dir_name).to_owned(),
            source_pages: res.source_page_count,
            output_images: res.output_image_count,
            branding_images: res.branding_image_count,
            master_total_bytes: res.master_total_bytes,
            final_total_bytes: res.final_total_bytes,
            zip_bytes,
            size_reduction_pct: red_pct,
            duration_ms: res.duration_ms,
            zip_verified: ver.verified,
            masters_unchanged: res.integrity.masters_verified_unchanged,
            originals_unchanged: res.integrity.originals_verified_unchanged,
            ai_stages_executed: res.integrity.ai_pipeline_stages_executed,
            zip_path,
            manifest_path: res.manifest_path.unwrap_or_default(),
        });
    }

    let bundle = BenchmarkBundle {
        format_comparison: format_rows,
        stress_tests: stress_rows,
        real_chapters,
    };
    let report_path = out_root.join("performance_and_size_benchmark.json");
    fs::write(&report_path, serde_json::to_vec_pretty(&bundle)?)?;
    println!("{}", serde_json::to_string_pretty(&bundle)?);
    let _ = PixelRect::from_xywh(0, 0, 1, 1);
    Ok(())
}
