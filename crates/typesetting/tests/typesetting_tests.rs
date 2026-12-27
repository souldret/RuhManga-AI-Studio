#![allow(clippy::expect_used)]

//! Comprehensive integration tests for `ruhmanga-typesetting` (Task 009 — Phase AI).
//!
//! Covers Turkish typography & casing, font discovery/import/corruption/fallback,
//! genuine `cosmic-text` shaping, Greedy/Balanced/ShapeAware layout & overflow,
//! all 8 style presets, stroke/shadow/rotation rendering, collision detection,
//! atomic single- and shared-patch transactional cleaning rollback, incremental
//! single-layer editing, deterministic recomposition, pixel integrity, and security guards.

use std::collections::HashMap;
use std::path::PathBuf;

use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, OutputFormat, PixelFormat,
    PngCompression, SaveOptions, decode_image_file, save_image_file,
};
use ruhmanga_typesetting::{
    CleanerPatchRef, CleanerTsAssets, CleanerTsImage, CleanerTsInput, CleanerTsQuality,
    CleanerTsRegion, DetectionTsImage, DetectionTsInput, DetectionTsRegion, FontManager, FontRole,
    FontSlant, FontWeight, LayerUpdatePatch, LayoutMode, LayoutShape, SafeTextArea, StylePreset,
    TextCaseTransform, TextLayerStatus, TextStyle, TranslationTsInput, TranslationTsSource,
    TranslationTsUnit, TsBBox, TsRect, TypesettingConfig, TypesettingEngine, TypesettingError,
    TypesettingResult, analyze_region_colors, apply_turkish_case_transform,
    compute_image_fingerprint, discover_bundled_fonts_dir, fit_text_layout, measure_shaped_line,
    normalize_turkish_nfc, render_text_layer, turkish_lowercase, turkish_uppercase,
    validate_safe_relative_asset_path, verify_typesetting_pixel_integrity,
};

fn bundled_engine() -> TypesettingEngine {
    let cfg = TypesettingConfig {
        include_system_fonts: false,
        ..TypesettingConfig::default()
    };
    TypesettingEngine::new(cfg).expect("bundled fonts should initialize cleanly")
}

fn make_temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("ruhmanga_ts_test_{name}_{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn fill_rgb_rect(buf: &mut [u8], w: u32, rect: TsRect, color: [u8; 3]) {
    for y in rect.y0..rect.y1 {
        for x in rect.x0..rect.x1 {
            let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
            buf[i] = color[0];
            buf[i + 1] = color[1];
            buf[i + 2] = color[2];
        }
    }
}

fn union_rect(a: TsRect, b: TsRect) -> TsRect {
    TsRect {
        x0: a.x0.min(b.x0),
        y0: a.y0.min(b.y0),
        x1: a.x1.max(b.x1),
        y1: a.y1.max(b.y1),
    }
}

fn build_synthetic_page(
    w: u32,
    h: u32,
    regions: &[(&str, TsRect, &str, bool)],
    shared_patch_id: Option<&str>,
) -> (
    ImageBuffer,
    DetectionTsInput,
    TranslationTsInput,
    CleanerTsInput,
    HashMap<String, (ImageBuffer, MaskBuffer)>,
) {
    let mut orig_bytes = vec![0u8; (w as usize) * (h as usize) * 3];
    for y in 0..h {
        for x in 0..w {
            let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
            orig_bytes[i] = ((x * 3 + y) % 180 + 35) as u8;
            orig_bytes[i + 1] = ((x + y * 2) % 160 + 40) as u8;
            orig_bytes[i + 2] = ((x * 2 + y * 3) % 150 + 50) as u8;
        }
    }

    for (_, rect, _, dark_bg) in regions {
        let bubble_bg = if *dark_bg {
            [24u8, 28, 36]
        } else {
            [248u8, 248, 248]
        };
        let orig_ink = if *dark_bg {
            [230u8, 230, 230]
        } else {
            [26u8, 26, 26]
        };
        fill_rgb_rect(&mut orig_bytes, w, *rect, bubble_bg);
        let inset_x = (rect.width() / 4).max(2);
        let inset_y = (rect.height() / 4).max(2);
        let ink_rect = TsRect {
            x0: rect.x0 + inset_x,
            y0: rect.y0 + inset_y,
            x1: rect.x1.saturating_sub(inset_x).max(rect.x0 + inset_x + 1),
            y1: rect.y1.saturating_sub(inset_y).max(rect.y0 + inset_y + 1),
        };
        fill_rgb_rect(&mut orig_bytes, w, ink_rect, orig_ink);
    }

    let orig = ImageBuffer::from_raw(
        ImageSize::new(w, h).expect("size"),
        PixelFormat::Rgb8,
        orig_bytes,
    )
    .expect("orig");
    let fp = compute_image_fingerprint(&orig);

    let all_union = regions
        .iter()
        .map(|(_, r, _, _)| *r)
        .reduce(union_rect)
        .unwrap_or(TsRect {
            x0: 0,
            y0: 0,
            x1: 1,
            y1: 1,
        });
    let all_ids: Vec<String> = regions
        .iter()
        .map(|(id, _, _, _)| (*id).to_owned())
        .collect();

    let mut det_regions = Vec::new();
    let mut tr_units = Vec::new();
    let mut cln_regions = Vec::new();
    let mut patches = HashMap::new();

    for (idx, (id, rect, text_tr, dark_bg)) in regions.iter().enumerate() {
        let bubble_bg = if *dark_bg {
            [24u8, 28, 36]
        } else {
            [248u8, 248, 248]
        };
        let bubble_id = format!("bubble-{idx}");

        det_regions.push(DetectionTsRegion {
            id: bubble_id.clone(),
            class: "bubble".to_owned(),
            bbox: TsBBox {
                x1: f64::from(rect.x0),
                y1: f64::from(rect.y0),
                x2: f64::from(rect.x1),
                y2: f64::from(rect.y1),
            },
            parent_bubble_id: None,
            reading_order_index: Some(idx * 2),
            review_required: false,
        });
        det_regions.push(DetectionTsRegion {
            id: (*id).to_owned(),
            class: "text_bubble".to_owned(),
            bbox: TsBBox {
                x1: f64::from(rect.x0 + 4),
                y1: f64::from(rect.y0 + 4),
                x2: f64::from(rect.x1.saturating_sub(4).max(rect.x0 + 5)),
                y2: f64::from(rect.y1.saturating_sub(4).max(rect.y0 + 5)),
            },
            parent_bubble_id: Some(bubble_id.clone()),
            reading_order_index: Some(idx * 2 + 1),
            review_required: false,
        });

        tr_units.push(TranslationTsUnit {
            translation_id: format!("tr-{id}"),
            source_ocr_id: format!("ocr-{id}"),
            source_detection_id: (*id).to_owned(),
            parent_bubble_id: Some(bubble_id.clone()),
            reading_order: Some(idx),
            status: "translated".to_owned(),
            requires_review: false,
            translated_text: Some((*text_tr).to_owned()),
        });

        let patch_id = shared_patch_id
            .map(str::to_owned)
            .unwrap_or_else(|| format!("patch-{id}"));
        let patch_rect = if shared_patch_id.is_some() {
            all_union
        } else {
            *rect
        };
        let patch_owners = if shared_patch_id.is_some() {
            all_ids.clone()
        } else {
            vec![(*id).to_owned()]
        };

        cln_regions.push(CleanerTsRegion {
            cleaning_id: format!("clean-{id}"),
            source_detection_id: (*id).to_owned(),
            source_ocr_id: Some(format!("ocr-{id}")),
            source_translation_id: Some(format!("tr-{id}")),
            parent_bubble_id: Some(bubble_id),
            authorization: "authorized".to_owned(),
            status: "cleaned".to_owned(),
            requires_review: false,
            mask_bbox: Some(*rect),
            patch: Some(CleanerPatchRef {
                patch_id: patch_id.clone(),
                source_image_fingerprint: fp.clone(),
                source_region_ids: patch_owners,
                origin_x: patch_rect.x0,
                origin_y: patch_rect.y0,
                width: patch_rect.width(),
                height: patch_rect.height(),
                cleaned_pixel_asset: format!("patches/{patch_id}.png"),
                mask_asset: format!("patches/{patch_id}_mask.png"),
            }),
            quality: Some(CleanerTsQuality {
                ready_for_typesetting: true,
                requires_review: false,
            }),
        });

        patches.entry(patch_id).or_insert_with(|| {
            let pw = patch_rect.width();
            let ph = patch_rect.height();
            let mut pbytes = Vec::with_capacity((pw as usize) * (ph as usize) * 3);
            for _ in 0..((pw as usize) * (ph as usize)) {
                pbytes.extend_from_slice(&bubble_bg);
            }
            let pimg = ImageBuffer::from_raw(
                ImageSize::new(pw, ph).expect("size"),
                PixelFormat::Rgb8,
                pbytes,
            )
            .expect("patch img");
            let pmask = MaskBuffer::from_raw(
                ImageSize::new(pw, ph).expect("size"),
                MaskKind::Binary,
                vec![255u8; (pw as usize) * (ph as usize)],
            )
            .expect("patch mask");
            (pimg, pmask)
        });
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

#[test]
fn turkish_typography_casing_and_nfc_normalization() {
    assert_eq!(turkish_uppercase("i"), "İ");
    assert_eq!(turkish_uppercase("ı"), "I");
    assert_eq!(turkish_lowercase("İ"), "i");
    assert_eq!(turkish_lowercase("I"), "ı");
    assert_eq!(
        turkish_uppercase("bir gün herkesten daha güçlü olacağım!"),
        "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!"
    );
    assert_eq!(
        turkish_lowercase("IŞIĞIN GÜCÜNÜ HİSSEDİYORUM."),
        "ışığın gücünü hissediyorum."
    );
    let nfd = "I\u{0307}stanbul";
    assert_eq!(normalize_turkish_nfc(nfd), "İstanbul");
    assert_eq!(
        apply_turkish_case_transform(nfd, TextCaseTransform::TurkishLowercase),
        "istanbul"
    );
    assert_eq!(
        apply_turkish_case_transform("ÇEVİKLİK +15\nGÜÇ +20", TextCaseTransform::TurkishUppercase),
        "ÇEVİKLİK +15\nGÜÇ +20"
    );
}

#[test]
fn font_manager_bundled_discovery_corrupted_rejection_import_and_fallback() {
    let tmp = make_temp_dir("fonts");
    let bad_font = tmp.join("corrupted.ttf");
    std::fs::write(
        &bad_font,
        b"NOT_A_VALID_TTF_BINARY_PAYLOAD_PADDING_TO_EXCEED_64_BYTES_1234567890",
    )
    .expect("write bad font");

    let mgr = FontManager::initialize(Some(&tmp), false).expect("init with bad custom font");
    let listed = mgr.list_fonts();
    assert!(
        listed.len() >= 7,
        "expected at least 7 bundled OFL Turkish font faces, got {}",
        listed.len()
    );
    assert!(
        listed.iter().all(
            |f| f.coverage.turkish_core_complete && f.coverage.missing_turkish_chars.is_empty()
        ),
        "every bundled starter font must have 100% Turkish core glyph coverage"
    );

    let err = FontManager::import_font_file(&bad_font, Some(&tmp))
        .expect_err("corrupted font import must fail cleanly");
    assert!(matches!(err, TypesettingError::Font { .. }));

    let bundled_dir = discover_bundled_fonts_dir().expect("bundled dir present");
    let src_ttf = bundled_dir.join("Bangers-Regular.ttf");
    let import_dir = tmp.join("user_import");
    let imported =
        FontManager::import_font_file(&src_ttf, Some(&import_dir)).expect("import valid OFL TTF");
    assert_eq!(imported.family, "Bangers");
    assert!(imported.coverage.turkish_core_complete);
    assert!(imported.file_sha256.is_some());

    let sel = mgr
        .resolve_font_for_region(
            Some("NonExistentComicFont999"),
            FontRole::Dialogue,
            FontWeight::Regular,
            FontSlant::Normal,
            "ŞİMDİ NE YAPACAĞIZ?",
        )
        .expect("fallback selection");
    assert!(sel.fallback_used);
    assert!(sel.fallback_reason.is_some());
    assert!(
        mgr.missing_chars_for_family(&sel.family, "ÇĞİÖŞÜçğıöşü")
            .is_empty()
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn cosmic_text_shaping_layout_modes_and_overflow_detection() {
    let mut engine = bundled_engine();
    let style = TextStyle::for_preset(StylePreset::Dialogue);
    let sel = engine
        .font_manager()
        .resolve_font_for_region(
            None,
            style.font_role,
            style.font_weight,
            style.font_slant,
            "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!",
        )
        .expect("resolve font");

    let (w16, g16, miss16) = measure_shaped_line(
        engine.font_manager_mut(),
        "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!",
        &sel,
        &style,
        16.0,
    );
    let (w32, g32, miss32) = measure_shaped_line(
        engine.font_manager_mut(),
        "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!",
        &sel,
        &style,
        32.0,
    );
    assert!(
        w32 > w16 * 1.7,
        "32px advance ({w32}) must scale above 16px ({w16})"
    );
    assert!(g16 > 20 && g32 == g16);
    assert_eq!(miss16, 0);
    assert_eq!(miss32, 0);

    let rect = TsRect {
        x0: 20,
        y0: 20,
        x1: 280,
        y1: 240,
    };
    let ellipse_area = SafeTextArea {
        bounds: rect,
        shape: LayoutShape::Ellipse {
            cx: 150.0,
            cy: 130.0,
            rx: 120.0,
            ry: 100.0,
        },
        padding_px: 10,
        is_heuristic: true,
        source_kind: "test_ellipse".to_owned(),
    };
    let text = "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!";
    let policy = TypesettingConfig::default().font_size_policy;

    let l_greedy = fit_text_layout(
        engine.font_manager_mut(),
        text,
        &sel,
        &style,
        &ellipse_area,
        LayoutMode::Greedy,
        &policy,
        None,
    )
    .expect("greedy fit");
    let l_bal = fit_text_layout(
        engine.font_manager_mut(),
        text,
        &sel,
        &style,
        &ellipse_area,
        LayoutMode::Balanced,
        &policy,
        None,
    )
    .expect("balanced fit");
    let l_shape = fit_text_layout(
        engine.font_manager_mut(),
        text,
        &sel,
        &style,
        &ellipse_area,
        LayoutMode::ShapeAware,
        &policy,
        None,
    )
    .expect("shape-aware fit");

    assert!(!l_greedy.overflow_detected);
    assert!(!l_bal.overflow_detected);
    assert!(!l_shape.overflow_detected);
    assert!(l_shape.lines.len() >= 2);
    assert_eq!(l_shape.missing_glyph_count, 0);

    let tiny_rect = TsRect {
        x0: 0,
        y0: 0,
        x1: 26,
        y1: 18,
    };
    let tiny = SafeTextArea {
        bounds: tiny_rect,
        shape: LayoutShape::Rectangle { rect: tiny_rect },
        padding_px: 2,
        is_heuristic: false,
        source_kind: "tiny_box".to_owned(),
    };
    let l_over = fit_text_layout(
        engine.font_manager_mut(),
        "BU METİN BU KADAR KÜÇÜK BİR ALANA ASLA SIĞAMAZ VE KESİLMEMELİDİR!",
        &sel,
        &style,
        &tiny,
        LayoutMode::ShapeAware,
        &policy,
        None,
    )
    .expect("overflow layout result");
    assert!(l_over.overflow_detected);
    assert!(l_over.font_size_px >= policy.min_font_size_px - 0.01);
}

#[test]
fn all_style_presets_and_stroke_shadow_rotation_render_cleanly() {
    let mut engine = bundled_engine();
    let presets = [
        (StylePreset::Dialogue, "ŞİMDİ NE YAPACAĞIZ?"),
        (StylePreset::Shout, "BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!"),
        (StylePreset::Thought, "Işığın gücünü hissediyorum."),
        (StylePreset::Whisper, "Kimse duymasın..."),
        (StylePreset::Narration, "O gece gökyüzü kızıla boyandı."),
        (
            StylePreset::System,
            "ÇEVİKLİK +15\nGÜÇ +20\nDAYANIKLILIK +10",
        ),
        (StylePreset::Effect, "GÖKSEL İBLİS'İN GÜCÜ!"),
        (StylePreset::Custom, "YETENEK ETKİNLEŞTİRİLDİ."),
    ];

    for (preset, sample) in presets {
        let style = TextStyle::for_preset(preset);
        let mode = if sample.contains('\n') {
            LayoutMode::PreserveExplicitBreaks
        } else {
            LayoutMode::Balanced
        };
        let (canvas, layer) = engine
            .render_standalone_text(sample, 480, 220, &style, mode, None)
            .expect("render preset");
        assert_eq!(canvas.format(), PixelFormat::Rgba8);
        let opaque_px = canvas
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 20)
            .count();
        assert!(
            opaque_px > 100,
            "preset {preset:?} rendered too few visible pixels ({opaque_px})"
        );
        assert_eq!(layer.quality.missing_glyph_count, 0);
        if sample.contains('\n') {
            assert_eq!(layer.quality.line_count, 3);
        }
    }

    let dark = ImageBuffer::from_raw(
        ImageSize::new(64, 64).expect("sz"),
        PixelFormat::Rgb8,
        vec![15u8; 64 * 64 * 3],
    )
    .expect("dark");
    let light = ImageBuffer::from_raw(
        ImageSize::new(64, 64).expect("sz"),
        PixelFormat::Rgb8,
        vec![245u8; 64 * 64 * 3],
    )
    .expect("light");
    let r = TsRect {
        x0: 0,
        y0: 0,
        x1: 64,
        y1: 64,
    };
    let dark_analysis = analyze_region_colors(&dark, r, None, 3.5);
    let light_analysis = analyze_region_colors(&light, r, None, 3.5);
    assert!(dark_analysis.recommended_fill_rgb[0] > 200);
    assert!(light_analysis.recommended_fill_rgb[0] < 40);
    assert!(dark_analysis.contrast_ratio > 10.0);
    assert!(light_analysis.contrast_ratio > 10.0);
}

#[test]
fn transactional_rollback_single_and_shared_cleaning_patch_groups() {
    let mut engine = bundled_engine();

    let r_ok = TsRect {
        x0: 30,
        y0: 40,
        x1: 230,
        y1: 210,
    };
    let r_fail = TsRect {
        x0: 290,
        y0: 90,
        x1: 318,
        y1: 112,
    };
    let (orig, det, tr, cln, patches) = build_synthetic_page(
        380,
        260,
        &[
            ("det-ok", r_ok, "ŞİMDİ NE YAPACAĞIZ?", false),
            (
                "det-fail",
                r_fail,
                "BU ÇOK UZUN BİR TÜRKÇE PARAGRAFTIR VE KÜÇÜK BALONA ASLA SIĞMAZ!",
                false,
            ),
        ],
        None,
    );

    let out = engine
        .typeset_page(&orig, None, &det, &tr, &cln, None, Some(&patches), None)
        .expect("typeset with partial rollback");
    assert_eq!(out.result.committed_patches.len(), 1);
    assert_eq!(out.result.rolled_back_patch_ids.len(), 1);
    assert_eq!(out.result.layers[1].status, TextLayerStatus::RolledBack);
    assert!(out.result.pixel_integrity.integrity_passed);
    assert_eq!(out.result.pixel_integrity.outside_allowed_changed_pixels, 0);

    for y in r_fail.y0..r_fail.y1 {
        for x in r_fail.x0..r_fail.x1 {
            let i = ((y as usize) * 380 + (x as usize)) * 3;
            assert_eq!(
                &orig.as_bytes()[i..i + 3],
                &out.final_image.as_bytes()[i..i + 3],
                "rolled-back pixel ({x},{y}) must match original verbatim"
            );
        }
    }

    // Shared cleaning patch linking two regions: if one fails, BOTH roll back atomically!
    let (orig2, det2, tr2, cln2, patches2) = build_synthetic_page(
        380,
        260,
        &[
            ("det-a", r_ok, "MERHABA!", false),
            (
                "det-b",
                r_fail,
                "BU ÇOK UZUN BİR TÜRKÇE METİNDİR VE ATOMİK GERİ ALMAYI TETİKLEMELİDİR!",
                false,
            ),
        ],
        Some("patch-shared"),
    );

    let out2 = engine
        .typeset_page(
            &orig2,
            None,
            &det2,
            &tr2,
            &cln2,
            None,
            Some(&patches2),
            None,
        )
        .expect("typeset shared patch rollback");
    assert_eq!(out2.result.committed_patches.len(), 0);
    assert_eq!(
        out2.result.rolled_back_patch_ids,
        vec!["patch-shared".to_owned()]
    );
    assert!(
        out2.result
            .layers
            .iter()
            .all(|l| l.status == TextLayerStatus::RolledBack)
    );
    assert_eq!(
        out2.final_image.as_bytes(),
        orig2.as_bytes(),
        "atomic shared-patch rollback must restore the entire original image bit-for-bit"
    );
}

#[test]
fn non_destructive_save_incremental_update_compose_and_integrity_tamper_detection() {
    let tmp = make_temp_dir("incremental");
    let cleaning_dir = tmp.join("cleaning");
    let ts_v1_dir = tmp.join("ts_v1");
    let ts_v2_dir = tmp.join("ts_v2");
    std::fs::create_dir_all(cleaning_dir.join("patches")).expect("mk patches");

    let r1 = TsRect {
        x0: 30,
        y0: 30,
        x1: 240,
        y1: 190,
    };
    let r2 = TsRect {
        x0: 270,
        y0: 210,
        x1: 470,
        y1: 370,
    };
    let (orig, det, tr, cln, patches) = build_synthetic_page(
        500,
        400,
        &[
            ("det-1", r1, "ŞİMDİ NE YAPACAĞIZ?", false),
            ("det-2", r2, "YETENEK ETKİNLEŞTİRİLDİ.", true),
        ],
        None,
    );

    let save_opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Default,
    })
    .with_overwrite(true);
    let limits = ImageLimits::default();
    for (pid, (pimg, pmask)) in &patches {
        save_image_file(
            pimg,
            &cleaning_dir.join(format!("patches/{pid}.png")),
            None,
            &save_opts,
            &limits,
        )
        .expect("save patch img");
        let mask_gray = ImageBuffer::from_raw(
            pmask.size(),
            PixelFormat::Grayscale8,
            pmask.as_bytes().to_vec(),
        )
        .expect("mask img");
        save_image_file(
            &mask_gray,
            &cleaning_dir.join(format!("patches/{pid}_mask.png")),
            None,
            &save_opts,
            &limits,
        )
        .expect("save patch mask");
    }

    let mut engine = bundled_engine();
    let v1 = engine
        .typeset_page(
            &orig,
            None,
            &det,
            &tr,
            &cln,
            Some(&cleaning_dir),
            None,
            Some(&ts_v1_dir),
        )
        .expect("v1 typeset");
    assert!(v1.result.pixel_integrity.integrity_passed);
    assert_eq!(v1.result.pixel_integrity.outside_allowed_changed_pixels, 0);
    assert!(ts_v1_dir.join("final.png").is_file());
    assert!(ts_v1_dir.join("result.json").is_file());
    assert!(ts_v1_dir.join("layers/text-layer-0001.png").is_file());
    assert!(ts_v1_dir.join("layers/text-layer-0002.png").is_file());

    let loaded_json = std::fs::read_to_string(ts_v1_dir.join("result.json")).expect("read json");
    let parsed = TypesettingResult::from_json_str(&loaded_json).expect("parse json");
    let (recomposed, allowed) =
        TypesettingEngine::compose_from_saved_result(&orig, &parsed, &ts_v1_dir)
            .expect("recompose");
    assert_eq!(recomposed.as_bytes(), v1.final_image.as_bytes());

    let mut tampered_bytes = recomposed.as_bytes().to_vec();
    tampered_bytes[0] = tampered_bytes[0].wrapping_add(17);
    let tampered = ImageBuffer::from_raw(orig.size(), PixelFormat::Rgb8, tampered_bytes)
        .expect("tampered img");
    let pi_bad = verify_typesetting_pixel_integrity(&orig, &tampered, &allowed, None)
        .expect("verify tampered");
    assert!(!pi_bad.integrity_passed);
    assert_eq!(pi_bad.outside_allowed_changed_pixels, 1);

    let v2 = engine
        .update_single_layer(
            &parsed,
            &ts_v1_dir,
            "text-layer-0001",
            &LayerUpdatePatch {
                font_family: None,
                font_size_px: Some(22.0),
                style_preset: Some(StylePreset::Shout),
                visible: Some(true),
                display_text_override: Some("HAZIR OL!".to_owned()),
            },
            Some(&orig),
            &ts_v2_dir,
        )
        .expect("incremental update");
    assert!(v2.pixel_integrity.integrity_passed);
    assert_eq!(v2.pixel_integrity.outside_allowed_changed_pixels, 0);
    let l1_v2 = v2
        .layers
        .iter()
        .find(|l| l.layer_id == "text-layer-0001")
        .expect("text-layer-0001");
    assert_eq!(l1_v2.display_text, "HAZIR OL!");
    assert!((l1_v2.quality.font_size_px - 22.0).abs() < 0.01);
    let final_v2 = decode_image_file(&ts_v2_dir.join("final.png"), &limits)
        .expect("decode v2")
        .buffer;
    assert_ne!(final_v2.as_bytes(), v1.final_image.as_bytes());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn collision_detection_and_security_guards() {
    let mut engine = bundled_engine();
    let r_a = TsRect {
        x0: 40,
        y0: 40,
        x1: 240,
        y1: 180,
    };
    let r_b = TsRect {
        x0: 60,
        y0: 60,
        x1: 260,
        y1: 200,
    };
    let (orig, det, tr, cln, patches) = build_synthetic_page(
        320,
        240,
        &[
            ("det-a", r_a, "BİRİNCİ SATIR METİN", false),
            ("det-b", r_b, "İKİNCİ ÇAKIŞAN METİN", false),
        ],
        None,
    );
    let out = engine
        .typeset_page(&orig, None, &det, &tr, &cln, None, Some(&patches), None)
        .expect("typeset collision");
    assert!(
        out.result
            .layers
            .iter()
            .any(|l| l.quality.collision_detected)
    );

    assert!(validate_safe_relative_asset_path("../secret.png").is_err());
    assert!(validate_safe_relative_asset_path("layers/layer-1.png").is_ok());

    let st = engine.run_self_test().expect("self-test");
    assert!(st.turkish_casing_ok);
    assert!(st.rollback_restored_original_ok);
    assert!(st.sibling_committed_ok);
    assert_eq!(st.outside_allowed_changed_pixels, 0);
    assert!(st.json_round_trip_ok);

    let eff = TextStyle::for_preset(StylePreset::Effect);
    let sel = engine
        .font_manager()
        .resolve_font_for_region(None, eff.font_role, eff.font_weight, eff.font_slant, "GÜÇ!")
        .expect("effect font");
    let eff_rect = TsRect {
        x0: 20,
        y0: 20,
        x1: 260,
        y1: 140,
    };
    let safe = SafeTextArea {
        bounds: eff_rect,
        shape: LayoutShape::Rectangle { rect: eff_rect },
        padding_px: 8,
        is_heuristic: false,
        source_kind: "effect_box".to_owned(),
    };
    let lay = fit_text_layout(
        engine.font_manager_mut(),
        "GÜÇ!",
        &sel,
        &eff,
        &safe,
        LayoutMode::Balanced,
        &TypesettingConfig::default().font_size_policy,
        None,
    )
    .expect("fit");
    let rnd = render_text_layer(
        engine.font_manager_mut(),
        &lay,
        &sel,
        &eff,
        [240, 40, 40],
        300,
        180,
    )
    .expect("render");
    assert!(rnd.non_transparent_pixels > 50);
}
