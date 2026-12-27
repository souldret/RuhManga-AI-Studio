//! Comprehensive integration tests for `ruhmanga-image` covering Phases D through S.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ruhmanga_image::{
    AlphaPolicy, ChannelOrder, CropBoundsPolicy, FloatRect, ImageBuffer, ImageError, ImageFormat,
    ImageLimits, ImageResult, ImageSize, Interpolation, MaskBuffer, MaskKind, Normalization,
    OutputFormat, PixelFormat, PixelRect, PngCompression, RoundingPolicy, SaveOptions,
    SpatialTransform, TensorLayout, TensorPreprocessConfig, TileConfig, TileStitcher, TilingMode,
    composite_with_mask, decode_image_bytes, decode_image_file, encode_image_to_bytes,
    extract_tiles_to_dir, generate_deterministic_pattern, image_to_tensor_f32, image_to_tensor_u8,
    inspect_image_bytes, inspect_image_file, letterbox_resize, load_and_validate_manifest,
    rasterize_float_rect, resize_exact, save_image_file, stitch_from_manifest,
};

fn unique_temp_dir(label: &str) -> ImageResult<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_img_test_{label}_{}_{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| ImageError::io(&dir, e))?;
    Ok(dir)
}

#[test]
fn png_jpeg_webp_roundtrip_alpha_unicode_and_overwrite_protection()
-> Result<(), Box<dyn std::error::Error>> {
    let limits = ImageLimits::default();
    let dir = unique_temp_dir("Çeviri_Bölüm_ŞİĞÜÖÇ")?;

    // 1. RGB8 PNG lossless round-trip on Turkish Unicode path
    let rgb = generate_deterministic_pattern(ImageSize::new(137, 211)?, PixelFormat::Rgb8)?;
    let png_path = dir.join("sayfa_01_çğıİöşü.png");
    let png_opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Fast,
    });
    let saved = save_image_file(&rgb, &png_path, None, &png_opts, &limits)?;
    assert!(saved.verified);
    let dec_png = decode_image_file(&png_path, &limits)?;
    assert_eq!(dec_png.metadata.format, ImageFormat::Png);
    assert_eq!(rgb.diff_pixel_count(&dec_png.buffer)?, 0);

    // Overwrite protection: default overwrite=false must reject existing path
    assert!(matches!(
        save_image_file(&rgb, &png_path, None, &png_opts, &limits),
        Err(ImageError::ExistingOutput { .. })
    ));
    // Source == output must always be rejected even if overwrite=true
    assert!(matches!(
        save_image_file(
            &rgb,
            &png_path,
            Some(&png_path),
            &png_opts.with_overwrite(true),
            &limits
        ),
        Err(ImageError::ExistingOutput { .. })
    ));
    // Explicit overwrite=true on distinct output must succeed on Windows
    save_image_file(
        &rgb,
        &png_path,
        None,
        &png_opts.with_overwrite(true),
        &limits,
    )?;

    // 2. RGBA8 PNG + WebP lossless round-trip preserving alpha bit-for-bit
    let rgba = generate_deterministic_pattern(ImageSize::new(97, 83)?, PixelFormat::Rgba8)?;
    let webp_path = dir.join("alpha_şeffaf.webp");
    save_image_file(
        &rgba,
        &webp_path,
        None,
        &SaveOptions::new(OutputFormat::WebpLossless),
        &limits,
    )?;
    let dec_webp = decode_image_file(&webp_path, &limits)?;
    assert_eq!(dec_webp.metadata.format, ImageFormat::Webp);
    assert!(dec_webp.metadata.has_alpha);
    assert_eq!(dec_webp.buffer.format(), PixelFormat::Rgba8);
    assert_eq!(rgba.diff_pixel_count(&dec_webp.buffer)?, 0);

    // 3. JPEG encode & content-based format detection even with misleading `.png` extension
    let misleading_path = dir.join("actually_jpeg.png");
    save_image_file(
        &rgba,
        &misleading_path,
        None,
        &SaveOptions::new(OutputFormat::Jpeg { quality: 90 }),
        &limits,
    )?;
    let meta = inspect_image_file(&misleading_path, &limits)?;
    assert_eq!(meta.format, ImageFormat::Jpeg);
    assert_eq!(meta.width, 97);
    assert_eq!(meta.height, 83);
    assert!(!meta.has_alpha);
    let dec_jpg = decode_image_file(&misleading_path, &limits)?;
    assert_eq!(dec_jpg.buffer.size(), ImageSize::new(97, 83)?);

    // 4. Grayscale PNG round-trip
    let gray = generate_deterministic_pattern(ImageSize::new(63, 45)?, PixelFormat::Grayscale8)?;
    let gray_bytes = encode_image_to_bytes(
        &gray,
        OutputFormat::Png {
            compression: PngCompression::Fast,
        },
        [255, 255, 255],
    )?;
    let dec_gray = decode_image_bytes(&gray_bytes, None, &limits)?;
    assert_eq!(dec_gray.buffer.format(), PixelFormat::Grayscale8);
    assert_eq!(gray.diff_pixel_count(&dec_gray.buffer)?, 0);

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn corrupted_truncated_unsupported_and_oversized_headers_fail_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    let limits = ImageLimits::default();

    // Corrupted random bytes
    assert!(matches!(
        decode_image_bytes(b"not an image at all", None, &limits),
        Err(ImageError::UnsupportedFormat { .. })
    ));

    // Truncated PNG
    let tiny = generate_deterministic_pattern(ImageSize::new(16, 16)?, PixelFormat::Rgb8)?;
    let valid_png = encode_image_to_bytes(
        &tiny,
        OutputFormat::Png {
            compression: PngCompression::Default,
        },
        [255, 255, 255],
    )?;
    let truncated = &valid_png[..valid_png.len() / 2];
    assert!(decode_image_bytes(truncated, None, &limits).is_err());

    // Oversized header crafted in PNG IHDR (50,000 x 50,000 = 2.5 billion pixels)
    let mut bomb_png = valid_png.clone();
    bomb_png[16..20].copy_from_slice(&50_000_u32.to_be_bytes());
    bomb_png[20..24].copy_from_slice(&50_000_u32.to_be_bytes());
    let tight_limits = ImageLimits {
        max_width: 1000,
        max_height: 1000,
        ..ImageLimits::default()
    };
    assert!(inspect_image_bytes(&bomb_png, None, &tight_limits).is_err());

    // File size limit check
    let tiny_file_limit = ImageLimits {
        max_input_file_bytes: 16,
        ..ImageLimits::default()
    };
    assert!(matches!(
        inspect_image_bytes(&valid_png, None, &tiny_file_limit),
        Err(ImageError::LimitExceeded {
            limit: "max_input_file_bytes",
            ..
        })
    ));

    Ok(())
}

#[test]
fn tiling_stitching_manifest_security_and_edge_cases() -> Result<(), Box<dyn std::error::Error>> {
    let limits = ImageLimits::default();
    let dir = unique_temp_dir("tiling_security")?;

    // Long vertical image (1080 x 4500) + fine line / deterministic pattern
    let long_size = ImageSize::new(1080, 4500)?;
    let long_img = generate_deterministic_pattern(long_size, PixelFormat::Rgb8)?;
    let v_cfg = TileConfig {
        mode: TilingMode::Vertical,
        max_tile_width: 1080,
        max_tile_height: 2048,
        overlap_x: 0,
        overlap_y: 256,
    };
    let v_plan = ruhmanga_image::TilePlan::build(long_size, 3, v_cfg, &limits)?;
    assert_eq!(v_plan.cols, 1);
    assert_eq!(v_plan.rows, 3);

    // Extract to disk + stitch back from manifest -> 0 pixel differences
    let tile_dir = dir.join("tiles_vertical");
    let (manifest_path, _manifest) =
        extract_tiles_to_dir(&long_img, &v_plan, &tile_dir, false, &limits)?;
    let stitched = stitch_from_manifest(&manifest_path, &limits)?;
    assert_eq!(long_img.diff_pixel_count(&stitched)?, 0);

    // 2D Grid tiling + RGBA8 round-trip (reverse placement order)
    let wide_size = ImageSize::new(1025, 773)?;
    let wide_rgba = generate_deterministic_pattern(wide_size, PixelFormat::Rgba8)?;
    let g_cfg = TileConfig {
        mode: TilingMode::Grid2D,
        max_tile_width: 400,
        max_tile_height: 300,
        overlap_x: 64,
        overlap_y: 48,
    };
    let g_plan = ruhmanga_image::TilePlan::build(wide_size, 4, g_cfg, &limits)?;
    assert!(g_plan.cols >= 3 && g_plan.rows >= 3);

    let mut stitcher = TileStitcher::from_plan(&g_plan, PixelFormat::Rgba8)?;
    for spec in g_plan.tiles.iter().rev() {
        let t = g_plan.extract_tile(&wide_rgba, spec.index)?;
        stitcher.place_tile(spec.index, &t)?;
    }
    let stitched_rgba = stitcher.finish()?;
    assert_eq!(wide_rgba.diff_pixel_count(&stitched_rgba)?, 0);

    // Duplicate tile rejection
    let mut dup_stitcher = TileStitcher::from_plan(&g_plan, PixelFormat::Rgba8)?;
    let t0 = g_plan.extract_tile(&wide_rgba, 0)?;
    dup_stitcher.place_tile(0, &t0)?;
    assert!(matches!(
        dup_stitcher.place_tile(0, &t0),
        Err(ImageError::InvalidManifest { .. })
    ));

    // Missing tile detection
    assert!(matches!(
        dup_stitcher.finish(),
        Err(ImageError::InvalidManifest { .. })
    ));

    // Wrong tile size rejection
    let mut wrong_sz_stitcher = TileStitcher::from_plan(&g_plan, PixelFormat::Rgba8)?;
    let bad_tile = ImageBuffer::zeros(ImageSize::new(10, 10)?, PixelFormat::Rgba8)?;
    assert!(matches!(
        wrong_sz_stitcher.place_tile(0, &bad_tile),
        Err(ImageError::DimensionMismatch { .. })
    ));

    // Manifest path traversal attack rejection
    let bad_manifest_path = tile_dir.join("evil_manifest.json");
    let raw_manifest = std::fs::read_to_string(&manifest_path)?;
    let tampered = raw_manifest.replace("tile_0000_r000_c000.png", "../outside.png");
    std::fs::write(&bad_manifest_path, tampered)?;
    assert!(matches!(
        load_and_validate_manifest(&bad_manifest_path, &limits),
        Err(ImageError::PathTraversal { .. })
    ));

    // Max tile count limit check
    let low_tile_limit = ImageLimits {
        max_tile_count: 2,
        ..ImageLimits::default()
    };
    assert!(matches!(
        ruhmanga_image::TilePlan::build(long_size, 3, v_cfg, &low_tile_limit),
        Err(ImageError::LimitExceeded {
            limit: "max_tile_count",
            ..
        })
    ));

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn nested_transforms_letterbox_masks_and_tensors_work_end_to_end()
-> Result<(), Box<dyn std::error::Error>> {
    let limits = ImageLimits::default();

    // Nested chain: 1080x6000 -> vertical tile at (0, 4096) -> resize -> letterbox 640x640
    let tile_size = ImageSize::new(1080, 1904)?;
    let tile_img = generate_deterministic_pattern(tile_size, PixelFormat::Rgb8)?;
    let lb = letterbox_resize(
        &tile_img,
        ImageSize::new(640, 640)?,
        Interpolation::Bilinear,
        [114, 114, 114, 255],
    )?;

    let orig_to_tile = SpatialTransform::into_crop_local(0, 4096)?;
    let orig_to_model = orig_to_tile.then(lb.forward_transform)?;
    let model_to_orig = orig_to_model.inverse()?;

    let orig_detection = FloatRect::from_edges(120.0, 4336.0, 500.0, 4800.0)?;
    let model_detection = orig_to_model.map_rect(orig_detection)?;
    let restored_orig = model_to_orig.map_rect(model_detection)?;
    assert!((restored_orig.x0 - 120.0).abs() < 1e-8);
    assert!((restored_orig.y0 - 4336.0).abs() < 1e-8);
    assert!((restored_orig.x1 - 500.0).abs() < 1e-8);
    assert!((restored_orig.y1 - 4800.0).abs() < 1e-8);

    // Outward rasterization policy
    let raster = rasterize_float_rect(
        FloatRect::from_edges(10.2, 20.8, 30.1, 40.9)?,
        RoundingPolicy::Outward,
        ImageSize::new(100, 100)?,
        CropBoundsPolicy::Strict,
    )?;
    assert_eq!(raster, PixelRect::from_edges(10, 20, 31, 41)?);

    // Exact resize check
    let small = resize_exact(
        &tile_img,
        ImageSize::new(128, 256)?,
        Interpolation::Lanczos3,
    )?;
    assert_eq!(small.image.size(), ImageSize::new(128, 256)?);

    // Masks: union, intersection, invert, mismatch check, soft compositing
    let ms = ImageSize::new(20, 20)?;
    let m_a = MaskBuffer::from_rect(
        ms,
        PixelRect::from_xywh(2, 2, 10, 10)?,
        CropBoundsPolicy::Strict,
    )?;
    let m_b = MaskBuffer::from_rect(
        ms,
        PixelRect::from_xywh(6, 6, 10, 10)?,
        CropBoundsPolicy::Strict,
    )?;
    let u = m_a.union(&m_b)?;
    let inter = m_a.intersection(&m_b)?;
    assert!(u.coverage_ratio() > m_a.coverage_ratio());
    assert!(inter.coverage_ratio() < m_a.coverage_ratio());
    let inv = m_a.invert()?;
    assert!(((m_a.coverage_ratio() + inv.coverage_ratio()) - 1.0).abs() < 1e-12);

    let wrong_img = ImageBuffer::zeros(ImageSize::new(19, 20)?, PixelFormat::Rgb8)?;
    let right_img = ImageBuffer::zeros(ms, PixelFormat::Rgb8)?;
    assert!(matches!(
        composite_with_mask(&wrong_img, &wrong_img, &m_a),
        Err(ImageError::DimensionMismatch { .. })
    ));
    let soft = MaskBuffer::from_raw(ms, MaskKind::Soft, vec![128; 400])?;
    let white = ImageBuffer::filled(ms, PixelFormat::Rgb8, &[255, 255, 255])?;
    let blended = composite_with_mask(&right_img, &white, &soft)?;
    assert_eq!(blended.pixel(0, 0), Some(&[128, 128, 128][..]));

    // Tensor preprocessing: MeanStd + ScaleNeg1Pos1 + U8 NCHW/NHWC
    let mean_std_cfg = TensorPreprocessConfig {
        layout: TensorLayout::Nchw,
        channel_order: ChannelOrder::Rgb,
        alpha_policy: AlphaPolicy::CompositeOver {
            background: [255, 255, 255],
        },
        normalization: Normalization::MeanStd {
            mean: vec![0.485, 0.456, 0.406],
            std: vec![0.229, 0.224, 0.225],
        },
        include_batch_dim: true,
    };
    let t_f32 = image_to_tensor_f32(
        &lb.image,
        &mean_std_cfg,
        Some(lb.forward_transform),
        &limits,
    )?;
    assert_eq!(t_f32.shape, vec![1, 3, 640, 640]);
    assert_eq!(t_f32.data.len(), 3 * 640 * 640);
    assert!(t_f32.spatial_transform.is_some());

    let t_u8 = image_to_tensor_u8(
        &right_img,
        TensorLayout::Nhwc,
        ChannelOrder::Bgr,
        AlphaPolicy::Drop,
        true,
        None,
        &limits,
    )?;
    assert_eq!(t_u8.shape, vec![1, 20, 20, 3]);
    assert_eq!(t_u8.data.len(), 20 * 20 * 3);

    Ok(())
}
