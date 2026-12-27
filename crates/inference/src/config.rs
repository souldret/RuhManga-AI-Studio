//! Configuration types for ONNX Runtime initialization and model sessions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::provider::ComputeDevice;

/// ONNX Runtime graph optimization level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GraphOptLevel {
    Disable,
    Level1,
    Level2,
    #[default]
    Level3,
}

/// CUDA EP memory arena extension strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CudaArenaStrategy {
    NextPowerOfTwo,
    #[default]
    SameAsRequested,
}

/// cuDNN convolution algorithm search strategy.
///
/// Defaults to `Heuristic` rather than `Exhaustive` to avoid excessive startup latency and
/// workspace VRAM spikes during model initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CudnnAlgoSearch {
    Default,
    #[default]
    Heuristic,
    Exhaustive,
}

/// Process-wide default ONNX Runtime session tuning applied when per-session overrides are unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTuning {
    pub intra_threads: Option<usize>,
    pub inter_threads: Option<usize>,
    pub graph_optimization_level: GraphOptLevel,
    pub enable_memory_pattern: bool,
    pub enable_cpu_mem_arena: bool,
    pub cuda_memory_limit_bytes: Option<usize>,
    pub cuda_arena_extend_strategy: CudaArenaStrategy,
    pub cudnn_conv_algo_search: CudnnAlgoSearch,
    pub intra_op_spinning: Option<bool>,
}

impl Default for SessionTuning {
    fn default() -> Self {
        Self {
            intra_threads: None,
            inter_threads: Some(1),
            graph_optimization_level: GraphOptLevel::Level3,
            enable_memory_pattern: true,
            enable_cpu_mem_arena: true,
            cuda_memory_limit_bytes: None,
            cuda_arena_extend_strategy: CudaArenaStrategy::SameAsRequested,
            cudnn_conv_algo_search: CudnnAlgoSearch::Heuristic,
            intra_op_spinning: None,
        }
    }
}

/// Configuration for initializing the process-wide ONNX Runtime dynamic library.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RuntimeConfig {
    /// Optional explicit path to `onnxruntime.dll` / `libonnxruntime.so`.
    /// When `None`, `ORT_DYLIB_PATH` and known local runtime locations are searched.
    pub library_path: Option<PathBuf>,
    /// Default session tuning applied across sessions created under this runtime.
    pub default_tuning: SessionTuning,
}

impl RuntimeConfig {
    /// Creates a `RuntimeConfig` with automatic local discovery.
    #[must_use]
    pub fn discover() -> Self {
        Self {
            library_path: None,
            default_tuning: SessionTuning::default(),
        }
    }

    /// Creates a `RuntimeConfig` pointing at an explicit shared library file.
    #[must_use]
    pub fn with_library_path(path: impl Into<PathBuf>) -> Self {
        Self {
            library_path: Some(path.into()),
            default_tuning: SessionTuning::default(),
        }
    }

    /// Sets default ONNX session tuning (CPU thread budget, CUDA arena cap, graph optimization).
    #[must_use]
    pub fn with_default_tuning(mut self, tuning: SessionTuning) -> Self {
        self.default_tuning = tuning;
        self
    }
}

/// Configuration for creating an ONNX model inference session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionConfig {
    /// Requested compute device (`Auto`, `Cpu`, or strict `Cuda`).
    pub device: ComputeDevice,
    /// Target NVIDIA CUDA device index when CUDA is requested or tried under `Auto`.
    pub cuda_device_id: i32,
    /// Optional intra-op CPU thread count.
    pub intra_threads: Option<usize>,
    /// Optional inter-op CPU thread count.
    pub inter_threads: Option<usize>,
    /// Enables ONNX Runtime per-node JSON profiling so operator execution providers
    /// can be verified directly from runtime traces.
    pub enable_profiling: bool,
    /// Optional graph optimization override.
    pub graph_optimization_level: Option<GraphOptLevel>,
    /// Optional memory pattern override.
    pub enable_memory_pattern: Option<bool>,
    /// Optional CPU arena allocator override.
    pub enable_cpu_mem_arena: Option<bool>,
    /// Optional CUDA EP arena limit (`gpu_mem_limit` — advisory arena cap, not total VRAM cap).
    pub cuda_memory_limit_bytes: Option<usize>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            device: ComputeDevice::Auto,
            cuda_device_id: 0,
            intra_threads: None,
            inter_threads: None,
            enable_profiling: false,
            graph_optimization_level: None,
            enable_memory_pattern: None,
            enable_cpu_mem_arena: None,
            cuda_memory_limit_bytes: None,
        }
    }
}

impl SessionConfig {
    /// Creates a configuration targeting the given compute device.
    #[must_use]
    pub fn for_device(device: ComputeDevice) -> Self {
        Self {
            device,
            ..Self::default()
        }
    }

    /// Sets the NVIDIA CUDA device index (0-based).
    #[must_use]
    pub fn with_cuda_device_id(mut self, device_id: i32) -> Self {
        self.cuda_device_id = device_id;
        self
    }

    /// Enables or disables ONNX Runtime node profiling.
    #[must_use]
    pub fn with_profiling(mut self, enable: bool) -> Self {
        self.enable_profiling = enable;
        self
    }

    /// Sets explicit intra-op and inter-op CPU thread counts.
    #[must_use]
    pub fn with_threads(mut self, intra: Option<usize>, inter: Option<usize>) -> Self {
        self.intra_threads = intra;
        self.inter_threads = inter;
        self
    }

    /// Sets an advisory CUDA memory arena limit in bytes (`gpu_mem_limit`).
    #[must_use]
    pub fn with_cuda_memory_limit_bytes(mut self, limit: Option<usize>) -> Self {
        self.cuda_memory_limit_bytes = limit;
        self
    }
}
