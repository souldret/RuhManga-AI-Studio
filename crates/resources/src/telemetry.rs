//! Real-time hardware telemetry with explicit `Measured`/`Estimated`/`Unavailable`/`Stale`
//! semantics, bounded cached `nvidia-smi` polling, and Windows Working Set vs Private Commit
//! separation.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, RefreshKind, System};

use crate::hardware::{ExtendedGpuInfo, probe_extended_nvidia_gpus};
use crate::win32_job::{OsProcessMemory, query_current_process_memory, query_process_memory};

/// Explicit provenance state for every telemetry measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementState {
    Measured,
    Estimated,
    Unavailable,
    Stale,
}

/// Configurable sampling intervals preventing `nvidia-smi` overhead on every inference region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryPolicy {
    /// Minimum interval between GPU probes during active pipeline execution (default: `1500 ms`).
    pub active_interval_ms: u64,
    /// Minimum interval between GPU probes during idle periods (default: `8000 ms`).
    pub idle_interval_ms: u64,
    /// Age beyond which a cached sample is marked `Stale` (default: `15000 ms`).
    pub stale_after_ms: u64,
    /// Whether GPU telemetry polling is enabled.
    pub gpu_polling_enabled: bool,
}

impl Default for TelemetryPolicy {
    fn default() -> Self {
        Self {
            active_interval_ms: 1_500,
            idle_interval_ms: 15_000,
            stale_after_ms: 30_000,
            gpu_polling_enabled: true,
        }
    }
}

/// Per-process memory snapshot separating physical Working Set from Private Commit Bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessMemorySnapshot {
    pub pid: u32,
    pub state: MeasurementState,
    pub working_set_bytes: Option<u64>,
    pub peak_working_set_bytes: Option<u64>,
    pub private_commit_bytes: Option<u64>,
    pub peak_commit_bytes: Option<u64>,
}

impl ProcessMemorySnapshot {
    #[must_use]
    pub fn from_os(mem: Option<OsProcessMemory>, pid: u32) -> Self {
        match mem {
            Some(m) => Self {
                pid: m.pid,
                state: MeasurementState::Measured,
                working_set_bytes: Some(m.working_set_bytes),
                peak_working_set_bytes: Some(m.peak_working_set_bytes),
                private_commit_bytes: Some(m.private_commit_bytes),
                peak_commit_bytes: Some(m.peak_commit_bytes),
            },
            None => Self {
                pid,
                state: MeasurementState::Unavailable,
                working_set_bytes: None,
                peak_working_set_bytes: None,
                private_commit_bytes: None,
                peak_commit_bytes: None,
            },
        }
    }
}

/// Live GPU telemetry snapshot.
///
/// Device-wide VRAM reflects ALL GPU applications running on the host (desktop compositor,
/// browsers, games, etc.) and is never falsely attributed solely to RuhManga.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuTelemetrySample {
    pub device_index: u32,
    pub name: String,
    pub pci_bus_id: Option<String>,
    pub total_vram_bytes: Option<u64>,
    pub used_vram_bytes: Option<u64>,
    pub free_vram_bytes: Option<u64>,
    /// Explicitly `None` on Windows WDDM when reliable per-process VRAM is unavailable.
    pub per_process_vram_bytes: Option<u64>,
    pub per_process_vram_state: MeasurementState,
    pub gpu_utilization_percent: Option<f32>,
    pub memory_utilization_percent: Option<f32>,
    pub temperature_celsius: Option<f32>,
    pub measurement_state: MeasurementState,
    pub wddm_limitation_note: Option<String>,
}

impl GpuTelemetrySample {
    #[must_use]
    pub fn from_extended(g: &ExtendedGpuInfo, state: MeasurementState) -> Self {
        Self {
            device_index: g.index,
            name: g.name.clone(),
            pci_bus_id: g.pci_bus_id.clone(),
            total_vram_bytes: g.vram_total_bytes,
            used_vram_bytes: g.vram_used_bytes,
            free_vram_bytes: g.vram_free_bytes,
            per_process_vram_bytes: None,
            per_process_vram_state: MeasurementState::Unavailable,
            gpu_utilization_percent: g.gpu_utilization_percent,
            memory_utilization_percent: g.memory_utilization_percent,
            temperature_celsius: g.temperature_celsius,
            measurement_state: state,
            wddm_limitation_note: if g.wddm_driver_model {
                Some("Windows WDDM: per-process VRAM unavailable; device-wide VRAM includes external GPU apps.".to_owned())
            } else {
                None
            },
        }
    }
}

/// Complete point-in-time telemetry sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySample {
    pub timestamp_unix_ms: u64,
    pub sample_overhead_ms: f64,
    pub cpu_utilization_percent: Option<f32>,
    pub cpu_state: MeasurementState,
    pub total_ram_bytes: Option<u64>,
    pub available_ram_bytes: Option<u64>,
    pub ram_state: MeasurementState,
    pub parent_process_memory: ProcessMemorySnapshot,
    pub vision_worker_memory: Option<ProcessMemorySnapshot>,
    pub translation_process_memory: Option<ProcessMemorySnapshot>,
    pub gpus: Vec<GpuTelemetrySample>,
    pub gpu_state: MeasurementState,
    pub telemetry_source: String,
}

impl TelemetrySample {
    /// Returns the primary GPU's free VRAM bytes if reliably measured and non-stale.
    #[must_use]
    pub fn primary_gpu_free_vram_bytes(&self) -> Option<u64> {
        if !matches!(
            self.gpu_state,
            MeasurementState::Measured | MeasurementState::Estimated
        ) {
            return None;
        }
        self.gpus.first().and_then(|g| g.free_vram_bytes)
    }

    /// Returns the primary GPU's total VRAM bytes if available.
    #[must_use]
    pub fn primary_gpu_total_vram_bytes(&self) -> Option<u64> {
        self.gpus.first().and_then(|g| g.total_vram_bytes)
    }
}

#[derive(Debug)]
struct CachedGpuProbe {
    collected_at: Instant,
    gpus: Vec<ExtendedGpuInfo>,
    source: String,
}

/// Thread-safe hardware telemetry collector with rate-limited GPU polling.
#[derive(Debug)]
pub struct TelemetryCollector {
    policy: TelemetryPolicy,
    sys: Mutex<System>,
    cached_gpu: Mutex<Option<CachedGpuProbe>>,
}

impl TelemetryCollector {
    #[must_use]
    pub fn new(policy: TelemetryPolicy) -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
                .with_memory(MemoryRefreshKind::nothing().with_ram()),
        );
        Self {
            policy,
            sys: Mutex::new(sys),
            cached_gpu: Mutex::new(None),
        }
    }

    #[must_use]
    pub const fn policy(&self) -> TelemetryPolicy {
        self.policy
    }

    /// Collects a real hardware telemetry sample (respecting rate-limited GPU caching unless
    /// `force_gpu_refresh` is `true`).
    #[must_use]
    pub fn sample(
        &self,
        active_workload: bool,
        force_gpu_refresh: bool,
        vision_worker_pid: Option<u32>,
        translation_pid: Option<u32>,
    ) -> TelemetrySample {
        let started = Instant::now();
        let now_ms = current_unix_ms();

        let (cpu_pct, total_ram, avail_ram) = match self.sys.lock() {
            Ok(mut sys) => {
                sys.refresh_memory();
                sys.refresh_cpu_usage();
                let cpu = sys.global_cpu_usage();
                let cpu_opt = if cpu.is_finite() { Some(cpu) } else { None };
                let total = sys.total_memory();
                let avail = sys.available_memory();
                (
                    cpu_opt,
                    if total > 0 { Some(total) } else { None },
                    if total > 0 { Some(avail) } else { None },
                )
            }
            Err(_) => (None, None, None),
        };

        let parent_mem =
            ProcessMemorySnapshot::from_os(query_current_process_memory(), std::process::id());
        let worker_mem = vision_worker_pid
            .map(|pid| ProcessMemorySnapshot::from_os(query_process_memory(pid), pid));
        let tr_mem = translation_pid
            .map(|pid| ProcessMemorySnapshot::from_os(query_process_memory(pid), pid));

        let (gpus, gpu_state, source) = self.sample_gpu(active_workload, force_gpu_refresh);

        TelemetrySample {
            timestamp_unix_ms: now_ms,
            sample_overhead_ms: started.elapsed().as_secs_f64() * 1000.0,
            cpu_utilization_percent: cpu_pct,
            cpu_state: if cpu_pct.is_some() {
                MeasurementState::Measured
            } else {
                MeasurementState::Unavailable
            },
            total_ram_bytes: total_ram,
            available_ram_bytes: avail_ram,
            ram_state: if total_ram.is_some() && avail_ram.is_some() {
                MeasurementState::Measured
            } else {
                MeasurementState::Unavailable
            },
            parent_process_memory: parent_mem,
            vision_worker_memory: worker_mem,
            translation_process_memory: tr_mem,
            gpus,
            gpu_state,
            telemetry_source: source,
        }
    }

    fn sample_gpu(
        &self,
        active_workload: bool,
        force_refresh: bool,
    ) -> (Vec<GpuTelemetrySample>, MeasurementState, String) {
        if !self.policy.gpu_polling_enabled {
            return (
                Vec::new(),
                MeasurementState::Unavailable,
                "disabled".to_owned(),
            );
        }

        let min_interval = Duration::from_millis(if active_workload {
            self.policy.active_interval_ms
        } else {
            self.policy.idle_interval_ms
        });
        let stale_after = Duration::from_millis(self.policy.stale_after_ms);

        if !force_refresh
            && let Ok(guard) = self.cached_gpu.lock()
            && let Some(ref cached) = *guard
            && cached.collected_at.elapsed() < min_interval
        {
            let st = if cached.gpus.is_empty() {
                MeasurementState::Unavailable
            } else if cached.collected_at.elapsed() > stale_after {
                MeasurementState::Stale
            } else {
                MeasurementState::Measured
            };
            let samples = cached
                .gpus
                .iter()
                .map(|g| GpuTelemetrySample::from_extended(g, st))
                .collect();
            return (samples, st, cached.source.clone());
        }

        let (gpus, source, _notes) = probe_extended_nvidia_gpus();
        let st = if gpus.is_empty() {
            MeasurementState::Unavailable
        } else {
            MeasurementState::Measured
        };
        let samples: Vec<GpuTelemetrySample> = gpus
            .iter()
            .map(|g| GpuTelemetrySample::from_extended(g, st))
            .collect();

        if let Ok(mut guard) = self.cached_gpu.lock() {
            *guard = Some(CachedGpuProbe {
                collected_at: Instant::now(),
                gpus,
                source: source.clone(),
            });
        }

        (samples, st, source)
    }
}

/// Returns current UNIX epoch timestamp in milliseconds.
#[must_use]
pub fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Returns available free bytes on the volume hosting `path` (read-only, longest mount-point
/// match). Returns `None` when the platform/filesystem probe is unavailable.
#[must_use]
pub fn available_disk_space_for_path(path: &Path) -> Option<u64> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let disks = Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64)> = None;
    for disk in disks.list() {
        let mount = disk.mount_point();
        let canonical_mount = std::fs::canonicalize(mount).unwrap_or_else(|_| mount.to_path_buf());
        if target.starts_with(&canonical_mount) {
            let plen = canonical_mount.as_os_str().len();
            if best.is_none_or(|(best_len, _)| plen > best_len) {
                best = Some((plen, disk.available_space()));
            }
        }
    }
    best.map(|(_, free)| free)
}
