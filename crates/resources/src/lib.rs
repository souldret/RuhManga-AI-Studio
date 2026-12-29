//! RuhManga AI Studio — Hardware Telemetry, Dynamic Resource Budgets, GPU/CPU Scheduler,
//! Model Lifecycle Management, OOM Recovery, and Audited Windows Job Object Supervision.

pub mod budget;
pub mod diagnostics;
pub mod hardware;
pub mod lifecycle;
pub mod profiles;
pub mod recovery;
pub mod scheduler;
pub mod telemetry;
pub mod win32_job;

pub use budget::{BudgetValidationError, CpuThreadBudget, MemoryPressureLevel, ResourceBudget};
pub use diagnostics::{
    PerformanceDiagnosticsSnapshot, ResourceEvent, ResourceEventKind, ResourceEventQueue,
};
pub use hardware::{
    CudaReadinessLadder, ExtendedGpuInfo, ExtendedHardwareInfo, collect_extended_hardware_info,
    parse_extended_nvidia_smi_csv,
};
pub use lifecycle::{
    LifecycleStatistics, LoadedModelEntry, ModelLifecycleManager, ModelLifecycleState,
    ModelSessionKey,
};
pub use profiles::{HardwareProfile, HardwareRecommendation, VramClass, resolve_hardware_profile};
pub use recovery::{
    NativeFailureClass, OomRecoveryAction, OomRecoveryPolicy, OomRecoveryState,
    classify_native_error,
};
pub use scheduler::{
    AdaptiveBatchDecision, AdaptiveTileDecision, AdmissionDecision, ModelBatchCapabilities,
    RequestedExecutionDevice, ResourceLease, ResourceRequest, ResourceReservation,
    ResourceScheduler, SchedulerError, SchedulerSnapshot, TaskPriority, plan_adaptive_batch,
    plan_adaptive_tiling,
};
pub use telemetry::{
    GpuTelemetrySample, MeasurementState, ProcessMemorySnapshot, TelemetryCollector,
    TelemetryPolicy, TelemetrySample, available_disk_space_for_path, current_unix_ms,
};
pub use win32_job::{
    JobObjectConfig, JobObjectError, OsProcessMemory, ProcessJobObject,
    query_current_process_memory, query_process_memory, register_process_dll_directory,
};
