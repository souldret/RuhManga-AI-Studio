//! Isolated-worker `StageExecutor` coordinating `WorkerSupervisor`, `ResourceScheduler`,
//! `ModelLifecycleManager`, `TelemetryCollector`, `OomRecoveryPolicy`, and reusable
//! `llama-server` translation sessions across consecutive pages.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ruhmanga_cleaner::CleanerResult;
use ruhmanga_detection::DetectionResult;
use ruhmanga_image::{ImageBuffer, OutputFormat, PngCompression, SaveOptions, save_image_file};
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::OcrResult;
use ruhmanga_resources::{
    AdmissionDecision, MemoryPressureLevel, ModelLifecycleManager, ModelSessionKey,
    OomRecoveryAction, OomRecoveryPolicy, OomRecoveryState, RequestedExecutionDevice,
    ResourceBudget, ResourceEventKind, ResourceEventQueue, ResourceRequest, ResourceScheduler,
    TaskPriority, TelemetryCollector, TelemetryPolicy, classify_native_error,
};
use ruhmanga_segmentation::SegmentationResult;
use ruhmanga_translation::{
    Glossary, OcrInputDocument, SeriesContextFile, TranslationConfig, TranslationEngine,
    TranslationResult,
};
use ruhmanga_typesetting::{
    CleanerTsInput, DetectionTsInput, TranslationTsInput, TypesettingEngine, TypesettingResult,
};
use ruhmanga_worker_protocol::{
    InpaintStagePayload, StageWorkPayload, WorkerOperation, WorkerResponsePayload,
    validate_staging_relative_path,
};
use tracing::{info, warn};

use crate::cancellation::CancellationToken;
use crate::checkpoint::write_bytes_atomically;
use crate::config::PipelineConfig;
use crate::error::{ErrorSeverity, PipelineError, PipelineErrorCode, PipelineResultError};
use crate::executor::{StageExecutionMeta, StageExecutor};
use crate::stage::PipelineStage;
use crate::worker_supervisor::{WorkerSupervisor, map_worker_error};

struct CachedTranslationEngine {
    config_fingerprint: String,
    engine: TranslationEngine,
}

/// Production isolated-worker stage executor.
///
/// - Vision stages (`Detect`, `Segment`, `Recognize`, `Clean`) execute in the isolated
///   `ruhmanga-vision-worker` OS process via `WorkerSupervisor`, keeping sessions warm across
///   consecutive pages while isolating native ONNX/CUDA crashes from the parent process!
/// - `Translate` runs via `ruhmanga-translation`'s isolated loopback `llama-server` process and
///   optionally stays warm across consecutive pages (automatically stopped before LaMa if budget
///   requires GPU VRAM!).
/// - `Typeset` executes pure-Rust `Cosmic Text` + `tiny-skia` directly in-process with zero AI deps.
pub struct IsolatedWorkerStageExecutor {
    pub registry: ModelRegistry,
    pub storage: ModelStorage,
    pub supervisor: Arc<WorkerSupervisor>,
    pub scheduler: ResourceScheduler,
    pub lifecycle: ModelLifecycleManager,
    pub telemetry: Arc<TelemetryCollector>,
    pub events: ResourceEventQueue,
    pub retain_translation_server: bool,
    pub keep_vision_sessions_warm: bool,
    translation_cache: Mutex<Option<CachedTranslationEngine>>,
    oom_recovery_count: Mutex<u64>,
}

impl std::fmt::Debug for IsolatedWorkerStageExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IsolatedWorkerStageExecutor")
            .field("retain_translation_server", &self.retain_translation_server)
            .field("keep_vision_sessions_warm", &self.keep_vision_sessions_warm)
            .finish()
    }
}

impl IsolatedWorkerStageExecutor {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        registry: ModelRegistry,
        storage: ModelStorage,
        supervisor: Arc<WorkerSupervisor>,
        budget: ResourceBudget,
        events: ResourceEventQueue,
        retain_translation_server: bool,
        keep_vision_sessions_warm: bool,
    ) -> Self {
        Self {
            registry,
            storage,
            supervisor,
            scheduler: ResourceScheduler::new(budget),
            lifecycle: ModelLifecycleManager::new(),
            telemetry: Arc::new(TelemetryCollector::new(TelemetryPolicy::default())),
            events,
            retain_translation_server,
            keep_vision_sessions_warm,
            translation_cache: Mutex::new(None),
            oom_recovery_count: Mutex::new(0),
        }
    }

    /// Explicitly stops any warm `llama-server` child process (e.g. before LaMa or on shutdown).
    pub fn stop_translation_server(&self) {
        if let Ok(mut guard) = self.translation_cache.lock()
            && guard.take().is_some()
        {
            info!("stopped cached llama-server child process cleanly");
        }
    }

    /// Returns total OOM recoveries executed by this executor.
    #[must_use]
    pub fn oom_recovery_count(&self) -> u64 {
        self.oom_recovery_count.lock().map(|g| *g).unwrap_or(0)
    }

    fn write_staging_input_png(
        image: &ImageBuffer,
        gen_dir: &Path,
        config: &PipelineConfig,
    ) -> PipelineResultError<PathBuf> {
        // Reuse existing immutable source if stored at job root, otherwise save staging PNG cleanly.
        let p = gen_dir.join("_worker_input.png");
        let opts = SaveOptions::new(OutputFormat::Png {
            compression: PngCompression::Fast,
        })
        .with_overwrite(true);
        save_image_file(image, &p, None, &opts, &config.image_limits()).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InternalError,
                ErrorSeverity::Recoverable,
                true,
                format!("failed to write worker input image `{}`: {e}", p.display()),
                "Check disk space and workspace write permissions.",
            )
        })?;
        Ok(p)
    }

    fn validate_and_read_worker_json<T: serde::de::DeserializeOwned>(
        gen_dir: &Path,
        rel_path: &str,
        stage: PipelineStage,
    ) -> PipelineResultError<T> {
        validate_staging_relative_path(rel_path).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InvalidArtifact,
                ErrorSeverity::Fatal,
                false,
                format!("worker returned unsafe artifact path `{rel_path}`: {e}"),
                "Reject untrusted worker artifact path.",
            )
            .with_stage(stage)
        })?;
        let full = gen_dir.join(rel_path);
        let raw = std::fs::read_to_string(&full).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InvalidArtifact,
                ErrorSeverity::Recoverable,
                true,
                format!(
                    "worker output artifact `{}` missing or unreadable: {e}",
                    full.display()
                ),
                "Re-run stage.",
            )
            .with_stage(stage)
        })?;
        serde_json::from_str(&raw).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InvalidArtifact,
                ErrorSeverity::Recoverable,
                true,
                format!("worker output artifact `{rel_path}` failed schema validation: {e}"),
                "Artifact was rejected before checkpoint commit; retry stage.",
            )
            .with_stage(stage)
        })
    }

    fn admit_stage_resources(
        &self,
        stage_name: &str,
        model_id: Option<&str>,
        requested_device: ComputeDevice,
        estimated_ram: u64,
        estimated_vram: u64,
        estimated_tensor: u64,
    ) -> PipelineResultError<(RequestedExecutionDevice, ruhmanga_resources::ResourceLease)> {
        let req_dev = match requested_device {
            ComputeDevice::Auto => RequestedExecutionDevice::Auto,
            ComputeDevice::Cpu => RequestedExecutionDevice::Cpu,
            ComputeDevice::Cuda => RequestedExecutionDevice::Cuda,
        };
        let worker_pid = self.supervisor.snapshot().active_pid;
        let sample = self.telemetry.sample(true, false, worker_pid, None);

        let mut req = ResourceRequest {
            request_id: format!("stage-{stage_name}"),
            stage_name: stage_name.to_owned(),
            model_id: model_id.map(ToOwned::to_owned),
            requested_device: req_dev,
            estimated_ram_bytes: estimated_ram,
            estimated_vram_bytes: estimated_vram,
            estimated_tensor_bytes: estimated_tensor,
            batch_size: 1,
            priority: TaskPriority::Foreground,
            requires_gpu_slot: req_dev != RequestedExecutionDevice::Cpu && estimated_vram > 0,
        };

        let idle_bytes = self.lifecycle.idle_evictable_bytes();
        let (decision, lease_opt) = self
            .scheduler
            .try_admit(&req, &sample, idle_bytes)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;

        match (decision, lease_opt) {
            (AdmissionDecision::Admitted { granted_device, .. }, Some(lease)) => {
                self.events.push(
                    ResourceEventKind::ResourceReserved,
                    None,
                    Some(stage_name.to_owned()),
                    format!(
                        "reserved lease={} dev={granted_device:?}",
                        lease.reservation_id()
                    ),
                );
                Ok((granted_device, lease))
            }
            (
                AdmissionDecision::RequiresModelEviction {
                    needed_vram_bytes, ..
                },
                _,
            ) => {
                let cands = self
                    .lifecycle
                    .select_eviction_candidates(needed_vram_bytes, Some(stage_name));
                for c in cands {
                    let _ = self.supervisor.unload_model(&c.model_id);
                    let _ = self.lifecycle.mark_evicted(&c);
                    self.events.push(
                        ResourceEventKind::ModelEvicted,
                        None,
                        Some(stage_name.to_owned()),
                        format!("evicted idle model `{}` to free resources", c.model_id),
                    );
                }
                let sample2 = self.telemetry.sample(true, false, worker_pid, None);
                let (dec2, l2) = self
                    .scheduler
                    .try_admit(&req, &sample2, 0)
                    .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
                if let (AdmissionDecision::Admitted { granted_device, .. }, Some(lease)) =
                    (dec2, l2)
                {
                    Ok((granted_device, lease))
                } else {
                    req.requested_device = RequestedExecutionDevice::Cpu;
                    req.requires_gpu_slot = false;
                    let (_, l3) = self
                        .scheduler
                        .try_admit(&req, &sample2, 0)
                        .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
                    let lease = l3.ok_or_else(|| {
                        PipelineError::new(
                            PipelineErrorCode::InferenceFailed,
                            ErrorSeverity::Recoverable,
                            true,
                            "resource admission denied even after idle model eviction",
                            "Free system RAM/VRAM and resume.",
                        )
                    })?;
                    Ok((RequestedExecutionDevice::Cpu, lease))
                }
            }
            (AdmissionDecision::RequiresDeviceFallback { reason, .. }, _) => {
                warn!(stage = stage_name, %reason, "scheduler triggered Auto CPU fallback");
                self.events.push(
                    ResourceEventKind::DeviceFallback,
                    None,
                    Some(stage_name.to_owned()),
                    reason,
                );
                req.requested_device = RequestedExecutionDevice::Cpu;
                req.requires_gpu_slot = false;
                let (_, l2) = self
                    .scheduler
                    .try_admit(&req, &sample, 0)
                    .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
                let lease = l2.ok_or_else(|| {
                    PipelineError::new(
                        PipelineErrorCode::InferenceFailed,
                        ErrorSeverity::Recoverable,
                        true,
                        "resource admission failed after CPU fallback",
                        "Reduce memory pressure and retry.",
                    )
                })?;
                Ok((RequestedExecutionDevice::Cpu, lease))
            }
            (AdmissionDecision::Rejected { reason }, _) => Err(PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("resource scheduler rejected stage `{stage_name}`: {reason}"),
                "Use Auto hardware profile or free GPU/RAM memory.",
            )),
            (other, _) => Err(PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Recoverable,
                true,
                format!("stage `{stage_name}` could not be admitted immediately: {other:?}"),
                "Retry when active resource slots clear.",
            )),
        }
    }

    fn execute_worker_with_oom_recovery(
        &self,
        stage: PipelineStage,
        requested_device: ComputeDevice,
        mut build_op: impl FnMut(&str) -> WorkerOperation,
        cancel: &CancellationToken,
    ) -> PipelineResultError<ruhmanga_worker_protocol::WorkerStageResultPayload> {
        let mut current_dev = match requested_device {
            ComputeDevice::Auto => RequestedExecutionDevice::Auto,
            ComputeDevice::Cpu => RequestedExecutionDevice::Cpu,
            ComputeDevice::Cuda => RequestedExecutionDevice::Cuda,
        };
        let req_dev = current_dev;
        let mut restarted = false;
        let mut attempt = 0u32;

        loop {
            let dev_str = match current_dev {
                RequestedExecutionDevice::Auto => "auto",
                RequestedExecutionDevice::Cpu => "cpu",
                RequestedExecutionDevice::Cuda => "cuda",
            };
            let op = build_op(dev_str);
            let timeout = self.supervisor.stage_timeout(stage.as_str());
            let resp = self
                .supervisor
                .send_request(None, op, timeout, cancel, true)?;
            if resp.ok {
                if let Some(WorkerResponsePayload::StageResult(sr)) = resp.payload {
                    return Ok(sr);
                }
                return Err(PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Fatal,
                    false,
                    "vision worker returned unexpected response payload for stage",
                    "Verify worker binary compatibility.",
                )
                .with_stage(stage));
            }

            let err_msg = resp
                .error
                .as_ref()
                .map(|e| e.message.clone())
                .unwrap_or_default();
            let class = classify_native_error(&err_msg);
            let state = OomRecoveryState {
                requested_device: req_dev,
                current_device: current_dev,
                attempt_index: attempt,
                has_idle_models_to_evict: self.lifecycle.idle_evictable_bytes() > 0,
                worker_restarted_for_request: restarted,
                current_batch_size: 1,
                current_max_tile_px: None,
                min_tile_px: 512,
                simulated_fault: false,
            };
            match OomRecoveryPolicy::next_action(class, &state) {
                OomRecoveryAction::EvictIdleModelsAndRetry => {
                    let _ = self.supervisor.unload_model("*");
                    self.events.push(
                        ResourceEventKind::OutOfMemoryRecovered,
                        None,
                        Some(stage.as_str().to_owned()),
                        "evicted idle worker models after OOM and retrying",
                    );
                    if let Ok(mut c) = self.oom_recovery_count.lock() {
                        *c += 1;
                    }
                    attempt += 1;
                }
                OomRecoveryAction::RestartWorkerAndRetry => {
                    let _ = self.supervisor.recycle();
                    restarted = true;
                    self.events.push(
                        ResourceEventKind::OutOfMemoryRecovered,
                        None,
                        Some(stage.as_str().to_owned()),
                        "recycled worker after OOM and retrying",
                    );
                    if let Ok(mut c) = self.oom_recovery_count.lock() {
                        *c += 1;
                    }
                    attempt += 1;
                }
                OomRecoveryAction::FallbackToCpu { reason } => {
                    current_dev = RequestedExecutionDevice::Cpu;
                    self.events.push(
                        ResourceEventKind::DeviceFallback,
                        None,
                        Some(stage.as_str().to_owned()),
                        reason,
                    );
                    if let Ok(mut c) = self.oom_recovery_count.lock() {
                        *c += 1;
                    }
                    attempt += 1;
                }
                OomRecoveryAction::ReduceBatchSizeAndRetry { .. }
                | OomRecoveryAction::ReduceTileSizeAndRetry { .. }
                | OomRecoveryAction::FailControlled { .. } => {
                    return Err(map_worker_error(stage, resp.error));
                }
            }
        }
    }
}

impl Drop for IsolatedWorkerStageExecutor {
    fn drop(&mut self) {
        self.stop_translation_server();
    }
}

impl StageExecutor for IsolatedWorkerStageExecutor {
    fn run_detect(
        &self,
        image: &ImageBuffer,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(DetectionResult, StageExecutionMeta)> {
        if cancel.is_cancel_requested() {
            return Err(PipelineError::cancelled(Some(PipelineStage::Detect)));
        }
        let (granted_dev, _lease) = self.admit_stage_resources(
            "detect",
            Some(&config.detection_model_id),
            config.detection.device,
            260 * 1024 * 1024,
            0, // CPU EP when cuDNN absent; scheduler admits cleanly
            640 * 640 * 3 * 4,
        )?;
        let eff_req_dev = match granted_dev {
            RequestedExecutionDevice::Cpu => ComputeDevice::Cpu,
            RequestedExecutionDevice::Cuda => ComputeDevice::Cuda,
            RequestedExecutionDevice::Auto => config.detection.device,
        };

        let staging_in = Self::write_staging_input_png(image, gen_dir, config)?;
        let stage_cfg_json = serde_json::to_string(&config.detection)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        let limits_json = serde_json::to_string(&config.image_limits())
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;

        let sr = self.execute_worker_with_oom_recovery(
            PipelineStage::Detect,
            eff_req_dev,
            |dev_s| {
                WorkerOperation::Detect(StageWorkPayload {
                    model_id: config.detection_model_id.clone(),
                    device: dev_s.to_owned(),
                    cuda_device_id: config.cuda_device_id,
                    input_image_path: staging_in.to_string_lossy().into_owned(),
                    output_dir: gen_dir.to_string_lossy().into_owned(),
                    detections_json_path: None,
                    segmentation_json_path: None,
                    segmentation_dir: None,
                    stage_config_json: stage_cfg_json.clone(),
                    image_limits_json: limits_json.clone(),
                    debug_enabled: config.debug_enabled,
                    intra_threads: config.resource_budget.maximum_cpu_threads,
                    inter_threads: Some(1),
                    cuda_memory_limit_bytes: None,
                })
            },
            cancel,
        )?;
        let _ = std::fs::remove_file(&staging_in);

        let result: DetectionResult = Self::validate_and_read_worker_json(
            gen_dir,
            &sr.result_json_relative_path,
            PipelineStage::Detect,
        )?;

        let key = ModelSessionKey {
            model_id: config.detection_model_id.clone(),
            model_revision: sr.model_revision.clone().unwrap_or_default(),
            model_hash: String::new(),
            runtime_version: sr.runtime_identity.clone(),
            execution_provider: sr.effective_provider.clone(),
            gpu_identity: None,
            options_fingerprint: "worker".to_owned(),
        };
        let reused = self.lifecycle.acquire_or_begin_load(
            key.clone(),
            "detect",
            220 * 1024 * 1024,
            self.supervisor.snapshot().worker_generation,
        );
        if !reused && !sr.session_reused {
            self.lifecycle.mark_loaded(&key, sr.model_load_ms);
            self.events.push(
                ResourceEventKind::ModelLoaded,
                None,
                Some("detect".to_owned()),
                format!(
                    "loaded `{}` ({:.1} ms)",
                    config.detection_model_id, sr.model_load_ms
                ),
            );
        }
        self.lifecycle.release_use(&key);

        if !self.keep_vision_sessions_warm {
            let _ = self.supervisor.unload_model(&config.detection_model_id);
            let _ = self.lifecycle.mark_evicted(&key);
        }

        let meta = StageExecutionMeta {
            model_identity: sr.model_identity,
            model_revision: sr.model_revision,
            runtime_identity: Some(sr.runtime_identity),
            effective_provider: Some(sr.effective_provider),
            fallback_reason: sr.fallback_reason,
            font_identity: None,
            model_load_ms: sr.model_load_ms,
            review_required_regions: sr.review_required_regions,
            warnings: sr.warnings,
        };
        Ok((result, meta))
    }

    fn run_segment(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(SegmentationResult, StageExecutionMeta)> {
        if cancel.is_cancel_requested() {
            return Err(PipelineError::cancelled(Some(PipelineStage::Segment)));
        }
        let (granted_dev, _lease) = self.admit_stage_resources(
            "segment",
            Some(&config.segmentation_model_id),
            config.segmentation.device,
            150 * 1024 * 1024,
            0,
            384 * 384 * 3,
        )?;
        let eff_req_dev = match granted_dev {
            RequestedExecutionDevice::Cpu => ComputeDevice::Cpu,
            RequestedExecutionDevice::Cuda => ComputeDevice::Cuda,
            RequestedExecutionDevice::Auto => config.segmentation.device,
        };

        let staging_in = Self::write_staging_input_png(image, gen_dir, config)?;
        let det_staging = gen_dir.join("_worker_detections.json");
        let det_bytes = serde_json::to_vec(detections)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&det_staging, &det_bytes)?;

        let stage_cfg_json = serde_json::to_string(&config.segmentation)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        let limits_json = serde_json::to_string(&config.image_limits())
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;

        let sr = self.execute_worker_with_oom_recovery(
            PipelineStage::Segment,
            eff_req_dev,
            |dev_s| {
                WorkerOperation::Segment(StageWorkPayload {
                    model_id: config.segmentation_model_id.clone(),
                    device: dev_s.to_owned(),
                    cuda_device_id: config.cuda_device_id,
                    input_image_path: staging_in.to_string_lossy().into_owned(),
                    output_dir: gen_dir.to_string_lossy().into_owned(),
                    detections_json_path: Some(det_staging.to_string_lossy().into_owned()),
                    segmentation_json_path: None,
                    segmentation_dir: None,
                    stage_config_json: stage_cfg_json.clone(),
                    image_limits_json: limits_json.clone(),
                    debug_enabled: config.debug_enabled,
                    intra_threads: config.resource_budget.maximum_cpu_threads,
                    inter_threads: Some(1),
                    cuda_memory_limit_bytes: None,
                })
            },
            cancel,
        )?;
        let _ = std::fs::remove_file(&staging_in);
        let _ = std::fs::remove_file(&det_staging);

        let result: SegmentationResult = Self::validate_and_read_worker_json(
            gen_dir,
            &sr.result_json_relative_path,
            PipelineStage::Segment,
        )?;

        if !self.keep_vision_sessions_warm {
            let _ = self.supervisor.unload_model(&config.segmentation_model_id);
        }

        let meta = StageExecutionMeta {
            model_identity: sr.model_identity,
            model_revision: sr.model_revision,
            runtime_identity: Some(sr.runtime_identity),
            effective_provider: Some(sr.effective_provider),
            fallback_reason: sr.fallback_reason,
            font_identity: None,
            model_load_ms: sr.model_load_ms,
            review_required_regions: sr.review_required_regions,
            warnings: sr.warnings,
        };
        Ok((result, meta))
    }

    fn run_ocr(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        segmentation: Option<(&SegmentationResult, &Path)>,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(OcrResult, StageExecutionMeta)> {
        if cancel.is_cancel_requested() {
            return Err(PipelineError::cancelled(Some(PipelineStage::Recognize)));
        }
        let (granted_dev, _lease) = self.admit_stage_resources(
            "recognize",
            None,
            config.ocr.device,
            180 * 1024 * 1024,
            0,
            48 * 320 * 3 * 4,
        )?;
        let eff_req_dev = match granted_dev {
            RequestedExecutionDevice::Cpu => ComputeDevice::Cpu,
            RequestedExecutionDevice::Cuda => ComputeDevice::Cuda,
            RequestedExecutionDevice::Auto => config.ocr.device,
        };

        let staging_in = Self::write_staging_input_png(image, gen_dir, config)?;
        let det_staging = gen_dir.join("_worker_detections.json");
        write_bytes_atomically(
            &det_staging,
            &serde_json::to_vec(detections)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )?;

        let mut seg_staging_opt: Option<PathBuf> = None;
        let seg_dir_str = if let Some((seg_res, seg_dir)) = segmentation {
            let sp = gen_dir.join("_worker_segmentation.json");
            write_bytes_atomically(
                &sp,
                &serde_json::to_vec(seg_res)
                    .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
            )?;
            seg_staging_opt = Some(sp);
            Some(seg_dir.to_string_lossy().into_owned())
        } else {
            None
        };

        let mut ocr_cfg = config.ocr.clone();
        ocr_cfg.device = eff_req_dev;
        let stage_cfg_json = serde_json::to_string(&ocr_cfg)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        let limits_json = serde_json::to_string(&config.image_limits())
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;

        let sr = self.execute_worker_with_oom_recovery(
            PipelineStage::Recognize,
            eff_req_dev,
            |dev_s| {
                WorkerOperation::Recognize(StageWorkPayload {
                    model_id: "ocr".to_owned(),
                    device: dev_s.to_owned(),
                    cuda_device_id: config.cuda_device_id,
                    input_image_path: staging_in.to_string_lossy().into_owned(),
                    output_dir: gen_dir.to_string_lossy().into_owned(),
                    detections_json_path: Some(det_staging.to_string_lossy().into_owned()),
                    segmentation_json_path: seg_staging_opt
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned()),
                    segmentation_dir: seg_dir_str.clone(),
                    stage_config_json: stage_cfg_json.clone(),
                    image_limits_json: limits_json.clone(),
                    debug_enabled: config.debug_enabled,
                    intra_threads: config.resource_budget.maximum_cpu_threads,
                    inter_threads: Some(1),
                    cuda_memory_limit_bytes: None,
                })
            },
            cancel,
        )?;
        let _ = std::fs::remove_file(&staging_in);
        let _ = std::fs::remove_file(&det_staging);
        if let Some(sp) = seg_staging_opt {
            let _ = std::fs::remove_file(sp);
        }

        let result: OcrResult = Self::validate_and_read_worker_json(
            gen_dir,
            &sr.result_json_relative_path,
            PipelineStage::Recognize,
        )?;

        if !self.keep_vision_sessions_warm {
            let _ = self.supervisor.unload_model("recognize");
        }

        let meta = StageExecutionMeta {
            model_identity: sr.model_identity,
            model_revision: sr.model_revision,
            runtime_identity: Some(sr.runtime_identity),
            effective_provider: Some(sr.effective_provider),
            fallback_reason: sr.fallback_reason,
            font_identity: None,
            model_load_ms: sr.model_load_ms,
            review_required_regions: sr.review_required_regions,
            warnings: sr.warnings,
        };
        Ok((result, meta))
    }

    fn run_translate(
        &self,
        ocr: &OcrResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(TranslationResult, StageExecutionMeta)> {
        if cancel.is_cancel_requested() {
            return Err(PipelineError::cancelled(Some(PipelineStage::Translate)));
        }

        let tr_cfg: TranslationConfig = config.translation.clone();
        let cfg_fp = serde_json::to_string(&tr_cfg).unwrap_or_default();

        let ocr_doc: OcrInputDocument = serde_json::from_str(
            &serde_json::to_string(ocr)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| PipelineError::invalid_config(format!("OCR->Translation conversion: {e}")))?;

        let mut glossary = if let Some(ref gp) = config.glossary_path {
            let raw = std::fs::read_to_string(gp)
                .map_err(|e| PipelineError::from_io(gp, &e).with_stage(PipelineStage::Translate))?;
            let (g, _) = Glossary::from_json_str(&raw).map_err(|e| {
                PipelineError::invalid_config(format!("invalid glossary JSON: {e}"))
                    .with_stage(PipelineStage::Translate)
            })?;
            Some(g)
        } else {
            None
        };
        let mut series_ctx = if let Some(ref cp) = config.series_context_path {
            let raw = std::fs::read_to_string(cp)
                .map_err(|e| PipelineError::from_io(cp, &e).with_stage(PipelineStage::Translate))?;
            let c: SeriesContextFile = serde_json::from_str(&raw).map_err(|e| {
                PipelineError::invalid_config(format!("invalid series context JSON: {e}"))
                    .with_stage(PipelineStage::Translate)
            })?;
            Some(c)
        } else {
            None
        };

        // Task 014: When a persistent `series_id` is configured, retrieve approved spoiler-aware
        // memory from SQLite, persist an immutable ContextSnapshot, and feed it to the translator!
        if let Some(ref sid) = config.series_id
            && glossary.is_none()
            && series_ctx.is_none()
        {
            let mem = if let Some(ref db_path) = config.memory_db_path {
                ruhmanga_memory::MemoryService::open_database_file(
                    db_path,
                    ruhmanga_core::APP_VERSION,
                )
            } else {
                ruhmanga_memory::MemoryService::open_default(ruhmanga_core::APP_VERSION)
            }
            .map_err(|e| {
                PipelineError::invalid_config(format!(
                    "failed to open persistent series memory for `{sid}`: {e}"
                ))
                .with_stage(PipelineStage::Translate)
            })?;
            let source_texts: Vec<String> = ocr_doc
                .regions
                .iter()
                .map(|r| r.normalized_text.clone())
                .filter(|t| !t.trim().is_empty())
                .collect();
            let bundle = mem
                .retrieve_context_and_snapshot(&ruhmanga_memory::RetrieveContextInput {
                    series_id: sid.clone(),
                    chapter_id: config.chapter_id.clone(),
                    chapter_order: None,
                    page_id: config.memory_page_id.clone(),
                    source_language: ocr_doc.language.effective.clone(),
                    source_texts,
                    context_signature: String::new(),
                    prompt_version: "v1".to_owned(),
                    allow_future_override: None,
                    include_glossary_override: None,
                    include_characters_override: None,
                    include_tm_override: if config.memory_reduced_context {
                        Some(false)
                    } else {
                        None
                    },
                    include_summaries_override: if config.memory_reduced_context {
                        Some(false)
                    } else {
                        None
                    },
                    include_facts_override: if config.memory_reduced_context {
                        Some(false)
                    } else {
                        None
                    },
                })
                .map_err(|e| {
                    PipelineError::invalid_config(format!(
                        "series memory retrieval failed for `{sid}`: {e}"
                    ))
                    .with_stage(PipelineStage::Translate)
                })?;

            // Persist the immutable snapshot metadata alongside the translation stage artifact!
            let snap_path = gen_dir.join("memory_snapshot.json");
            if let Ok(bytes) = serde_json::to_vec_pretty(&bundle.snapshot) {
                let _ = std::fs::write(&snap_path, bytes);
            }
            glossary = Some(bundle.glossary);
            series_ctx = Some(bundle.series_context);
        }

        let (result, tr_load_ms) = if self.retain_translation_server {
            let mut guard = self
                .translation_cache
                .lock()
                .map_err(|_| PipelineError::invalid_config("translation cache mutex poisoned"))?;
            let needs_new = guard
                .as_ref()
                .is_none_or(|c| c.config_fingerprint != cfg_fp);
            let mut load_ms = 0.0;
            if needs_new {
                *guard = None;
                let t0 = Instant::now();
                let eng = TranslationEngine::start_local(
                    self.registry.clone(),
                    self.storage.clone(),
                    tr_cfg,
                )
                .map_err(|e| {
                    PipelineError::new(
                        PipelineErrorCode::TranslationFailed,
                        ErrorSeverity::Fatal,
                        false,
                        format!("translation engine init failed: {e}"),
                        "Verify llama.cpp runtime and GGUF model.",
                    )
                    .with_stage(PipelineStage::Translate)
                })?;
                load_ms = t0.elapsed().as_secs_f64() * 1000.0;
                *guard = Some(CachedTranslationEngine {
                    config_fingerprint: cfg_fp,
                    engine: eng,
                });
            }
            let cached = guard.as_mut().ok_or_else(|| {
                PipelineError::invalid_config("translation engine cache unexpectedly empty")
            })?;
            let tr_cancel = cached.engine.cancellation_handle();
            cancel.sync_to_downstream(&tr_cancel);
            let res = cached
                .engine
                .translate_ocr_document(&ocr_doc, glossary.as_ref(), series_ctx.as_ref())
                .map_err(|e| {
                    PipelineError::new(
                        PipelineErrorCode::TranslationFailed,
                        ErrorSeverity::Recoverable,
                        true,
                        format!("translation failed: {e}"),
                        "Retry translation stage.",
                    )
                    .with_stage(PipelineStage::Translate)
                })?;
            (res, load_ms)
        } else {
            let t0 = Instant::now();
            let mut eng =
                TranslationEngine::start_local(self.registry.clone(), self.storage.clone(), tr_cfg)
                    .map_err(|e| {
                        PipelineError::new(
                            PipelineErrorCode::TranslationFailed,
                            ErrorSeverity::Fatal,
                            false,
                            format!("translation engine init failed: {e}"),
                            "Verify llama.cpp runtime and GGUF model.",
                        )
                        .with_stage(PipelineStage::Translate)
                    })?;
            let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let tr_cancel = eng.cancellation_handle();
            cancel.sync_to_downstream(&tr_cancel);
            let res = eng
                .translate_ocr_document(&ocr_doc, glossary.as_ref(), series_ctx.as_ref())
                .map_err(|e| {
                    PipelineError::new(
                        PipelineErrorCode::TranslationFailed,
                        ErrorSeverity::Recoverable,
                        true,
                        format!("translation failed: {e}"),
                        "Retry translation stage.",
                    )
                    .with_stage(PipelineStage::Translate)
                })?;
            drop(eng);
            (res, load_ms)
        };

        let json = serde_json::to_vec_pretty(&result)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&gen_dir.join("result.json"), &json)?;

        let meta = StageExecutionMeta {
            model_identity: Some(result.model.id.clone()),
            model_revision: Some(result.model.revision.clone()),
            runtime_identity: Some(result.model.backend_kind.clone()),
            effective_provider: Some(result.model.effective_device.clone()),
            fallback_reason: result.model.fallback_reason.clone(),
            font_identity: None,
            model_load_ms: tr_load_ms,
            review_required_regions: result.statistics.review_required_regions,
            warnings: Vec::new(),
        };
        Ok((result, meta))
    }

    fn run_clean(
        &self,
        image: &ImageBuffer,
        source_file_sha256: &str,
        detections: &DetectionResult,
        segmentation: &SegmentationResult,
        segmentation_gen_dir: &Path,
        ocr: &OcrResult,
        translation: &TranslationResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(CleanerResult, StageExecutionMeta)> {
        if cancel.is_cancel_requested() {
            return Err(PipelineError::cancelled(Some(PipelineStage::Clean)));
        }

        // If memory pressure is elevated and we are keeping a cached llama-server, stop it before
        // running Cleaner/LaMa so VRAM stays safe!
        let sample =
            self.telemetry
                .sample(true, false, self.supervisor.snapshot().active_pid, None);
        if matches!(self.scheduler.snapshot().active_gpu_slots, 1..)
            || sample
                .available_ram_bytes
                .is_some_and(|r| r < 4 * 1024 * 1024 * 1024)
            || sample
                .primary_gpu_free_vram_bytes()
                .is_some_and(|v| v < 3 * 1024 * 1024 * 1024)
        {
            self.stop_translation_server();
        }

        let (granted_dev, _lease) = self.admit_stage_resources(
            "clean",
            Some("lama-manga-dynamic-fp32"),
            config.cleaner.inpainting.device,
            320 * 1024 * 1024,
            0,
            512 * 512 * 4 * 4,
        )?;
        let eff_req_dev = match granted_dev {
            RequestedExecutionDevice::Cpu => ComputeDevice::Cpu,
            RequestedExecutionDevice::Cuda => ComputeDevice::Cuda,
            RequestedExecutionDevice::Auto => config.cleaner.inpainting.device,
        };

        let staging_in = Self::write_staging_input_png(image, gen_dir, config)?;
        let det_p = gen_dir.join("_worker_detections.json");
        let seg_p = gen_dir.join("_worker_segmentation.json");
        let ocr_p = gen_dir.join("_worker_ocr.json");
        let tr_p = gen_dir.join("_worker_translation.json");
        write_bytes_atomically(
            &det_p,
            &serde_json::to_vec(detections)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )?;
        write_bytes_atomically(
            &seg_p,
            &serde_json::to_vec(segmentation)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )?;
        write_bytes_atomically(
            &ocr_p,
            &serde_json::to_vec(ocr).map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )?;
        write_bytes_atomically(
            &tr_p,
            &serde_json::to_vec(translation)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )?;

        let mut cleaner_cfg = config.cleaner.clone();
        cleaner_cfg.inpainting.device = eff_req_dev;
        cleaner_cfg.overwrite_outputs = true;
        let cleaner_cfg_json = serde_json::to_string(&cleaner_cfg)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        let limits_json = serde_json::to_string(&config.image_limits())
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;

        let sr = self.execute_worker_with_oom_recovery(
            PipelineStage::Clean,
            eff_req_dev,
            |dev_s| {
                WorkerOperation::Inpaint(InpaintStagePayload {
                    device: dev_s.to_owned(),
                    cuda_device_id: config.cuda_device_id,
                    input_image_path: staging_in.to_string_lossy().into_owned(),
                    source_file_sha256: source_file_sha256.to_owned(),
                    detections_json_path: det_p.to_string_lossy().into_owned(),
                    segmentation_json_path: seg_p.to_string_lossy().into_owned(),
                    segmentation_dir: segmentation_gen_dir.to_string_lossy().into_owned(),
                    ocr_json_path: ocr_p.to_string_lossy().into_owned(),
                    translation_json_path: tr_p.to_string_lossy().into_owned(),
                    output_dir: gen_dir.to_string_lossy().into_owned(),
                    cleaner_config_json: cleaner_cfg_json.clone(),
                    image_limits_json: limits_json.clone(),
                    intra_threads: config.resource_budget.maximum_cpu_threads,
                    inter_threads: Some(1),
                    cuda_memory_limit_bytes: None,
                })
            },
            cancel,
        )?;
        let _ = std::fs::remove_file(&staging_in);
        let _ = std::fs::remove_file(&det_p);
        let _ = std::fs::remove_file(&seg_p);
        let _ = std::fs::remove_file(&ocr_p);
        let _ = std::fs::remove_file(&tr_p);

        let result: CleanerResult = Self::validate_and_read_worker_json(
            gen_dir,
            &sr.result_json_relative_path,
            PipelineStage::Clean,
        )?;

        if !self.keep_vision_sessions_warm {
            let _ = self.supervisor.unload_model("clean");
        }

        let meta = StageExecutionMeta {
            model_identity: sr.model_identity,
            model_revision: sr.model_revision,
            runtime_identity: Some(sr.runtime_identity),
            effective_provider: Some(sr.effective_provider),
            fallback_reason: sr.fallback_reason,
            font_identity: None,
            model_load_ms: sr.model_load_ms,
            review_required_regions: sr.review_required_regions,
            warnings: sr.warnings,
        };
        Ok((result, meta))
    }

    fn run_typeset(
        &self,
        image: &ImageBuffer,
        source_file_sha256: &str,
        detections: &DetectionResult,
        translation: &TranslationResult,
        cleaning: &CleanerResult,
        cleaning_gen_dir: &Path,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(TypesettingResult, StageExecutionMeta)> {
        if cancel.is_cancel_requested() {
            return Err(PipelineError::cancelled(Some(PipelineStage::Typeset)));
        }
        // Pure Rust, zero ONNX/CUDA/llama.cpp dependencies — executes directly in parent!
        let det_ts: DetectionTsInput = serde_json::from_str(
            &serde_json::to_string(detections)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| PipelineError::invalid_config(format!("det->ts: {e}")))?;
        let tr_ts: TranslationTsInput = serde_json::from_str(
            &serde_json::to_string(translation)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| PipelineError::invalid_config(format!("tr->ts: {e}")))?;
        let cln_ts: CleanerTsInput = serde_json::from_str(
            &serde_json::to_string(cleaning)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| PipelineError::invalid_config(format!("cln->ts: {e}")))?;

        let mut ts_cfg = config.typesetting.clone();
        ts_cfg.overwrite_outputs = true;
        let t_load = Instant::now();
        let mut engine = TypesettingEngine::new(ts_cfg).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("typesetting engine init failed: {e}"),
                "Verify bundled Turkish fonts.",
            )
            .with_stage(PipelineStage::Typeset)
        })?;
        let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

        let out = engine
            .typeset_page(
                image,
                Some(source_file_sha256.to_owned()),
                &det_ts,
                &tr_ts,
                &cln_ts,
                Some(cleaning_gen_dir),
                None,
                Some(gen_dir),
            )
            .map_err(|e| {
                PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Recoverable,
                    true,
                    format!("typesetting execution failed: {e}"),
                    "Inspect Turkish font and bubble layout settings.",
                )
                .with_stage(PipelineStage::Typeset)
            })?;

        let meta = StageExecutionMeta {
            model_identity: None,
            model_revision: None,
            runtime_identity: Some("pure_rust_cosmic_text_tiny_skia".to_owned()),
            effective_provider: Some("cpu_pure_rust".to_owned()),
            fallback_reason: None,
            font_identity: config.typesetting.default_style.font_family.clone(),
            model_load_ms: load_ms,
            review_required_regions: out.result.statistics.review_required_layers,
            warnings: Vec::new(),
        };
        Ok((out.result, meta))
    }
}

/// Evaluates current memory pressure using the executor's budget and live telemetry.
#[must_use]
pub fn sample_memory_pressure(
    budget: &ResourceBudget,
    telemetry: &TelemetryCollector,
    worker_pid: Option<u32>,
) -> (MemoryPressureLevel, ruhmanga_resources::TelemetrySample) {
    let s = telemetry.sample(true, false, worker_pid, None);
    let p = budget.evaluate_memory_pressure(&s);
    (p, s)
}
