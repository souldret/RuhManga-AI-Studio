//! CLI handlers for `ruhmanga hardware`, `ruhmanga resources`, and `ruhmanga workers` (Task 011).

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::{Subcommand, ValueEnum};
use ruhmanga_core::{format_bytes_gib, format_bytes_mib};
use ruhmanga_detection::DetectionConfig;
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    save_image_file,
};
use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{DEFAULT_DETECTOR_MODEL_ID, ModelStorage};
use ruhmanga_pipeline::{
    CancellationToken, PipelineConfig, WorkerSupervisor, WorkerSupervisorConfig,
    resolve_vision_worker_executable,
};
use ruhmanga_resources::{
    HardwareProfile, ResourceBudget, ResourceEventQueue, ResourceRequest, ResourceScheduler,
    TaskPriority, TelemetryCollector, TelemetryPolicy, collect_extended_hardware_info,
    plan_adaptive_batch, plan_adaptive_tiling, resolve_hardware_profile,
};
use ruhmanga_worker_protocol::{StageWorkPayload, WorkerOperation, WorkerResponsePayload};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliHardwareProfile {
    Auto,
    CpuOnly,
    LowMemory,
    Balanced,
    HighPerformance,
}

impl From<CliHardwareProfile> for HardwareProfile {
    fn from(v: CliHardwareProfile) -> Self {
        match v {
            CliHardwareProfile::Auto => Self::Auto,
            CliHardwareProfile::CpuOnly => Self::CpuOnly,
            CliHardwareProfile::LowMemory => Self::LowMemory,
            CliHardwareProfile::Balanced => Self::Balanced,
            CliHardwareProfile::HighPerformance => Self::HighPerformance,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum HardwareCommands {
    /// Display extended CPU, RAM, GPU, CUDA readiness ladder, and process memory info.
    Info {
        #[arg(long)]
        json: bool,
    },
    /// Diagnose GPU, cuDNN 9, Windows Job Objects, and telemetry compatibility.
    Diagnose {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ResourcesCommands {
    /// Capture one live hardware telemetry sample and memory pressure evaluation.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Recommend a hardware execution profile from actual available RAM/VRAM.
    Recommend {
        #[arg(long, value_enum, default_value_t = CliHardwareProfile::Auto)]
        profile: CliHardwareProfile,
        #[arg(long)]
        json: bool,
    },
    /// Compute a resource budget, thread budget, and adaptive tile/batch plan for a pipeline config.
    Plan {
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliHardwareProfile::Auto)]
        profile: CliHardwareProfile,
        #[arg(long, default_value_t = 1080)]
        image_width: u32,
        #[arg(long, default_value_t = 6000)]
        image_height: u32,
        #[arg(long)]
        json: bool,
    },
    /// Run resource budget, reservation lease, adaptive batch/tile, and Job Object self-test.
    SelfTest {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum WorkersCommands {
    /// Check isolated vision worker executable resolution, Job Object support, and capabilities.
    Diagnose {
        #[arg(long)]
        json: bool,
    },
    /// Spawn isolated `ruhmanga-vision-worker`, verify Handshake/Ping/Status/Shutdown (and optional real model reuse).
    SelfTest {
        /// Run real RT-DETR inference twice inside the isolated worker to verify warm session reuse and eviction.
        #[arg(long)]
        real_models: bool,
        #[arg(long, default_value = "cpu")]
        device: String,
        #[arg(long)]
        json: bool,
    },
}

fn print_json<T: Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("Error: JSON serialization failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn runtime_dirs(runtime_config: &RuntimeConfig) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(ref p) = runtime_config.library_path
        && let Some(d) = p.parent()
    {
        dirs.push(d.to_path_buf());
    }
    if let Ok(resolved) = ruhmanga_inference::resolve_runtime_library_path(runtime_config)
        && let Some(d) = resolved.parent()
    {
        dirs.push(d.to_path_buf());
    }
    dirs
}

pub fn handle_hardware_command(
    runtime_config: &RuntimeConfig,
    command: HardwareCommands,
) -> ExitCode {
    let dirs = runtime_dirs(runtime_config);
    let hw = collect_extended_hardware_info(&dirs);

    match command {
        HardwareCommands::Info { json } => {
            if json {
                return print_json(&hw);
            }
            println!("RuhManga Hardware Information");
            println!(
                "  OS          : {} ({})",
                hw.system.os_name, hw.system.architecture
            );
            println!(
                "  CPU         : {} (phys={:?}, log={:?}, par={:?})",
                hw.system.cpu.model.as_deref().unwrap_or("Unknown"),
                hw.system.cpu.physical_cores,
                hw.system.cpu.logical_processors,
                hw.available_parallelism
            );
            if let (Some(t), Some(a)) = (
                hw.system.memory.total_bytes,
                hw.system.memory.available_bytes,
            ) {
                println!(
                    "  RAM         : {} total / {} available",
                    format_bytes_gib(t),
                    format_bytes_gib(a)
                );
            }
            if let Some(pm) = hw.current_process_memory {
                println!(
                    "  Process Mem : working_set={} | private_commit={}",
                    format_bytes_mib(pm.working_set_bytes),
                    format_bytes_mib(pm.private_commit_bytes)
                );
            }
            for g in &hw.extended_gpus {
                println!(
                    "  GPU [{}]     : {} (PCI={}, driver={}, VRAM={:?}/{:?} free/total, util={:?}%, temp={:?}C)",
                    g.index,
                    g.name,
                    g.pci_bus_id.as_deref().unwrap_or("Unknown"),
                    g.driver_version.as_deref().unwrap_or("Unknown"),
                    g.vram_free_bytes.map(format_bytes_mib),
                    g.vram_total_bytes.map(format_bytes_mib),
                    g.gpu_utilization_percent,
                    g.temperature_celsius
                );
            }
            println!(
                "  CUDA Ladder : gpu_detected={} cuda_ep={} cudnn9={} vision_cuda_ready={} llama_cuda_ready={}",
                hw.cuda_readiness.gpu_detected,
                hw.cuda_readiness.cuda_provider_registered,
                hw.cuda_readiness.cudnn9_available,
                hw.cuda_readiness.onnx_vision_cuda_ready,
                hw.cuda_readiness.llama_cpp_cuda_ready
            );
            println!("  Job Objects : {}", hw.windows_job_objects_supported);
            ExitCode::SUCCESS
        }
        HardwareCommands::Diagnose { json } => {
            #[derive(Serialize)]
            struct HardwareDiagnosis {
                cpu_ready: bool,
                onnx_vision_cuda_ready: bool,
                llama_cpp_cuda_ready: bool,
                windows_job_objects_supported: bool,
                telemetry_source: String,
                blocking_reasons: Vec<String>,
                notes: Vec<String>,
            }
            let diag = HardwareDiagnosis {
                cpu_ready: hw.system.capabilities.cpu_inference_supported,
                onnx_vision_cuda_ready: hw.cuda_readiness.onnx_vision_cuda_ready,
                llama_cpp_cuda_ready: hw.cuda_readiness.llama_cpp_cuda_ready,
                windows_job_objects_supported: hw.windows_job_objects_supported,
                telemetry_source: hw.telemetry_source.clone(),
                blocking_reasons: hw.cuda_readiness.blocking_reasons.clone(),
                notes: hw.notes.clone(),
            };
            if json {
                return print_json(&diag);
            }
            println!("RuhManga Hardware Diagnosis");
            println!("  CPU Inference Ready     : {}", diag.cpu_ready);
            println!(
                "  ONNX Vision CUDA Ready  : {}",
                diag.onnx_vision_cuda_ready
            );
            println!("  llama.cpp CUDA Ready    : {}", diag.llama_cpp_cuda_ready);
            println!(
                "  Windows Job Objects     : {}",
                diag.windows_job_objects_supported
            );
            println!("  GPU Telemetry Source    : {}", diag.telemetry_source);
            for b in &diag.blocking_reasons {
                println!("  [BLOCKER] {b}");
            }
            for n in &diag.notes {
                println!("  [NOTE]    {n}");
            }
            ExitCode::SUCCESS
        }
    }
}

pub fn handle_resources_command(
    runtime_config: &RuntimeConfig,
    command: ResourcesCommands,
) -> ExitCode {
    let dirs = runtime_dirs(runtime_config);
    let hw = collect_extended_hardware_info(&dirs);
    let collector = TelemetryCollector::new(TelemetryPolicy::default());

    match command {
        ResourcesCommands::Status { json } => {
            let sample = collector.sample(false, true, None, None);
            let budget = ResourceBudget::from_hardware(&hw);
            let pressure = budget.evaluate_memory_pressure(&sample);
            #[derive(Serialize)]
            struct StatusOut {
                memory_pressure: ruhmanga_resources::MemoryPressureLevel,
                telemetry: ruhmanga_resources::TelemetrySample,
                default_budget: ResourceBudget,
            }
            let out = StatusOut {
                memory_pressure: pressure,
                telemetry: sample,
                default_budget: budget,
            };
            if json {
                return print_json(&out);
            }
            println!("RuhManga Live Resource Status");
            println!("  Memory Pressure : {:?}", out.memory_pressure);
            println!(
                "  Sample Overhead : {:.2} ms",
                out.telemetry.sample_overhead_ms
            );
            if let (Some(a), Some(t)) = (
                out.telemetry.available_ram_bytes,
                out.telemetry.total_ram_bytes,
            ) {
                println!(
                    "  System RAM      : {} available / {} total ({:?})",
                    format_bytes_gib(a),
                    format_bytes_gib(t),
                    out.telemetry.ram_state
                );
            }
            if let Some(g) = out.telemetry.gpus.first() {
                println!(
                    "  GPU [{}] VRAM    : {} free / {} total (per-process={:?}, util={:?}%)",
                    g.device_index,
                    g.free_vram_bytes
                        .map(format_bytes_mib)
                        .unwrap_or_else(|| "N/A".to_owned()),
                    g.total_vram_bytes
                        .map(format_bytes_mib)
                        .unwrap_or_else(|| "N/A".to_owned()),
                    g.per_process_vram_state,
                    g.gpu_utilization_percent
                );
            } else {
                println!("  GPU Telemetry   : {:?}", out.telemetry.gpu_state);
            }
            ExitCode::SUCCESS
        }
        ResourcesCommands::Recommend { profile, json } => {
            let sample = collector.sample(false, true, None, None);
            let rec = resolve_hardware_profile(&hw, &sample, profile.into());
            if json {
                return print_json(&rec);
            }
            println!("RuhManga Hardware Profile Recommendation");
            println!("  Requested Profile     : {}", rec.requested_profile);
            println!("  Effective Profile     : {}", rec.effective_profile);
            println!("  VRAM Class            : {:?}", rec.vram_class);
            println!(
                "  Vision Device         : {}",
                rec.recommended_vision_device
            );
            println!(
                "  Translation Device    : {}",
                rec.recommended_translation_device
            );
            println!(
                "  CPU Thread Budget     : ort_intra={} ort_inter={} llama={} rayon={}",
                rec.thread_budget.onnx_intra_op_threads,
                rec.thread_budget.onnx_inter_op_threads,
                rec.thread_budget.llama_cpp_threads,
                rec.thread_budget.rayon_worker_threads
            );
            println!("  Keep Worker Warm      : {}", rec.keep_vision_worker_warm);
            for r in &rec.rationale {
                println!("  [WHY]      {r}");
            }
            for a in &rec.advisories {
                println!("  [ADVISORY] {a}");
            }
            ExitCode::SUCCESS
        }
        ResourcesCommands::Plan {
            config,
            profile,
            image_width,
            image_height,
            json,
        } => {
            let pipeline_cfg = if let Some(ref p) = config {
                match std::fs::read_to_string(p)
                    .and_then(|s| PipelineConfig::from_json_str(&s).map_err(std::io::Error::other))
                {
                    Ok(c) => Some(c),
                    Err(err) => {
                        eprintln!("Error loading config `{}`: {err}", p.display());
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                None
            };
            let sample = collector.sample(false, true, None, None);
            let rec = resolve_hardware_profile(&hw, &sample, profile.into());
            let pressure = rec.budget.evaluate_memory_pressure(&sample);
            let det_tile =
                plan_adaptive_tiling("detect", image_width, image_height, &rec.budget, pressure);
            let lama_tile =
                plan_adaptive_tiling("clean", image_width, image_height, &rec.budget, pressure);
            let seg_batch = plan_adaptive_batch(
                ruhmanga_resources::ModelBatchCapabilities::for_known_model("comic-text-mask-fp32"),
                8,
                &rec.budget,
                pressure,
            );
            let ocr_batch = plan_adaptive_batch(
                ruhmanga_resources::ModelBatchCapabilities::for_known_model("paddle-ocr-v5-korean"),
                8,
                &rec.budget,
                pressure,
            );

            #[derive(Serialize)]
            struct ResourcePlanOut {
                config_preset: Option<String>,
                memory_pressure: ruhmanga_resources::MemoryPressureLevel,
                recommendation: ruhmanga_resources::HardwareRecommendation,
                detection_tiling: ruhmanga_resources::AdaptiveTileDecision,
                lama_tiling: ruhmanga_resources::AdaptiveTileDecision,
                segmentation_batch: ruhmanga_resources::AdaptiveBatchDecision,
                ocr_batch: ruhmanga_resources::AdaptiveBatchDecision,
            }
            let out = ResourcePlanOut {
                config_preset: pipeline_cfg.map(|c| c.preset.as_str().to_owned()),
                memory_pressure: pressure,
                recommendation: rec,
                detection_tiling: det_tile,
                lama_tiling: lama_tile,
                segmentation_batch: seg_batch,
                ocr_batch,
            };
            if json {
                return print_json(&out);
            }
            println!("RuhManga Resource Execution Plan ({image_width}x{image_height})");
            println!(
                "  Effective Profile : {}",
                out.recommendation.effective_profile
            );
            println!("  Memory Pressure   : {:?}", out.memory_pressure);
            println!(
                "  Detection Tile    : {}x{} (overlap={}, tiles={})",
                out.detection_tiling.selected_tile_width,
                out.detection_tiling.selected_tile_height,
                out.detection_tiling.overlap_px,
                out.detection_tiling.estimated_tile_count
            );
            println!(
                "  LaMa Tile Cap     : {}x{} (overlap={})",
                out.lama_tiling.selected_tile_width,
                out.lama_tiling.selected_tile_height,
                out.lama_tiling.overlap_px
            );
            println!(
                "  Batch Decisions   : seg={} ({}), ocr={} ({})",
                out.segmentation_batch.selected_batch_size,
                out.segmentation_batch.reason,
                out.ocr_batch.selected_batch_size,
                out.ocr_batch.reason
            );
            ExitCode::SUCCESS
        }
        ResourcesCommands::SelfTest { json } => {
            let t0 = Instant::now();
            let sample = collector.sample(false, true, None, None);
            let budget = ResourceBudget::from_hardware(&hw);
            let budget_ok = budget.validate().is_ok();
            let sched = ResourceScheduler::new(budget.clone());
            let req = ResourceRequest {
                request_id: "self-test-1".to_owned(),
                stage_name: "detect".to_owned(),
                model_id: Some(DEFAULT_DETECTOR_MODEL_ID.to_owned()),
                requested_device: ruhmanga_resources::RequestedExecutionDevice::Cpu,
                estimated_ram_bytes: 64 * 1024 * 1024,
                estimated_vram_bytes: 0,
                estimated_tensor_bytes: 8 * 1024 * 1024,
                batch_size: 1,
                priority: TaskPriority::Foreground,
                requires_gpu_slot: false,
            };
            let lease_ok = match sched.try_admit(&req, &sample, 0) {
                Ok((_, Some(lease))) => {
                    drop(lease);
                    sched.snapshot().active_reservation_count == 0
                }
                _ => false,
            };
            let job_object_ok = if cfg!(windows) {
                ruhmanga_resources::ProcessJobObject::create(
                    ruhmanga_resources::JobObjectConfig::default(),
                )
                .map(|j| j.is_active())
                .unwrap_or(false)
            } else {
                true
            };
            let passed = budget_ok && lease_ok && job_object_ok;

            #[derive(Serialize)]
            struct ResSelfTest {
                passed: bool,
                budget_valid: bool,
                lease_roundtrip_zero_leak: bool,
                windows_job_object_verified: bool,
                telemetry_overhead_ms: f64,
                total_ms: f64,
            }
            let rep = ResSelfTest {
                passed,
                budget_valid: budget_ok,
                lease_roundtrip_zero_leak: lease_ok,
                windows_job_object_verified: job_object_ok,
                telemetry_overhead_ms: sample.sample_overhead_ms,
                total_ms: t0.elapsed().as_secs_f64() * 1000.0,
            };
            if json {
                let c = print_json(&rep);
                return if passed { c } else { ExitCode::FAILURE };
            }
            println!(
                "RuhManga Resources Self-Test: {}",
                if passed { "PASS" } else { "FAIL" }
            );
            println!("  Budget Validation      : {}", rep.budget_valid);
            println!(
                "  Lease Zero-Leak Check  : {}",
                rep.lease_roundtrip_zero_leak
            );
            println!(
                "  Windows Job Object     : {}",
                rep.windows_job_object_verified
            );
            println!(
                "  Telemetry Overhead     : {:.2} ms",
                rep.telemetry_overhead_ms
            );
            if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

pub fn handle_workers_command(
    runtime_config: &RuntimeConfig,
    models_dir: Option<PathBuf>,
    command: WorkersCommands,
) -> ExitCode {
    let storage = match ModelStorage::resolve(models_dir) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("Error resolving models storage: {err}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        WorkersCommands::Diagnose { json } => {
            let exe = resolve_vision_worker_executable(None);
            let found = exe.is_some();
            #[derive(Serialize)]
            struct WorkerDiag {
                worker_executable_found: bool,
                worker_executable_path: Option<PathBuf>,
                protocol_version: u32,
                windows_job_object_supported: bool,
                models_root: PathBuf,
            }
            let out = WorkerDiag {
                worker_executable_found: found,
                worker_executable_path: exe,
                protocol_version: ruhmanga_worker_protocol::PROTOCOL_VERSION,
                windows_job_object_supported: cfg!(windows),
                models_root: storage.root_dir().to_path_buf(),
            };
            if json {
                let c = print_json(&out);
                return if found { c } else { ExitCode::FAILURE };
            }
            println!("RuhManga Vision Worker Diagnosis");
            println!("  Worker Binary Found : {}", out.worker_executable_found);
            println!(
                "  Worker Binary Path  : {}",
                out.worker_executable_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "NOT FOUND".to_owned())
            );
            println!("  IPC Protocol Version: v{}", out.protocol_version);
            println!(
                "  Windows Job Objects : {}",
                out.windows_job_object_supported
            );
            if found {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        WorkersCommands::SelfTest {
            real_models,
            device,
            json,
        } => {
            let t0 = Instant::now();
            let mut sup_cfg =
                WorkerSupervisorConfig::for_models_root(storage.root_dir().to_path_buf());
            sup_cfg.runtime_library_path = runtime_config.library_path.clone();
            let events = ResourceEventQueue::new(64);
            let sup = WorkerSupervisor::new(sup_cfg, events);

            let hs = match sup.ensure_started() {
                Ok(h) => h,
                Err(err) => {
                    eprintln!("Error starting vision worker: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let snap_live = sup.snapshot();
            let ping_ok = sup.ping().is_ok();

            let mut real_detect_cold_ms: Option<f64> = None;
            let mut real_detect_warm_ms: Option<f64> = None;
            let mut warm_session_reused = false;
            let mut eviction_verified = false;

            if real_models {
                let tmp = std::env::temp_dir()
                    .join(format!("ruhmanga_worker_selftest_{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&tmp);
                let _ = std::fs::create_dir_all(&tmp);
                let img_path = tmp.join("fixture.png");
                if let Ok(sz) = ImageSize::new(320, 320)
                    && let Ok(b) =
                        ImageBuffer::from_raw(sz, PixelFormat::Rgb8, vec![240u8; 320 * 320 * 3])
                {
                    let opts = SaveOptions::new(OutputFormat::Png {
                        compression: PngCompression::Fast,
                    })
                    .with_overwrite(true);
                    let _ = save_image_file(&b, &img_path, None, &opts, &ImageLimits::default());
                }
                let det_cfg_json =
                    serde_json::to_string(&DetectionConfig::default()).unwrap_or_default();
                let lim_json = serde_json::to_string(&ImageLimits::default()).unwrap_or_default();

                let make_op = |out_sub: &str| {
                    WorkerOperation::Detect(StageWorkPayload {
                        model_id: DEFAULT_DETECTOR_MODEL_ID.to_owned(),
                        device: device.clone(),
                        cuda_device_id: 0,
                        input_image_path: img_path.to_string_lossy().into_owned(),
                        output_dir: tmp.join(out_sub).to_string_lossy().into_owned(),
                        detections_json_path: None,
                        segmentation_json_path: None,
                        segmentation_dir: None,
                        stage_config_json: det_cfg_json.clone(),
                        image_limits_json: lim_json.clone(),
                        debug_enabled: false,
                        intra_threads: None,
                        inter_threads: Some(1),
                        cuda_memory_limit_bytes: None,
                    })
                };

                let cancel = CancellationToken::new();
                let timeout = sup.stage_timeout("detect");
                let r1 = sup.send_request(None, make_op("run1"), timeout, &cancel, false);
                let r2 = sup.send_request(None, make_op("run2"), timeout, &cancel, false);
                if let (Ok(resp1), Ok(resp2)) = (r1, r2) {
                    if let Some(WorkerResponsePayload::StageResult(s1)) = resp1.payload {
                        real_detect_cold_ms = Some(s1.model_load_ms + s1.inference_ms);
                    }
                    if let Some(WorkerResponsePayload::StageResult(s2)) = resp2.payload {
                        real_detect_warm_ms = Some(s2.model_load_ms + s2.inference_ms);
                        warm_session_reused = s2.session_reused && s2.model_load_ms == 0.0;
                    }
                }
                eviction_verified = sup.unload_model(DEFAULT_DETECTOR_MODEL_ID).unwrap_or(false);
                let _ = std::fs::remove_dir_all(&tmp);
            }

            let shutdown_ok = sup.shutdown().is_ok();
            let passed = ping_ok
                && shutdown_ok
                && (!real_models || (warm_session_reused && eviction_verified));

            #[derive(Serialize)]
            struct WorkerSelfTestOut {
                passed: bool,
                worker_pid: u32,
                parent_pid: u32,
                separate_os_process: bool,
                job_object_active: bool,
                onnxruntime_version: Option<String>,
                cudnn9_detected: bool,
                ping_ok: bool,
                real_models_tested: bool,
                real_detect_cold_ms: Option<f64>,
                real_detect_warm_ms: Option<f64>,
                warm_session_reused: bool,
                eviction_verified: bool,
                clean_shutdown_ok: bool,
                total_ms: f64,
            }
            let out = WorkerSelfTestOut {
                passed,
                worker_pid: hs.worker_pid,
                parent_pid: std::process::id(),
                separate_os_process: hs.worker_pid != std::process::id(),
                job_object_active: snap_live.job_object_active,
                onnxruntime_version: hs.onnxruntime_version,
                cudnn9_detected: hs.cudnn9_detected,
                ping_ok,
                real_models_tested: real_models,
                real_detect_cold_ms,
                real_detect_warm_ms,
                warm_session_reused,
                eviction_verified,
                clean_shutdown_ok: shutdown_ok,
                total_ms: t0.elapsed().as_secs_f64() * 1000.0,
            };
            if json {
                let c = print_json(&out);
                return if passed { c } else { ExitCode::FAILURE };
            }
            println!(
                "RuhManga Isolated Vision Worker Self-Test: {}",
                if passed { "PASS" } else { "FAIL" }
            );
            println!(
                "  Process Isolation  : parent_pid={} != worker_pid={} (separate={})",
                out.parent_pid, out.worker_pid, out.separate_os_process
            );
            println!("  Windows Job Object : {}", out.job_object_active);
            println!(
                "  ONNX Runtime       : {} (cuDNN 9={})",
                out.onnxruntime_version.as_deref().unwrap_or("unavailable"),
                out.cudnn9_detected
            );
            if real_models {
                println!("  Cold Detect (ms)   : {:?}", out.real_detect_cold_ms);
                println!("  Warm Detect (ms)   : {:?}", out.real_detect_warm_ms);
                println!("  Session Reused     : {}", out.warm_session_reused);
                println!("  Model Evicted      : {}", out.eviction_verified);
            }
            println!("  Clean Shutdown     : {}", out.clean_shutdown_ok);
            if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
