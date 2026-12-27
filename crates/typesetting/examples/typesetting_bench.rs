#![allow(clippy::expect_used)]

//! Release performance benchmark harness for `ruhmanga-typesetting` (Task 009 — Phase AH).
//!
//! Measures real timings (zero fabricated numbers):
//! - Cold font initialization (`FontManager::initialize`)
//! - Standard manga page (`1600x2400`) with 1, 10, 25, 50, and 100 Turkish text layers
//! - Effect rendering overhead (stroke + shadow + rotation)
//! - Incremental single-layer update vs full 50-layer page render
//! - Long vertical webtoon pages: `1080x10000`, `1080x30000`, `1080x50000`

use std::collections::HashMap;
use std::time::Instant;

use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, OutputFormat, PixelFormat,
    PngCompression, SaveOptions, save_image_file,
};
use ruhmanga_typesetting::{
    CleanerPatchRef, CleanerTsAssets, CleanerTsImage, CleanerTsInput, CleanerTsQuality,
    CleanerTsRegion, DetectionTsImage, DetectionTsInput, DetectionTsRegion, LayerUpdatePatch,
    LayoutMode, StylePreset, TextStyle, TranslationTsInput, TranslationTsSource, TranslationTsUnit,
    TsBBox, TsRect, TypesettingConfig, TypesettingEngine, compute_image_fingerprint,
};
use serde::Serialize;

const SAMPLE_LINES: &[&str] = &[
    "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!",
    "ŞİMDİ NE YAPACAĞIZ?",
    "GÖKSEL İBLİS'İN GÜCÜ!",
    "IŞIĞIN GÜCÜNÜ HİSSEDİYORUM.",
    "ÇEVİKLİK +15 / GÜÇ +20 / DAYANIKLILIK +10",
    "YETENEK ETKİNLEŞTİRİLDİ.",
    "Bu kadar güçlü bir düşmanla ilk kez karşılaşıyorum!",
    "Geri çekilin, burayı ben tutacağım!",
];

#[derive(Debug, Serialize)]
struct BenchRow {
    scenario: String,
    width: u32,
    height: u32,
    layer_count: usize,
    total_ms: f64,
    layout_ms: f64,
    rendering_ms: f64,
    rollback_and_composition_ms: f64,
    ms_per_layer: f64,
    outside_allowed_changed_pixels: u64,
}

#[derive(Debug, Serialize)]
struct BenchSuite {
    font_init_ms: f64,
    bundled_font_faces: usize,
    standard_page_rows: Vec<BenchRow>,
    webtoon_rows: Vec<BenchRow>,
    effect_render_ms: f64,
    incremental_single_layer_update_ms: f64,
    full_50_layer_render_ms: f64,
    incremental_speedup_x: f64,
}

fn build_grid_scene(
    w: u32,
    h: u32,
    count: usize,
) -> (
    ImageBuffer,
    DetectionTsInput,
    TranslationTsInput,
    CleanerTsInput,
    HashMap<String, (ImageBuffer, MaskBuffer)>,
) {
    let orig = ImageBuffer::from_raw(
        ImageSize::new(w, h).expect("size"),
        PixelFormat::Rgb8,
        vec![242u8; (w as usize) * (h as usize) * 3],
    )
    .expect("orig");
    let fp = compute_image_fingerprint(&orig);

    let cols = if w >= 1400 { 4u32 } else { 2u32 };
    let rows = ((count as u32).div_ceil(cols)).max(1);
    let cell_w = (w / cols).max(200);
    let cell_h = (h / rows).clamp(140, 320);

    let mut det_regions = Vec::with_capacity(count * 2);
    let mut tr_units = Vec::with_capacity(count);
    let mut cln_regions = Vec::with_capacity(count);
    let mut patches = HashMap::with_capacity(count);

    for i in 0..count {
        let c = (i as u32) % cols;
        let r = (i as u32) / cols;
        let x0 = (c * cell_w + 16).min(w.saturating_sub(180));
        let y0 = ((r * (h / rows.max(1))) + 16).min(h.saturating_sub(120));
        let x1 = (x0 + cell_w.saturating_sub(32)).min(w.saturating_sub(8));
        let y1 = (y0 + cell_h.saturating_sub(24)).min(h.saturating_sub(8));
        let rect = TsRect { x0, y0, x1, y1 };

        let id = format!("det-{:04}", i + 1);
        let bubble_id = format!("bub-{:04}", i + 1);
        let pid = format!("patch-{id}");

        det_regions.push(DetectionTsRegion {
            id: bubble_id.clone(),
            class: "bubble".to_owned(),
            bbox: TsBBox {
                x1: f64::from(x0),
                y1: f64::from(y0),
                x2: f64::from(x1),
                y2: f64::from(y1),
            },
            parent_bubble_id: None,
            reading_order_index: Some(i * 2),
            review_required: false,
        });
        det_regions.push(DetectionTsRegion {
            id: id.clone(),
            class: "text_bubble".to_owned(),
            bbox: TsBBox {
                x1: f64::from(x0 + 4),
                y1: f64::from(y0 + 4),
                x2: f64::from(x1.saturating_sub(4)),
                y2: f64::from(y1.saturating_sub(4)),
            },
            parent_bubble_id: Some(bubble_id.clone()),
            reading_order_index: Some(i * 2 + 1),
            review_required: false,
        });
        tr_units.push(TranslationTsUnit {
            translation_id: format!("tr-{id}"),
            source_ocr_id: format!("ocr-{id}"),
            source_detection_id: id.clone(),
            parent_bubble_id: Some(bubble_id.clone()),
            reading_order: Some(i),
            status: "translated".to_owned(),
            requires_review: false,
            translated_text: Some(SAMPLE_LINES[i % SAMPLE_LINES.len()].to_owned()),
        });
        cln_regions.push(CleanerTsRegion {
            cleaning_id: format!("cln-{id}"),
            source_detection_id: id.clone(),
            source_ocr_id: Some(format!("ocr-{id}")),
            source_translation_id: Some(format!("tr-{id}")),
            parent_bubble_id: Some(bubble_id),
            authorization: "authorized".to_owned(),
            status: "cleaned".to_owned(),
            requires_review: false,
            mask_bbox: Some(rect),
            patch: Some(CleanerPatchRef {
                patch_id: pid.clone(),
                source_image_fingerprint: fp.clone(),
                source_region_ids: vec![id],
                origin_x: rect.x0,
                origin_y: rect.y0,
                width: rect.width(),
                height: rect.height(),
                cleaned_pixel_asset: format!("patches/{pid}.png"),
                mask_asset: format!("patches/{pid}_mask.png"),
            }),
            quality: Some(CleanerTsQuality {
                ready_for_typesetting: true,
                requires_review: false,
            }),
        });
        let pimg = ImageBuffer::from_raw(
            ImageSize::new(rect.width(), rect.height()).expect("sz"),
            PixelFormat::Rgb8,
            vec![252u8; (rect.width() as usize) * (rect.height() as usize) * 3],
        )
        .expect("pimg");
        let pmask = MaskBuffer::from_raw(
            ImageSize::new(rect.width(), rect.height()).expect("sz"),
            MaskKind::Binary,
            vec![255u8; (rect.width() as usize) * (rect.height() as usize)],
        )
        .expect("pmask");
        patches.insert(pid, (pimg, pmask));
    }

    let det = DetectionTsInput {
        schema_version: 1,
        image: DetectionTsImage {
            width: w,
            height: h,
            source_fingerprint: Some(fp.clone()),
        },
        regions: det_regions,
    };
    let tr = TranslationTsInput {
        schema_version: 1,
        source: Some(TranslationTsSource {
            image_width: w,
            image_height: h,
            image_fingerprint_sha256: fp.clone(),
        }),
        source_image_fingerprint: Some(fp.clone()),
        source_image_width: Some(w),
        source_image_height: Some(h),
        regions: tr_units,
    };
    let cln = CleanerTsInput {
        schema_version: 1,
        image: CleanerTsImage {
            width: w,
            height: h,
            source_image_fingerprint: fp,
        },
        assets: Some(CleanerTsAssets {
            cleaned_image_path: None,
            protected_mask_path: None,
        }),
        regions: cln_regions,
    };
    (orig, det, tr, cln, patches)
}

fn main() {
    let t_init = Instant::now();
    let cfg = TypesettingConfig {
        include_system_fonts: false,
        save_layer_assets: false,
        ..TypesettingConfig::default()
    };
    let mut engine = TypesettingEngine::new(cfg).expect("init typesetting engine");
    let font_init_ms = t_init.elapsed().as_secs_f64() * 1000.0;
    let bundled_faces = engine.font_manager().list_fonts().len();

    let mut standard_rows = Vec::new();
    for &count in &[1usize, 10, 25, 50, 100] {
        let (orig, det, tr, cln, patches) = build_grid_scene(1600, 2400, count);
        let out = engine
            .typeset_page(&orig, None, &det, &tr, &cln, None, Some(&patches), None)
            .expect("typeset std");
        let tm = &out.result.timing_ms;
        standard_rows.push(BenchRow {
            scenario: format!("standard_1600x2400_{count}_layers"),
            width: 1600,
            height: 2400,
            layer_count: count,
            total_ms: tm.total_ms,
            layout_ms: tm.layout_ms,
            rendering_ms: tm.rendering_ms,
            rollback_and_composition_ms: tm.rollback_and_composition_ms,
            ms_per_layer: tm.total_ms / (count as f64),
            outside_allowed_changed_pixels: out
                .result
                .pixel_integrity
                .outside_allowed_changed_pixels,
        });
    }

    let mut webtoon_rows = Vec::new();
    for &(h, count) in &[(10_000u32, 15usize), (30_000, 40), (50_000, 65)] {
        let (orig, det, tr, cln, patches) = build_grid_scene(1080, h, count);
        let out = engine
            .typeset_page(&orig, None, &det, &tr, &cln, None, Some(&patches), None)
            .expect("typeset webtoon");
        let tm = &out.result.timing_ms;
        webtoon_rows.push(BenchRow {
            scenario: format!("webtoon_1080x{h}_{count}_layers"),
            width: 1080,
            height: h,
            layer_count: count,
            total_ms: tm.total_ms,
            layout_ms: tm.layout_ms,
            rendering_ms: tm.rendering_ms,
            rollback_and_composition_ms: tm.rollback_and_composition_ms,
            ms_per_layer: tm.total_ms / (count as f64),
            outside_allowed_changed_pixels: out
                .result
                .pixel_integrity
                .outside_allowed_changed_pixels,
        });
    }

    let eff = TextStyle::for_preset(StylePreset::Effect);
    let t_eff = Instant::now();
    for _ in 0..10 {
        let _ = engine
            .render_standalone_text(
                "GÖKSEL İBLİS'İN GÜCÜ!",
                440,
                180,
                &eff,
                LayoutMode::Balanced,
                None,
            )
            .expect("effect");
    }
    let effect_render_ms = (t_eff.elapsed().as_secs_f64() * 1000.0) / 10.0;

    let tmp = std::env::temp_dir().join("ruhmanga_ts_bench_inc");
    let _ = std::fs::remove_dir_all(&tmp);
    let cln_dir = tmp.join("cln");
    let v1_dir = tmp.join("v1");
    let v2_dir = tmp.join("v2");
    std::fs::create_dir_all(cln_dir.join("patches")).expect("mk");

    let (orig50, det50, tr50, cln50, patches50) = build_grid_scene(1600, 2400, 50);
    let save_opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Fast,
    })
    .with_overwrite(true);
    let limits = ImageLimits::default();
    for (pid, (pimg, pmask)) in &patches50 {
        save_image_file(
            pimg,
            &cln_dir.join(format!("patches/{pid}.png")),
            None,
            &save_opts,
            &limits,
        )
        .expect("save pimg");
        let mask_gray = ImageBuffer::from_raw(
            pmask.size(),
            PixelFormat::Grayscale8,
            pmask.as_bytes().to_vec(),
        )
        .expect("mask img");
        save_image_file(
            &mask_gray,
            &cln_dir.join(format!("patches/{pid}_mask.png")),
            None,
            &save_opts,
            &limits,
        )
        .expect("save pmask");
    }
    let mut disk_engine = TypesettingEngine::new(TypesettingConfig {
        include_system_fonts: false,
        save_layer_assets: true,
        overwrite_outputs: true,
        ..TypesettingConfig::default()
    })
    .expect("disk engine");
    let full_50 = disk_engine
        .typeset_page(
            &orig50,
            None,
            &det50,
            &tr50,
            &cln50,
            Some(&cln_dir),
            None,
            Some(&v1_dir),
        )
        .expect("full 50");
    let full_50_ms = full_50.result.timing_ms.total_ms;

    let inc_out = disk_engine
        .update_single_layer(
            &full_50.result,
            &v1_dir,
            "text-layer-0001",
            &LayerUpdatePatch {
                font_family: None,
                font_size_px: Some(20.0),
                style_preset: Some(StylePreset::Shout),
                visible: Some(true),
                display_text_override: Some("GÜNCELLENDİ!".to_owned()),
            },
            Some(&orig50),
            &v2_dir,
        )
        .expect("incremental update");
    let inc_ms = inc_out.timing_ms.total_ms;
    let _ = std::fs::remove_dir_all(&tmp);

    let suite = BenchSuite {
        font_init_ms,
        bundled_font_faces: bundled_faces,
        standard_page_rows: standard_rows,
        webtoon_rows,
        effect_render_ms,
        incremental_single_layer_update_ms: inc_ms,
        full_50_layer_render_ms: full_50_ms,
        incremental_speedup_x: if inc_ms > 0.0 {
            full_50_ms / inc_ms
        } else {
            0.0
        },
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&suite).expect("serialize bench")
    );
}
