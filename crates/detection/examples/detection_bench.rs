//! Release benchmark harness for `ruhmanga-detection` (RT-DETR-v2 FP32 and optional INT8 variants).
//!
//! Run in release mode after downloading the verified model:
//! `cargo run --release --locked -p ruhmanga-detection --example detection_bench`

use std::process::ExitCode;
use std::time::Instant;

use ruhmanga_core::{current_process_memory_bytes, format_bytes_mib};
use ruhmanga_detection::{
    DetectionConfig, DetectionTileMode, OverlayConfig, RtdetrDetector, render_detection_overlay,
};
use ruhmanga_image::{ImageBuffer, ImageLimits, ImageSize, PixelFormat};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{DEFAULT_DETECTOR_MODEL_ID, ModelRegistry, ModelStorage};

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
        .unwrap_or(DEFAULT_DETECTOR_MODEL_ID);

    if let Err(err) = run_bench(model_id, device) {
        eprintln!("detection_bench error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_bench(model_id: &str, device: ComputeDevice) -> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    let manifest = registry.get(model_id)?;
    let storage = ModelStorage::resolve(None)?;
    let limits = ImageLimits::default();

    println!("RuhManga AI Studio — RT-DETR Detection Release Benchmark");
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

    let cfg = DetectionConfig {
        device,
        ..DetectionConfig::default()
    };
    let mut detector = RtdetrDetector::load(manifest, &storage, &RuntimeConfig::discover(), cfg)?;
    println!("Effective EP  : {}", detector.effective_provider());
    if let Some(fb) = detector.fallback_reason() {
        println!("Fallback      : {fb}");
    }
    println!(
        "Model Verify  : {:.2} ms | Session Create : {:.2} ms",
        detector.verification_duration().as_secs_f64() * 1000.0,
        detector.session_load_duration().as_secs_f64() * 1000.0
    );
    if let Some(rss) = current_process_memory_bytes() {
        println!("Proc Mem Load : {}", format_bytes_mib(rss));
    }
    println!();

    let sizes: &[(&str, u32, u32, usize, DetectionTileMode)] = &[
        (
            "800x1200 (Manga Page)",
            800,
            1200,
            5,
            DetectionTileMode::FullImage,
        ),
        (
            "1080x1920 (Standard Page)",
            1080,
            1920,
            5,
            DetectionTileMode::FullImage,
        ),
        (
            "1080x10000 (Webtoon Short)",
            1080,
            10_000,
            2,
            DetectionTileMode::VerticalTiles,
        ),
        (
            "1080x30000 (Webtoon Long)",
            1080,
            30_000,
            1,
            DetectionTileMode::VerticalTiles,
        ),
        (
            "1080x50000 (Webtoon Stress)",
            1080,
            50_000,
            1,
            DetectionTileMode::VerticalTiles,
        ),
    ];

    for &(label, w, h, warm_iters, mode) in sizes {
        let img = make_synthetic_comic_strip(ImageSize::new(w, h)?)?;
        let calc_buf = img.byte_len() as u64;
        let run_cfg = DetectionConfig {
            device,
            tile_mode: mode,
            ..DetectionConfig::default()
        };

        let cold = detector.detect_with_config(&img, &run_cfg, &limits)?;
        let mut warm_totals = Vec::with_capacity(warm_iters);
        let mut warm_inf = Vec::with_capacity(warm_iters);
        let mut warm_pre = Vec::with_capacity(warm_iters);
        let mut warm_post = Vec::with_capacity(warm_iters);
        let mut last_res = cold.clone();
        for _ in 0..warm_iters {
            let r = detector.detect_with_config(&img, &run_cfg, &limits)?;
            warm_totals.push(r.timing_ms.total_ms);
            warm_inf.push(r.timing_ms.inference_ms);
            warm_pre.push(r.timing_ms.preprocessing_ms);
            warm_post.push(r.timing_ms.postprocessing_ms);
            last_res = r;
        }
        warm_totals.sort_by(f64::total_cmp);
        warm_inf.sort_by(f64::total_cmp);
        warm_pre.sort_by(f64::total_cmp);
        warm_post.sort_by(f64::total_cmp);

        let json_t0 = Instant::now();
        let _json = last_res.to_json_pretty()?;
        let json_ms = json_t0.elapsed().as_secs_f64() * 1000.0;

        let ov_t0 = Instant::now();
        let _ov = render_detection_overlay(&img, &last_res, &OverlayConfig::default())?;
        let ov_ms = ov_t0.elapsed().as_secs_f64() * 1000.0;

        println!(
            "--- {label} (tiles={}, warm_iters={warm_iters}) ---",
            last_res.execution.tile_count
        );
        println!("  Calc RGB8 Buf  : {}", format_bytes_mib(calc_buf));
        println!(
            "  Cold Total     : {:.2} ms (inf={:.2} ms, pre={:.2} ms, post={:.3} ms)",
            cold.timing_ms.total_ms,
            cold.timing_ms.inference_ms,
            cold.timing_ms.preprocessing_ms,
            cold.timing_ms.postprocessing_ms
        );
        println!(
            "  Warm Median    : total {:.2} ms | inf {:.2} ms | pre {:.2} ms | post {:.3} ms | dedup {:.3} ms | assoc {:.3} ms | order {:.3} ms",
            median(&warm_totals),
            median(&warm_inf),
            median(&warm_pre),
            median(&warm_post),
            last_res.timing_ms.deduplication_ms,
            last_res.timing_ms.association_ms,
            last_res.timing_ms.reading_order_ms
        );
        println!(
            "  JSON / Overlay : json {:.3} ms | overlay {:.2} ms",
            json_ms, ov_ms
        );
        println!(
            "  Detections     : raw={} accepted={} bubbles={} text_in_bubble={} free_text={} dups_removed={} review={}",
            last_res.statistics.raw_detections,
            last_res.statistics.accepted_detections,
            last_res.statistics.bubble_count,
            last_res.statistics.text_in_bubble_count,
            last_res.statistics.free_text_count,
            last_res.statistics.duplicate_detections_removed,
            last_res.statistics.review_candidates
        );
        if let Some(rss) = current_process_memory_bytes() {
            println!("  Measured Proc  : {}", format_bytes_mib(rss));
        }
        println!();
    }

    Ok(())
}

fn median(sorted: &[f64]) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) * 0.5
    }
}

/// Generates a deterministic comic-like page/strip with bordered panels and speech bubbles
/// spaced every ~1200px so tiled webtoon detection exercises real bubbles & cross-tile overlaps.
fn make_synthetic_comic_strip(size: ImageSize) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut img = ImageBuffer::filled(size, PixelFormat::Rgb8, &[245, 245, 245])?;
    let w = size.width();
    let h = size.height();

    // Draw bordered oval-like speech bubbles with dark pseudo-text bars every 950px
    let mut cy = 320_u32;
    let mut toggle = false;
    while cy + 200 < h {
        let cx = if toggle { (w * 2) / 3 } else { w / 3 };
        let rx = (w / 5).clamp(80, 180) as i64;
        let ry = 130_i64;
        draw_bubble(&mut img, cx as i64, cy as i64, rx, ry);
        toggle = !toggle;
        cy = cy.saturating_add(950);
    }
    Ok(img)
}

fn draw_bubble(img: &mut ImageBuffer, cx: i64, cy: i64, rx: i64, ry: i64) {
    let w = img.width() as i64;
    let h = img.height() as i64;
    let bytes = img.as_bytes_mut();
    let y0 = (cy - ry - 6).max(0);
    let y1 = (cy + ry + 6).min(h - 1);
    let x0 = (cx - rx - 6).max(0);
    let x1 = (cx + rx + 6).min(w - 1);

    for y in y0..=y1 {
        let dy = (y - cy) as f64 / (ry as f64);
        for x in x0..=x1 {
            let dx = (x - cx) as f64 / (rx as f64);
            let dist = dx * dx + dy * dy;
            let color = if dist <= 1.0 {
                // Inside bubble: draw horizontal dark text bars
                let in_x = (x - cx).abs() < (rx * 6) / 10;
                let rel_y = y - (cy - ry / 2);
                if in_x && rel_y >= 0 && rel_y < ry && (rel_y % 26) < 12 {
                    Some([15_u8, 15, 15])
                } else {
                    Some([255, 255, 255])
                }
            } else if dist <= 1.12 {
                Some([0, 0, 0])
            } else {
                None
            };
            if let Some(rgb) = color {
                let off = ((y as usize) * (w as usize) + (x as usize)) * 3;
                if off + 3 <= bytes.len() {
                    bytes[off..off + 3].copy_from_slice(&rgb);
                }
            }
        }
    }
}
