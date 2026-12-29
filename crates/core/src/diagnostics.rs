//! Runtime environment inspection used by `ruhmanga doctor`.
//!
//! All checks report only directly observed facts. Unverified capabilities such
//! as CUDA inference execution are explicitly marked as not verified.

use crate::process::silent_command;
use std::fmt;
use std::path::PathBuf;
use std::process::Stdio;

use crate::app_info::{AppMetadata, app_metadata};
use crate::error::{CoreError, CoreResult};

/// Outcome classification for a diagnostic probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticStatus {
    /// Fact was directly detected on the current host.
    Detected,
    /// Tool, hardware, or capability was not found or unavailable.
    NotAvailable,
    /// Present or planned, but compatibility/execution has not been verified.
    NotVerified,
}

impl fmt::Display for DiagnosticStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detected => f.write_str("DETECTED"),
            Self::NotAvailable => f.write_str("NOT AVAILABLE"),
            Self::NotVerified => f.write_str("NOT VERIFIED"),
        }
    }
}

/// Basic host and process information obtained through the Rust standard library
/// and optional read-only OS probes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInfo {
    pub os: &'static str,
    pub os_family: &'static str,
    pub os_version: Option<String>,
    pub arch: &'static str,
    pub logical_cpu_cores: Option<usize>,
    pub current_dir: Option<PathBuf>,
    pub executable_path: Option<PathBuf>,
}

/// Single GPU record reported by `nvidia-smi`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDeviceInfo {
    pub name: String,
    pub driver_version: String,
    pub memory_total_mib: Option<u64>,
    pub memory_free_mib: Option<u64>,
}

/// Result of probing NVIDIA GPUs through `nvidia-smi`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuProbeResult {
    /// `nvidia-smi` succeeded and returned one or more GPU entries.
    Detected { devices: Vec<GpuDeviceInfo> },
    /// `nvidia-smi` could not be executed or returned no usable device data.
    NotAvailable { reason: String },
}

impl GpuProbeResult {
    /// Returns the coarse status classification for the GPU probe.
    #[must_use]
    pub const fn status(&self) -> DiagnosticStatus {
        match self {
            Self::Detected { .. } => DiagnosticStatus::Detected,
            Self::NotAvailable { .. } => DiagnosticStatus::NotAvailable,
        }
    }
}

/// Explicit status for CUDA inference verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CudaVerificationStatus {
    pub status: DiagnosticStatus,
    pub summary: &'static str,
}

impl CudaVerificationStatus {
    /// Default Task 001 state: CUDA inference has not been built or tested yet.
    #[must_use]
    pub const fn unverified_not_implemented() -> Self {
        Self {
            status: DiagnosticStatus::NotVerified,
            summary: "CUDA inference test has not been performed yet; ONNX Runtime / CUDA integration is not implemented.",
        }
    }
}

/// Aggregated environment report produced by `collect_environment_report`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentReport {
    pub app: AppMetadata,
    pub host: HostInfo,
    pub nvidia_gpu: GpuProbeResult,
    pub cuda_inference: CudaVerificationStatus,
}

/// Collects observable host and GPU diagnostics without modifying system state.
#[must_use]
pub fn collect_environment_report() -> EnvironmentReport {
    let host = HostInfo {
        os: std::env::consts::OS,
        os_family: std::env::consts::FAMILY,
        os_version: probe_os_version(),
        arch: std::env::consts::ARCH,
        logical_cpu_cores: std::thread::available_parallelism()
            .ok()
            .map(std::num::NonZeroUsize::get),
        current_dir: std::env::current_dir().ok(),
        executable_path: std::env::current_exe().ok(),
    };

    let nvidia_gpu = probe_nvidia_smi();
    let cuda_inference = CudaVerificationStatus::unverified_not_implemented();

    EnvironmentReport {
        app: app_metadata(),
        host,
        nvidia_gpu,
        cuda_inference,
    }
}

/// Parses CSV lines emitted by:
/// `nvidia-smi --query-gpu=name,driver_version,memory.total,memory.free --format=csv,noheader,nounits`
pub fn parse_nvidia_smi_csv(raw: &str) -> CoreResult<Vec<GpuDeviceInfo>> {
    let mut devices = Vec::new();

    for (index, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let columns: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if columns.len() < 4 {
            return Err(CoreError::environment_probe(
                "nvidia-smi",
                format!(
                    "line {} expected 4 CSV columns, found {}",
                    index + 1,
                    columns.len()
                ),
            ));
        }

        if columns[0].is_empty() {
            return Err(CoreError::environment_probe(
                "nvidia-smi",
                format!("line {} has an empty GPU name", index + 1),
            ));
        }

        let memory_total_mib = parse_optional_u64(columns[2]);
        let memory_free_mib = parse_optional_u64(columns[3]);

        devices.push(GpuDeviceInfo {
            name: columns[0].to_owned(),
            driver_version: columns[1].to_owned(),
            memory_total_mib,
            memory_free_mib,
        });
    }

    if devices.is_empty() {
        return Err(CoreError::environment_probe(
            "nvidia-smi",
            "command returned no GPU records",
        ));
    }

    Ok(devices)
}

fn parse_optional_u64(value: &str) -> Option<u64> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("[N/A]")
        || trimmed.eq_ignore_ascii_case("N/A")
    {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

fn probe_nvidia_smi() -> GpuProbeResult {
    let output = silent_command("nvidia-smi")
        .args([
            "--query-gpu=name,driver_version,memory.total,memory.free",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            match parse_nvidia_smi_csv(&stdout) {
                Ok(devices) => GpuProbeResult::Detected { devices },
                Err(err) => GpuProbeResult::NotAvailable {
                    reason: format!("nvidia-smi output could not be parsed ({err})"),
                },
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            let detail = if stderr.is_empty() {
                format!("exit status {}", out.status)
            } else {
                format!("exit status {}: {stderr}", out.status)
            };
            GpuProbeResult::NotAvailable {
                reason: format!("nvidia-smi failed ({detail})"),
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => GpuProbeResult::NotAvailable {
            reason: "nvidia-smi executable not found in PATH".to_owned(),
        },
        Err(err) => GpuProbeResult::NotAvailable {
            reason: format!("failed to invoke nvidia-smi ({err})"),
        },
    }
}

fn probe_os_version() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        // Query OS version directly via sysinfo without spawning `cmd.exe /C ver`.
        sysinfo::System::long_os_version().or_else(sysinfo::System::os_version)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let output = silent_command("uname")
            .args(["-sr"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if text.is_empty() { None } else { Some(text) }
    }
}

/// Extracts the non-empty version banner line emitted by Windows `cmd /C ver`.
pub fn parse_windows_ver_output(raw: &str) -> Option<String> {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_nvidia_gpu_record() -> CoreResult<()> {
        let sample = "NVIDIA GeForce RTX 3060, 621.47, 12288, 10559\n";
        let devices = parse_nvidia_smi_csv(sample)?;

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "NVIDIA GeForce RTX 3060");
        assert_eq!(devices[0].driver_version, "621.47");
        assert_eq!(devices[0].memory_total_mib, Some(12288));
        assert_eq!(devices[0].memory_free_mib, Some(10559));
        Ok(())
    }

    #[test]
    fn parses_multiple_gpus_and_na_memory() -> CoreResult<()> {
        let sample = "\
NVIDIA GeForce RTX 3060, 621.47, 12288, 10000
NVIDIA Tesla T4, 550.54, [N/A], N/A
";
        let devices = parse_nvidia_smi_csv(sample)?;

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[1].name, "NVIDIA Tesla T4");
        assert_eq!(devices[1].memory_total_mib, None);
        assert_eq!(devices[1].memory_free_mib, None);
        Ok(())
    }

    #[test]
    fn rejects_empty_and_malformed_nvidia_smi_csv() {
        assert!(parse_nvidia_smi_csv("   \n\t\n").is_err());
        assert!(parse_nvidia_smi_csv("NVIDIA GeForce RTX 3060, 621.47").is_err());
        assert!(parse_nvidia_smi_csv(", 621.47, 12288, 10000").is_err());
    }

    #[test]
    fn parses_windows_ver_output_ignoring_blank_lines() {
        let raw = "\r\nMicrosoft Windows [Version 10.0.26300.1]\r\n\r\n";
        assert_eq!(
            parse_windows_ver_output(raw).as_deref(),
            Some("Microsoft Windows [Version 10.0.26300.1]")
        );
        assert_eq!(parse_windows_ver_output("  \r\n  "), None);
    }

    #[test]
    fn cuda_status_never_claims_verified_in_bootstrap_phase() {
        let report = collect_environment_report();
        assert_eq!(report.cuda_inference.status, DiagnosticStatus::NotVerified);
        assert!(
            report
                .cuda_inference
                .summary
                .to_ascii_lowercase()
                .contains("not been performed")
        );
    }
}
