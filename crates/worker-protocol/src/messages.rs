//! Typed request, response, and event envelopes for `ruhmanga-vision-worker` IPC.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current wire protocol version. Any mismatch between parent and worker fails handshake cleanly.
pub const PROTOCOL_VERSION: u32 = 1;

/// Path validation errors for worker-reported artifact paths.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PathValidationError {
    #[error("artifact path is empty")]
    Empty,
    #[error("artifact path contains NUL byte")]
    ContainsNul,
    #[error("artifact path must be relative, got `{0}`")]
    AbsoluteOrRooted(String),
    #[error("artifact path contains forbidden parent traversal (`..`): `{0}`")]
    ParentTraversal(String),
    #[error("artifact path contains Windows drive prefix or backslash: `{0}`")]
    ForbiddenWindowsSyntax(String),
}

/// Validates a relative artifact path exchanged over IPC before resolving inside a staging dir.
pub fn validate_staging_relative_path(rel: &str) -> Result<(), PathValidationError> {
    if rel.trim().is_empty() {
        return Err(PathValidationError::Empty);
    }
    if rel.contains('\0') {
        return Err(PathValidationError::ContainsNul);
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(PathValidationError::AbsoluteOrRooted(rel.to_owned()));
    }
    if rel.contains('\\') || rel.contains(':') {
        return Err(PathValidationError::ForbiddenWindowsSyntax(rel.to_owned()));
    }
    for comp in rel.split('/') {
        if comp == ".." {
            return Err(PathValidationError::ParentTraversal(rel.to_owned()));
        }
    }
    Ok(())
}

/// Envelope sent from parent supervisor to `ruhmanga-vision-worker`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRequestEnvelope {
    pub protocol_version: u32,
    pub request_id: String,
    pub worker_generation: u64,
    pub job_id: Option<String>,
    pub operation: WorkerOperation,
}

/// Typed operations supported by `ruhmanga-vision-worker`.
///
/// Arbitrary shell commands and arbitrary binary execution are intentionally excluded.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerOperation {
    Handshake {
        parent_pid: u32,
        runtime_library_path: Option<String>,
        models_root: String,
        intra_threads: Option<usize>,
        inter_threads: Option<usize>,
        cuda_memory_limit_bytes: Option<usize>,
    },
    Ping,
    GetCapabilities,
    LoadModel {
        stage: String,
        model_id: String,
        device: String,
        cuda_device_id: i32,
    },
    UnloadModel {
        model_id: String,
    },
    Detect(StageWorkPayload),
    Segment(StageWorkPayload),
    Recognize(StageWorkPayload),
    Inpaint(InpaintStagePayload),
    Cancel {
        target_request_id: String,
    },
    GetStatus,
    Shutdown,

    /// Strictly test-only fault injection operations (never compiled in production binaries).
    #[cfg(feature = "fault-injection")]
    FaultAbort,
    #[cfg(feature = "fault-injection")]
    FaultHang {
        sleep_ms: u64,
    },
    #[cfg(feature = "fault-injection")]
    FaultInvalidJson,
    #[cfg(feature = "fault-injection")]
    FaultCorruptArtifact {
        output_dir: String,
    },
}

/// Payload for file-backed vision stages (`Detect`, `Segment`, `Recognize`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageWorkPayload {
    pub model_id: String,
    pub device: String,
    pub cuda_device_id: i32,
    pub input_image_path: String,
    pub output_dir: String,
    pub detections_json_path: Option<String>,
    pub segmentation_json_path: Option<String>,
    pub segmentation_dir: Option<String>,
    /// Stage-specific configuration serialized as JSON (validated by the worker's real crate).
    pub stage_config_json: String,
    pub image_limits_json: String,
    pub debug_enabled: bool,
    pub intra_threads: Option<usize>,
    pub inter_threads: Option<usize>,
    pub cuda_memory_limit_bytes: Option<usize>,
}

/// Payload for file-backed cleaning / LaMa inpainting stage (`Inpaint`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InpaintStagePayload {
    pub device: String,
    pub cuda_device_id: i32,
    pub input_image_path: String,
    pub source_file_sha256: String,
    pub detections_json_path: String,
    pub segmentation_json_path: String,
    pub segmentation_dir: String,
    pub ocr_json_path: String,
    pub translation_json_path: String,
    pub output_dir: String,
    pub cleaner_config_json: String,
    pub image_limits_json: String,
    pub intra_threads: Option<usize>,
    pub inter_threads: Option<usize>,
    pub cuda_memory_limit_bytes: Option<usize>,
}

/// Envelope returned from `ruhmanga-vision-worker` to parent supervisor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerResponseEnvelope {
    pub protocol_version: u32,
    pub request_id: String,
    pub worker_generation: u64,
    pub worker_pid: u32,
    pub job_id: Option<String>,
    pub ok: bool,
    pub payload: Option<WorkerResponsePayload>,
    pub error: Option<WorkerErrorPayload>,
    pub elapsed_ms: f64,
}

/// Typed response payload variants.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerResponsePayload {
    Handshake(WorkerHandshakeResponse),
    Pong {
        uptime_ms: u64,
        loaded_model_count: usize,
    },
    Capabilities(WorkerCapabilitiesPayload),
    ModelLoaded {
        model_id: String,
        effective_provider: String,
        reused_session: bool,
        load_ms: f64,
    },
    ModelUnloaded {
        model_id: String,
        was_loaded: bool,
    },
    StageResult(WorkerStageResultPayload),
    Cancelled {
        target_request_id: String,
        acknowledged: bool,
    },
    Status(WorkerStatusSnapshotPayload),
    ShutdownAck,
}

/// Worker handshake confirmation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerHandshakeResponse {
    pub worker_pid: u32,
    pub worker_version: String,
    pub protocol_version: u32,
    pub onnxruntime_version: Option<String>,
    pub cpu_provider_ready: bool,
    pub cuda_provider_compiled: bool,
    pub cudnn9_detected: bool,
}

/// Worker capabilities report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerCapabilitiesPayload {
    pub supported_operations: Vec<String>,
    pub onnxruntime_loaded: bool,
    pub onnxruntime_version: Option<String>,
    pub cpu_provider_ready: bool,
    pub cuda_provider_compiled: bool,
    pub cudnn9_detected: bool,
    pub max_message_bytes: usize,
}

/// Metadata returned when a vision stage completes inside the worker's staging directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerStageResultPayload {
    pub stage: String,
    pub result_json_relative_path: String,
    pub model_identity: Option<String>,
    pub model_revision: Option<String>,
    pub runtime_identity: String,
    pub effective_provider: String,
    pub fallback_reason: Option<String>,
    pub model_load_ms: f64,
    pub session_reused: bool,
    pub inference_ms: f64,
    pub review_required_regions: usize,
    pub warnings: Vec<String>,
}

/// Live worker status snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerStatusSnapshotPayload {
    pub worker_pid: u32,
    pub uptime_ms: u64,
    pub requests_completed: u64,
    pub loaded_models: Vec<WorkerModelStatusPayload>,
    pub working_set_bytes: Option<u64>,
    pub private_bytes: Option<u64>,
}

/// One cached model session inside the worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerModelStatusPayload {
    pub cache_key: String,
    pub model_id: String,
    pub stage: String,
    pub effective_provider: String,
    pub use_count: u64,
    pub last_used_unix_ms: u64,
}

/// Structured error returned by the worker when an operation fails cleanly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerErrorPayload {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub is_oom: bool,
    pub detail: Option<String>,
}

/// Optional progress/diagnostic event envelope emitted during long worker calls.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerEventEnvelope {
    pub protocol_version: u32,
    pub request_id: String,
    pub worker_generation: u64,
    pub kind: WorkerEventKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerEventKind {
    Heartbeat,
    ModelLoading,
    ModelReady,
    StageProgress,
    Warning,
}
