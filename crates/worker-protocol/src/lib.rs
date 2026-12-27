//! Versioned, bounded IPC protocol between the RuhManga parent supervisor and
//! the isolated `ruhmanga-vision-worker` process.
//!
//! Security boundary note: Process isolation provides crash containment and native
//! allocator/VRAM cleanup boundaries, NOT a full OS security sandbox. Artifact paths
//! exchanged over IPC are treated as untrusted relative paths validated inside the
//! job staging workspace.

pub mod framing;
pub mod messages;

pub use framing::{
    DEFAULT_MAX_MESSAGE_BYTES, FramingError, read_framed_message, write_framed_message,
};
pub use messages::{
    InpaintStagePayload, PROTOCOL_VERSION, PathValidationError, StageWorkPayload,
    WorkerCapabilitiesPayload, WorkerErrorPayload, WorkerEventEnvelope, WorkerEventKind,
    WorkerHandshakeResponse, WorkerModelStatusPayload, WorkerOperation, WorkerRequestEnvelope,
    WorkerResponseEnvelope, WorkerResponsePayload, WorkerStageResultPayload,
    WorkerStatusSnapshotPayload, validate_staging_relative_path,
};
