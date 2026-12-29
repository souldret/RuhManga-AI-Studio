//! Core shared types, metadata, error definitions, and hardware diagnostics
//! for RuhManga AI Studio.
//!
//! `ruhmanga-core` intentionally stays free of heavy AI runtime dependencies
//! (such as ONNX Runtime or CUDA bindings).

pub mod app_info;
pub mod diagnostics;
pub mod error;
pub mod hardware;
pub mod process;

pub use app_info::{
    APP_DESCRIPTION, APP_NAME, APP_SLUG, APP_VERSION, AppMetadata, MSRV, RUST_EDITION,
    app_metadata, version_banner,
};
pub use diagnostics::{
    CudaVerificationStatus, DiagnosticStatus, EnvironmentReport, GpuDeviceInfo, GpuProbeResult,
    HostInfo, collect_environment_report, parse_nvidia_smi_csv, parse_windows_ver_output,
};
pub use error::{CoreError, CoreResult};
pub use hardware::{
    CpuInformation, CudaHostInfo, ExecutionProviderState, ExecutionProviderStatus, GpuInformation,
    GpuProbeStatus, HardwareCapabilities, InferenceVerificationRecord, MemoryInformation,
    NativeLibraryProbe, RuntimeInformation, SystemInformation, collect_system_information,
    current_process_memory_bytes, format_bytes_gib, format_bytes_mib, parse_nvcc_version_output,
    parse_nvidia_smi_gpu_csv, parse_nvidia_smi_header_cuda_version, probe_native_libraries,
};
pub use process::{CREATE_NO_WINDOW, configure_silent_command, silent_command};
