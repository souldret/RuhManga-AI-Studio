//! Release benchmark harness for `ruhmanga-image` across standard manga and long webtoon sizes.
//!
//! Run in release mode only:
//! `cargo run --release -p ruhmanga-image --example image_bench`

use std::process::ExitCode;
use std::time::{Duration, Instant};

use ruhmanga_core::{current_process_memory_bytes, format_bytes_mib};
use ruhmanga_image::{
    CropBoundsPolicy, ImageLimits, ImageResult, ImageSize, Interpolation, OutputFormat,
    PixelFormat, PixelRect, PngCompression, TensorPreprocessConfig, TileConfig, TilePlan,
    TileStitcher, TilingMode, decode_image_bytes, encode_image_to_bytes,
    generate_deterministic_pattern, image_to_tensor_f32, inspect_image_bytes, letterbox_resize,
    resize_exact,
};

struct BenchSpec {
    label: &'static str,
    width: u32,
    height: u32,
    iterations: usize,
    run_webp_encode: bool,
}

fn main() -> ExitCode {
    if cfg!(debug_assertions) {
        eprintln!("WARNING: running image_bench in DEBUG mode! Always run with `--release`.");
    }

    let specs = [
        BenchSpec {
            label: "1080x1920 (Standard Page)",
            width: 1080,
            height: 1920,
            iterations: 5,
            run_webp_encode: true,
        },
        BenchSpec {
            label: "2048x4096 (High-Res Spread)",
            width: 2048,
            height: 4096,
            iterations: 3,
            run_webp_encode: true,
        },
        BenchSpec {
            label: "1080x10000 (Webtoon Short)",
            width: 1080,
            height: 10_000,
            iterations: 3,
            run_webp_encode: true,
        },
        BenchSpec {
            label: "1080x30000 (Webtoon Long)",
            width: 1080,
            height: 30_000,
            iterations: 2,
            run_webp_encode: false,
        },
        BenchSpec {
            label: "1080x50000 (Webtoon Stress)",
            width: 1080,
            height: 50_000,
            iterations: 2,
            run_webp_encode: false,
        },
    ];

    println!("RuhManga AI Studio — Image Processing Release Benchmarks");
    println!("========================================================");
    println!(
        "Build profile : {}",
        if cfg!(debug_assertions) {
            "DEBUG"
        } else {
            "RELEASE"
        }
    );
    if let Some(rss) = current_process_memory_bytes() {
        println!("Baseline Proc : {}", format_bytes_mib(rss));
    }
    println!();

    for spec in &specs {
        if let Err(err) = run_one_benchmark(spec) {
            eprintln!("Benchmark `{}` failed: {err}", spec.label);
            return ExitCode::FAILURE;
        }
    }

    ExitCode::SUCCESS
}

fn run_one_benchmark(spec: &BenchSpec) -> ImageResult<()> {
    let limits = ImageLimits::default();
    let size = ImageSize::new(spec.width, spec.height)?;
    let img = generate_deterministic_pattern(size, PixelFormat::Rgb8)?;
    let rgb_bytes = img.byte_len() as u64;

    println!("--- {} ({} iter(s)) ---", spec.label, spec.iterations);
    println!("  Calc RGB8 Buffer : {}", format_bytes_mib(rgb_bytes));

    // Encode PNG (fast) once to produce an encoded fixture in memory + time encoding
    let mut png_bytes = Vec::new();
    let png_enc = measure(spec.iterations, || -> ImageResult<()> {
        png_bytes = encode_image_to_bytes(
            &img,
            OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            [255, 255, 255],
        )?;
        Ok(())
    })?;
    println!(
        "  PNG Encode (Fast): median {:.2} ms (encoded size {})",
        png_enc.median_ms,
        format_bytes_mib(png_bytes.len() as u64)
    );

    if spec.run_webp_encode {
        let mut webp_len = 0_usize;
        let webp_enc = measure(spec.iterations, || -> ImageResult<()> {
            let b = encode_image_to_bytes(&img, OutputFormat::WebpLossless, [255, 255, 255])?;
            webp_len = b.len();
            Ok(())
        })?;
        println!(
            "  WebP Lossless Enc: median {:.2} ms (encoded size {})",
            webp_enc.median_ms,
            format_bytes_mib(webp_len as u64)
        );
    } else {
        println!("  WebP Lossless Enc: SKIPPED (exceeds WebP 16383px max dimension limit)");
    }

    let meta_t = measure(spec.iterations, || -> ImageResult<()> {
        let _ = inspect_image_bytes(&png_bytes, None, &limits)?;
        Ok(())
    })?;
    println!("  Metadata Inspect : median {:.3} ms", meta_t.median_ms);

    let dec_t = measure(spec.iterations, || -> ImageResult<()> {
        let _ = decode_image_bytes(&png_bytes, None, &limits)?;
        Ok(())
    })?;
    println!("  Full PNG Decode  : median {:.2} ms", dec_t.median_ms);
    drop(png_bytes);

    let rgba_t = measure(spec.iterations, || -> ImageResult<()> {
        let _ = img.to_rgba8()?;
        Ok(())
    })?;
    println!("  RGB8 -> RGBA8    : median {:.2} ms", rgba_t.median_ms);

    let crop_rect = PixelRect::from_xywh(0, 0, spec.width.min(640), spec.height.min(640))?;
    let crop_t = measure(spec.iterations, || -> ImageResult<()> {
        let _ = img.crop(crop_rect, CropBoundsPolicy::Strict)?;
        Ok(())
    })?;
    println!("  Crop 640x640     : median {:.3} ms", crop_t.median_ms);

    // Resize & Letterbox on either full page (<= 4096) or single 1080x2048 tile for ultra-tall strips
    let tile_cfg = TileConfig {
        mode: TilingMode::Vertical,
        max_tile_width: spec.width,
        max_tile_height: 2048,
        overlap_x: 0,
        overlap_y: 256,
    };

    let mut plan_opt = None;
    let plan_t = measure(spec.iterations, || -> ImageResult<()> {
        plan_opt = Some(TilePlan::build(size, 3, tile_cfg, &limits)?);
        Ok(())
    })?;
    let Some(plan) = plan_opt else {
        return Ok(());
    };
    println!(
        "  Tile Plan ({:2} t) : median {:.4} ms (est. working {})",
        plan.tiles.len(),
        plan_t.median_ms,
        format_bytes_mib(plan.memory_estimate.estimated_total_working_bytes)
    );

    let first_tile = plan.extract_tile(&img, 0)?;
    let resize_t = measure(spec.iterations, || -> ImageResult<()> {
        let _ = resize_exact(
            &first_tile,
            ImageSize::new(640, 640)?,
            Interpolation::Bilinear,
        )?;
        Ok(())
    })?;
    println!(
        "  Resize ({}x{}->640x640 Bilinear): median {:.2} ms",
        first_tile.width(),
        first_tile.height(),
        resize_t.median_ms
    );

    let mut lb_img_opt = None;
    let lb_t = measure(spec.iterations, || -> ImageResult<()> {
        let r = letterbox_resize(
            &first_tile,
            ImageSize::new(640, 640)?,
            Interpolation::Bilinear,
            [114, 114, 114, 255],
        )?;
        lb_img_opt = Some(r.image);
        Ok(())
    })?;
    println!("  Letterbox -> 640 : median {:.2} ms", lb_t.median_ms);

    if let Some(lb_img) = lb_img_opt {
        let tensor_cfg = TensorPreprocessConfig::default();
        let tensor_t = measure(spec.iterations, || -> ImageResult<()> {
            let _ = image_to_tensor_f32(&lb_img, &tensor_cfg, None, &limits)?;
            Ok(())
        })?;
        println!("  Tensor NCHW 640  : median {:.2} ms", tensor_t.median_ms);
    }

    // Sequential tile extraction + deterministic ownership stitching (1 tile in RAM at a time)
    let mut extract_total_ms = 0.0;
    let mut stitch_total_ms = 0.0;
    for _ in 0..spec.iterations {
        let mut stitcher = TileStitcher::from_plan(&plan, PixelFormat::Rgb8)?;
        let mut ext_dur = Duration::ZERO;
        let mut st_dur = Duration::ZERO;
        for tile_spec in &plan.tiles {
            let t0 = Instant::now();
            let tile = plan.extract_tile(&img, tile_spec.index)?;
            ext_dur += t0.elapsed();

            let t1 = Instant::now();
            stitcher.place_tile(tile_spec.index, &tile)?;
            st_dur += t1.elapsed();
        }
        let t2 = Instant::now();
        let stitched = stitcher.finish()?;
        st_dur += t2.elapsed();
        debug_assert_eq!(stitched.size(), size);
        extract_total_ms += ext_dur.as_secs_f64() * 1000.0;
        stitch_total_ms += st_dur.as_secs_f64() * 1000.0;
    }
    println!(
        "  Tile Extract All : mean {:.2} ms ({} tiles sequential)",
        extract_total_ms / (spec.iterations as f64),
        plan.tiles.len()
    );
    println!(
        "  Stitch Full Img  : mean {:.2} ms",
        stitch_total_ms / (spec.iterations as f64)
    );

    if let Some(rss) = current_process_memory_bytes() {
        println!("  Measured Proc Mem: {}", format_bytes_mib(rss));
    }
    println!();
    Ok(())
}

struct Stats {
    median_ms: f64,
}

fn measure<F>(iterations: usize, mut f: F) -> ImageResult<Stats>
where
    F: FnMut() -> ImageResult<()>,
{
    let n = iterations.max(1);
    let mut samples = Vec::with_capacity(n);
    for _ in 0..n {
        let start = Instant::now();
        f()?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    let median_ms = if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    };
    Ok(Stats { median_ms })
}
