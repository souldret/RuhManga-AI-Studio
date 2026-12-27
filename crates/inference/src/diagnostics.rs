//! Runtime diagnostics, self-test execution, GPU operator verification, and basic timing stats.

use std::path::Path;
use std::time::Duration;

use ruhmanga_core::{
    ExecutionProviderState, ExecutionProviderStatus, RuntimeInformation, SystemInformation,
    collect_system_information, current_process_memory_bytes, probe_native_libraries,
};
use serde::Serialize;

use crate::config::{RuntimeConfig, SessionConfig};
use crate::error::{InferenceError, InferenceResult};
use crate::fixture::build_add_self_f32_onnx_bytes;
use crate::provider::{
    ComputeDevice, EffectiveProvider, evaluate_cuda_provider_status, is_cuda_compiled,
};
use crate::runtime::{
    current_runtime, discover_runtime_search_dirs, initialize_runtime, resolve_runtime_library_path,
};
use crate::session::{InferenceSession, NodeExecutionTrace, TensorInput};

/// Default smoke-test input vector `[1.0, 2.0, 3.0, 4.0]`.
pub const SMOKE_TEST_INPUT: [f32; 4] = [1.0, 2.0, 3.0, 4.0];

/// Expected smoke-test output vector `[2.0, 4.0, 6.0, 8.0]` for `Y = X + X`.
pub const SMOKE_TEST_EXPECTED: [f32; 4] = [2.0, 4.0, 6.0, 8.0];

/// Default warm iteration count for smoke-test micro-measurements.
pub const DEFAULT_WARM_ITERATIONS: usize = 20;

/// Summary timing statistics for warm inference runs (in microseconds).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InferenceTimingStats {
    pub runtime_init_us: f64,
    pub session_create_us: f64,
    pub first_inference_us: f64,
    pub warm_iterations: usize,
    pub warm_mean_us: f64,
    pub warm_median_us: f64,
    pub warm_min_us: f64,
    pub warm_max_us: f64,
}

/// Complete report produced by `run_self_test`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SelfTestReport {
    pub model_description: String,
    pub requested_device: ComputeDevice,
    pub effective_provider: EffectiveProvider,
    pub fallback_reason: Option<String>,
    pub provider_state: ExecutionProviderState,
    pub gpu_execution_verified: bool,
    pub verification_method: String,
    pub profiled_nodes: Vec<NodeExecutionTrace>,
    pub input: Vec<f32>,
    pub expected_output: Vec<f32>,
    pub actual_output: Vec<f32>,
    pub output_matched: bool,
    pub timing: InferenceTimingStats,
    pub process_memory_bytes_after: Option<u64>,
    pub gpu_vram_used_bytes_before: Option<u64>,
    pub gpu_vram_used_bytes_after: Option<u64>,
    pub disclaimer: String,
}

/// Collects ONNX Runtime and execution provider status without loading any AI model.
///
/// If ONNX Runtime is discoverable on disk, it is initialized once to query real
/// version and provider registration capabilities; if unavailable, returns a clean
/// `RuntimeInformation` with `onnxruntime_loaded = false` and never panics.
#[must_use]
pub fn collect_runtime_information(
    system: &SystemInformation,
    runtime_config: &RuntimeConfig,
) -> RuntimeInformation {
    let extra_dirs = discover_runtime_search_dirs(runtime_config);
    let native_libraries = probe_native_libraries(&extra_dirs);

    let runtime = if let Some(existing) = current_runtime() {
        Ok(existing)
    } else if resolve_runtime_library_path(runtime_config).is_ok() {
        initialize_runtime(runtime_config)
    } else {
        Err(InferenceError::runtime_unavailable(
            "ONNX Runtime dynamic library not discovered",
            None,
        ))
    };

    match runtime {
        Ok(rt) => {
            let cuda_listed = rt.is_cuda_ep_available_in_runtime();
            let cpu_provider = ExecutionProviderStatus {
                name: "CPUExecutionProvider".to_owned(),
                state: ExecutionProviderState::Registered,
                detail: "Built-in ONNX Runtime CPU provider ready (run `ruhmanga inference self-test --device cpu` to verify execution)".to_owned(),
            };
            let cuda_provider = evaluate_cuda_provider_status(
                true,
                system.capabilities.nvidia_gpu_present,
                cuda_listed,
                &native_libraries,
            );

            RuntimeInformation {
                os: std::env::consts::OS,
                architecture: std::env::consts::ARCH,
                onnxruntime_loaded: true,
                onnxruntime_version: rt.version().map(ToOwned::to_owned),
                onnxruntime_build_info: Some(rt.build_info().to_owned()),
                onnxruntime_library_path: Some(rt.library_path().to_path_buf()),
                cpu_provider,
                cuda_provider,
                native_libraries,
                last_inference_verification: None,
            }
        }
        Err(err) => {
            let reason = err.to_string();
            let cpu_provider = ExecutionProviderStatus {
                name: "CPUExecutionProvider".to_owned(),
                state: ExecutionProviderState::RuntimeUnavailable,
                detail: reason.clone(),
            };
            let cuda_provider = if !is_cuda_compiled() {
                ExecutionProviderStatus {
                    name: "CUDAExecutionProvider".to_owned(),
                    state: ExecutionProviderState::NotCompiled,
                    detail: "ruhmanga-inference was built without the `cuda` feature".to_owned(),
                }
            } else {
                ExecutionProviderStatus {
                    name: "CUDAExecutionProvider".to_owned(),
                    state: ExecutionProviderState::RuntimeUnavailable,
                    detail: reason,
                }
            };

            RuntimeInformation {
                os: std::env::consts::OS,
                architecture: std::env::consts::ARCH,
                onnxruntime_loaded: false,
                onnxruntime_version: None,
                onnxruntime_build_info: None,
                onnxruntime_library_path: None,
                cpu_provider,
                cuda_provider,
                native_libraries,
                last_inference_verification: None,
            }
        }
    }
}

/// Runs the real ONNX `Y = X + X` smoke-test self-test on the requested compute device.
///
/// When `model_path` is `Some`, loads the ONNX fixture from disk; otherwise uses
/// the identical deterministic in-memory ONNX bytes from `build_add_self_f32_onnx_bytes()`.
pub fn run_self_test(
    runtime_config: &RuntimeConfig,
    device: ComputeDevice,
    cuda_device_id: i32,
    warm_iterations: usize,
    model_path: Option<&Path>,
) -> InferenceResult<SelfTestReport> {
    let runtime = initialize_runtime(runtime_config)?;
    let iterations = warm_iterations.max(1);
    let vram_before = if matches!(device, ComputeDevice::Cuda | ComputeDevice::Auto) {
        sample_gpu_vram_used_bytes(cuda_device_id)
    } else {
        None
    };

    let session_cfg = SessionConfig::for_device(device)
        .with_cuda_device_id(cuda_device_id)
        .with_profiling(true);

    let mut session = match model_path {
        Some(path) => InferenceSession::from_file(&runtime, path, &session_cfg)?,
        None => {
            let bytes = build_add_self_f32_onnx_bytes();
            InferenceSession::from_memory(&runtime, &bytes, &session_cfg)?
        }
    };

    let input_tensor = TensorInput::Float32 {
        shape: &[SMOKE_TEST_INPUT.len()],
        data: &SMOKE_TEST_INPUT,
    };

    // Cold / first inference run.
    let first = session.run_single_f32(input_tensor.clone())?;
    let output_matched = floats_approx_equal(&first.data, &SMOKE_TEST_EXPECTED, 1e-5);
    if !output_matched {
        return Err(InferenceError::InferenceFailed {
            reason: format!(
                "smoke-test numerical mismatch: expected {:?}, got {:?}",
                SMOKE_TEST_EXPECTED, first.data
            ),
        });
    }

    // Repeated warm inference runs.
    let mut warm_durations = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let out = session.run_single_f32(input_tensor.clone())?;
        if !floats_approx_equal(&out.data, &SMOKE_TEST_EXPECTED, 1e-5) {
            return Err(InferenceError::InferenceFailed {
                reason: format!(
                    "warm smoke-test numerical mismatch: expected {:?}, got {:?}",
                    SMOKE_TEST_EXPECTED, out.data
                ),
            });
        }
        warm_durations.push(out.duration);
    }

    let profiled_nodes = session.collect_node_execution_traces()?;
    let effective_provider = session.effective_provider().clone();
    let fallback_reason = session.fallback_reason().map(ToOwned::to_owned);

    let (gpu_execution_verified, verification_method, provider_state) = match &effective_provider {
        EffectiveProvider::Cuda { .. } => {
            let cuda_nodes = profiled_nodes
                .iter()
                .filter(|n| n.provider == "CUDAExecutionProvider")
                .count();
            let cpu_nodes = profiled_nodes
                .iter()
                .filter(|n| n.provider == "CPUExecutionProvider")
                .count();

            if cuda_nodes > 0 && cpu_nodes == 0 {
                (
                    true,
                    format!(
                        "ONNX Runtime profiling confirmed {cuda_nodes} operator(s) executed on CUDAExecutionProvider with CPU fallback disabled"
                    ),
                    ExecutionProviderState::InferenceVerified,
                )
            } else {
                (
                    false,
                    format!(
                        "CUDA session ran, but profiling observed {cuda_nodes} CUDA node(s) and {cpu_nodes} CPU node(s); GPU execution cannot be claimed as verified"
                    ),
                    ExecutionProviderState::NotVerified,
                )
            }
        }
        EffectiveProvider::Cpu => {
            let cpu_nodes = profiled_nodes
                .iter()
                .filter(|n| n.provider == "CPUExecutionProvider")
                .count();
            (
                false,
                if cpu_nodes > 0 {
                    format!(
                        "ONNX Runtime profiling confirmed {cpu_nodes} operator(s) executed on CPUExecutionProvider"
                    )
                } else {
                    "CPUExecutionProvider completed inference with verified numerical output"
                        .to_owned()
                },
                ExecutionProviderState::InferenceVerified,
            )
        }
    };

    let timing = compute_timing_stats(
        runtime.init_duration(),
        session.session_creation_duration(),
        first.duration,
        &warm_durations,
    );
    let vram_after = match effective_provider {
        EffectiveProvider::Cuda { device_id } => sample_gpu_vram_used_bytes(device_id),
        EffectiveProvider::Cpu => None,
    };

    Ok(SelfTestReport {
        model_description: "Deterministic ONNX smoke-test model: Y = X + X (Add, float32[N], opset 17)"
            .to_owned(),
        requested_device: device,
        effective_provider,
        fallback_reason,
        provider_state,
        gpu_execution_verified,
        verification_method,
        profiled_nodes,
        input: SMOKE_TEST_INPUT.to_vec(),
        expected_output: SMOKE_TEST_EXPECTED.to_vec(),
        actual_output: first.data,
        output_matched,
        timing,
        process_memory_bytes_after: current_process_memory_bytes(),
        gpu_vram_used_bytes_before: vram_before,
        gpu_vram_used_bytes_after: vram_after,
        disclaimer: "This synthetic 4-element Add smoke test validates runtime execution only and does not represent real manga detection, OCR, or inpainting performance.".to_owned(),
    })
}

fn sample_gpu_vram_used_bytes(device_id: i32) -> Option<u64> {
    let idx = u32::try_from(device_id).ok()?;
    let sys = collect_system_information();
    sys.gpus
        .into_iter()
        .find(|g| g.index == idx)
        .and_then(|g| g.vram_used_bytes)
}

/// Computes mean, median, min, and max timings in microseconds.
#[must_use]
pub fn compute_timing_stats(
    runtime_init: Duration,
    session_create: Duration,
    first_inference: Duration,
    warm_runs: &[Duration],
) -> InferenceTimingStats {
    let mut samples_us: Vec<f64> = warm_runs
        .iter()
        .map(|d| d.as_secs_f64() * 1_000_000.0)
        .collect();
    samples_us.sort_by(f64::total_cmp);

    let count = samples_us.len();
    let warm_mean_us = if count > 0 {
        samples_us.iter().sum::<f64>() / (count as f64)
    } else {
        0.0
    };
    let warm_median_us = if count == 0 {
        0.0
    } else if count % 2 == 1 {
        samples_us[count / 2]
    } else {
        (samples_us[count / 2 - 1] + samples_us[count / 2]) / 2.0
    };
    let warm_min_us = samples_us.first().copied().unwrap_or(0.0);
    let warm_max_us = samples_us.last().copied().unwrap_or(0.0);

    InferenceTimingStats {
        runtime_init_us: runtime_init.as_secs_f64() * 1_000_000.0,
        session_create_us: session_create.as_secs_f64() * 1_000_000.0,
        first_inference_us: first_inference.as_secs_f64() * 1_000_000.0,
        warm_iterations: count,
        warm_mean_us,
        warm_median_us,
        warm_min_us,
        warm_max_us,
    }
}

fn floats_approx_equal(actual: &[f32], expected: &[f32], eps: f32) -> bool {
    if actual.len() != expected.len() {
        return false;
    }
    actual
        .iter()
        .zip(expected.iter())
        .all(|(a, b)| (a - b).abs() <= eps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_median_and_mean_timing_stats() {
        let warm = [
            Duration::from_micros(100),
            Duration::from_micros(300),
            Duration::from_micros(200),
            Duration::from_micros(400),
        ];
        let stats = compute_timing_stats(
            Duration::from_millis(10),
            Duration::from_millis(2),
            Duration::from_micros(500),
            &warm,
        );
        assert_eq!(stats.warm_iterations, 4);
        assert!((stats.warm_mean_us - 250.0).abs() < 1e-6);
        assert!((stats.warm_median_us - 250.0).abs() < 1e-6);
        assert!((stats.warm_min_us - 100.0).abs() < 1e-6);
        assert!((stats.warm_max_us - 400.0).abs() < 1e-6);
    }
}
