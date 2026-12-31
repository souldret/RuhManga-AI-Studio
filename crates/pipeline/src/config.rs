//! Centralized versioned `PipelineConfig` (`schema_version = 1`), processing presets
//! (`Fast`, `Balanced`, `Accurate`), precedence resolution, resource budgets, retry
//! policies, and canonical secret-free configuration fingerprinting (Phases E, F, U, V, W).

use std::path::PathBuf;

use ruhmanga_cleaner::{CleanerConfig, CleaningMode, FreeTextCleaningPolicy};
use ruhmanga_detection::{DetectionConfig, DetectionTileMode, ReadingOrderMode};
use ruhmanga_image::ImageLimits;
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{
    DEFAULT_DETECTOR_MODEL_ID, DEFAULT_INPAINTING_MODEL_ID, DEFAULT_SEGMENTATION_MODEL_ID,
    DEFAULT_TRANSLATION_MODEL_ID, FAST_TRANSLATION_MODEL_ID,
};
use ruhmanga_ocr::{OcrConfig, OcrLanguage, OcrPreset};
use ruhmanga_resources::HardwareProfile;
use ruhmanga_segmentation::{FreeTextPolicy, MaskPreset, SegmentationConfig};
use ruhmanga_translation::{
    TranslationConfig, TranslationDevice, TranslationLanguage, TranslationPreset,
    TranslationProfile,
};
use ruhmanga_typesetting::{LayoutMode, StylePreset, TextStyle, TypesettingConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{PipelineError, PipelineResultError};

pub const PIPELINE_CONFIG_SCHEMA_VERSION: u32 = 1;

/// High-level processing presets expanding into real engine settings (Phase F).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PipelinePreset {
    Fast,
    #[default]
    Balanced,
    Accurate,
}

impl PipelinePreset {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Accurate => "accurate",
        }
    }
}

/// Failure handling policy (Phase W).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    FailFast,
    #[default]
    PreserveAndReview,
}

/// Source image storage policy inside a job workspace (Phase G).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SourceStoragePolicy {
    /// Reference original input path and verify SHA-256 on every resume (zero duplicate copy).
    #[default]
    ReferenceOriginal,
    /// Copy immutable source bytes into `jobs/<job-id>/source.<ext>` and verify SHA-256.
    ImmutableLocalCopy,
}

/// Final output encoding format (default: lossless PNG for bit-exact pixel integrity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PipelineOutputFormat {
    #[default]
    Png,
    Jpeg {
        quality: u8,
    },
    WebpLossless,
}

/// Basic pipeline resource budgets (Phase U).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudget {
    pub maximum_image_pixels: u64,
    pub maximum_decoded_image_bytes: u64,
    pub maximum_temporary_image_bytes: u64,
    pub maximum_concurrent_jobs: usize,
    pub maximum_cpu_threads: Option<usize>,
    pub maximum_context_tokens: usize,
    pub maximum_model_instances: usize,
    pub maximum_cached_artifact_bytes: u64,
    pub maximum_debug_output_bytes: u64,
    pub minimum_free_disk_space_bytes: u64,
}

impl Default for ResourceBudget {
    fn default() -> Self {
        let img = ImageLimits::default();
        Self {
            maximum_image_pixels: img.max_total_pixels,
            maximum_decoded_image_bytes: img.max_decoded_bytes,
            maximum_temporary_image_bytes: img.max_temporary_bytes,
            maximum_concurrent_jobs: 1,
            maximum_cpu_threads: None,
            maximum_context_tokens: 4096,
            maximum_model_instances: 1,
            maximum_cached_artifact_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
            maximum_debug_output_bytes: 512 * 1024 * 1024,         // 512 MiB
            minimum_free_disk_space_bytes: 256 * 1024 * 1024,      // 256 MiB
        }
    }
}

/// Stage-level retry policy with a hard total retry cap to prevent nested retry explosion (Phase V).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPolicy {
    pub max_stage_retries: usize,
    pub max_total_pipeline_retries: usize,
    pub retry_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_stage_retries: 1,
            max_total_pipeline_retries: 4,
            retry_delay_ms: 50,
        }
    }
}

/// Vision execution isolation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Run ONNX vision stages (`Detect`, `Segment`, `Recognize`, `Clean`) in the isolated
    /// `ruhmanga-vision-worker` OS process (default for native crash containment).
    #[default]
    IsolatedWorker,
    /// Run ONNX vision stages in-process (retained for debugging & direct overhead benchmarking).
    InProcess,
}

/// Explicit CLI / caller overrides layered on top of user config and preset defaults.
#[derive(Debug, Clone, Default)]
pub struct PipelineOverrides {
    pub source_language: Option<OcrLanguage>,
    pub compute_device: Option<ComputeDevice>,
    pub cuda_device_id: Option<i32>,
    pub preset: Option<PipelinePreset>,
    pub hardware_profile: Option<HardwareProfile>,
    pub execution_mode: Option<ExecutionMode>,
    pub failure_policy: Option<FailurePolicy>,
    pub reading_order: Option<ReadingOrderMode>,
    pub translation_profile: Option<TranslationProfile>,
    pub translation_model_id: Option<String>,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub glossary_path: Option<PathBuf>,
    pub font_family: Option<String>,
    pub fonts_dir: Option<PathBuf>,
    pub cache_enabled: Option<bool>,
    pub checkpoint_enabled: Option<bool>,
    pub debug_enabled: Option<bool>,
    pub overwrite_output: Option<bool>,
    pub ocr_uses_segmentation_masks: Option<bool>,
    pub output_format: Option<PipelineOutputFormat>,
}

/// Complete, versioned, effective pipeline configuration (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineConfig {
    pub schema_version: u32,
    pub source_language: OcrLanguage,
    pub target_language: String,
    pub compute_device: ComputeDevice,
    pub cuda_device_id: i32,
    pub preset: PipelinePreset,
    #[serde(default)]
    pub hardware_profile: HardwareProfile,
    #[serde(default)]
    pub execution_mode: ExecutionMode,
    pub failure_policy: FailurePolicy,
    pub source_storage_policy: SourceStoragePolicy,
    /// Whether OCR uses Task 005 segmentation masks (controls exact DAG dependency edge!).
    pub ocr_uses_segmentation_masks: bool,
    pub cache_enabled: bool,
    pub checkpoint_enabled: bool,
    pub debug_enabled: bool,
    pub overwrite_output: bool,
    pub output_format: PipelineOutputFormat,
    /// Explicit detection model ID (defaults to `comic-text-bubble-rtdetr-v2-fp32`).
    pub detection_model_id: String,
    /// Explicit segmentation model ID (defaults to `comic-text-mask-fp32`).
    pub segmentation_model_id: String,
    /// Optional persistent Series Memory ID (Task 014; `None` = standalone mode).
    #[serde(default)]
    pub series_id: Option<String>,
    /// Optional chapter ID inside `series_id` for spoiler-aware chronological context.
    #[serde(default)]
    pub chapter_id: Option<String>,
    /// Optional glossary JSON file path (used by translation stage).
    #[serde(default)]
    pub glossary_path: Option<PathBuf>,
    /// Optional series context JSON file path (used by translation stage).
    #[serde(default)]
    pub series_context_path: Option<PathBuf>,
    /// Optional explicit SQLite database path for series memory retrieval (Task 015 frozen batch snapshots).
    #[serde(default)]
    pub memory_db_path: Option<PathBuf>,
    /// Optional page id recorded in the immutable ContextSnapshot (Task 015 batch page identity).
    #[serde(default)]
    pub memory_page_id: Option<String>,
    /// When true, retrieval uses explicitly approved reduced context (glossary + characters only;
    /// no translation-memory, story-summary, or story-fact injection).
    #[serde(default)]
    pub memory_reduced_context: bool,
    pub detection: DetectionConfig,
    pub segmentation: SegmentationConfig,
    pub ocr: OcrConfig,
    pub translation: TranslationConfig,
    pub cleaner: CleanerConfig,
    pub typesetting: TypesettingConfig,
    pub resource_budget: ResourceBudget,
    pub retry_policy: RetryPolicy,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self::for_preset(PipelinePreset::Balanced)
    }
}

impl PipelineConfig {
    /// Expands a `PipelinePreset` into concrete, honest engine settings (Phase F).
    #[must_use]
    pub fn for_preset(preset: PipelinePreset) -> Self {
        let mut det = DetectionConfig {
            device: ComputeDevice::Auto,
            tile_mode: DetectionTileMode::Auto,
            reading_order: ReadingOrderMode::Webtoon,
            ..DetectionConfig::default()
        };
        let mut seg = SegmentationConfig {
            device: ComputeDevice::Auto,
            preset: MaskPreset::Balanced,
            free_text_policy: FreeTextPolicy::SegmentForReview,
            ..SegmentationConfig::default()
        };
        let mut ocr = OcrConfig {
            device: ComputeDevice::Auto,
            language: OcrLanguage::Auto,
            preset: OcrPreset::Balanced,
            ..OcrConfig::default()
        };
        let mut tr = TranslationConfig {
            device: TranslationDevice::Auto,
            preset: TranslationPreset::Balanced,
            profile: TranslationProfile::General,
            model_id: Some(DEFAULT_TRANSLATION_MODEL_ID.to_owned()),
            use_cache: true,
            ..TranslationConfig::default()
        };
        let mut cln = CleanerConfig {
            mode: CleaningMode::Auto,
            free_text_policy: FreeTextCleaningPolicy::DialogueAndNarration,
            overwrite_outputs: true,
            ..CleanerConfig::default()
        };
        cln.inpainting.device = ComputeDevice::Auto;
        cln.inpainting.model_id = DEFAULT_INPAINTING_MODEL_ID.to_owned();

        let mut ts = TypesettingConfig {
            layout_mode: LayoutMode::ShapeAware,
            default_style: TextStyle::for_preset(StylePreset::Dialogue),
            include_system_fonts: false,
            overwrite_outputs: true,
            ..TypesettingConfig::default()
        };

        let mut retry_policy = RetryPolicy::default();

        match preset {
            PipelinePreset::Fast => {
                // Fast daily translation: verified primary detector (no unverified auto-switch),
                // conservative segmentation, minimal OCR retries, fast 1.8B GGUF model, limited context,
                // solid/classical cleaner priority (LaMa only when needed), fast balanced typesetting.
                seg.preset = MaskPreset::Conservative;
                ocr.preset = OcrPreset::Fast;
                ocr.max_retries_per_region = 0;
                tr.preset = TranslationPreset::Fast;
                tr.model_id = Some(FAST_TRANSLATION_MODEL_ID.to_owned());
                tr.context_prev_regions = 1;
                tr.context_next_regions = 0;
                tr.max_retries_per_unit = 1;
                tr.enable_editor_pass = false;
                cln.max_retries = 1;
                ts.layout_mode = LayoutMode::Balanced;
                ts.max_layout_retries = 1;
                retry_policy.max_stage_retries = 0;
                retry_policy.max_total_pipeline_retries = 2;
            }
            PipelinePreset::Balanced => {
                // Verified defaults across all 6 engines.
                det.thresholds = ruhmanga_detection::ClassThresholds::uniform(0.30);
                seg.preset = MaskPreset::Balanced;
                ocr.preset = OcrPreset::Balanced;
                tr.preset = TranslationPreset::Balanced;
                tr.model_id = Some(DEFAULT_TRANSLATION_MODEL_ID.to_owned());
                tr.context_prev_regions = 2;
                tr.context_next_regions = 1;
                tr.max_retries_per_unit = 2;
                tr.enable_editor_pass = false;
                cln.max_retries = 2;
                ts.layout_mode = LayoutMode::ShapeAware;
                ts.max_layout_retries = 3;
            }
            PipelinePreset::Accurate => {
                // Higher validation & bounded context/retries while preserving strict safety bounds.
                det.thresholds = ruhmanga_detection::ClassThresholds::uniform(0.25);
                seg.preset = MaskPreset::Balanced;
                ocr.preset = OcrPreset::Accurate;
                ocr.max_retries_per_region = 2;
                tr.preset = TranslationPreset::Accurate;
                tr.model_id = Some(DEFAULT_TRANSLATION_MODEL_ID.to_owned());
                tr.context_prev_regions = 3;
                tr.context_next_regions = 2;
                tr.max_retries_per_unit = 3;
                tr.enable_editor_pass = false; // Opt-in when editor model explicitly configured
                cln.max_retries = 2;
                ts.layout_mode = LayoutMode::ShapeAware;
                ts.max_layout_retries = 3;
                retry_policy.max_stage_retries = 1;
                retry_policy.max_total_pipeline_retries = 5;
            }
        }

        Self {
            schema_version: PIPELINE_CONFIG_SCHEMA_VERSION,
            source_language: OcrLanguage::Auto,
            target_language: "turkish".to_owned(),
            compute_device: ComputeDevice::Auto,
            cuda_device_id: 0,
            preset,
            hardware_profile: HardwareProfile::Auto,
            execution_mode: ExecutionMode::IsolatedWorker,
            failure_policy: FailurePolicy::PreserveAndReview,
            source_storage_policy: SourceStoragePolicy::ReferenceOriginal,
            ocr_uses_segmentation_masks: true,
            cache_enabled: true,
            checkpoint_enabled: true,
            debug_enabled: false,
            overwrite_output: false,
            output_format: PipelineOutputFormat::Png,
            detection_model_id: DEFAULT_DETECTOR_MODEL_ID.to_owned(),
            segmentation_model_id: DEFAULT_SEGMENTATION_MODEL_ID.to_owned(),
            series_id: None,
            chapter_id: None,
            glossary_path: None,
            series_context_path: None,
            memory_db_path: None,
            memory_page_id: None,
            memory_reduced_context: false,
            detection: det,
            segmentation: seg,
            ocr,
            translation: tr,
            cleaner: cln,
            typesetting: ts,
            resource_budget: ResourceBudget::default(),
            retry_policy,
        }
    }

    /// Applies explicit CLI/caller overrides with strict precedence:
    /// `Explicit CLI overrides > User configuration > Selected preset > Defaults`.
    pub fn apply_overrides(&mut self, ov: &PipelineOverrides) {
        if let Some(preset) = ov.preset
            && preset != self.preset
        {
            let mut next = Self::for_preset(preset);
            next.source_language = self.source_language;
            next.compute_device = self.compute_device;
            next.cuda_device_id = self.cuda_device_id;
            next.hardware_profile = self.hardware_profile;
            next.execution_mode = self.execution_mode;
            next.failure_policy = self.failure_policy;
            next.glossary_path = self.glossary_path.clone();
            next.series_context_path = self.series_context_path.clone();
            next.debug_enabled = self.debug_enabled;
            next.cache_enabled = self.cache_enabled;
            next.checkpoint_enabled = self.checkpoint_enabled;
            next.overwrite_output = self.overwrite_output;
            next.output_format = self.output_format;
            *self = next;
        }
        if let Some(hp) = ov.hardware_profile {
            self.hardware_profile = hp;
            if hp == HardwareProfile::CpuOnly {
                self.compute_device = ComputeDevice::Cpu;
            }
        }
        if let Some(em) = ov.execution_mode {
            self.execution_mode = em;
        }
        if let Some(lang) = ov.source_language {
            self.source_language = lang;
        }
        if let Some(dev) = ov.compute_device {
            self.compute_device = dev;
        }
        if let Some(cid) = ov.cuda_device_id {
            self.cuda_device_id = cid;
        }
        if let Some(fp) = ov.failure_policy {
            self.failure_policy = fp;
        }
        if let Some(ro) = ov.reading_order {
            self.detection.reading_order = ro;
        }
        if let Some(prof) = ov.translation_profile {
            self.translation.profile = prof;
        }
        if let Some(ref mid) = ov.translation_model_id {
            self.translation.model_id = Some(mid.clone());
        }
        if let Some(ref sid) = ov.series_id {
            self.series_id = Some(sid.clone());
        }
        if let Some(ref cid) = ov.chapter_id {
            self.chapter_id = Some(cid.clone());
        }
        if let Some(ref gp) = ov.glossary_path {
            self.glossary_path = Some(gp.clone());
        }
        if let Some(ref fam) = ov.font_family {
            self.typesetting.default_style.font_family = Some(fam.clone());
        }
        if let Some(ref fdir) = ov.fonts_dir {
            self.typesetting.custom_fonts_dir = Some(fdir.clone());
        }
        if let Some(c) = ov.cache_enabled {
            self.cache_enabled = c;
        }
        if let Some(cp) = ov.checkpoint_enabled {
            self.checkpoint_enabled = cp;
        }
        if let Some(dbg) = ov.debug_enabled {
            self.debug_enabled = dbg;
        }
        if let Some(ow) = ov.overwrite_output {
            self.overwrite_output = ow;
        }
        if let Some(use_seg) = ov.ocr_uses_segmentation_masks {
            self.ocr_uses_segmentation_masks = use_seg;
        }
        if let Some(fmt) = ov.output_format {
            self.output_format = fmt;
        }

        self.sync_downstream_engine_configs();
    }

    /// Synchronizes top-level device/language/debug fields cleanly into child engine configs.
    pub fn sync_downstream_engine_configs(&mut self) {
        self.detection.device = self.compute_device;
        self.detection.cuda_device_id = self.cuda_device_id;

        self.segmentation.device = self.compute_device;
        self.segmentation.cuda_device_id = self.cuda_device_id;
        self.segmentation.generate_debug_artifacts = self.debug_enabled;

        self.ocr.device = self.compute_device;
        self.ocr.cuda_device_id = self.cuda_device_id;
        self.ocr.language = self.source_language;

        self.translation.device = match self.compute_device {
            ComputeDevice::Auto => TranslationDevice::Auto,
            ComputeDevice::Cpu => TranslationDevice::Cpu,
            ComputeDevice::Cuda => TranslationDevice::Cuda,
        };
        self.translation.source_language = ocr_lang_to_translation_lang(self.source_language);

        self.cleaner.inpainting.device = self.compute_device;
        self.cleaner.inpainting.cuda_device_id = self.cuda_device_id.max(0) as u32;
        self.cleaner.debug_outputs = self.debug_enabled;

        self.typesetting.debug_outputs = self.debug_enabled;
    }

    /// Builds an `ImageLimits` strictly honoring `resource_budget`.
    #[must_use]
    pub fn image_limits(&self) -> ImageLimits {
        ImageLimits {
            max_total_pixels: self.resource_budget.maximum_image_pixels,
            max_decoded_bytes: self.resource_budget.maximum_decoded_image_bytes,
            max_temporary_bytes: self.resource_budget.maximum_temporary_image_bytes,
            ..ImageLimits::default()
        }
    }

    /// Validates all fields, thresholds, budgets, and downstream configs before execution starts.
    pub fn validate(&self) -> PipelineResultError<()> {
        if self.schema_version != PIPELINE_CONFIG_SCHEMA_VERSION {
            return Err(PipelineError::invalid_config(format!(
                "unsupported pipeline config schema_version `{}` (expected {})",
                self.schema_version, PIPELINE_CONFIG_SCHEMA_VERSION
            )));
        }
        if !self.target_language.trim().eq_ignore_ascii_case("turkish") {
            return Err(PipelineError::invalid_config(format!(
                "unsupported target_language `{}` (only `turkish` is supported)",
                self.target_language
            )));
        }
        if self.resource_budget.maximum_image_pixels == 0
            || self.resource_budget.maximum_decoded_image_bytes == 0
            || self.resource_budget.maximum_concurrent_jobs == 0
            || self.resource_budget.maximum_model_instances == 0
        {
            return Err(PipelineError::invalid_config(
                "resource_budget limits must all be > 0",
            ));
        }
        if let PipelineOutputFormat::Jpeg { quality } = self.output_format
            && (quality == 0 || quality > 100)
        {
            return Err(PipelineError::invalid_config(format!(
                "invalid JPEG quality `{quality}` (expected 1..=100)"
            )));
        }
        self.detection
            .validate()
            .map_err(|e| PipelineError::invalid_config(format!("detection config: {e}")))?;
        self.segmentation
            .validate()
            .map_err(|e| PipelineError::invalid_config(format!("segmentation config: {e}")))?;
        self.ocr
            .validate()
            .map_err(|e| PipelineError::invalid_config(format!("ocr config: {e}")))?;
        self.translation
            .validate()
            .map_err(|e| PipelineError::invalid_config(format!("translation config: {e}")))?;
        self.cleaner
            .validate()
            .map_err(|e| PipelineError::invalid_config(format!("cleaner config: {e}")))?;
        self.typesetting
            .validate()
            .map_err(|e| PipelineError::invalid_config(format!("typesetting config: {e}")))?;
        Ok(())
    }

    /// Produces a scrubbed copy guaranteed to contain zero external API keys or secrets
    /// before persisting to `jobs/<job-id>/config.json` or `job.json`.
    #[must_use]
    pub fn scrubbed_for_persistence(&self) -> Self {
        let mut copy = self.clone();
        copy.translation.external_api.api_key_env_var = String::new();
        copy
    }

    /// Deterministic SHA-256 hash of the scrubbed effective configuration.
    pub fn effective_fingerprint_sha256(&self) -> PipelineResultError<String> {
        let scrubbed = self.scrubbed_for_persistence();
        let bytes = serde_json::to_vec(&scrubbed)
            .map_err(|e| PipelineError::invalid_config(format!("serialize config failed: {e}")))?;
        Ok(sha256_hex(&bytes))
    }

    /// Load user JSON config from disk, validating `schema_version = 1`.
    pub fn from_json_str(raw: &str) -> PipelineResultError<Self> {
        let mut cfg: Self = serde_json::from_str(raw)
            .map_err(|e| PipelineError::invalid_config(format!("invalid pipeline JSON: {e}")))?;
        cfg.sync_downstream_engine_configs();
        cfg.validate()?;
        Ok(cfg)
    }
}

#[must_use]
pub fn ocr_lang_to_translation_lang(lang: OcrLanguage) -> TranslationLanguage {
    match lang {
        OcrLanguage::Auto => TranslationLanguage::Auto,
        OcrLanguage::Japanese => TranslationLanguage::Japanese,
        OcrLanguage::Korean => TranslationLanguage::Korean,
        OcrLanguage::ChineseSimplified => TranslationLanguage::ChineseSimplified,
        OcrLanguage::ChineseTraditional => TranslationLanguage::ChineseTraditional,
        OcrLanguage::English => TranslationLanguage::English,
    }
}

#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}
