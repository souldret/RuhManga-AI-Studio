//! ONNX Runtime integration and inference foundation for RuhManga AI Studio.
//!
//! This crate isolates all `ort` / ONNX Runtime interactions from `ruhmanga-core`.

pub mod config;
pub mod diagnostics;
pub mod error;
pub mod fixture;
pub mod provider;
pub mod runtime;
pub mod session;

pub use config::{
    CudaArenaStrategy, CudnnAlgoSearch, GraphOptLevel, RuntimeConfig, SessionConfig, SessionTuning,
};
pub use diagnostics::{
    DEFAULT_WARM_ITERATIONS, InferenceTimingStats, SMOKE_TEST_EXPECTED, SMOKE_TEST_INPUT,
    SelfTestReport, collect_runtime_information, compute_timing_stats, run_self_test,
};
pub use error::{InferenceError, InferenceResult};
pub use fixture::build_add_self_f32_onnx_bytes;
pub use provider::{
    ComputeDevice, EffectiveProvider, diagnose_missing_cuda_dependencies,
    evaluate_cuda_provider_status, is_cuda_compiled,
};
pub use runtime::{
    InitializedRuntime, ORT_CRATE_VERSION, TARGET_ORT_API_VERSION, current_runtime,
    discover_runtime_search_dirs, initialize_runtime, parse_ort_version_from_build_info,
    resolve_runtime_library_path, validate_explicit_library_path,
};
pub use session::{
    Float32InferenceOutput, InferenceSession, ModelMetadataInfo, MultiOutputInferenceResult,
    NodeExecutionTrace, OwnedTensorOutput, TensorDataType, TensorDimension, TensorInput,
    TensorMetadata, checked_element_count, inspect_model_file, parse_ort_profiling_providers,
    validate_tensor_input,
};
