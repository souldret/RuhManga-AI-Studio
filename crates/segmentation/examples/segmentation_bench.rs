//! Release benchmark harness for `ruhmanga-segmentation` (`comic-text-mask-fp32` and optional
//! `comic-text-mask-distill-int8`).
//!
//! Run in release mode after downloading the verified model:
//! `cargo run --release --locked -p ruhmanga-segmentation --example segmentation_bench`

use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use ruhmanga_core::{current_process_memory_bytes, format_bytes_mib};
use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion,
    DetectionResult, DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary,
    ImageRefSummary, ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{ImageBuffer, ImageLimits, ImageSize, PixelFormat};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{DEFAULT_SEGMENTATION_MODEL_ID, ModelRegistry, ModelStorage};
use ruhmanga_segmentation::{SegmentationConfig, TextMaskSegmenter};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let device = if args.iter().any(|a| a == "--cuda") {
        ComputeDevice::Cuda
    } else if args.iter().any(|a| a == "--auto") {
        ComputeDevice::Auto
    } else {
        ComputeDevice::Cpu
    };
    let model_id = args
        .windows(2)
        .find(|w| w[0] == "--model-id")
        .map(|w| w[1].as_str())
        .unwrap_or(DEFAULT_SEGMENTATION_MODEL_ID);

    if let Err(err) = run_bench(model_id, device) {
        eprintln!("segmentation_bench error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_bench(model_id: &str, device: ComputeDevice) -> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    let manifest = registry.get(model_id)?;
    let storage = ModelStorage::resolve(None)?;
    let limits = ImageLimits::default();

    println!("RuhManga AI Studio — Text Segmentation Release Benchmark");
    println!("========================================================");
    println!(
        "Build Profile : {}",
        if cfg!(debug_assertions) {
            "DEBUG"
        } else {
            "RELEASE"
        }
    );
    println!(
        "Model ID      : {} ({:?}, {} bytes)",
        manifest.model_id, manifest.precision, manifest.file_size_bytes
    );
    println!("Device Policy : {device}");

    let cfg = SegmentationConfig {
        device,
        overwrite: true,
        ..SegmentationConfig::default()
    };
    let mut seg = TextMaskSegmenter::load(manifest, &storage, &RuntimeConfig::discover(), cfg)?;
    println!("Effective EP  : {}", seg.effective_provider());
    if let Some(fb) = seg.fallback_reason() {
        println!("Fallback      : {fb}");
    }
    println!(
        "Model Verify  : {:.2} ms | Session Create : {:.2} ms",
        seg.verification_duration().as_secs_f64() * 1000.0,
        seg.session_load_duration().as_secs_f64() * 1000.0
    );
    if let Some(rss) = current_process_memory_bytes() {
        println!("Proc Mem Load : {}", format_bytes_mib(rss));
    }
    println!();

    // 1. Single-region cold + warm distribution (25 warm iterations for median + p95)
    let (img_1, det_1) = make_synthetic_page(1080, 1920, 1)?;
    let cold_1 = seg.segment(&img_1, &det_1, None, &limits)?;
    let mut warm_totals = Vec::with_capacity(25);
    let mut warm_infers = Vec::with_capacity(25);
    for _ in 0..25 {
        let r = seg.segment(&img_1, &det_1, None, &limits)?;
        warm_totals.push(r.timing_ms.total_ms);
        warm_infers.push(r.timing_ms.inference_ms);
    }
    let (med_tot, p95_tot) = median_and_p95(&mut warm_totals);
    let (med_inf, p95_inf) = median_and_p95(&mut warm_infers);
    println!("--- Single Text Region (1080x1920, warm_iters=25) ---");
    println!(
        "  Cold Total   : {:.2} ms (infer={:.2} ms, pre={:.2} ms, post={:.2} ms, ref={:.2} ms)",
        cold_1.timing_ms.total_ms,
        cold_1.timing_ms.inference_ms,
        cold_1.timing_ms.preprocessing_ms,
        cold_1.timing_ms.postprocessing_ms,
        cold_1.timing_ms.refinement_ms,
    );
    println!(
        "  Warm Median  : total {:.2} ms (p95 {:.2} ms) | infer {:.2} ms (p95 {:.2} ms) | {:.2} regions/s",
        med_tot,
        p95_tot,
        med_inf,
        p95_inf,
        1000.0 / med_tot.max(0.001)
    );
    if let Some(rss) = current_process_memory_bytes() {
        println!("  Measured RSS : {}", format_bytes_mib(rss));
    }
    println!();

    // 2. Scaling across 10, 25, 50, 100 regions + long webtoon (1080x15000, 40 regions, with PNG output)
    let scenarios: &[(&str, u32, u32, usize, bool)] = &[
        ("10 Text Regions (1080x1920)", 1080, 1920, 10, false),
        ("25 Text Regions (1080x3600)", 1080, 3600, 25, false),
        ("50 Text Regions (1080x7200)", 1080, 7200, 50, false),
        ("100 Text Regions (1080x14400)", 1080, 14_400, 100, false),
        (
            "Long Webtoon + Full Disk Output (1080x20000, 30 regions)",
            1080,
            20_000,
            30,
            true,
        ),
    ];

    for &(label, w, h, n_regions, write_disk) in scenarios {
        let (img, det) = make_synthetic_page(w, h, n_regions)?;
        let out_dir = if write_disk {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            Some(std::env::temp_dir().join(format!("ruhmanga_seg_bench_{nanos}")))
        } else {
            None
        };
        let res = seg.segment(&img, &det, out_dir.as_deref(), &limits)?;
        let rps = (res.statistics.segmented_regions as f64)
            / (res.timing_ms.total_ms / 1000.0).max(0.0001);
        let avg_reg_ms = res.timing_ms.total_ms / (res.statistics.segmented_regions.max(1) as f64);

        println!("--- {label} ---");
        println!(
            "  Calc RGB8 Buf: {} | Regions: {} segmented ({} auto-clean, {} review, {} failed)",
            format_bytes_mib(img.byte_len() as u64),
            res.statistics.segmented_regions,
            res.statistics.automatic_cleaning_eligible_regions,
            res.statistics.review_required_regions,
            res.statistics.failed_regions
        );
        println!(
            "  Total        : {:.2} ms ({:.2} ms/region | {:.2} regions/s)",
            res.timing_ms.total_ms, avg_reg_ms, rps
        );
        println!(
            "  Breakdown    : crop={:.2}ms pre={:.2}ms infer={:.2}ms post={:.2}ms ref={:.2}ms qual={:.2}ms comp={:.2}ms io={:.2}ms",
            res.timing_ms.crop_extraction_ms,
            res.timing_ms.preprocessing_ms,
            res.timing_ms.inference_ms,
            res.timing_ms.postprocessing_ms,
            res.timing_ms.refinement_ms,
            res.timing_ms.quality_analysis_ms,
            res.timing_ms.composition_ms,
            res.timing_ms.io_ms
        );
        if let Some(rss) = current_process_memory_bytes() {
            println!("  Measured RSS : {}", format_bytes_mib(rss));
        }
        println!();
        if let Some(dir) = out_dir {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    Ok(())
}

fn median_and_p95(values: &mut [f64]) -> (f64, f64) {
    values.sort_by(|a, b| a.total_cmp(b));
    let n = values.len();
    let med = if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) * 0.5
    };
    let p95_idx = ((n as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1);
    (med, values[p95_idx])
}

fn make_synthetic_page(
    width: u32,
    height: u32,
    text_regions: usize,
) -> Result<(ImageBuffer, DetectionResult), Box<dyn std::error::Error>> {
    let size = ImageSize::new(width, height)?;
    let mut bytes = vec![240u8; (width as usize) * (height as usize) * 3];
    let mut regions = Vec::with_capacity(text_regions * 2);

    let cols = 2usize;
    let rows = text_regions.div_ceil(cols).max(1);
    let cell_w = (width as usize) / cols;
    let cell_h = (height as usize) / rows;

    for idx in 0..text_regions {
        let r = idx / cols;
        let c = idx % cols;
        let bx0 = c * cell_w + 30;
        let by0 = r * cell_h + 20;
        let bw = (cell_w.saturating_sub(60)).clamp(140, 360);
        let bh = (cell_h.saturating_sub(40)).clamp(90, 220);
        let bx1 = (bx0 + bw).min(width as usize - 10);
        let by1 = (by0 + bh).min(height as usize - 10);

        // White speech bubble box
        for y in by0..by1 {
            for x in bx0..bx1 {
                let off = (y * (width as usize) + x) * 3;
                bytes[off] = 255;
                bytes[off + 1] = 255;
                bytes[off + 2] = 255;
            }
        }

        // Bold dark text strokes inside bubble
        let tx0 = bx0 + 25;
        let ty0 = by0 + 20;
        let tx1 = bx1.saturating_sub(25).max(tx0 + 20);
        let ty1 = by1.saturating_sub(20).max(ty0 + 20);
        for y in ty0..ty1 {
            for x in tx0..tx1 {
                if ((x - tx0) % 18) < 5 && ((y - ty0) % 24) < 16 {
                    let off = (y * (width as usize) + x) * 3;
                    bytes[off] = 15;
                    bytes[off + 1] = 15;
                    bytes[off + 2] = 15;
                }
            }
        }

        let b_id = format!("bubble-{:04}", idx + 1);
        let t_id = format!("text-{:04}", idx + 1);
        regions.push(DetectionRegion {
            id: b_id.clone(),
            class: DetectionClass::Bubble,
            raw_class_id: 0,
            confidence: 0.96,
            bbox: DetectionBBox::new(bx0 as f64, by0 as f64, bx1 as f64, by1 as f64)?,
            source_tile_id: None,
            model_id: "bench".to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: None,
            review_required: false,
            review_reasons: Vec::new(),
        });
        regions.push(DetectionRegion {
            id: t_id,
            class: DetectionClass::TextInBubble,
            raw_class_id: 1,
            confidence: 0.93,
            bbox: DetectionBBox::new(tx0 as f64, ty0 as f64, tx1 as f64, ty1 as f64)?,
            source_tile_id: None,
            model_id: "bench".to_owned(),
            model_revision: "rev".to_owned(),
            parent_bubble_id: Some(b_id),
            association_confidence: Some(1.0),
            reading_order_index: Some(idx),
            review_required: false,
            review_reasons: Vec::new(),
        });
    }

    let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
    let det = DetectionResult {
        schema_version: DETECTION_SCHEMA_VERSION,
        image: ImageRefSummary {
            width,
            height,
            source_fingerprint: Some(compute_image_fingerprint(&img)),
        },
        model: ModelRefSummary {
            id: "bench".to_owned(),
            revision: "rev".to_owned(),
            sha256: "0".repeat(64),
            architecture: "RT-DETR-v2".to_owned(),
        },
        config: DetectionConfig::default(),
        execution: ExecutionSummary {
            requested_device: "cpu".to_owned(),
            effective_provider: "CPUExecutionProvider".to_owned(),
            fallback_reason: None,
            tile_mode_requested: DetectionTileMode::Auto,
            tile_mode_effective: DetectionTileMode::FullImage,
            tile_count: 1,
            reading_order_mode: ReadingOrderMode::Webtoon,
        },
        tiles: Vec::new(),
        statistics: DetectionStatistics::default(),
        timing_ms: DetectionTimingMs::default(),
        regions,
    };
    Ok((img, det))
}
