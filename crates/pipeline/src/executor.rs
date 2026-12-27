//! Real stage executor calling the actual Rust library APIs of Tasks 004–009 with strict
//! sequential model lifecycle coordination (load -> execute -> release/drop) (Phases J, T).
//!
//! No CLI shelling, no re-implemented algorithms, and no keeping all AI models permanently in VRAM!

use std::path::Path;
use std::time::Instant;

use ruhmanga_cleaner::{CleanerEngine, CleanerResult, OcrCleanerInput, TranslationCleanerInput};
use ruhmanga_detection::{
    DetectionResult, OverlayConfig, RtdetrDetector, render_detection_overlay,
};
use ruhmanga_image::{ImageBuffer, OutputFormat, PngCompression, SaveOptions, save_image_file};
use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{OcrEngine, OcrResult};
use ruhmanga_segmentation::{SegmentationResult, TextMaskSegmenter};
use ruhmanga_translation::{
    Glossary, OcrInputDocument, SeriesContextFile, TranslationEngine, TranslationResult,
};
use ruhmanga_typesetting::{
    CleanerTsInput, DetectionTsInput, TranslationTsInput, TypesettingEngine, TypesettingResult,
};

use crate::cancellation::CancellationToken;
use crate::checkpoint::write_bytes_atomically;
use crate::config::PipelineConfig;
use crate::error::{ErrorSeverity, PipelineError, PipelineErrorCode, PipelineResultError};
use crate::stage::PipelineStage;

/// Metadata returned by a stage execution for checkpoints, events, and statistics.
#[derive(Debug, Clone)]
pub struct StageExecutionMeta {
    pub model_identity: Option<String>,
    pub model_revision: Option<String>,
    pub runtime_identity: Option<String>,
    pub effective_provider: Option<String>,
    pub fallback_reason: Option<String>,
    pub font_identity: Option<String>,
    pub model_load_ms: f64,
    pub review_required_regions: usize,
    pub warnings: Vec<String>,
}

/// Abstract stage execution boundary allowing `RealStageExecutor` in production and
/// deterministic failure-injection executors strictly inside automated tests.
pub trait StageExecutor: Send + Sync {
    fn run_detect(
        &self,
        image: &ImageBuffer,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(DetectionResult, StageExecutionMeta)>;

    fn run_segment(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(SegmentationResult, StageExecutionMeta)>;

    fn run_ocr(
        &self,
        image: &ImageBuffer,
        detections: &DetectionResult,
        segmentation: Option<(&SegmentationResult, &Path)>,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(OcrResult, StageExecutionMeta)>;

    fn run_translate(
        &self,
        ocr: &OcrResult,
        config: &PipelineConfig,
        gen_dir: &Path,
        cancel: &CancellationToken,
    ) -> PipelineResultError<(TranslationResult, StageExecutionMeta)>;

    #[allow(clippy::too_many_arguments)]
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
    ) -> PipelineResultError<(CleanerResult, StageExecutionMeta)>;

    #[allow(clippy::too_many_arguments)]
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
    ) -> PipelineResultError<(TypesettingResult, StageExecutionMeta)>;
}

/// Production stage executor invoking real Rust engines sequentially and dropping each heavy
/// AI session/process as soon as its stage finishes to bound RAM & VRAM cleanly!
#[derive(Debug, Clone)]
pub struct RealStageExecutor {
    pub registry: ModelRegistry,
    pub storage: ModelStorage,
    pub runtime_config: RuntimeConfig,
}

impl RealStageExecutor {
    #[must_use]
    pub fn new(
        registry: ModelRegistry,
        storage: ModelStorage,
        runtime_config: RuntimeConfig,
    ) -> Self {
        Self {
            registry,
            storage,
            runtime_config,
        }
    }
}

impl StageExecutor for RealStageExecutor {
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
        let manifest = self
            .registry
            .get(&config.detection_model_id)
            .map_err(|e| {
                PipelineError::missing_model(&config.detection_model_id, e.to_string())
                    .with_stage(PipelineStage::Detect)
            })?
            .clone();

        let limits = config.image_limits();
        let mut detector = RtdetrDetector::load(
            &manifest,
            &self.storage,
            &self.runtime_config,
            config.detection.clone(),
        )
        .map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("detection model load failed: {e}"),
                "Verify ONNX Runtime and detection model checksum via `ruhmanga models verify`.",
            )
            .with_stage(PipelineStage::Detect)
            .with_root_cause(e.to_string())
        })?;

        let load_ms = detector.session_load_duration().as_secs_f64() * 1000.0;
        let result = detector.detect(image, &limits).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Recoverable,
                true,
                format!("RT-DETR detection inference failed: {e}"),
                "Retry detection stage or run on CPU device.",
            )
            .with_stage(PipelineStage::Detect)
            .with_root_cause(e.to_string())
        })?;

        let meta = StageExecutionMeta {
            model_identity: Some(manifest.model_id.clone()),
            model_revision: Some(manifest.revision.clone()),
            runtime_identity: Some("onnxruntime".to_owned()),
            effective_provider: Some(detector.effective_provider().to_string()),
            fallback_reason: detector.fallback_reason().map(ToOwned::to_owned),
            font_identity: None,
            model_load_ms: load_ms,
            review_required_regions: result.regions.iter().filter(|r| r.review_required).count(),
            warnings: Vec::new(),
        };
        // Explicit sequential lifecycle release before persisting outputs!
        drop(detector);

        let json = serde_json::to_vec_pretty(&result)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&gen_dir.join("result.json"), &json)?;

        if config.debug_enabled {
            let ov_cfg = OverlayConfig::default();
            if let Ok(ov) = render_detection_overlay(image, &result, &ov_cfg) {
                let save_opts = SaveOptions::new(OutputFormat::Png {
                    compression: PngCompression::Fast,
                })
                .with_overwrite(true);
                let _ =
                    save_image_file(&ov, &gen_dir.join("overlay.png"), None, &save_opts, &limits);
            }
        }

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
        let manifest = self
            .registry
            .get(&config.segmentation_model_id)
            .map_err(|e| {
                PipelineError::missing_model(&config.segmentation_model_id, e.to_string())
                    .with_stage(PipelineStage::Segment)
            })?
            .clone();

        let limits = config.image_limits();
        let mut segmenter = TextMaskSegmenter::load(
            &manifest,
            &self.storage,
            &self.runtime_config,
            config.segmentation.clone(),
        )
        .map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("segmentation model load failed: {e}"),
                "Verify Comic Text Mask model via `ruhmanga models verify`.",
            )
            .with_stage(PipelineStage::Segment)
            .with_root_cause(e.to_string())
        })?;

        let load_ms = segmenter.session_load_duration().as_secs_f64() * 1000.0;
        let result = segmenter
            .segment(image, detections, Some(gen_dir), &limits)
            .map_err(|e| {
                PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Recoverable,
                    true,
                    format!("segmentation execution failed: {e}"),
                    "Retry segmentation stage.",
                )
                .with_stage(PipelineStage::Segment)
                .with_root_cause(e.to_string())
            })?;

        let meta = StageExecutionMeta {
            model_identity: Some(manifest.model_id.clone()),
            model_revision: Some(manifest.revision.clone()),
            runtime_identity: Some("onnxruntime".to_owned()),
            effective_provider: Some(segmenter.effective_provider()),
            fallback_reason: segmenter.fallback_reason().map(ToOwned::to_owned),
            font_identity: None,
            model_load_ms: load_ms,
            review_required_regions: result.statistics.review_required_regions,
            warnings: Vec::new(),
        };
        drop(segmenter);

        // Ensure canonical `result.json` exists cleanly inside `gen_dir`.
        if !gen_dir.join("result.json").is_file() {
            let json = serde_json::to_vec_pretty(&result)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
            write_bytes_atomically(&gen_dir.join("result.json"), &json)?;
        }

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
        let limits = config.image_limits();
        let mut engine = OcrEngine::new(
            self.registry.clone(),
            self.storage.clone(),
            self.runtime_config.clone(),
            config.ocr.clone(),
        )
        .map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InferenceFailed,
                ErrorSeverity::Fatal,
                false,
                format!("OCR engine initialization failed: {e}"),
                "Verify OCR model manifests and config.",
            )
            .with_stage(PipelineStage::Recognize)
            .with_root_cause(e.to_string())
        })?;

        let seg_arg = segmentation.map(|(sr, dir)| (sr, Some(dir)));
        let result = engine
            .recognize_page(image, detections, seg_arg, &limits)
            .map_err(|e| {
                PipelineError::new(
                    PipelineErrorCode::InferenceFailed,
                    ErrorSeverity::Recoverable,
                    true,
                    format!("OCR recognition failed: {e}"),
                    "Verify required language OCR models and retry OCR stage.",
                )
                .with_stage(PipelineStage::Recognize)
                .with_root_cause(e.to_string())
            })?;

        let primary_model = result.models_used.first();
        let meta = StageExecutionMeta {
            model_identity: primary_model.map(|m| m.model_id.clone()),
            model_revision: primary_model.map(|m| m.revision.clone()),
            runtime_identity: Some("onnxruntime".to_owned()),
            effective_provider: primary_model.map(|m| m.effective_provider.clone()),
            fallback_reason: primary_model.and_then(|m| m.fallback_reason.clone()),
            font_identity: None,
            model_load_ms: result.timing_ms.model_load_ms,
            review_required_regions: result.statistics.review_required_regions,
            warnings: Vec::new(),
        };
        drop(engine);

        let json = serde_json::to_vec_pretty(&result)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&gen_dir.join("result.json"), &json)?;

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

        // Convert typed `OcrResult` -> `OcrInputDocument` via canonical schema v1 JSON view.
        let ocr_json = serde_json::to_string(ocr)
            .map_err(|e| PipelineError::invalid_config(format!("serialize OCR result: {e}")))?;
        let ocr_doc: OcrInputDocument = serde_json::from_str(&ocr_json).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InvalidArtifact,
                ErrorSeverity::Fatal,
                false,
                format!("OCR->Translation schema conversion failed: {e}"),
                "Ensure OCR schema_version = 1 matches Translation expectations.",
            )
            .with_stage(PipelineStage::Translate)
        })?;

        let glossary: Option<Glossary> = if let Some(ref gp) = config.glossary_path {
            let raw = std::fs::read_to_string(gp).map_err(|e| PipelineError::from_io(gp, &e))?;
            let (g, _diag) = Glossary::from_json_str(&raw).map_err(|e| {
                PipelineError::invalid_config(format!("invalid glossary `{}`: {e}", gp.display()))
                    .with_stage(PipelineStage::Translate)
            })?;
            Some(g)
        } else {
            None
        };

        let series_ctx: Option<SeriesContextFile> = if let Some(ref sp) = config.series_context_path
        {
            let raw = std::fs::read_to_string(sp).map_err(|e| PipelineError::from_io(sp, &e))?;
            Some(serde_json::from_str(&raw).map_err(|e| {
                PipelineError::invalid_config(format!(
                    "invalid series context `{}`: {e}",
                    sp.display()
                ))
                .with_stage(PipelineStage::Translate)
            })?)
        } else {
            None
        };

        let t_start = Instant::now();
        let mut engine = TranslationEngine::start_local(
            self.registry.clone(),
            self.storage.clone(),
            config.translation.clone(),
        )
        .map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::TranslationFailed,
                ErrorSeverity::Fatal,
                false,
                format!("failed to start local llama-server translation engine: {e}"),
                "Verify llama-server runtime and GGUF model via `ruhmanga translation runtime info`.",
            )
            .with_stage(PipelineStage::Translate)
            .with_root_cause(e.to_string())
        })?;

        let load_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        let tr_cancel = engine.cancellation_handle();
        cancel.sync_to_downstream(&tr_cancel);

        let result = engine
            .translate_ocr_document(&ocr_doc, glossary.as_ref(), series_ctx.as_ref())
            .map_err(|e| {
                if cancel.is_cancel_requested() {
                    PipelineError::cancelled(Some(PipelineStage::Translate))
                } else {
                    PipelineError::new(
                        PipelineErrorCode::TranslationFailed,
                        ErrorSeverity::Recoverable,
                        true,
                        format!("translation stage failed: {e}"),
                        "Retry translation stage or switch to fast 1.8B model if VRAM is tight.",
                    )
                    .with_stage(PipelineStage::Translate)
                    .with_root_cause(e.to_string())
                }
            })?;

        let meta = StageExecutionMeta {
            model_identity: Some(result.model.id.clone()),
            model_revision: Some(result.model.revision.clone()),
            runtime_identity: Some(format!("llama.cpp ({})", result.model.runtime_version)),
            effective_provider: Some(result.model.effective_device.clone()),
            fallback_reason: result.model.fallback_reason.clone(),
            font_identity: None,
            model_load_ms: load_ms,
            review_required_regions: result.statistics.review_required_regions,
            warnings: Vec::new(),
        };
        // Drop engine immediately -> guarantees `llama-server` shuts down cleanly & frees VRAM!
        drop(engine);

        let json = serde_json::to_vec_pretty(&result)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        write_bytes_atomically(&gen_dir.join("result.json"), &json)?;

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

        let ocr_json =
            serde_json::to_string(ocr).map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        let ocr_in: OcrCleanerInput = serde_json::from_str(&ocr_json).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InvalidArtifact,
                ErrorSeverity::Fatal,
                false,
                format!("OCR->Cleaner conversion failed: {e}"),
                "Verify OCR artifact schema.",
            )
            .with_stage(PipelineStage::Clean)
        })?;

        let tr_json = serde_json::to_string(translation)
            .map_err(|e| PipelineError::invalid_config(e.to_string()))?;
        let tr_in: TranslationCleanerInput = serde_json::from_str(&tr_json).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::InvalidArtifact,
                ErrorSeverity::Fatal,
                false,
                format!("Translation->Cleaner conversion failed: {e}"),
                "Verify Translation artifact schema.",
            )
            .with_stage(PipelineStage::Clean)
        })?;

        let mut cleaner_cfg = config.cleaner.clone();
        cleaner_cfg.overwrite_outputs = true;

        let mut engine = CleanerEngine::new(
            cleaner_cfg,
            self.registry.clone(),
            self.storage.clone(),
            self.runtime_config.library_path.clone(),
        )
        .map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::CleaningFailed,
                ErrorSeverity::Fatal,
                false,
                format!("cleaner init failed: {e}"),
                "Verify cleaner configuration.",
            )
            .with_stage(PipelineStage::Clean)
        })?;
        let cln_cancel = engine.cancel_handle();
        cancel.sync_to_downstream(&cln_cancel);

        let out = engine
            .clean_page(
                image,
                Some(source_file_sha256.to_owned()),
                detections,
                segmentation,
                Some(segmentation_gen_dir),
                &ocr_in,
                &tr_in,
                Some(gen_dir),
                None,
            )
            .map_err(|e| {
                if cancel.is_cancel_requested() {
                    PipelineError::cancelled(Some(PipelineStage::Clean))
                } else {
                    PipelineError::new(
                        PipelineErrorCode::CleaningFailed,
                        ErrorSeverity::Recoverable,
                        true,
                        format!("cleaning stage failed: {e}"),
                        "Verify segmentation masks & optional LaMa model, then retry clean stage.",
                    )
                    .with_stage(PipelineStage::Clean)
                    .with_root_cause(e.to_string())
                }
            })?;

        let model_id = out.result.model.as_ref().map(|m| m.model_id.clone());
        let model_rev = out.result.model.as_ref().map(|m| m.revision.clone());
        let eff_ep = out
            .result
            .model
            .as_ref()
            .map(|m| m.effective_provider.clone())
            .or_else(|| Some("classical_cpu_no_model".to_owned()));
        let fb = out
            .result
            .model
            .as_ref()
            .and_then(|m| m.fallback_reason.clone());
        let meta = StageExecutionMeta {
            model_identity: model_id,
            model_revision: model_rev,
            runtime_identity: Some(if out.result.model.is_some() {
                "onnxruntime".to_owned()
            } else {
                "pure_rust_classical".to_owned()
            }),
            effective_provider: eff_ep,
            fallback_reason: fb,
            font_identity: None,
            model_load_ms: out.result.timing_ms.model_load_ms,
            review_required_regions: out.result.statistics.cleaned_review_required_regions,
            warnings: Vec::new(),
        };
        drop(engine);

        Ok((out.result, meta))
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

        let det_ts: DetectionTsInput = serde_json::from_str(
            &serde_json::to_string(detections)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| {
            PipelineError::invalid_config(format!("Detection->Typeset schema error: {e}"))
                .with_stage(PipelineStage::Typeset)
        })?;
        let tr_ts: TranslationTsInput = serde_json::from_str(
            &serde_json::to_string(translation)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| {
            PipelineError::invalid_config(format!("Translation->Typeset schema error: {e}"))
                .with_stage(PipelineStage::Typeset)
        })?;
        let cln_ts: CleanerTsInput = serde_json::from_str(
            &serde_json::to_string(cleaning)
                .map_err(|e| PipelineError::invalid_config(e.to_string()))?,
        )
        .map_err(|e| {
            PipelineError::invalid_config(format!("Cleaner->Typeset schema error: {e}"))
                .with_stage(PipelineStage::Typeset)
        })?;

        let mut ts_cfg = config.typesetting.clone();
        ts_cfg.overwrite_outputs = true;

        let mut engine = TypesettingEngine::new(ts_cfg).map_err(|e| {
            PipelineError::new(
                PipelineErrorCode::TypesettingFailed,
                ErrorSeverity::Fatal,
                false,
                format!("typesetting engine init failed: {e}"),
                "Verify bundled SIL OFL-1.1 fonts via `ruhmanga fonts list`.",
            )
            .with_stage(PipelineStage::Typeset)
        })?;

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
                    PipelineErrorCode::TypesettingFailed,
                    ErrorSeverity::Recoverable,
                    true,
                    format!("typesetting stage failed: {e}"),
                    "Inspect font availability and cleaning patch paths, then retry typesetting.",
                )
                .with_stage(PipelineStage::Typeset)
                .with_root_cause(e.to_string())
            })?;

        let font_id = out.result.layers.iter().find_map(|l| {
            l.font
                .as_ref()
                .map(|f| format!("{}:{}", f.family, f.weight))
        });
        let meta = StageExecutionMeta {
            model_identity: None,
            model_revision: None,
            runtime_identity: Some("pure_rust_cosmic_text_tiny_skia".to_owned()),
            effective_provider: Some("cpu_pure_rust".to_owned()),
            fallback_reason: None,
            font_identity: font_id,
            model_load_ms: out.result.timing_ms.font_init_ms,
            review_required_regions: out.result.statistics.review_required_layers
                + out.result.statistics.rolled_back_regions,
            warnings: Vec::new(),
        };

        Ok((out.result, meta))
    }
}
