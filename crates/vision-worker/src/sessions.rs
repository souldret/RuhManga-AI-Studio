//! Persistent warm ONNX model session cache inside `ruhmanga-vision-worker`.
//!
//! Reuses verified `RtdetrDetector`, `TextMaskSegmenter`, `OcrEngine`, and `CleanerEngine`
//! instances across consecutive pages/requests to eliminate redundant cold model reloads,
//! while supporting explicit `UnloadModel` eviction requested by the parent `ResourceScheduler`.

use std::collections::HashMap;
use std::time::Instant;

use ruhmanga_cleaner::{CleanerConfig, CleanerEngine};
use ruhmanga_detection::{DetectionConfig, RtdetrDetector};
use ruhmanga_inference::{ComputeDevice, RuntimeConfig};
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{OcrConfig, OcrEngine};
use ruhmanga_resources::current_unix_ms;
use ruhmanga_segmentation::{SegmentationConfig, TextMaskSegmenter};
use ruhmanga_worker_protocol::WorkerModelStatusPayload;

struct CachedEntry<T> {
    model_id: String,
    stage: &'static str,
    effective_provider: String,
    use_count: u64,
    last_used_unix_ms: u64,
    value: T,
}

/// Manages reusable model sessions inside the isolated vision worker process.
pub struct WorkerSessionStore {
    detectors: HashMap<String, CachedEntry<RtdetrDetector>>,
    segmenters: HashMap<String, CachedEntry<TextMaskSegmenter>>,
    ocr_engines: HashMap<String, CachedEntry<OcrEngine>>,
    cleaner_engines: HashMap<String, CachedEntry<CleanerEngine>>,
}

impl WorkerSessionStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            detectors: HashMap::new(),
            segmenters: HashMap::new(),
            ocr_engines: HashMap::new(),
            cleaner_engines: HashMap::new(),
        }
    }

    /// Returns total resident cached engine/session count.
    #[must_use]
    pub fn loaded_count(&self) -> usize {
        self.detectors.len()
            + self.segmenters.len()
            + self.ocr_engines.len()
            + self.cleaner_engines.len()
    }

    /// Snapshots all currently loaded sessions for `GetStatus`.
    #[must_use]
    pub fn status_list(&self) -> Vec<WorkerModelStatusPayload> {
        let mut out = Vec::new();
        for (k, v) in &self.detectors {
            out.push(WorkerModelStatusPayload {
                cache_key: k.clone(),
                model_id: v.model_id.clone(),
                stage: v.stage.to_owned(),
                effective_provider: v.effective_provider.clone(),
                use_count: v.use_count,
                last_used_unix_ms: v.last_used_unix_ms,
            });
        }
        for (k, v) in &self.segmenters {
            out.push(WorkerModelStatusPayload {
                cache_key: k.clone(),
                model_id: v.model_id.clone(),
                stage: v.stage.to_owned(),
                effective_provider: v.effective_provider.clone(),
                use_count: v.use_count,
                last_used_unix_ms: v.last_used_unix_ms,
            });
        }
        for (k, v) in &self.ocr_engines {
            out.push(WorkerModelStatusPayload {
                cache_key: k.clone(),
                model_id: v.model_id.clone(),
                stage: v.stage.to_owned(),
                effective_provider: v.effective_provider.clone(),
                use_count: v.use_count,
                last_used_unix_ms: v.last_used_unix_ms,
            });
        }
        for (k, v) in &self.cleaner_engines {
            out.push(WorkerModelStatusPayload {
                cache_key: k.clone(),
                model_id: v.model_id.clone(),
                stage: v.stage.to_owned(),
                effective_provider: v.effective_provider.clone(),
                use_count: v.use_count,
                last_used_unix_ms: v.last_used_unix_ms,
            });
        }
        out
    }

    /// Unloads a matching model ID (or `"*"` to evict all resident sessions).
    pub fn unload(&mut self, model_id: &str) -> bool {
        if model_id == "*" || model_id.eq_ignore_ascii_case("all") {
            let had = self.loaded_count() > 0;
            self.detectors.clear();
            self.segmenters.clear();
            self.ocr_engines.clear();
            self.cleaner_engines.clear();
            return had;
        }
        let before = self.loaded_count();
        self.detectors.retain(|_, v| v.model_id != model_id);
        self.segmenters.retain(|_, v| v.model_id != model_id);
        self.ocr_engines
            .retain(|_, v| v.model_id != model_id && v.stage != model_id);
        self.cleaner_engines
            .retain(|_, v| v.model_id != model_id && v.stage != model_id);
        self.loaded_count() < before
    }

    /// Gets or loads a reusable `RtdetrDetector` session.
    #[allow(clippy::too_many_arguments)]
    pub fn get_or_load_detector(
        &mut self,
        model_id: &str,
        device: ComputeDevice,
        cuda_device_id: i32,
        det_cfg: &DetectionConfig,
        registry: &ModelRegistry,
        storage: &ModelStorage,
        runtime_cfg: &RuntimeConfig,
    ) -> Result<(&mut RtdetrDetector, bool, f64), String> {
        let key = format!("detect:{model_id}:{device}:{cuda_device_id}");
        let now = current_unix_ms();
        if !self.detectors.contains_key(&key) {
            let manifest = registry
                .get(model_id)
                .map_err(|e| format!("detection manifest `{model_id}` error: {e}"))?
                .clone();
            let mut cfg = det_cfg.clone();
            cfg.device = device;
            cfg.cuda_device_id = cuda_device_id;

            let t0 = Instant::now();
            let det = RtdetrDetector::load(&manifest, storage, runtime_cfg, cfg)
                .map_err(|e| format!("RT-DETR load failed: {e}"))?;
            let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let ep = det.effective_provider().to_string();

            self.detectors.insert(
                key.clone(),
                CachedEntry {
                    model_id: model_id.to_owned(),
                    stage: "detect",
                    effective_provider: ep,
                    use_count: 1,
                    last_used_unix_ms: now,
                    value: det,
                },
            );
            let entry = self
                .detectors
                .get_mut(&key)
                .ok_or_else(|| "internal cache insert failure".to_owned())?;
            return Ok((&mut entry.value, false, load_ms));
        }
        let entry = self
            .detectors
            .get_mut(&key)
            .ok_or_else(|| "internal cache lookup failure".to_owned())?;
        entry.use_count += 1;
        entry.last_used_unix_ms = now;
        Ok((&mut entry.value, true, 0.0))
    }

    /// Gets or loads a reusable `TextMaskSegmenter` session.
    #[allow(clippy::too_many_arguments)]
    pub fn get_or_load_segmenter(
        &mut self,
        model_id: &str,
        device: ComputeDevice,
        cuda_device_id: i32,
        seg_cfg: &SegmentationConfig,
        registry: &ModelRegistry,
        storage: &ModelStorage,
        runtime_cfg: &RuntimeConfig,
    ) -> Result<(&mut TextMaskSegmenter, bool, f64), String> {
        let key = format!("segment:{model_id}:{device}:{cuda_device_id}");
        let now = current_unix_ms();
        if !self.segmenters.contains_key(&key) {
            let manifest = registry
                .get(model_id)
                .map_err(|e| format!("segmentation manifest `{model_id}` error: {e}"))?
                .clone();
            let mut cfg = seg_cfg.clone();
            cfg.device = device;
            cfg.cuda_device_id = cuda_device_id;

            let t0 = Instant::now();
            let seg = TextMaskSegmenter::load(&manifest, storage, runtime_cfg, cfg)
                .map_err(|e| format!("Comic Text Mask load failed: {e}"))?;
            let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let ep = seg.effective_provider();

            self.segmenters.insert(
                key.clone(),
                CachedEntry {
                    model_id: model_id.to_owned(),
                    stage: "segment",
                    effective_provider: ep,
                    use_count: 1,
                    last_used_unix_ms: now,
                    value: seg,
                },
            );
            let entry = self
                .segmenters
                .get_mut(&key)
                .ok_or_else(|| "internal cache insert failure".to_owned())?;
            return Ok((&mut entry.value, false, load_ms));
        }
        let entry = self
            .segmenters
            .get_mut(&key)
            .ok_or_else(|| "internal cache lookup failure".to_owned())?;
        entry.use_count += 1;
        entry.last_used_unix_ms = now;
        Ok((&mut entry.value, true, 0.0))
    }

    /// Gets or creates a reusable `OcrEngine` (internally caching loaded language ONNX sessions!).
    pub fn get_or_load_ocr_engine(
        &mut self,
        ocr_cfg: &OcrConfig,
        registry: &ModelRegistry,
        storage: &ModelStorage,
        runtime_cfg: &RuntimeConfig,
    ) -> Result<(&mut OcrEngine, bool), String> {
        let cfg_key = serde_json::to_string(ocr_cfg).unwrap_or_default();
        let key = format!("ocr:{cfg_key}");
        let now = current_unix_ms();
        if !self.ocr_engines.contains_key(&key) {
            let eng = OcrEngine::new(
                registry.clone(),
                storage.clone(),
                runtime_cfg.clone(),
                ocr_cfg.clone(),
            )
            .map_err(|e| format!("OCR engine init failed: {e}"))?;
            self.ocr_engines.insert(
                key.clone(),
                CachedEntry {
                    model_id: format!("ocr-{:?}", ocr_cfg.language).to_ascii_lowercase(),
                    stage: "recognize",
                    effective_provider: format!("{}", ocr_cfg.device),
                    use_count: 1,
                    last_used_unix_ms: now,
                    value: eng,
                },
            );
            let entry = self
                .ocr_engines
                .get_mut(&key)
                .ok_or_else(|| "internal ocr cache insert failure".to_owned())?;
            return Ok((&mut entry.value, false));
        }
        let entry = self
            .ocr_engines
            .get_mut(&key)
            .ok_or_else(|| "internal ocr cache lookup failure".to_owned())?;
        entry.use_count += 1;
        entry.last_used_unix_ms = now;
        Ok((&mut entry.value, true))
    }

    /// Gets or creates a reusable `CleanerEngine` (internally lazy-loading & caching LaMa ONNX!).
    pub fn get_or_load_cleaner_engine(
        &mut self,
        cleaner_cfg: &CleanerConfig,
        registry: &ModelRegistry,
        storage: &ModelStorage,
        runtime_cfg: &RuntimeConfig,
    ) -> Result<(&mut CleanerEngine, bool), String> {
        let cfg_key = serde_json::to_string(cleaner_cfg).unwrap_or_default();
        let key = format!("clean:{cfg_key}");
        let now = current_unix_ms();
        if !self.cleaner_engines.contains_key(&key) {
            let eng = CleanerEngine::new(
                cleaner_cfg.clone(),
                registry.clone(),
                storage.clone(),
                runtime_cfg.library_path.clone(),
            )
            .map_err(|e| format!("cleaner init failed: {e}"))?;
            self.cleaner_engines.insert(
                key.clone(),
                CachedEntry {
                    model_id: "lama-manga-dynamic-fp32".to_owned(),
                    stage: "clean",
                    effective_provider: format!("{:?}", cleaner_cfg.inpainting.device),
                    use_count: 1,
                    last_used_unix_ms: now,
                    value: eng,
                },
            );
            let entry = self
                .cleaner_engines
                .get_mut(&key)
                .ok_or_else(|| "internal cleaner cache insert failure".to_owned())?;
            return Ok((&mut entry.value, false));
        }
        let entry = self
            .cleaner_engines
            .get_mut(&key)
            .ok_or_else(|| "internal cleaner cache lookup failure".to_owned())?;
        entry.use_count += 1;
        entry.last_used_unix_ms = now;
        Ok((&mut entry.value, true))
    }
}
