//! GUI-ready backend controller coordinating isolated vision workers, live telemetry,
//! resource budgets, non-blocking background job execution, and safe shutdown for Task 012.

use std::path::PathBuf;
use std::sync::Arc;

use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_resources::{
    ExtendedHardwareInfo, HardwareProfile, HardwareRecommendation, LifecycleStatistics,
    MemoryPressureLevel, PerformanceDiagnosticsSnapshot, ResourceBudget, ResourceEvent,
    ResourceEventQueue, TelemetrySample, collect_extended_hardware_info, resolve_hardware_profile,
};

use crate::cancellation::CancellationToken;
use crate::engine::{BackgroundJobHandle, PipelineEngine, PipelineWorkspacePaths};
use crate::error::PipelineResultError;
use crate::progress::EventBus;
use crate::types::{PipelineRequest, PipelineResult};
use crate::worker_executor::IsolatedWorkerStageExecutor;
use crate::worker_supervisor::{
    WorkerSupervisor, WorkerSupervisorConfig, WorkerSupervisorSnapshot,
};

/// Frontend-agnostic desktop backend controller (zero Tauri/React/CLI dependencies).
pub struct StudioBackendController {
    hardware: ExtendedHardwareInfo,
    recommendation: HardwareRecommendation,
    supervisor: Arc<WorkerSupervisor>,
    executor: Arc<IsolatedWorkerStageExecutor>,
    engine: Arc<PipelineEngine>,
    events: ResourceEventQueue,
}

impl std::fmt::Debug for StudioBackendController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StudioBackendController")
            .field("effective_profile", &self.recommendation.effective_profile)
            .finish()
    }
}

impl StudioBackendController {
    /// Initializes the backend controller using live hardware telemetry and the chosen profile.
    #[must_use]
    pub fn new(
        workspace: PipelineWorkspacePaths,
        registry: ModelRegistry,
        storage: ModelStorage,
        runtime_config: RuntimeConfig,
        requested_profile: HardwareProfile,
        retain_translation_server: bool,
    ) -> Self {
        let extra_dirs: Vec<PathBuf> = runtime_config
            .library_path
            .as_ref()
            .and_then(|p| p.parent().map(|d| vec![d.to_path_buf()]))
            .unwrap_or_default();
        let hardware = collect_extended_hardware_info(&extra_dirs);
        let events = ResourceEventQueue::new(256);

        let initial_collector = ruhmanga_resources::TelemetryCollector::new(
            ruhmanga_resources::TelemetryPolicy::default(),
        );
        let initial_sample = initial_collector.sample(false, true, None, None);
        let recommendation =
            resolve_hardware_profile(&hardware, &initial_sample, requested_profile);

        let mut sup_cfg = WorkerSupervisorConfig::for_models_root(storage.root_dir().to_path_buf());
        sup_cfg.runtime_library_path = runtime_config.library_path.clone();
        sup_cfg.intra_threads = Some(recommendation.thread_budget.onnx_intra_op_threads);
        sup_cfg.inter_threads = Some(recommendation.thread_budget.onnx_inter_op_threads);
        sup_cfg.cuda_memory_limit_bytes = recommendation
            .budget
            .onnx_cuda_arena_limit_bytes
            .and_then(|v| usize::try_from(v).ok());

        let supervisor = Arc::new(WorkerSupervisor::new(sup_cfg, events.clone()));
        let executor = Arc::new(IsolatedWorkerStageExecutor::new(
            registry.clone(),
            storage.clone(),
            Arc::clone(&supervisor),
            recommendation.budget.clone(),
            events.clone(),
            retain_translation_server,
            recommendation.keep_vision_worker_warm,
        ));
        let engine = Arc::new(PipelineEngine::with_executor(
            workspace,
            registry,
            storage,
            runtime_config,
            Arc::clone(&executor) as Arc<dyn crate::executor::StageExecutor>,
        ));

        Self {
            hardware,
            recommendation,
            supervisor,
            executor,
            engine,
            events,
        }
    }

    #[must_use]
    pub fn hardware_info(&self) -> &ExtendedHardwareInfo {
        &self.hardware
    }

    #[must_use]
    pub fn hardware_recommendation(&self) -> &HardwareRecommendation {
        &self.recommendation
    }

    #[must_use]
    pub fn engine(&self) -> &PipelineEngine {
        self.engine.as_ref()
    }

    /// Returns a shared handle to the same warm pipeline engine (Task 015 batch scheduler
    /// reuses one engine + warm worker/translation sessions across consecutive pages).
    #[must_use]
    pub fn engine_arc(&self) -> Arc<PipelineEngine> {
        Arc::clone(&self.engine)
    }

    #[must_use]
    pub fn supervisor(&self) -> &Arc<WorkerSupervisor> {
        &self.supervisor
    }

    /// Starts a non-blocking background translation job for future desktop GUI consumption.
    pub fn start_background_job(
        &self,
        request: PipelineRequest,
        progress_bus: Arc<EventBus>,
    ) -> PipelineResultError<BackgroundJobHandle> {
        self.engine.run_job_in_background(request, progress_bus)
    }

    /// Resumes (or retries from an optional stage) an existing job on a background thread.
    pub fn resume_background_job(
        &self,
        job_id: crate::types::JobId,
        retry_from_stage: Option<crate::stage::PipelineStage>,
        progress_bus: Arc<EventBus>,
    ) -> PipelineResultError<BackgroundJobHandle> {
        self.engine
            .resume_job_in_background(job_id, retry_from_stage, progress_bus)
    }

    /// Runs a sequence of pages reusing the SAME warm isolated vision worker & coordinated LLM server!
    pub fn run_consecutive_pages(
        &self,
        requests: &[PipelineRequest],
        cancel: &CancellationToken,
        progress_bus: Option<&EventBus>,
    ) -> PipelineResultError<Vec<PipelineResult>> {
        let mut results = Vec::with_capacity(requests.len());
        for req in requests {
            if cancel.is_cancel_requested() {
                break;
            }
            let r = self.engine.run_new_job(req, cancel, progress_bus)?;
            results.push(r);
        }
        Ok(results)
    }

    /// Samples live hardware & worker telemetry.
    #[must_use]
    pub fn telemetry_sample(&self, force_gpu_refresh: bool) -> TelemetrySample {
        let worker_pid = self.supervisor.snapshot().active_pid;
        self.executor
            .telemetry
            .sample(true, force_gpu_refresh, worker_pid, None)
    }

    /// Returns current worker health snapshot.
    #[must_use]
    pub fn worker_status(&self) -> WorkerSupervisorSnapshot {
        self.supervisor.snapshot()
    }

    /// Returns current resident model lifecycle statistics.
    #[must_use]
    pub fn loaded_models(&self) -> LifecycleStatistics {
        self.executor.lifecycle.statistics()
    }

    /// Returns a cloned handle to the shared thread-safe `ModelLifecycleManager`.
    #[must_use]
    pub fn lifecycle(&self) -> ruhmanga_resources::ModelLifecycleManager {
        self.executor.lifecycle.clone()
    }

    /// Evaluates current host memory pressure.
    #[must_use]
    pub fn memory_pressure(&self) -> MemoryPressureLevel {
        let s = self.telemetry_sample(false);
        self.recommendation.budget.evaluate_memory_pressure(&s)
    }

    /// Updates dynamic resource budget preferences at runtime.
    pub fn update_resource_budget(&mut self, budget: ResourceBudget) -> PipelineResultError<()> {
        budget
            .validate()
            .map_err(|e| crate::error::PipelineError::invalid_config(e.to_string()))?;
        self.executor
            .scheduler
            .update_budget(budget.clone())
            .map_err(|e| crate::error::PipelineError::invalid_config(e.to_string()))?;
        self.recommendation.budget = budget;
        Ok(())
    }

    /// Returns buffered resource/worker events.
    #[must_use]
    pub fn resource_events(&self) -> Vec<ResourceEvent> {
        self.events.snapshot()
    }

    /// Returns a unified GUI-ready performance diagnostics snapshot.
    #[must_use]
    pub fn diagnostics_snapshot(
        &self,
        current_job_id: Option<String>,
        current_stage: Option<String>,
    ) -> PerformanceDiagnosticsSnapshot {
        let ws = self.supervisor.snapshot();
        let tel = self.telemetry_sample(false);
        let pressure = self.recommendation.budget.evaluate_memory_pressure(&tel);
        let lc = self.executor.lifecycle.statistics();
        PerformanceDiagnosticsSnapshot {
            timestamp_unix_ms: tel.timestamp_unix_ms,
            current_job_id,
            current_stage,
            active_model: lc.entries.first().map(|e| e.key.model_id.clone()),
            active_worker_pid: ws.active_pid,
            active_worker_state: format!("{:?}", ws.state),
            requested_device: self.recommendation.recommended_vision_device.clone(),
            actual_device: ws.handshake.as_ref().map(|h| {
                if h.cudnn9_detected {
                    "CUDA/Auto".to_owned()
                } else {
                    "CPU".to_owned()
                }
            }),
            memory_pressure: pressure,
            telemetry: tel,
            budget: self.recommendation.budget.clone(),
            scheduler: self.executor.scheduler.snapshot(),
            model_lifecycle: lc,
            current_tile_size: None,
            current_batch_size: Some(1),
            translation_context_size: Some(self.recommendation.budget.maximum_translation_context),
            worker_restart_count: u64::from(ws.restart_count),
            oom_recovery_count: self.executor.oom_recovery_count(),
        }
    }

    /// Gracefully shuts down the isolated vision worker and any cached `llama-server` process.
    pub fn shutdown(&self) -> PipelineResultError<()> {
        self.executor.stop_translation_server();
        self.supervisor.shutdown()
    }
}

impl Drop for StudioBackendController {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
