#![allow(clippy::expect_used)]

//! Task 018 release benchmark for desktop preview cache latency, bounded preview retention and
//! backend initialization cost. Uses an isolated temporary directory only.
//!
//! Run: `cargo run --release -p ruhmanga-desktop --example task018_preview_bench -- <out.json>`

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ruhmanga_desktop_lib::preview::{PREVIEW_CACHE_MAX_FILES, PreviewService};
use ruhmanga_desktop_lib::settings::AppPathsInfo;
use ruhmanga_desktop_lib::state::DesktopAppState;
use ruhmanga_image::{
    ImageLimits, ImageSize, Interpolation, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    encode_image_to_bytes, generate_deterministic_pattern, resize_fit_aspect, save_image_file,
};
use ruhmanga_resources::query_current_process_memory;
use serde::Serialize;

#[derive(Serialize)]
struct ProcMem {
    working_set_bytes: u64,
    private_commit_bytes: u64,
}

fn proc_mem() -> ProcMem {
    let mem = query_current_process_memory().expect("process memory query");
    ProcMem {
        working_set_bytes: mem.working_set_bytes,
        private_commit_bytes: mem.private_commit_bytes,
    }
}

fn median_ms(samples: &mut [f64]) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    }
}

#[derive(Serialize)]
struct PreviewBench {
    iterations: usize,
    cold_input_register_ms: f64,
    warm_file_preview_ms_median: f64,
    warm_file_preview_ms_p95: f64,
    uncached_resize_plus_png_ms_median: f64,
    warm_buffer_preview_hit_ms_median: f64,
    buffer_preview_hit_speedup_vs_uncached: f64,
    storage_report_ms: f64,
    bounded_cycles: usize,
    preview_files_after_cycles: usize,
    preview_limit_files: usize,
    within_limit: bool,
    working_set_before_bytes: u64,
    working_set_after_bytes: u64,
    working_set_delta_bytes: i64,
    private_commit_before_bytes: u64,
    private_commit_after_bytes: u64,
    private_commit_delta_bytes: i64,
}

fn p95(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((sorted.len() as f64) * 0.95).ceil() as usize;
    sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
}

fn run_bench(root: &Path) -> PreviewBench {
    // 1) Real 1080x5000 webtoon source image.
    let img = generate_deterministic_pattern(
        ImageSize::new(1080, 5000).expect("size"),
        PixelFormat::Rgb8,
    )
    .expect("pattern");
    let src_path = root.join("webtoon_1080x5000.png");
    save_image_file(
        &img,
        &src_path,
        None,
        &SaveOptions::new(OutputFormat::Png {
            compression: PngCompression::Fast,
        }),
        &ImageLimits::default(),
    )
    .expect("save source");

    let previews_dir = root.join("previews");
    let svc = PreviewService::new(previews_dir, ImageLimits::default());

    // Cold registration: inspect + hash + preview resize + PNG encode.
    let t_cold = Instant::now();
    let info = svc.register_input_image(&src_path).expect("register input");
    let cold_input_register_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
    assert!(info.preview.preview_width <= 2048 && info.preview.preview_height <= 2048);
    assert!(info.preview.downscaled);

    // Warm file-preview hit (same path/tag/edge) — hash-cache + registered descriptor reuse.
    let iterations = 20usize;
    let mut warm_samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let t = Instant::now();
        let desc = svc
            .register_image_file_preview(&src_path, 2048, "src")
            .expect("warm preview");
        assert_eq!(desc.preview_id, info.preview.preview_id);
        warm_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // Uncached equivalent of generating a preview: resize_fit_aspect + PNG encode.
    let mut uncached_samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let t = Instant::now();
        let resized = resize_fit_aspect(
            &img,
            ImageSize::new(2048, 2048).expect("box"),
            Interpolation::Bilinear,
        )
        .expect("resize");
        let bytes = encode_image_to_bytes(
            &resized.image,
            OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            [255, 255, 255],
        )
        .expect("encode");
        assert!(!bytes.is_empty());
        uncached_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // Warm in-memory buffer preview hit (same seed) — must skip resize/encode entirely.
    let small =
        generate_deterministic_pattern(ImageSize::new(256, 256).expect("small"), PixelFormat::Rgb8)
            .expect("small pattern");
    let _first = svc
        .register_buffer_preview_bounded("bench", "fixed-seed", &small, 256)
        .expect("first buffer preview");
    let mut warm_buf_samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let t = Instant::now();
        let d = svc
            .register_buffer_preview_bounded("bench", "fixed-seed", &small, 256)
            .expect("warm buffer preview");
        assert!(d.preview_id.starts_with("prv-bench-"));
        warm_buf_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }

    // storage report latency (uses initialized isolated backend paths).
    let paths = AppPathsInfo::under_root(&root.join("report_probe"));
    let state = Arc::new(DesktopAppState::initialize_with_paths(paths).expect("init state"));
    let t_report = Instant::now();
    let report = state.storage_report();
    let storage_report_ms = t_report.elapsed().as_secs_f64() * 1000.0;
    assert!(report.free_disk_bytes.is_some());
    drop(state);

    // Bounded cache cycles: 50 unique buffer previews on top of existing 1080x5000 previews.
    let before = proc_mem();
    let bounded_cycles = 50usize;
    for i in 0..bounded_cycles {
        let buf = generate_deterministic_pattern(
            ImageSize::new(96, 96).expect("buf size"),
            PixelFormat::Rgb8,
        )
        .expect("buf");
        let _ = svc
            .register_buffer_preview_bounded("cyc", &format!("cycle-{i}"), &buf, 128)
            .expect("cycle preview");
    }
    let after = proc_mem();
    let stats = svc.disk_stats();

    PreviewBench {
        iterations,
        cold_input_register_ms,
        warm_file_preview_ms_median: median_ms(&mut warm_samples),
        warm_file_preview_ms_p95: p95(&warm_samples),
        uncached_resize_plus_png_ms_median: median_ms(&mut uncached_samples),
        warm_buffer_preview_hit_ms_median: median_ms(&mut warm_buf_samples),
        buffer_preview_hit_speedup_vs_uncached: 0.0,
        storage_report_ms,
        bounded_cycles,
        preview_files_after_cycles: stats.file_count,
        preview_limit_files: PREVIEW_CACHE_MAX_FILES,
        within_limit: stats.file_count <= PREVIEW_CACHE_MAX_FILES,
        working_set_before_bytes: before.working_set_bytes,
        working_set_after_bytes: after.working_set_bytes,
        working_set_delta_bytes: after.working_set_bytes as i64 - before.working_set_bytes as i64,
        private_commit_before_bytes: before.private_commit_bytes,
        private_commit_after_bytes: after.private_commit_bytes,
        private_commit_delta_bytes: after.private_commit_bytes as i64
            - before.private_commit_bytes as i64,
    }
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    backend_init_ms: f64,
    preview: PreviewBench,
    process_memory_after: ProcMem,
}

fn main() {
    let out_path = env::args().nth(1).map(PathBuf::from);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let root = env::temp_dir().join(format!(
        "ruhmanga_task018_preview_bench_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("mk bench root");

    let t_init = Instant::now();
    let paths = AppPathsInfo::under_root(&root.join("init_probe"));
    let _state = DesktopAppState::initialize_with_paths(paths).expect("init probe");
    let backend_init_ms = t_init.elapsed().as_secs_f64() * 1000.0;
    drop(_state);

    let work_root = root.join("work");
    fs::create_dir_all(&work_root).expect("mk work root");
    let mut preview = run_bench(&work_root);
    let uncached = preview.uncached_resize_plus_png_ms_median;
    if preview.warm_buffer_preview_hit_ms_median > 0.0 {
        preview.buffer_preview_hit_speedup_vs_uncached =
            uncached / preview.warm_buffer_preview_hit_ms_median;
    }
    let report = Report {
        schema: "ruhmanga.task018.preview_bench.v1",
        backend_init_ms,
        preview,
        process_memory_after: proc_mem(),
    };
    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    if let Some(path) = out_path {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).ok();
        }
        fs::write(&path, &json).expect("write report");
        println!("WROTE {}", path.display());
    } else {
        println!("{json}");
    }
    let _ = fs::remove_dir_all(&root);
}
