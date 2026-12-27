//! Release benchmark harness for Task 008 (`ruhmanga-cleaner`):
//! 1. LaMa dynamic crop size scaling (`128x128`, `256x256`, `512x512`, `768x768`, `1024x1024`).
//! 2. Strategy comparison (`SolidFill`, `GradientReconstruction`, `ClassicalInpainting`, `LaMaAi`)
//!    against clean ground-truth backgrounds (MAE, MSE, PSNR, SSIM, latency).
//! 3. Auto vs AI-Only page cleaning comparison across realistic mixed pages (`10`, `25`, `50` regions)
//!    and long webtoon canvases (`800x1200`, `1080x1920`, `1080x10000`, `1080x30000`, `1080x50000`).

use std::collections::HashMap;
use std::time::Instant;

use ruhmanga_cleaner::{
    CleanerConfig, CleanerEngine, CleaningMode, CleaningStrategy, LamaInpainter, OcrCleanerImage,
    OcrCleanerInput, OcrCleanerRegion, TranslationCleanerInput, TranslationCleanerUnit,
    classical_inpaint_region, evaluate_ground_truth_metrics, gradient_reconstruct_region,
    solid_fill_region, verify_pixel_integrity,
};
use ruhmanga_detection::{
    DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion, DetectionResult,
    DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary, ImageRefSummary,
    ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{ImageBuffer, ImageSize, MaskBuffer, MaskKind, PixelFormat, PixelRect};
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{DEFAULT_INPAINTING_MODEL_ID, ModelRegistry, ModelStorage};
use ruhmanga_segmentation::{
    DetectionSourceRef, FreeTextPolicy, MaskPreset, PageMaskAssets, PostprocessOrder,
    RegionSegmentationStatus, SEGMENTATION_SCHEMA_VERSION, SegmentationExecutionSummary,
    SegmentationModelSummary, SegmentationRegionRecord, SegmentationResult, SegmentationStatistics,
    SegmentationTimingMs, SourceImageIdentity, ThresholdComparison,
};
use sysinfo::{Pid, ProcessesToUpdate, System};

fn current_rss_mib() -> f64 {
    let mut sys = System::new();
    let pid = Pid::from_u32(std::process::id());
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    sys.process(pid)
        .map_or(0.0, |p| (p.memory() as f64) / (1024.0 * 1024.0))
}

fn make_textured_crop_with_text(w: u32, h: u32) -> (ImageBuffer, ImageBuffer, MaskBuffer) {
    let size = ImageSize::new(w, h).ok().unwrap_or_else(|| unreachable!());
    let mut gt = vec![0u8; (w as usize) * (h as usize) * 3];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let idx = (y * (w as usize) + x) * 3;
            gt[idx] = (150 + (x * 70 / (w as usize))) as u8;
            gt[idx + 1] = (130 + (y * 60 / (h as usize))) as u8;
            gt[idx + 2] = (110 + ((x ^ y) & 15)) as u8;
        }
    }
    let gt_img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, gt.clone())
        .ok()
        .unwrap_or_else(|| unreachable!());

    let mut dirty = gt;
    let mut mask = vec![0u8; (w as usize) * (h as usize)];
    let mx0 = (w as usize) / 4;
    let mx1 = ((w as usize) * 3) / 4;
    let my0 = (h as usize) * 3 / 8;
    let my1 = (h as usize) * 5 / 8;
    for y in my0..my1 {
        for x in mx0..mx1 {
            if (x % 7 < 3) || (y % 9 < 3) {
                let idx = (y * (w as usize) + x) * 3;
                dirty[idx] = 15;
                dirty[idx + 1] = 15;
                dirty[idx + 2] = 15;
                mask[y * (w as usize) + x] = 255;
            }
        }
    }
    let dirty_img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, dirty)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let mask_buf = MaskBuffer::from_raw(size, MaskKind::Binary, mask)
        .ok()
        .unwrap_or_else(|| unreachable!());
    (gt_img, dirty_img, mask_buf)
}

#[allow(clippy::type_complexity)]
fn build_mixed_page(
    w: u32,
    h: u32,
    region_count: usize,
) -> (
    ImageBuffer,
    DetectionResult,
    SegmentationResult,
    OcrCleanerInput,
    TranslationCleanerInput,
    HashMap<String, (PixelRect, MaskBuffer)>,
) {
    let size = ImageSize::new(w, h).ok().unwrap_or_else(|| unreachable!());
    let mut rgb = vec![245u8; (w as usize) * (h as usize) * 3];
    let mut det_regions = Vec::new();
    let mut seg_regions = Vec::new();
    let mut ocr_regions = Vec::new();
    let mut tr_units = Vec::new();
    let mut masks = HashMap::new();

    // Realistic manga/webtoon distribution: 70% solid speech bubbles, 15% smooth gradient boxes, 15% textured artwork!
    let step_y = ((h.saturating_sub(140)) / (region_count.max(1) as u32)).max(90);
    for i in 0..region_count {
        let bx = 80 + ((i as u32 * 137) % w.saturating_sub(320).max(1));
        let by = 40 + ((i as u32) * step_y).min(h.saturating_sub(120));
        let bw = 140u32;
        let bh = 70u32;

        let kind = i % 20;
        for y in by..(by + bh).min(h) {
            for x in bx..(bx + bw).min(w) {
                let idx = ((y as usize) * (w as usize) + (x as usize)) * 3;
                if kind < 14 {
                    // Solid off-white or pale colored bubble
                    rgb[idx] = 248;
                    rgb[idx + 1] = 246;
                    rgb[idx + 2] = 241;
                } else if kind < 17 {
                    // Smooth gradient panel
                    let dx = (x - bx) as u8;
                    let dy = (y - by) as u8;
                    rgb[idx] = 40u8.saturating_add(dx / 2);
                    rgb[idx + 1] = 90u8.saturating_add(dy);
                    rgb[idx + 2] = 170u8.saturating_add(dx / 3);
                } else {
                    // Textured artwork (screentone + diagonal lines)
                    let pat = if ((x + y) % 2 == 0) || ((x + 2 * y) % 9 == 0) {
                        215u8
                    } else {
                        115u8
                    };
                    rgb[idx] = pat;
                    rgb[idx + 1] = pat.saturating_sub(15);
                    rgb[idx + 2] = pat.saturating_sub(25);
                }
            }
        }

        // Paint dark text strokes inside inner [bx+28..bx+112, by+20..by+50]
        let mx0 = bx + 28;
        let my0 = by + 20;
        let mw = 84u32;
        let mh = 30u32;
        let mut lmask = vec![0u8; (mw as usize) * (mh as usize)];
        for ly in 0..mh as usize {
            for lx in 0..mw as usize {
                if (lx % 6 < 3) || (ly % 8 < 2) {
                    let gx = (mx0 as usize) + lx;
                    let gy = (my0 as usize) + ly;
                    let idx = (gy * (w as usize) + gx) * 3;
                    rgb[idx] = 15;
                    rgb[idx + 1] = 15;
                    rgb[idx + 2] = 15;
                    lmask[ly * (mw as usize) + lx] = 255;
                }
            }
        }

        let det_id = format!("det-{:04}", i + 1);
        let seg_id = format!("seg-{:04}", i + 1);
        let ocr_id = format!("ocr-{:04}", i + 1);
        let tr_id = format!("tr-{:04}", i + 1);
        let bbox = DetectionBBox::new(
            f64::from(mx0),
            f64::from(my0),
            f64::from(mx0 + mw),
            f64::from(my0 + mh),
        )
        .ok()
        .unwrap_or_else(|| unreachable!());

        det_regions.push(DetectionRegion {
            id: det_id.clone(),
            class: DetectionClass::TextInBubble,
            raw_class_id: DetectionClass::TextInBubble.rtdetr_id(),
            confidence: 0.96,
            bbox,
            source_tile_id: None,
            model_id: "bench-det".to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: Some(i),
            review_required: false,
            review_reasons: Vec::new(),
        });
        seg_regions.push(SegmentationRegionRecord {
            region_id: seg_id.clone(),
            source_detection_id: det_id.clone(),
            source_class: DetectionClass::TextInBubble,
            parent_bubble_id: None,
            status: RegionSegmentationStatus::Segmented,
            automatic_cleaning_eligible: true,
            original_bbox: bbox,
            expanded_crop_rect: None,
            actual_mask_rect: None,
            sub_crop_count: 1,
            model_id: "bench-seg".to_owned(),
            model_revision: "rev".to_owned(),
            model_sha256: "0".repeat(64),
            threshold_used: 0.5,
            preset_used: MaskPreset::Balanced,
            mask: None,
            raw_mask: None,
            debug_artifacts: None,
            quality: None,
            error: None,
            skip_reason: None,
            processing_ms: 0.0,
        });
        ocr_regions.push(OcrCleanerRegion {
            ocr_region_id: ocr_id.clone(),
            source_detection_id: det_id.clone(),
            source_segmentation_id: Some(seg_id.clone()),
            parent_bubble_id: None,
            status: "recognized".to_owned(),
            raw_text: "TEST".to_owned(),
            normalized_text: "TEST".to_owned(),
            quality: None,
        });
        tr_units.push(TranslationCleanerUnit {
            translation_id: tr_id,
            source_ocr_id: ocr_id,
            source_detection_id: det_id,
            source_segmentation_id: Some(seg_id.clone()),
            parent_bubble_id: None,
            status: "success".to_owned(),
            requires_review: false,
            raw_source_text: "TEST".to_owned(),
            effective_source_text: "TEST".to_owned(),
            translated_text: Some("DENEME".to_owned()),
            quality: None,
        });
        let rect = PixelRect::from_edges(mx0, my0, mx0 + mw, my0 + mh)
            .ok()
            .unwrap_or_else(|| unreachable!());
        let mb = MaskBuffer::from_raw(
            ImageSize::new(rect.width(), rect.height())
                .ok()
                .unwrap_or_else(|| unreachable!()),
            MaskKind::Binary,
            lmask,
        )
        .ok()
        .unwrap_or_else(|| unreachable!());
        masks.insert(seg_id, (rect, mb));
    }

    let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, rgb)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let fp = compute_image_fingerprint(&img);
    let det = DetectionResult {
        schema_version: 1,
        image: ImageRefSummary {
            width: w,
            height: h,
            source_fingerprint: Some(fp.clone()),
        },
        model: ModelRefSummary {
            id: "bench-det".to_owned(),
            revision: "rev".to_owned(),
            sha256: "0".repeat(64),
            architecture: "RT-DETR".to_owned(),
        },
        execution: ExecutionSummary {
            requested_device: "cpu".to_owned(),
            effective_provider: "Cpu".to_owned(),
            fallback_reason: None,
            tile_mode_requested: DetectionTileMode::FullImage,
            tile_mode_effective: DetectionTileMode::FullImage,
            tile_count: 1,
            reading_order_mode: ReadingOrderMode::Webtoon,
        },
        config: DetectionConfig::default(),
        statistics: DetectionStatistics::default(),
        timing_ms: DetectionTimingMs::default(),
        tiles: Vec::new(),
        regions: det_regions,
    };
    let seg = SegmentationResult {
        schema_version: SEGMENTATION_SCHEMA_VERSION,
        image: SourceImageIdentity {
            width: w,
            height: h,
            pixel_format: "Rgb8".to_owned(),
            image_fingerprint_sha256: fp.clone(),
            detection_fingerprint_verified: true,
        },
        detection_source: DetectionSourceRef {
            detection_schema_version: 1,
            detector_model_id: "bench-det".to_owned(),
            detector_model_revision: "rev".to_owned(),
            total_detection_regions: det.regions.len(),
        },
        model: SegmentationModelSummary {
            id: "bench-seg".to_owned(),
            revision: "rev".to_owned(),
            sha256: "0".repeat(64),
            architecture: "UNet".to_owned(),
            license: "MIT".to_owned(),
            input_size: 384,
        },
        execution: SegmentationExecutionSummary {
            requested_device: "cpu".to_owned(),
            effective_provider: "Cpu".to_owned(),
            fallback_reason: None,
            threshold: 0.5,
            threshold_comparison: ThresholdComparison::GreaterThan,
            postprocess_order: PostprocessOrder::default(),
            preset: MaskPreset::Balanced,
            free_text_policy: FreeTextPolicy::default(),
        },
        statistics: SegmentationStatistics::default(),
        timing_ms: SegmentationTimingMs::default(),
        page_masks: PageMaskAssets::default(),
        regions: seg_regions,
    };
    let ocr = OcrCleanerInput {
        schema_version: 1,
        image: OcrCleanerImage {
            width: w,
            height: h,
            image_fingerprint_sha256: fp.clone(),
        },
        regions: ocr_regions,
    };
    let tr = TranslationCleanerInput {
        schema_version: 1,
        source: None,
        source_image_fingerprint: Some(fp),
        source_image_width: Some(w),
        source_image_height: Some(h),
        units: tr_units,
    };
    (img, det, seg, ocr, tr, masks)
}

fn main() {
    println!("=== RuhManga Task 008 Release Cleaner Benchmarks (CPU EP) ===");
    println!("Initial host RSS: {:.1} MiB\n", current_rss_mib());

    let registry = ModelRegistry::load_builtin()
        .ok()
        .unwrap_or_else(|| unreachable!());
    let storage = ModelStorage::resolve(None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    let manifest = registry
        .get(DEFAULT_INPAINTING_MODEL_ID)
        .ok()
        .unwrap_or_else(|| unreachable!())
        .clone();

    let mut inp_cfg = CleanerConfig::default().inpainting;
    inp_cfg.device = ComputeDevice::Cpu;
    inp_cfg.max_tile_size = 1024;
    inp_cfg.max_tile_pixels = 1024 * 1024;

    let mut lama = LamaInpainter::load(&manifest, &storage, inp_cfg, None)
        .ok()
        .unwrap_or_else(|| unreachable!());
    println!(
        "LaMa model loaded: {} ({}) | load_ms={:.2} | RSS={:.1} MiB\n",
        manifest.model_id,
        &manifest.revision[..12],
        lama.load_ms(),
        current_rss_mib()
    );

    // 1. Dynamic LaMa crop size scaling (Phase AI)
    println!(
        "--- 1. LaMa Dynamic Crop Scaling (CPU, 3 warm iters for <=512, 1 iter for >=768) ---"
    );
    for side in [128u32, 256, 512, 768, 1024] {
        let (gt, dirty, mask) = make_textured_crop_with_text(side, side);
        let iters = if side <= 512 { 3 } else { 1 };
        let mut times = Vec::with_capacity(iters);
        let mut last_out = None;
        for _ in 0..iters {
            let res = lama
                .inpaint_single_crop(&dirty, &mask)
                .ok()
                .unwrap_or_else(|| unreachable!());
            times.push(res.inference_ms);
            last_out = Some(res.reconstructed_crop);
        }
        times.sort_by(f64::total_cmp);
        let med = times[times.len() / 2];
        let out_img = last_out.unwrap_or_else(|| unreachable!());
        let metrics = evaluate_ground_truth_metrics(&gt, &out_img, &mask)
            .ok()
            .unwrap_or_else(|| unreachable!());
        println!(
            "  {:4}x{:<4}: median={:8.2} ms | masked_MAE={:5.2} PSNR={:5.2} dB SSIM={:.4} outside_diff={} | RSS={:.1} MiB",
            side,
            side,
            med,
            metrics.masked_mae,
            metrics.masked_psnr_db,
            metrics.masked_ssim,
            metrics.outside_mask_changed_pixels,
            current_rss_mib()
        );
    }

    // 2. Method comparison on 256x256 synthetic backgrounds (Solid, Gradient, Textured)
    println!("\n--- 2. Strategy Comparison (256x256 ground truth) ---");
    let (gt_tex, dirty_tex, mask_tex) = make_textured_crop_with_text(256, 256);
    let excl_tex = mask_tex.dilate(1).ok().unwrap_or_else(|| unreachable!());
    for (name, strat) in [
        ("SolidFill(median)", CleaningStrategy::SolidFill),
        (
            "GradientReconstruct",
            CleaningStrategy::GradientReconstruction,
        ),
        ("ClassicalHarmonic", CleaningStrategy::ClassicalInpainting),
        ("LaMaAI(FP32)", CleaningStrategy::LaMaAi),
    ] {
        let t = Instant::now();
        let res_img = match strat {
            CleaningStrategy::SolidFill => {
                solid_fill_region(&dirty_tex, &mask_tex, [185, 160, 118])
                    .ok()
                    .unwrap_or_else(|| unreachable!())
            }
            CleaningStrategy::GradientReconstruction => {
                gradient_reconstruct_region(&dirty_tex, &mask_tex, &excl_tex, 50.0)
                    .ok()
                    .unwrap_or_else(|| unreachable!())
                    .crop
            }
            CleaningStrategy::ClassicalInpainting => {
                classical_inpaint_region(&dirty_tex, &mask_tex, &excl_tex, 60, None)
                    .ok()
                    .unwrap_or_else(|| unreachable!())
            }
            CleaningStrategy::LaMaAi => {
                lama.inpaint_single_crop(&dirty_tex, &mask_tex)
                    .ok()
                    .unwrap_or_else(|| unreachable!())
                    .reconstructed_crop
            }
            _ => unreachable!(),
        };
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let m = evaluate_ground_truth_metrics(&gt_tex, &res_img, &mask_tex)
            .ok()
            .unwrap_or_else(|| unreachable!());
        println!(
            "  {:20}: {:7.2} ms | MAE={:5.2} PSNR={:5.2} dB SSIM={:.4} bnd_MAE={:5.2} outside_diff={}",
            name,
            ms,
            m.masked_mae,
            m.masked_psnr_db,
            m.masked_ssim,
            m.boundary_mae,
            m.outside_mask_changed_pixels
        );
    }

    // 3. Auto vs AI-Only page comparison (10 and 25 mixed regions on 1080x1920)
    println!("\n--- 3. Auto Strategy vs AI-Only Comparison (1080x1920 mixed manga page) ---");
    for n_regions in [10usize, 25] {
        let (img, det, seg, ocr, tr, masks) = build_mixed_page(1080, 1920, n_regions);
        for (label, mode) in [
            ("AUTO", CleaningMode::Auto),
            ("AI_ONLY", CleaningMode::AiOnly),
        ] {
            let mut cfg = CleanerConfig {
                mode,
                save_patches: false,
                ..CleanerConfig::default()
            };
            cfg.inpainting.device = ComputeDevice::Cpu;
            let mut engine = CleanerEngine::new(
                cfg,
                ModelRegistry::load_builtin()
                    .ok()
                    .unwrap_or_else(|| unreachable!()),
                ModelStorage::resolve(None)
                    .ok()
                    .unwrap_or_else(|| unreachable!()),
                None,
            )
            .ok()
            .unwrap_or_else(|| unreachable!());
            let out = engine
                .clean_page(&img, None, &det, &seg, None, &ocr, &tr, None, Some(&masks))
                .ok()
                .unwrap_or_else(|| unreachable!());
            let st = &out.result.statistics;
            let tm = &out.result.timing_ms;
            println!(
                "  {:2} regions [{:7}]: total={:8.1} ms (model_load={:6.1} lama={:7.1} classical={:5.1}) | solid={} grad={} lama={} | outside_diff={}",
                n_regions,
                label,
                tm.total_ms,
                tm.model_load_ms,
                tm.lama_inference_ms,
                tm.classical_cleaning_ms,
                st.solid_fill_regions,
                st.gradient_regions,
                st.lama_ai_regions,
                out.result.pixel_integrity.outside_mask_changed_pixels
            );
        }
    }

    // 4. Long Webtoon Canvas Scaling (`800x1200`, `1080x1920`, `1080x10000`, `1080x30000`, `1080x50000`)
    println!("\n--- 4. Page & Long Webtoon Canvas Scaling (Auto Mode, Bounded Region Crops) ---");
    for (w, h, n_reg) in [
        (800u32, 1200u32, 10usize),
        (1080, 1920, 15),
        (1080, 10_000, 25),
        (1080, 30_000, 50),
        (1080, 50_000, 100),
    ] {
        let (img, det, seg, ocr, tr, masks) = build_mixed_page(w, h, n_reg);
        let mut cfg = CleanerConfig {
            mode: CleaningMode::Auto,
            save_patches: false,
            ..CleanerConfig::default()
        };
        cfg.inpainting.device = ComputeDevice::Cpu;
        let mut engine = CleanerEngine::new(
            cfg,
            ModelRegistry::load_builtin()
                .ok()
                .unwrap_or_else(|| unreachable!()),
            ModelStorage::resolve(None)
                .ok()
                .unwrap_or_else(|| unreachable!()),
            None,
        )
        .ok()
        .unwrap_or_else(|| unreachable!());
        let out = engine
            .clean_page(&img, None, &det, &seg, None, &ocr, &tr, None, Some(&masks))
            .ok()
            .unwrap_or_else(|| unreachable!());
        let st = &out.result.statistics;
        let tm = &out.result.timing_ms;
        let pi = verify_pixel_integrity(&img, &out.cleaned_image, &out.effective_mask, None)
            .ok()
            .unwrap_or_else(|| unreachable!());
        println!(
            "  {:4}x{:<5} ({:3} reg): total={:8.1} ms ({:5.1} reg/s) | solid={:2} grad={:2} lama={:2} | outside_diff={} | RSS={:.1} MiB",
            w,
            h,
            n_reg,
            tm.total_ms,
            (n_reg as f64) / (tm.total_ms / 1000.0).max(1e-6),
            st.solid_fill_regions,
            st.gradient_regions,
            st.lama_ai_regions,
            pi.outside_mask_changed_pixels,
            current_rss_mib()
        );
    }
}
