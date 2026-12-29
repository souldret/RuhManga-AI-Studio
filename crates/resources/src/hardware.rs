//! Enhanced hardware detection extending `ruhmanga-core::hardware` with GPU UUID / PCI bus
//! identity, utilization, temperature, explicit 5-stage CUDA readiness, and cuDNN 9 checks.

use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use ruhmanga_core::{SystemInformation, collect_system_information, probe_native_libraries};
use serde::{Deserialize, Serialize};

use crate::win32_job::{OsProcessMemory, query_current_process_memory};

const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_secs(3);
const BYTES_PER_MIB: u64 = 1024 * 1024;

/// Extended GPU device identity and live counters from `nvidia-smi`.
///
/// Note: On multi-GPU hosts, NVIDIA NVML / `nvidia-smi` index may differ from ONNX Runtime
/// CUDA device ordering (`CUDA_VISIBLE_DEVICES`); match devices by `uuid` or `pci_bus_id`
/// whenever available.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedGpuInfo {
    pub index: u32,
    pub vendor: String,
    pub name: String,
    pub uuid: Option<String>,
    pub pci_bus_id: Option<String>,
    pub driver_version: Option<String>,
    pub driver_model: Option<String>,
    pub vram_total_bytes: Option<u64>,
    pub vram_used_bytes: Option<u64>,
    pub vram_free_bytes: Option<u64>,
    pub gpu_utilization_percent: Option<f32>,
    pub memory_utilization_percent: Option<f32>,
    pub temperature_celsius: Option<f32>,
    /// True when Windows WDDM driver model is active (per-process NVML VRAM is typically unavailable).
    pub wddm_driver_model: bool,
}

/// Explicit 5-stage CUDA readiness ladder preventing false conflation of GPU presence with
/// verified CUDA inference execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CudaReadinessLadder {
    pub gpu_detected: bool,
    pub cuda_backend_available: bool,
    pub cudnn9_available: bool,
    pub cuda_provider_registered: bool,
    pub cuda_session_created: bool,
    pub cuda_execution_verified: bool,
    pub onnx_vision_cuda_ready: bool,
    pub llama_cpp_cuda_ready: bool,
    pub blocking_reasons: Vec<String>,
}

/// Complete extended hardware snapshot extending `ruhmanga-core::SystemInformation`.
#[derive(Debug, Clone, Serialize)]
pub struct ExtendedHardwareInfo {
    pub system: SystemInformation,
    pub available_parallelism: Option<usize>,
    pub current_process_memory: Option<OsProcessMemory>,
    pub extended_gpus: Vec<ExtendedGpuInfo>,
    pub cuda_readiness: CudaReadinessLadder,
    pub windows_job_objects_supported: bool,
    pub telemetry_source: String,
    pub notes: Vec<String>,
}

/// Collects extended hardware capabilities and CUDA readiness without mutating system state.
#[must_use]
pub fn collect_extended_hardware_info(extra_runtime_dirs: &[PathBuf]) -> ExtendedHardwareInfo {
    let system = collect_system_information();
    let available_parallelism = std::thread::available_parallelism().ok().map(usize::from);
    let current_process_memory = query_current_process_memory();

    let (extended_gpus, telemetry_source, mut notes) = probe_extended_nvidia_gpus();

    let probes = probe_native_libraries(extra_runtime_dirs);
    let cudnn9_available = probes
        .iter()
        .any(|p| p.found && p.library_name.to_ascii_lowercase().contains("cudnn64_9"));
    let cudart_found = probes.iter().any(|p| {
        p.found
            && (p.library_name.to_ascii_lowercase().contains("cudart")
                || p.category.to_ascii_lowercase().contains("cuda"))
    });
    let ort_cuda_ep_found = probes.iter().any(|p| {
        p.found
            && p.library_name
                .to_ascii_lowercase()
                .contains("onnxruntime_providers_cuda")
    });

    let gpu_detected = !extended_gpus.is_empty() || system.capabilities.nvidia_gpu_present;
    let cuda_backend_available = gpu_detected && (cudart_found || ort_cuda_ep_found);
    let onnx_vision_cuda_ready = gpu_detected && ort_cuda_ep_found && cudnn9_available;

    let mut blocking_reasons = Vec::new();
    if !gpu_detected {
        blocking_reasons.push("No NVIDIA GPU detected on host.".to_owned());
    } else {
        if !ort_cuda_ep_found {
            blocking_reasons.push(
                "onnxruntime_providers_cuda.dll not detected in runtime directories.".to_owned(),
            );
        }
        if !cudnn9_available {
            blocking_reasons.push(
                "cuDNN 9 (cudnn64_9.dll) not detected — ONNX Runtime Conv vision models (RT-DETR, Comic Text Mask, OCR, LaMa) require CPU EP on this host until cuDNN 9 is provisioned."
                    .to_owned(),
            );
        }
    }

    if cfg!(windows) && gpu_detected {
        notes.push(
            "Windows WDDM note: Per-process GPU VRAM counters are typically unavailable via NVML/nvidia-smi; device-wide VRAM reflects all GPU applications on the host."
                .to_owned(),
        );
    }

    let cuda_readiness = CudaReadinessLadder {
        gpu_detected,
        cuda_backend_available,
        cudnn9_available,
        cuda_provider_registered: ort_cuda_ep_found,
        cuda_session_created: false,
        cuda_execution_verified: false,
        onnx_vision_cuda_ready,
        llama_cpp_cuda_ready: gpu_detected,
        blocking_reasons,
    };

    ExtendedHardwareInfo {
        system,
        available_parallelism,
        current_process_memory,
        extended_gpus,
        cuda_readiness,
        windows_job_objects_supported: cfg!(windows),
        telemetry_source,
        notes,
    }
}

/// Probes NVIDIA GPUs via bounded-timeout `nvidia-smi` with float-safe field parsing.
pub(crate) fn probe_extended_nvidia_gpus() -> (Vec<ExtendedGpuInfo>, String, Vec<String>) {
    let query = "index,name,uuid,pci.bus_id,driver_version,memory.total,memory.used,memory.free,utilization.gpu,utilization.memory,temperature.gpu";
    let mut cmd = ruhmanga_core::silent_command("nvidia-smi");
    cmd.args([
        &format!("--query-gpu={query}"),
        "--format=csv,noheader,nounits",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return (
                Vec::new(),
                "unavailable".to_owned(),
                vec![format!(
                    "nvidia-smi unavailable ({err}); CPU-only mode supported."
                )],
            );
        }
    };

    let stdout_pipe = child.stdout.take();
    let reader_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_string(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= NVIDIA_SMI_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let output = reader_handle.join().unwrap_or_default();
    let Some(exit) = status else {
        return (
            Vec::new(),
            "timeout".to_owned(),
            vec!["nvidia-smi timed out after 3000 ms.".to_owned()],
        );
    };
    if !exit.success() {
        return (
            Vec::new(),
            "failed".to_owned(),
            vec![format!("nvidia-smi exited with status {exit}.")],
        );
    }

    let gpus = parse_extended_nvidia_smi_csv(&output);
    let source = if gpus.is_empty() {
        "unavailable".to_owned()
    } else {
        "nvidia-smi".to_owned()
    };
    (gpus, source, Vec::new())
}

/// Parses extended `nvidia-smi` CSV lines, safely handling floats (e.g. `40.53` temp) and `[N/A]`.
#[must_use]
pub fn parse_extended_nvidia_smi_csv(raw: &str) -> Vec<ExtendedGpuInfo> {
    let mut gpus = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if cols.len() < 11 {
            continue;
        }
        let Ok(index) = cols[0].parse::<u32>() else {
            continue;
        };
        let name = cols[1].to_owned();
        if name.is_empty() {
            continue;
        }
        let uuid = clean_opt_str(cols[2]);
        let pci_bus_id = clean_opt_str(cols[3]);
        let driver_version = clean_opt_str(cols[4]);
        let vram_total_bytes = parse_mib_to_bytes(cols[5]);
        let vram_used_bytes = parse_mib_to_bytes(cols[6]);
        let vram_free_bytes = parse_mib_to_bytes(cols[7]);
        let gpu_utilization_percent = parse_opt_f32(cols[8]);
        let memory_utilization_percent = parse_opt_f32(cols[9]);
        let temperature_celsius = parse_opt_f32(cols[10]);

        gpus.push(ExtendedGpuInfo {
            index,
            vendor: "NVIDIA".to_owned(),
            name,
            uuid,
            pci_bus_id,
            driver_version,
            driver_model: if cfg!(windows) {
                Some("WDDM".to_owned())
            } else {
                None
            },
            vram_total_bytes,
            vram_used_bytes,
            vram_free_bytes,
            gpu_utilization_percent,
            memory_utilization_percent,
            temperature_celsius,
            wddm_driver_model: cfg!(windows),
        });
    }
    gpus
}

fn clean_opt_str(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty()
        || t.eq_ignore_ascii_case("N/A")
        || t.eq_ignore_ascii_case("[N/A]")
        || t.eq_ignore_ascii_case("[Not Supported]")
        || t.eq_ignore_ascii_case("Not Supported")
    {
        None
    } else {
        Some(t.to_owned())
    }
}

fn parse_opt_f32(raw: &str) -> Option<f32> {
    let s = clean_opt_str(raw)?;
    let val = s.parse::<f32>().ok()?;
    if val.is_finite() { Some(val) } else { None }
}

fn parse_mib_to_bytes(raw: &str) -> Option<u64> {
    let s = clean_opt_str(raw)?;
    if let Ok(mib) = s.parse::<u64>() {
        return mib.checked_mul(BYTES_PER_MIB);
    }
    let mib_f = s.parse::<f64>().ok()?;
    if mib_f.is_finite() && mib_f >= 0.0 {
        Some((mib_f * (BYTES_PER_MIB as f64)).round() as u64)
    } else {
        None
    }
}
