//! Execution provider abstractions and policy types.

use std::fmt;
use std::str::FromStr;

use ruhmanga_core::{ExecutionProviderState, ExecutionProviderStatus, NativeLibraryProbe};
use serde::{Deserialize, Serialize};

/// Compute device policy requested by a caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeDevice {
    /// Prefer CUDA when available and functional; fall back to CPU with explicit reason otherwise.
    Auto,
    /// Always run on the CPU execution provider without attempting CUDA registration.
    Cpu,
    /// Strictly require the CUDA execution provider with CPU fallback disabled.
    Cuda,
}

impl fmt::Display for ComputeDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::Cpu => f.write_str("cpu"),
            Self::Cuda => f.write_str("cuda"),
        }
    }
}

impl FromStr for ComputeDevice {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "cpu" => Ok(Self::Cpu),
            "cuda" => Ok(Self::Cuda),
            other => Err(format!(
                "unsupported compute device `{other}`; expected one of: auto, cpu, cuda"
            )),
        }
    }
}

/// Effective backend actually bound to a model session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum EffectiveProvider {
    Cpu,
    Cuda { device_id: i32 },
}

impl EffectiveProvider {
    /// Returns the canonical ONNX Runtime execution provider name.
    #[must_use]
    pub const fn ort_provider_name(&self) -> &'static str {
        match self {
            Self::Cpu => "CPUExecutionProvider",
            Self::Cuda { .. } => "CUDAExecutionProvider",
        }
    }
}

impl fmt::Display for EffectiveProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cpu => f.write_str("CPUExecutionProvider"),
            Self::Cuda { device_id } => write!(f, "CUDAExecutionProvider (device {device_id})"),
        }
    }
}

/// Returns whether this crate was compiled with the `cuda` Cargo feature enabled.
#[must_use]
pub const fn is_cuda_compiled() -> bool {
    cfg!(feature = "cuda")
}

/// Evaluates missing core Windows/Linux CUDA runtime DLLs required to initialize CUDA EP.
#[must_use]
pub fn diagnose_missing_cuda_dependencies(probes: &[NativeLibraryProbe]) -> Vec<String> {
    let mut missing = Vec::new();

    let has = |name: &str| {
        probes
            .iter()
            .any(|p| p.library_name.eq_ignore_ascii_case(name) && p.found)
    };

    #[cfg(target_os = "windows")]
    {
        if !has("onnxruntime_providers_cuda.dll") {
            missing.push("onnxruntime_providers_cuda.dll (ONNX Runtime CUDA EP plugin)".to_owned());
        }
        if !has("onnxruntime_providers_shared.dll") {
            missing
                .push("onnxruntime_providers_shared.dll (ONNX Runtime provider bridge)".to_owned());
        }
        let has_cuda13 = has("cudart64_13.dll") && has("cublas64_13.dll");
        let has_cuda12 = has("cudart64_12.dll") && has("cublas64_12.dll");
        if !has_cuda13 && !has_cuda12 {
            missing.push(
                "CUDA Toolkit runtime DLLs (cudart64_13.dll/cublas64_13.dll or CUDA 12 equivalents)"
                    .to_owned(),
            );
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if !has("libonnxruntime_providers_cuda.so") {
            missing.push("libonnxruntime_providers_cuda.so".to_owned());
        }
    }

    missing
}

/// Checks whether cuDNN 9 runtime libraries (required by CNN/Conv vision ops on CUDA) are present.
#[must_use]
pub fn is_cudnn9_present(probes: &[NativeLibraryProbe]) -> bool {
    #[cfg(target_os = "windows")]
    {
        probes
            .iter()
            .any(|p| p.library_name.eq_ignore_ascii_case("cudnn64_9.dll") && p.found)
    }
    #[cfg(not(target_os = "windows"))]
    {
        probes
            .iter()
            .any(|p| p.library_name.eq_ignore_ascii_case("libcudnn.so.9") && p.found)
    }
}

/// Builds a baseline CUDA `ExecutionProviderStatus` from compile flags, hardware,
/// runtime loading state, and native library probes.
///
/// Crucially, merely seeing `CUDAExecutionProvider` listed by ONNX Runtime never
/// marks it as `InferenceVerified` — it reports `NotVerified` until real GPU
/// execution is verified.
#[must_use]
pub fn evaluate_cuda_provider_status(
    runtime_loaded: bool,
    nvidia_gpu_present: bool,
    cuda_ep_listed_by_ort: Option<bool>,
    probes: &[NativeLibraryProbe],
) -> ExecutionProviderStatus {
    if !is_cuda_compiled() {
        return ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::NotCompiled,
            detail: "ruhmanga-inference was built without the `cuda` Cargo feature".to_owned(),
        };
    }

    if !nvidia_gpu_present {
        return ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::HardwareUnavailable,
            detail: "No NVIDIA GPU detected on this host".to_owned(),
        };
    }

    if !runtime_loaded {
        return ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::RuntimeUnavailable,
            detail: "ONNX Runtime dynamic library is not loaded".to_owned(),
        };
    }

    let missing_deps = diagnose_missing_cuda_dependencies(probes);
    if !missing_deps.is_empty() {
        return ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::DependenciesMissing,
            detail: format!(
                "Missing core CUDA dependencies: {}",
                missing_deps.join("; ")
            ),
        };
    }

    let cudnn_note = if is_cudnn9_present(probes) {
        "cuDNN 9 detected"
    } else {
        "cuDNN 9 (cudnn64_9.dll) NOT detected — required for future CNN/Conv vision models"
    };

    match cuda_ep_listed_by_ort {
        Some(true) => ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::NotVerified,
            detail: format!(
                "CUDA EP is reported by ONNX Runtime and core CUDA DLLs are present ({cudnn_note}); run `ruhmanga inference self-test --device cuda` to verify GPU operator execution"
            ),
        },
        Some(false) => ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::RegistrationFailed,
            detail: "Loaded ONNX Runtime binary does not include CUDAExecutionProvider".to_owned(),
        },
        None => ExecutionProviderStatus {
            name: "CUDAExecutionProvider".to_owned(),
            state: ExecutionProviderState::NotVerified,
            detail: format!(
                "CUDA provider availability could not be queried from ONNX Runtime ({cudnn_note})"
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compute_device_strings() {
        assert_eq!("auto".parse::<ComputeDevice>(), Ok(ComputeDevice::Auto));
        assert_eq!("CPU".parse::<ComputeDevice>(), Ok(ComputeDevice::Cpu));
        assert_eq!("cuda".parse::<ComputeDevice>(), Ok(ComputeDevice::Cuda));
        assert!("directml".parse::<ComputeDevice>().is_err());
    }

    #[test]
    fn cuda_listed_by_ort_alone_is_never_marked_inference_verified() {
        let fake_probes = vec![
            NativeLibraryProbe {
                library_name: "onnxruntime_providers_cuda.dll".to_owned(),
                category: "onnxruntime_cuda".to_owned(),
                found: true,
                resolved_path: None,
                note: None,
            },
            NativeLibraryProbe {
                library_name: "onnxruntime_providers_shared.dll".to_owned(),
                category: "onnxruntime_cuda".to_owned(),
                found: true,
                resolved_path: None,
                note: None,
            },
            NativeLibraryProbe {
                library_name: "cudart64_13.dll".to_owned(),
                category: "cuda_13".to_owned(),
                found: true,
                resolved_path: None,
                note: None,
            },
            NativeLibraryProbe {
                library_name: "cublas64_13.dll".to_owned(),
                category: "cuda_13".to_owned(),
                found: true,
                resolved_path: None,
                note: None,
            },
            NativeLibraryProbe {
                library_name: "cudnn64_9.dll".to_owned(),
                category: "cudnn_9".to_owned(),
                found: true,
                resolved_path: None,
                note: None,
            },
        ];

        let status = evaluate_cuda_provider_status(true, true, Some(true), &fake_probes);
        if is_cuda_compiled() {
            assert_eq!(status.state, ExecutionProviderState::NotVerified);
            assert_ne!(status.state, ExecutionProviderState::InferenceVerified);
        } else {
            assert_eq!(status.state, ExecutionProviderState::NotCompiled);
        }
    }
}
