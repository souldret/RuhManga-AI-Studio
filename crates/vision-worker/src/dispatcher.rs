//! Request dispatcher inside `ruhmanga-vision-worker` executing real Detection, Segmentation,
//! OCR, and LaMa Inpainting stages into isolated staging directories.

use std::path::{Path, PathBuf};
use std::time::Instant;

use ruhmanga_cleaner::{CleanerConfig, OcrCleanerInput, TranslationCleanerInput};
use ruhmanga_detection::{
    DetectionConfig, DetectionResult, OverlayConfig, render_detection_overlay,
};
use ruhmanga_image::{
    ImageLimits, OutputFormat, PngCompression, SaveOptions, decode_image_file, save_image_file,
};
use ruhmanga_inference::{
    ComputeDevice, RuntimeConfig, SessionTuning, initialize_runtime, is_cuda_compiled,
};
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::OcrConfig;
use ruhmanga_resources::{classify_native_error, query_current_process_memory};
use ruhmanga_segmentation::{SegmentationConfig, SegmentationResult};
use ruhmanga_worker_protocol::{
    DEFAULT_MAX_MESSAGE_BYTES, InpaintStagePayload, PROTOCOL_VERSION, StageWorkPayload,
    WorkerCapabilitiesPayload, WorkerErrorPayload, WorkerHandshakeResponse, WorkerOperation,
    WorkerRequestEnvelope, WorkerResponseEnvelope, WorkerResponsePayload, WorkerStageResultPayload,
};

use crate::sessions::WorkerSessionStore;

/// Stateful worker runtime handling validated IPC requests sequentially.
pub struct WorkerDispatcher {
    started_at: Instant,
    requests_completed: u64,
    worker_generation: u64,
    registry: Option<ModelRegistry>,
    storage: Option<ModelStorage>,
    runtime_cfg: RuntimeConfig,
    onnxruntime_version: Option<String>,
    cudnn9_detected: bool,
    sessions: WorkerSessionStore,
    should_shutdown: bool,
}

impl WorkerDispatcher {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            requests_completed: 0,
            worker_generation: 0,
            registry: None,
            storage: None,
            runtime_cfg: RuntimeConfig::discover(),
            onnxruntime_version: None,
            cudnn9_detected: false,
            sessions: WorkerSessionStore::new(),
            should_shutdown: false,
        }
    }

    #[must_use]
    pub const fn should_shutdown(&self) -> bool {
        self.should_shutdown
    }

    /// Dispatches one validated request envelope and returns a correlated response envelope.
    pub fn handle_request(&mut self, req: WorkerRequestEnvelope) -> WorkerResponseEnvelope {
        let t0 = Instant::now();
        let pid = std::process::id();

        if req.protocol_version != PROTOCOL_VERSION {
            return WorkerResponseEnvelope {
                protocol_version: PROTOCOL_VERSION,
                request_id: req.request_id,
                worker_generation: req.worker_generation,
                worker_pid: pid,
                job_id: req.job_id,
                ok: false,
                payload: None,
                error: Some(WorkerErrorPayload {
                    code: "protocol_version_mismatch".to_owned(),
                    message: format!(
                        "worker supports protocol v{PROTOCOL_VERSION}, received v{}",
                        req.protocol_version
                    ),
                    retryable: false,
                    is_oom: false,
                    detail: None,
                }),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            };
        }

        if self.worker_generation != 0 && req.worker_generation != self.worker_generation {
            return WorkerResponseEnvelope {
                protocol_version: PROTOCOL_VERSION,
                request_id: req.request_id,
                worker_generation: self.worker_generation,
                worker_pid: pid,
                job_id: req.job_id,
                ok: false,
                payload: None,
                error: Some(WorkerErrorPayload {
                    code: "stale_worker_generation".to_owned(),
                    message: format!(
                        "worker generation mismatch: active={}, requested={}",
                        self.worker_generation, req.worker_generation
                    ),
                    retryable: false,
                    is_oom: false,
                    detail: None,
                }),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            };
        }

        let outcome = self.dispatch_inner(&req);
        self.requests_completed += 1;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        match outcome {
            Ok(payload) => WorkerResponseEnvelope {
                protocol_version: PROTOCOL_VERSION,
                request_id: req.request_id,
                worker_generation: self.worker_generation.max(req.worker_generation),
                worker_pid: pid,
                job_id: req.job_id,
                ok: true,
                payload: Some(payload),
                error: None,
                elapsed_ms,
            },
            Err(err) => WorkerResponseEnvelope {
                protocol_version: PROTOCOL_VERSION,
                request_id: req.request_id,
                worker_generation: self.worker_generation.max(req.worker_generation),
                worker_pid: pid,
                job_id: req.job_id,
                ok: false,
                payload: None,
                error: Some(err),
                elapsed_ms,
            },
        }
    }

    fn dispatch_inner(
        &mut self,
        req: &WorkerRequestEnvelope,
    ) -> Result<WorkerResponsePayload, WorkerErrorPayload> {
        match &req.operation {
            WorkerOperation::Handshake {
                parent_pid: _,
                runtime_library_path,
                models_root,
                intra_threads,
                inter_threads,
                cuda_memory_limit_bytes,
            } => {
                self.worker_generation = req.worker_generation.max(1);
                let tuning = SessionTuning {
                    intra_threads: *intra_threads,
                    inter_threads: inter_threads.or(Some(1)),
                    cuda_memory_limit_bytes: *cuda_memory_limit_bytes,
                    ..SessionTuning::default()
                };
                self.runtime_cfg = match runtime_library_path {
                    Some(p) => RuntimeConfig::with_library_path(PathBuf::from(p))
                        .with_default_tuning(tuning),
                    None => RuntimeConfig::discover().with_default_tuning(tuning),
                };

                let reg = ModelRegistry::load_builtin().map_err(|e| {
                    make_err(
                        "registry_error",
                        format!("failed to load builtin model registry: {e}"),
                        false,
                    )
                })?;
                let st = ModelStorage::with_root(PathBuf::from(models_root)).map_err(|e| {
                    make_err(
                        "storage_error",
                        format!("failed to open models root `{models_root}`: {e}"),
                        false,
                    )
                })?;
                self.registry = Some(reg);
                self.storage = Some(st);

                // Register the ONNX Runtime library directory (containing co-located cuDNN 9 DLLs)
                // into this isolated worker's process-local DLL search path before loading ORT.
                if let Ok(lib_path) =
                    ruhmanga_inference::resolve_runtime_library_path(&self.runtime_cfg)
                    && let Some(lib_dir) = lib_path.parent()
                {
                    let _ = ruhmanga_resources::register_process_dll_directory(lib_dir);
                }

                // Initialize ONNX Runtime once inside this isolated worker process.
                if let Ok(rt) = initialize_runtime(&self.runtime_cfg) {
                    self.onnxruntime_version = rt.version().map(ToOwned::to_owned);
                    self.cudnn9_detected = rt.cudnn9_detected();
                }

                Ok(WorkerResponsePayload::Handshake(WorkerHandshakeResponse {
                    worker_pid: std::process::id(),
                    worker_version: env!("CARGO_PKG_VERSION").to_owned(),
                    protocol_version: PROTOCOL_VERSION,
                    onnxruntime_version: self.onnxruntime_version.clone(),
                    cpu_provider_ready: self.onnxruntime_version.is_some(),
                    cuda_provider_compiled: is_cuda_compiled(),
                    cudnn9_detected: self.cudnn9_detected,
                }))
            }
            WorkerOperation::Ping => Ok(WorkerResponsePayload::Pong {
                uptime_ms: u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
                loaded_model_count: self.sessions.loaded_count(),
            }),
            WorkerOperation::GetCapabilities => Ok(WorkerResponsePayload::Capabilities(
                WorkerCapabilitiesPayload {
                    supported_operations: vec![
                        "handshake",
                        "ping",
                        "get_capabilities",
                        "load_model",
                        "unload_model",
                        "detect",
                        "segment",
                        "recognize",
                        "inpaint",
                        "cancel",
                        "get_status",
                        "shutdown",
                    ]
                    .into_iter()
                    .map(ToOwned::to_owned)
                    .collect(),
                    onnxruntime_loaded: self.onnxruntime_version.is_some(),
                    onnxruntime_version: self.onnxruntime_version.clone(),
                    cpu_provider_ready: self.onnxruntime_version.is_some(),
                    cuda_provider_compiled: is_cuda_compiled(),
                    cudnn9_detected: self.cudnn9_detected,
                    max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
                },
            )),
            WorkerOperation::LoadModel {
                stage,
                model_id,
                device,
                cuda_device_id,
            } => self.handle_load_model(stage, model_id, device, *cuda_device_id),
            WorkerOperation::UnloadModel { model_id } => {
                let was_loaded = self.sessions.unload(model_id);
                Ok(WorkerResponsePayload::ModelUnloaded {
                    model_id: model_id.clone(),
                    was_loaded,
                })
            }
            WorkerOperation::Detect(payload) => self.handle_detect(payload),
            WorkerOperation::Segment(payload) => self.handle_segment(payload),
            WorkerOperation::Recognize(payload) => self.handle_recognize(payload),
            WorkerOperation::Inpaint(payload) => self.handle_inpaint(payload),
            WorkerOperation::Cancel { target_request_id } => Ok(WorkerResponsePayload::Cancelled {
                target_request_id: target_request_id.clone(),
                acknowledged: true,
            }),
            WorkerOperation::GetStatus => {
                let mem = query_current_process_memory();
                Ok(WorkerResponsePayload::Status(
                    ruhmanga_worker_protocol::WorkerStatusSnapshotPayload {
                        worker_pid: std::process::id(),
                        uptime_ms: u64::try_from(self.started_at.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                        requests_completed: self.requests_completed,
                        loaded_models: self.sessions.status_list(),
                        working_set_bytes: mem.map(|m| m.working_set_bytes),
                        private_bytes: mem.map(|m| m.private_commit_bytes),
                    },
                ))
            }
            WorkerOperation::Shutdown => {
                self.sessions.unload("*");
                self.should_shutdown = true;
                Ok(WorkerResponsePayload::ShutdownAck)
            }
        }
    }

    fn require_initialized(&self) -> Result<(&ModelRegistry, &ModelStorage), WorkerErrorPayload> {
        let reg = self
            .registry
            .as_ref()
            .ok_or_else(|| make_err("not_initialized", "worker handshake not completed", false))?;
        let st = self
            .storage
            .as_ref()
            .ok_or_else(|| make_err("not_initialized", "worker handshake not completed", false))?;
        Ok((reg, st))
    }

    fn handle_load_model(
        &mut self,
        stage: &str,
        model_id: &str,
        device_str: &str,
        cuda_device_id: i32,
    ) -> Result<WorkerResponsePayload, WorkerErrorPayload> {
        let device = parse_device(device_str)?;
        let (reg, st) = self.require_initialized()?;
        let reg = reg.clone();
        let st = st.clone();
        let rt_cfg = self.runtime_cfg.clone();

        match stage {
            "detect" => {
                let cfg = DetectionConfig::default();
                let (det, reused, load_ms) = self
                    .sessions
                    .get_or_load_detector(
                        model_id,
                        device,
                        cuda_device_id,
                        &cfg,
                        &reg,
                        &st,
                        &rt_cfg,
                    )
                    .map_err(|e| make_err("model_load_failed", e, true))?;
                Ok(WorkerResponsePayload::ModelLoaded {
                    model_id: model_id.to_owned(),
                    effective_provider: det.effective_provider().to_string(),
                    reused_session: reused,
                    load_ms,
                })
            }
            "segment" => {
                let cfg = SegmentationConfig::default();
                let (seg, reused, load_ms) = self
                    .sessions
                    .get_or_load_segmenter(
                        model_id,
                        device,
                        cuda_device_id,
                        &cfg,
                        &reg,
                        &st,
                        &rt_cfg,
                    )
                    .map_err(|e| make_err("model_load_failed", e, true))?;
                Ok(WorkerResponsePayload::ModelLoaded {
                    model_id: model_id.to_owned(),
                    effective_provider: seg.effective_provider().to_string(),
                    reused_session: reused,
                    load_ms,
                })
            }
            other => Err(make_err(
                "unsupported_preload_stage",
                format!("preload not supported for stage `{other}`"),
                false,
            )),
        }
    }

    fn handle_detect(
        &mut self,
        p: &StageWorkPayload,
    ) -> Result<WorkerResponsePayload, WorkerErrorPayload> {
        let (reg, st) = self.require_initialized()?;
        let reg = reg.clone();
        let st = st.clone();
        let rt_cfg = self.runtime_cfg.clone();

        let limits: ImageLimits = serde_json::from_str(&p.image_limits_json).map_err(|e| {
            make_err(
                "invalid_payload",
                format!("bad image limits json: {e}"),
                false,
            )
        })?;
        let det_cfg: DetectionConfig = serde_json::from_str(&p.stage_config_json).map_err(|e| {
            make_err(
                "invalid_payload",
                format!("bad detection config json: {e}"),
                false,
            )
        })?;
        let device = parse_device(&p.device)?;
        let decoded = decode_image_file(Path::new(&p.input_image_path), &limits)
            .map_err(|e| make_err("io_error", format!("decode input image failed: {e}"), false))?;

        let manifest = reg
            .get(&p.model_id)
            .map_err(|e| make_err("missing_model", e.to_string(), false))?
            .clone();

        let (detector, reused, load_ms) = self
            .sessions
            .get_or_load_detector(
                &p.model_id,
                device,
                p.cuda_device_id,
                &det_cfg,
                &reg,
                &st,
                &rt_cfg,
            )
            .map_err(|e| make_err("inference_failed", e, true))?;

        let t_inf = Instant::now();
        let result = detector.detect(&decoded.buffer, &limits).map_err(|e| {
            make_err(
                "inference_failed",
                format!("RT-DETR detect failed: {e}"),
                true,
            )
        })?;
        let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;
        let ep = detector.effective_provider().to_string();
        let fallback_reason = detector.fallback_reason().map(ToOwned::to_owned);

        let out_dir = PathBuf::from(&p.output_dir);
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| make_err("io_error", format!("mkdir staging failed: {e}"), false))?;
        let json_bytes = serde_json::to_vec_pretty(&result)
            .map_err(|e| make_err("serialization_failed", e.to_string(), false))?;
        std::fs::write(out_dir.join("result.json"), &json_bytes).map_err(|e| {
            make_err(
                "io_error",
                format!("write detection result failed: {e}"),
                false,
            )
        })?;

        if p.debug_enabled
            && let Ok(ov) =
                render_detection_overlay(&decoded.buffer, &result, &OverlayConfig::default())
        {
            let save_opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Fast,
            })
            .with_overwrite(true);
            let _ = save_image_file(&ov, &out_dir.join("overlay.png"), None, &save_opts, &limits);
        }

        let review_count = result.regions.iter().filter(|r| r.review_required).count();
        Ok(WorkerResponsePayload::StageResult(
            WorkerStageResultPayload {
                stage: "detect".to_owned(),
                result_json_relative_path: "result.json".to_owned(),
                model_identity: Some(manifest.model_id),
                model_revision: Some(manifest.revision),
                runtime_identity: "onnxruntime_isolated_worker".to_owned(),
                effective_provider: ep,
                fallback_reason,
                model_load_ms: load_ms,
                session_reused: reused,
                inference_ms: inf_ms,
                review_required_regions: review_count,
                warnings: Vec::new(),
            },
        ))
    }

    fn handle_segment(
        &mut self,
        p: &StageWorkPayload,
    ) -> Result<WorkerResponsePayload, WorkerErrorPayload> {
        let (reg, st) = self.require_initialized()?;
        let reg = reg.clone();
        let st = st.clone();
        let rt_cfg = self.runtime_cfg.clone();

        let limits: ImageLimits = serde_json::from_str(&p.image_limits_json).map_err(|e| {
            make_err(
                "invalid_payload",
                format!("bad image limits json: {e}"),
                false,
            )
        })?;
        let seg_cfg: SegmentationConfig =
            serde_json::from_str(&p.stage_config_json).map_err(|e| {
                make_err(
                    "invalid_payload",
                    format!("bad segmentation config json: {e}"),
                    false,
                )
            })?;
        let device = parse_device(&p.device)?;
        let det_path = p.detections_json_path.as_deref().ok_or_else(|| {
            make_err(
                "invalid_payload",
                "segment requires detections_json_path",
                false,
            )
        })?;
        let detections: DetectionResult =
            serde_json::from_str(&std::fs::read_to_string(det_path).map_err(|e| {
                make_err("io_error", format!("read detections failed: {e}"), false)
            })?)
            .map_err(|e| {
                make_err(
                    "invalid_payload",
                    format!("parse detections failed: {e}"),
                    false,
                )
            })?;
        let decoded = decode_image_file(Path::new(&p.input_image_path), &limits)
            .map_err(|e| make_err("io_error", format!("decode input image failed: {e}"), false))?;

        let manifest = reg
            .get(&p.model_id)
            .map_err(|e| make_err("missing_model", e.to_string(), false))?
            .clone();

        let (segmenter, reused, load_ms) = self
            .sessions
            .get_or_load_segmenter(
                &p.model_id,
                device,
                p.cuda_device_id,
                &seg_cfg,
                &reg,
                &st,
                &rt_cfg,
            )
            .map_err(|e| make_err("inference_failed", e, true))?;

        let out_dir = PathBuf::from(&p.output_dir);
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| make_err("io_error", format!("mkdir staging failed: {e}"), false))?;

        let t_inf = Instant::now();
        let output = segmenter
            .segment(&decoded.buffer, &detections, Some(&out_dir), &limits)
            .map_err(|e| {
                make_err(
                    "inference_failed",
                    format!("segmentation failed: {e}"),
                    true,
                )
            })?;
        let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;
        let ep = segmenter.effective_provider();
        let fallback_reason = segmenter.fallback_reason().map(ToOwned::to_owned);
        if !out_dir.join("result.json").is_file() {
            let json_bytes = serde_json::to_vec_pretty(&output)
                .map_err(|e| make_err("serialization_failed", e.to_string(), false))?;
            std::fs::write(out_dir.join("result.json"), &json_bytes).map_err(|e| {
                make_err("io_error", format!("write seg result failed: {e}"), false)
            })?;
        }

        Ok(WorkerResponsePayload::StageResult(
            WorkerStageResultPayload {
                stage: "segment".to_owned(),
                result_json_relative_path: "result.json".to_owned(),
                model_identity: Some(manifest.model_id),
                model_revision: Some(manifest.revision),
                runtime_identity: "onnxruntime_isolated_worker".to_owned(),
                effective_provider: ep,
                fallback_reason,
                model_load_ms: load_ms,
                session_reused: reused,
                inference_ms: inf_ms,
                review_required_regions: output.statistics.review_required_regions,
                warnings: Vec::new(),
            },
        ))
    }

    fn handle_recognize(
        &mut self,
        p: &StageWorkPayload,
    ) -> Result<WorkerResponsePayload, WorkerErrorPayload> {
        let (reg, st) = self.require_initialized()?;
        let reg = reg.clone();
        let st = st.clone();
        let rt_cfg = self.runtime_cfg.clone();

        let limits: ImageLimits = serde_json::from_str(&p.image_limits_json).map_err(|e| {
            make_err(
                "invalid_payload",
                format!("bad image limits json: {e}"),
                false,
            )
        })?;
        let ocr_cfg: OcrConfig = serde_json::from_str(&p.stage_config_json).map_err(|e| {
            make_err(
                "invalid_payload",
                format!("bad ocr config json: {e}"),
                false,
            )
        })?;
        let det_path = p.detections_json_path.as_deref().ok_or_else(|| {
            make_err(
                "invalid_payload",
                "recognize requires detections_json_path",
                false,
            )
        })?;
        let detections: DetectionResult =
            serde_json::from_str(&std::fs::read_to_string(det_path).map_err(|e| {
                make_err("io_error", format!("read detections failed: {e}"), false)
            })?)
            .map_err(|e| {
                make_err(
                    "invalid_payload",
                    format!("parse detections failed: {e}"),
                    false,
                )
            })?;
        let seg_opt: Option<(SegmentationResult, PathBuf)> = match (
            p.segmentation_json_path.as_deref(),
            p.segmentation_dir.as_deref(),
        ) {
            (Some(sp), Some(sd)) => {
                let s: SegmentationResult =
                    serde_json::from_str(&std::fs::read_to_string(sp).map_err(|e| {
                        make_err("io_error", format!("read segmentation failed: {e}"), false)
                    })?)
                    .map_err(|e| {
                        make_err(
                            "invalid_payload",
                            format!("parse segmentation failed: {e}"),
                            false,
                        )
                    })?;
                Some((s, PathBuf::from(sd)))
            }
            _ => None,
        };
        let decoded = decode_image_file(Path::new(&p.input_image_path), &limits)
            .map_err(|e| make_err("io_error", format!("decode input image failed: {e}"), false))?;

        let (ocr_engine, engine_reused) = self
            .sessions
            .get_or_load_ocr_engine(&ocr_cfg, &reg, &st, &rt_cfg)
            .map_err(|e| make_err("inference_failed", e, true))?;

        let out_dir = PathBuf::from(&p.output_dir);
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| make_err("io_error", format!("mkdir staging failed: {e}"), false))?;
        let seg_ref = seg_opt.as_ref().map(|(s, d)| (s, Some(d.as_path())));

        let t_inf = Instant::now();
        let ocr_res = ocr_engine
            .recognize_page(&decoded.buffer, &detections, seg_ref, &limits)
            .map_err(|e| make_err("inference_failed", format!("OCR failed: {e}"), true))?;
        let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;

        let json_bytes = serde_json::to_vec_pretty(&ocr_res)
            .map_err(|e| make_err("serialization_failed", e.to_string(), false))?;
        std::fs::write(out_dir.join("result.json"), &json_bytes)
            .map_err(|e| make_err("io_error", format!("write OCR result failed: {e}"), false))?;

        let first_model = ocr_res.models_used.first();
        let load_ms = ocr_res.timing_ms.model_load_ms;
        Ok(WorkerResponsePayload::StageResult(
            WorkerStageResultPayload {
                stage: "recognize".to_owned(),
                result_json_relative_path: "result.json".to_owned(),
                model_identity: first_model.map(|m| m.model_id.clone()),
                model_revision: first_model.map(|m| m.revision.clone()),
                runtime_identity: "onnxruntime_isolated_worker".to_owned(),
                effective_provider: first_model
                    .map(|m| m.effective_provider.clone())
                    .unwrap_or_else(|| "CPUExecutionProvider".to_owned()),
                fallback_reason: first_model.and_then(|m| m.fallback_reason.clone()),
                model_load_ms: load_ms,
                session_reused: engine_reused && load_ms < 1.0,
                inference_ms: inf_ms,
                review_required_regions: ocr_res.statistics.review_required_regions,
                warnings: Vec::new(),
            },
        ))
    }

    fn handle_inpaint(
        &mut self,
        p: &InpaintStagePayload,
    ) -> Result<WorkerResponsePayload, WorkerErrorPayload> {
        let (reg, st) = self.require_initialized()?;
        let reg = reg.clone();
        let st = st.clone();
        let rt_cfg = self.runtime_cfg.clone();

        let limits: ImageLimits = serde_json::from_str(&p.image_limits_json).map_err(|e| {
            make_err(
                "invalid_payload",
                format!("bad image limits json: {e}"),
                false,
            )
        })?;
        let mut cleaner_cfg: CleanerConfig =
            serde_json::from_str(&p.cleaner_config_json).map_err(|e| {
                make_err(
                    "invalid_payload",
                    format!("bad cleaner config json: {e}"),
                    false,
                )
            })?;
        cleaner_cfg.overwrite_outputs = true;

        let decoded = decode_image_file(Path::new(&p.input_image_path), &limits)
            .map_err(|e| make_err("io_error", format!("decode input image failed: {e}"), false))?;
        let detections: DetectionResult = serde_json::from_str(
            &std::fs::read_to_string(&p.detections_json_path)
                .map_err(|e| make_err("io_error", format!("read detections failed: {e}"), false))?,
        )
        .map_err(|e| {
            make_err(
                "invalid_payload",
                format!("parse detections failed: {e}"),
                false,
            )
        })?;
        let segmentation: SegmentationResult =
            serde_json::from_str(&std::fs::read_to_string(&p.segmentation_json_path).map_err(
                |e| make_err("io_error", format!("read segmentation failed: {e}"), false),
            )?)
            .map_err(|e| {
                make_err(
                    "invalid_payload",
                    format!("parse segmentation failed: {e}"),
                    false,
                )
            })?;
        let ocr_in: OcrCleanerInput = serde_json::from_str(
            &std::fs::read_to_string(&p.ocr_json_path)
                .map_err(|e| make_err("io_error", format!("read ocr failed: {e}"), false))?,
        )
        .map_err(|e| make_err("invalid_payload", format!("parse ocr failed: {e}"), false))?;
        let tr_in: TranslationCleanerInput =
            serde_json::from_str(&std::fs::read_to_string(&p.translation_json_path).map_err(
                |e| make_err("io_error", format!("read translation failed: {e}"), false),
            )?)
            .map_err(|e| {
                make_err(
                    "invalid_payload",
                    format!("parse translation failed: {e}"),
                    false,
                )
            })?;

        let (cleaner, engine_reused) = self
            .sessions
            .get_or_load_cleaner_engine(&cleaner_cfg, &reg, &st, &rt_cfg)
            .map_err(|e| make_err("inference_failed", e, true))?;

        let out_dir = PathBuf::from(&p.output_dir);
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| make_err("io_error", format!("mkdir staging failed: {e}"), false))?;

        let t_inf = Instant::now();
        let out = cleaner
            .clean_page(
                &decoded.buffer,
                Some(p.source_file_sha256.clone()),
                &detections,
                &segmentation,
                Some(Path::new(&p.segmentation_dir)),
                &ocr_in,
                &tr_in,
                Some(&out_dir),
                None,
            )
            .map_err(|e| make_err("inference_failed", format!("cleaner failed: {e}"), true))?;
        let inf_ms = t_inf.elapsed().as_secs_f64() * 1000.0;

        let load_ms = out.result.timing_ms.model_load_ms;
        let model_info = out.result.model.as_ref();
        Ok(WorkerResponsePayload::StageResult(
            WorkerStageResultPayload {
                stage: "clean".to_owned(),
                result_json_relative_path: "result.json".to_owned(),
                model_identity: model_info.map(|m| m.model_id.clone()),
                model_revision: model_info.map(|m| m.revision.clone()),
                runtime_identity: if model_info.is_some() {
                    "onnxruntime_isolated_worker".to_owned()
                } else {
                    "pure_rust_classical_in_worker".to_owned()
                },
                effective_provider: model_info
                    .map(|m| m.effective_provider.clone())
                    .unwrap_or_else(|| "classical_cpu_no_model".to_owned()),
                fallback_reason: model_info.and_then(|m| m.fallback_reason.clone()),
                model_load_ms: load_ms,
                session_reused: engine_reused && model_info.is_some() && load_ms < 1.0,
                inference_ms: inf_ms,
                review_required_regions: out.result.statistics.cleaned_review_required_regions,
                warnings: Vec::new(),
            },
        ))
    }
}

fn parse_device(s: &str) -> Result<ComputeDevice, WorkerErrorPayload> {
    match s.to_ascii_lowercase().as_str() {
        "auto" => Ok(ComputeDevice::Auto),
        "cpu" => Ok(ComputeDevice::Cpu),
        "cuda" => Ok(ComputeDevice::Cuda),
        other => Err(make_err(
            "invalid_device",
            format!("unknown execution device `{other}`"),
            false,
        )),
    }
}

fn make_err(code: &str, message: impl Into<String>, retryable: bool) -> WorkerErrorPayload {
    let msg = message.into();
    let is_oom = matches!(
        classify_native_error(&msg),
        ruhmanga_resources::NativeFailureClass::OutOfMemory
    );
    WorkerErrorPayload {
        code: code.to_owned(),
        message: msg,
        retryable,
        is_oom,
        detail: None,
    }
}
