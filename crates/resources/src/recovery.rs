//! Native runtime error classification and controlled CUDA / RAM Out-Of-Memory recovery policy.

use serde::{Deserialize, Serialize};

use crate::scheduler::RequestedExecutionDevice;

/// Distinct native failure classes preventing false OOM classification of operator/driver/shape bugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeFailureClass {
    OutOfMemory,
    UnsupportedOperator,
    InvalidInputShape,
    CorruptedModel,
    DriverError,
    MissingCudaDependency,
    WorkerCrash,
    Timeout,
    Other,
}

/// Classifies a native runtime/worker error message conservatively.
#[must_use]
pub fn classify_native_error(message: &str) -> NativeFailureClass {
    let lower = message.to_ascii_lowercase();
    if lower.contains("cudnn64_9")
        || lower.contains("missing dependencies")
        || lower.contains("cublas")
        || lower.contains("cudart")
    {
        return NativeFailureClass::MissingCudaDependency;
    }
    if lower.contains("out of memory")
        || lower.contains("cudaerrormemoryallocation")
        || lower.contains("cuda_error_out_of_memory")
        || lower.contains("bfcarena")
        || lower.contains("failed to allocate memory")
        || lower.contains("oom")
    {
        return NativeFailureClass::OutOfMemory;
    }
    if lower.contains("unsupported operator")
        || lower.contains("not implemented")
        || lower.contains("assigned to the default cpu ep")
    {
        return NativeFailureClass::UnsupportedOperator;
    }
    if lower.contains("shape") || lower.contains("dimension") || lower.contains("rank mismatch") {
        return NativeFailureClass::InvalidInputShape;
    }
    if lower.contains("corrupt")
        || lower.contains("invalid protobuf")
        || lower.contains("checksum")
        || lower.contains("sha-256")
    {
        return NativeFailureClass::CorruptedModel;
    }
    if lower.contains("driver")
        || lower.contains("cudaerrordevice")
        || lower.contains("tdr")
        || lower.contains("device lost")
    {
        return NativeFailureClass::DriverError;
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return NativeFailureClass::Timeout;
    }
    if lower.contains("exited unexpectedly")
        || lower.contains("broken pipe")
        || lower.contains("crashed")
        || lower.contains("abort")
    {
        return NativeFailureClass::WorkerCrash;
    }
    NativeFailureClass::Other
}

/// Concrete ordered recovery step decided by `OomRecoveryPolicy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum OomRecoveryAction {
    EvictIdleModelsAndRetry,
    RestartWorkerAndRetry,
    ReduceBatchSizeAndRetry { new_batch_size: usize },
    ReduceTileSizeAndRetry { new_max_tile_px: u32 },
    FallbackToCpu { reason: String },
    FailControlled { reason: String },
}

/// Context passed into `OomRecoveryPolicy::next_action`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OomRecoveryState {
    pub requested_device: RequestedExecutionDevice,
    pub current_device: RequestedExecutionDevice,
    pub attempt_index: u32,
    pub has_idle_models_to_evict: bool,
    pub worker_restarted_for_request: bool,
    pub current_batch_size: usize,
    pub current_max_tile_px: Option<u32>,
    pub min_tile_px: u32,
    pub simulated_fault: bool,
}

/// Controlled recovery state machine for real and simulated CUDA/RAM OOM faults.
#[derive(Debug, Clone, Copy, Default)]
pub struct OomRecoveryPolicy;

impl OomRecoveryPolicy {
    /// Determines the next safe recovery action. Strict CUDA NEVER silently falls back to CPU!
    #[must_use]
    pub fn next_action(
        failure_class: NativeFailureClass,
        state: &OomRecoveryState,
    ) -> OomRecoveryAction {
        if failure_class != NativeFailureClass::OutOfMemory {
            return OomRecoveryAction::FailControlled {
                reason: format!(
                    "native failure classified as {failure_class:?}, not OOM — OOM recovery ladder skipped"
                ),
            };
        }

        if state.has_idle_models_to_evict {
            return OomRecoveryAction::EvictIdleModelsAndRetry;
        }
        if !state.worker_restarted_for_request {
            return OomRecoveryAction::RestartWorkerAndRetry;
        }
        if state.current_batch_size > 1 {
            return OomRecoveryAction::ReduceBatchSizeAndRetry {
                new_batch_size: (state.current_batch_size / 2).max(1),
            };
        }
        if let Some(tile) = state.current_max_tile_px
            && tile > state.min_tile_px
        {
            let next_tile = ((tile * 3) / 4).max(state.min_tile_px);
            if next_tile < tile {
                return OomRecoveryAction::ReduceTileSizeAndRetry {
                    new_max_tile_px: next_tile,
                };
            }
        }
        if state.requested_device == RequestedExecutionDevice::Auto
            && state.current_device != RequestedExecutionDevice::Cpu
        {
            return OomRecoveryAction::FallbackToCpu {
                reason: if state.simulated_fault {
                    "simulated CUDA OOM exhausted GPU mitigations; Auto mode falling back to CPU"
                        .to_owned()
                } else {
                    "CUDA OOM exhausted GPU mitigations; Auto mode falling back to CPU".to_owned()
                },
            };
        }
        OomRecoveryAction::FailControlled {
            reason: if state.requested_device == RequestedExecutionDevice::Cuda {
                "strict CUDA mode exhausted GPU OOM recovery mitigations (CPU fallback forbidden in strict CUDA mode)"
                    .to_owned()
            } else {
                "OOM recovery exhausted all mitigations on CPU".to_owned()
            },
        }
    }
}
