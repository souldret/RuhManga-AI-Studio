//! Phase Z release-mode benchmark harness for `ruhmanga-ocr`.
//!
//! Run with:
//! `cargo run --release --locked -p ruhmanga-ocr --example ocr_bench`

use std::time::Instant;

use ruhmanga_detection::{
    DETECTION_SCHEMA_VERSION, DetectionBBox, DetectionClass, DetectionConfig, DetectionRegion,
    DetectionResult, DetectionStatistics, DetectionTileMode, DetectionTimingMs, ExecutionSummary,
    ImageRefSummary, ModelRefSummary, ReadingOrderMode, compute_image_fingerprint,
};
use ruhmanga_image::{ImageBuffer, ImageLimits, ImageSize, PixelFormat};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{
    DEFAULT_CHINESE_OCR_MODEL_ID, DEFAULT_ENGLISH_OCR_MODEL_ID, DEFAULT_JAPANESE_OCR_MODEL_ID,
    DEFAULT_KOREAN_OCR_MODEL_ID, ModelRegistry, ModelStorage,
};
use ruhmanga_ocr::{
    MangaOcrSession, OcrConfig, OcrEngine, OcrLanguage, OcrPreset, PaddleRecognizerSession,
    TextOrientation,
};
use sysinfo::{Pid, ProcessesToUpdate, System};

fn current_rss_mib() -> f64 {
    let mut sys = System::new();
    let pid = Pid::from_u32(std::process::id());
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    sys.process(pid)
        .map(|p| (p.memory() as f64) / (1024.0 * 1024.0))
        .unwrap_or(0.0)
}

fn synthetic_text_crop(
    w: u32,
    h: u32,
    stripes: usize,
) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
    let mut rgb = vec![255u8; (w as usize) * (h as usize) * 3];
    let step = (w as usize) / (stripes + 1).max(2);
    for i in 0..stripes {
        let x0 = (i + 1) * step;
        let x1 = (x0 + 8).min(w as usize - 4);
        for y in (h as usize / 5)..(h as usize * 4 / 5) {
            for x in x0..x1 {
                let o = (y * (w as usize) + x) * 3;
                rgb[o..o + 3].copy_from_slice(&[18, 18, 18]);
            }
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, h)?,
        PixelFormat::Rgb8,
        rgb,
    )?)
}

fn build_multi_region_page(
    width: u32,
    height: u32,
    region_count: usize,
) -> Result<(ImageBuffer, DetectionResult), Box<dyn std::error::Error>> {
    let mut rgb = vec![255u8; (width as usize) * (height as usize) * 3];
    let mut regions = Vec::with_capacity(region_count);
    let cols = 2usize;
    let rows = region_count.div_ceil(cols).max(1);
    let cell_w = (width as usize) / cols;
    let cell_h = ((height as usize) / rows).max(48);

    for i in 0..region_count {
        let r = i / cols;
        let c = i % cols;
        let x0 = (c * cell_w + 16).min(width as usize - 140);
        let y0 = (r * cell_h + 8).min(height as usize - 44);
        let x1 = (x0 + 120).min(width as usize - 4);
        let y1 = (y0 + 36).min(height as usize - 4);

        for g in 0..4 {
            let gx0 = x0 + 12 + g * 24;
            let gx1 = (gx0 + 10).min(x1 - 4);
            for y in (y0 + 6)..(y1 - 6) {
                for x in gx0..gx1 {
                    let o = (y * (width as usize) + x) * 3;
                    rgb[o..o + 3].copy_from_slice(&[20, 20, 20]);
                }
            }
        }

        regions.push(DetectionRegion {
            id: format!("det-{:04}", i + 1),
            class: DetectionClass::TextInBubble,
            raw_class_id: 1,
            confidence: 0.95,
            bbox: DetectionBBox::new(x0 as f64, y0 as f64, x1 as f64, y1 as f64)?,
            source_tile_id: None,
            model_id: "bench".to_owned(),
            model_revision: "bench".to_owned(),
            parent_bubble_id: None,
            association_confidence: None,
            reading_order_index: Some(i),
            review_required: false,
            review_reasons: Vec::new(),
        });
    }

    let img = ImageBuffer::from_raw(ImageSize::new(width, height)?, PixelFormat::Rgb8, rgb)?;
    let fp = compute_image_fingerprint(&img);
    let det = DetectionResult {
        schema_version: DETECTION_SCHEMA_VERSION,
        image: ImageRefSummary {
            width,
            height,
            source_fingerprint: Some(fp),
        },
        model: ModelRefSummary {
            id: "bench".to_owned(),
            revision: "bench".to_owned(),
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

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    let storage = ModelStorage::resolve(None)?;
    let runtime = RuntimeConfig::discover();
    let limits = ImageLimits::default();

    println!("=== RuhManga Task 006 Release OCR Benchmarks (CPUExecutionProvider) ===");
    println!("Initial Process RSS: {:.1} MiB", current_rss_mib());

    // 1. Manga OCR Base detailed encoder + decoder + tokens/sec
    let manga_manifest = registry.get(DEFAULT_JAPANESE_OCR_MODEL_ID)?;
    let mut manga_sess =
        MangaOcrSession::load(manga_manifest, &storage, &runtime, ComputeDevice::Cpu, 0)?;
    println!(
        "\n[1] Manga OCR Base ({}) load={:.2} ms | RSS={:.1} MiB",
        manga_manifest.model_id,
        manga_sess.load_duration().as_secs_f64() * 1000.0,
        current_rss_mib()
    );
    let jp_crop = synthetic_text_crop(160, 220, 4)?;
    let cold_jp = manga_sess.recognize_crop(&jp_crop, 64, false, &limits)?;
    let cold_jp_total = (cold_jp.preprocess_duration
        + cold_jp.encoder_duration
        + cold_jp.decoder_duration
        + cold_jp.decode_text_duration)
        .as_secs_f64()
        * 1000.0;
    println!(
        "    Cold pass: total={:.2}ms (enc={:.2}ms, dec={:.2}ms, tokens={}, text={:?})",
        cold_jp_total,
        cold_jp.encoder_duration.as_secs_f64() * 1000.0,
        cold_jp.decoder_duration.as_secs_f64() * 1000.0,
        cold_jp.token_ids.len(),
        cold_jp.raw_text
    );
    let mut jp_totals = Vec::new();
    let mut jp_encs = Vec::new();
    let mut jp_decs = Vec::new();
    let mut jp_toks = 0usize;
    let mut jp_dec_sum = 0.0_f64;
    for _ in 0..8 {
        let out = manga_sess.recognize_crop(&jp_crop, 64, false, &limits)?;
        let enc_ms = out.encoder_duration.as_secs_f64() * 1000.0;
        let dec_ms = out.decoder_duration.as_secs_f64() * 1000.0;
        let tot_ms = (out.preprocess_duration
            + out.encoder_duration
            + out.decoder_duration
            + out.decode_text_duration)
            .as_secs_f64()
            * 1000.0;
        jp_totals.push(tot_ms);
        jp_encs.push(enc_ms);
        jp_decs.push(dec_ms);
        jp_toks += out.token_ids.len();
        jp_dec_sum += dec_ms;
    }
    jp_totals.sort_by(f64::total_cmp);
    jp_encs.sort_by(f64::total_cmp);
    jp_decs.sort_by(f64::total_cmp);
    let tok_per_sec = if jp_dec_sum > 0.0 {
        (jp_toks as f64) / (jp_dec_sum / 1000.0)
    } else {
        0.0
    };
    println!(
        "    Warm (8 runs): total median={:.2}ms p95={:.2}ms | enc median={:.2}ms | dec median={:.2}ms | {:.1} tok/s",
        percentile(&jp_totals, 0.50),
        percentile(&jp_totals, 0.95),
        percentile(&jp_encs, 0.50),
        percentile(&jp_decs, 0.50),
        tok_per_sec
    );
    drop(manga_sess);

    // 2. PaddleOCR EN / KO / ZH line-level benchmarks
    let line_crop = synthetic_text_crop(260, 48, 8)?;
    for id in [
        DEFAULT_ENGLISH_OCR_MODEL_ID,
        DEFAULT_KOREAN_OCR_MODEL_ID,
        DEFAULT_CHINESE_OCR_MODEL_ID,
    ] {
        let m = registry.get(id)?;
        let mut sess = PaddleRecognizerSession::load(m, &storage, &runtime, ComputeDevice::Cpu, 0)?;
        let cold = sess.recognize_line(&line_crop, false, &limits)?;
        let cold_ms =
            (cold.preprocess_duration + cold.inference_duration + cold.ctc_decode_duration)
                .as_secs_f64()
                * 1000.0;
        let mut warm = Vec::new();
        for _ in 0..15 {
            let out = sess.recognize_line(&line_crop, false, &limits)?;
            warm.push(
                (out.preprocess_duration + out.inference_duration + out.ctc_decode_duration)
                    .as_secs_f64()
                    * 1000.0,
            );
        }
        warm.sort_by(f64::total_cmp);
        let med = percentile(&warm, 0.50);
        let lines_per_sec = if med > 0.0 { 1000.0 / med } else { 0.0 };
        println!(
            "\n[2] PaddleOCR ({id}) load={:.2}ms | cold={:.2}ms | warm median={:.2}ms p95={:.2}ms | {:.1} lines/s | RSS={:.1} MiB",
            sess.load_duration().as_secs_f64() * 1000.0,
            cold_ms,
            med,
            percentile(&warm, 0.95),
            lines_per_sec,
            current_rss_mib()
        );
        drop(sess);
    }

    // 3. Page scaling: 1, 10, 25, 50, 100 regions (English PP-OCRv5 Fast mode, reused session)
    println!("\n[3] Page Scaling (English PP-OCRv5, Fast preset, session reused):");
    let en_cfg = OcrConfig {
        device: ComputeDevice::Cpu,
        language: OcrLanguage::English,
        orientation: TextOrientation::Horizontal,
        preset: OcrPreset::Fast,
        ..OcrConfig::default()
    };
    let mut engine = OcrEngine::new(registry.clone(), storage.clone(), runtime.clone(), en_cfg)?;
    let _ = engine.ensure_model_loaded(DEFAULT_ENGLISH_OCR_MODEL_ID)?;
    for count in [1usize, 10, 25, 50, 100] {
        let h = ((count / 2 + 1) * 56).max(600) as u32;
        let (img, det) = build_multi_region_page(1080, h, count)?;
        let t0 = Instant::now();
        let res = engine.recognize_page(&img, &det, None, &limits)?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "    {:>3} regions ({}x{}): total={:.2}ms ({:.2}ms/region, lines={}, RSS={:.1} MiB)",
            count,
            img.width(),
            img.height(),
            ms,
            ms / (count as f64),
            res.statistics.total_lines_recognized,
            current_rss_mib()
        );
    }

    // 4. Long Webtoon (1080 x 6000, 30 regions, Korean PP-OCRv5)
    println!("\n[4] Long Webtoon Stress (1080 x 6000, 30 regions, Korean PP-OCRv5):");
    let (webtoon_img, webtoon_det) = build_multi_region_page(1080, 6000, 30)?;
    let ko_cfg = OcrConfig {
        device: ComputeDevice::Cpu,
        language: OcrLanguage::Korean,
        orientation: TextOrientation::Horizontal,
        preset: OcrPreset::Fast,
        ..OcrConfig::default()
    };
    let ko_load = engine.ensure_model_loaded(DEFAULT_KOREAN_OCR_MODEL_ID)?;
    let t0 = Instant::now();
    let wt_res =
        engine.recognize_page_with_config(&webtoon_img, &webtoon_det, None, &limits, &ko_cfg)?;
    let wt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "    Korean load={:.2}ms | 30 regions on 1080x6000: total={:.2}ms ({:.2}ms/region, RSS={:.1} MiB)",
        ko_load,
        wt_ms,
        wt_ms / 30.0,
        current_rss_mib()
    );
    assert_eq!(wt_res.statistics.recognized_regions, 30);

    // 5. Mixed-language switching (English -> Korean -> Chinese -> Japanese, zero redundant reloads)
    println!("\n[5] Mixed-Language Switching (Cached Session Reuse):");
    let (switch_img, switch_det) = build_multi_region_page(240, 120, 1)?;
    for lang in [
        OcrLanguage::English,
        OcrLanguage::Korean,
        OcrLanguage::ChineseSimplified,
        OcrLanguage::Japanese,
        OcrLanguage::English,
        OcrLanguage::Korean,
    ] {
        let model_id = lang
            .default_model_id()
            .unwrap_or(DEFAULT_ENGLISH_OCR_MODEL_ID);
        let load_ms = engine.ensure_model_loaded(model_id)?;
        let t0 = Instant::now();
        let c = OcrConfig {
            device: ComputeDevice::Cpu,
            language: lang,
            preset: OcrPreset::Fast,
            ..OcrConfig::default()
        };
        let _ = engine.recognize_page_with_config(&switch_img, &switch_det, None, &limits, &c)?;
        println!(
            "    lang={:<18} model={:<24} reload={:.2}ms step={:.2}ms | loaded_models={} | RSS={:.1} MiB",
            lang.as_str(),
            model_id,
            load_ms,
            t0.elapsed().as_secs_f64() * 1000.0,
            engine.loaded_models().len(),
            current_rss_mib()
        );
    }

    println!("\nPeak/End Process RSS: {:.1} MiB", current_rss_mib());
    Ok(())
}
