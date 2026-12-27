//! Translation configuration, compute device policy, profiles, presets, and external API opt-in.

use std::path::PathBuf;

use ruhmanga_models::{DEFAULT_TRANSLATION_MODEL_ID, FAST_TRANSLATION_MODEL_ID};
use serde::{Deserialize, Serialize};

use crate::error::{TranslationError, TranslationResultError};

/// Target compute device policy for local llama.cpp inference (consistent with `ruhmanga-inference`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationDevice {
    #[default]
    Auto,
    Cpu,
    Cuda,
}

impl TranslationDevice {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
        }
    }
}

/// Supported source and target language identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationLanguage {
    Auto,
    Japanese,
    Korean,
    ChineseSimplified,
    ChineseTraditional,
    English,
    Turkish,
}

impl TranslationLanguage {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Japanese => "japanese",
            Self::Korean => "korean",
            Self::ChineseSimplified => "chinese_simplified",
            Self::ChineseTraditional => "chinese_traditional",
            Self::English => "english",
            Self::Turkish => "turkish",
        }
    }

    /// Full English language name used in Hy-MT3 and LLM prompts.
    #[must_use]
    pub const fn prompt_name(self) -> &'static str {
        match self {
            Self::Auto => "Source Language",
            Self::Japanese => "Japanese",
            Self::Korean => "Korean",
            Self::ChineseSimplified => "Simplified Chinese",
            Self::ChineseTraditional => "Traditional Chinese",
            Self::English => "English",
            Self::Turkish => "Turkish",
        }
    }

    /// Parses canonical language names from OCR JSON or CLI flags.
    #[must_use]
    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "ja" | "jp" | "japanese" => Some(Self::Japanese),
            "ko" | "kr" | "korean" => Some(Self::Korean),
            "zh" | "zh-cn" | "zh_cn" | "zh-hans" | "chinese" | "chinese-simplified"
            | "chinese_simplified" => Some(Self::ChineseSimplified),
            "zh-tw" | "zh_tw" | "zh-hant" | "chinese-traditional" | "chinese_traditional" => {
                Some(Self::ChineseTraditional)
            }
            "en" | "english" => Some(Self::English),
            "tr" | "turkish" => Some(Self::Turkish),
            _ => None,
        }
    }
}

/// Fansub domain translation profile guiding Turkish tone and genre terminology.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationProfile {
    #[default]
    General,
    Murim,
    Fantasy,
    System,
    Modern,
    Romance,
    Custom,
}

impl TranslationProfile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Murim => "murim",
            Self::Fantasy => "fantasy",
            Self::System => "system",
            Self::Modern => "modern",
            Self::Romance => "romance",
            Self::Custom => "custom",
        }
    }
}

/// Quality vs. speed preset controlling default model selection, context depth, and retry budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationPreset {
    /// Lightweight model (`hy-mt3-1.8b-q4-k-m`), bounded context, minimum retries, single pass.
    Fast,
    /// Primary balanced model (`hy-mt3-7b-q4-k-m`), page context, glossary, quality checks, controlled retry.
    #[default]
    Balanced,
    /// Primary balanced model with broader context, strict terminology validation, optional 2nd-pass editing.
    Accurate,
}

impl TranslationPreset {
    #[must_use]
    pub const fn default_model_id(self) -> &'static str {
        match self {
            Self::Fast => FAST_TRANSLATION_MODEL_ID,
            Self::Balanced | Self::Accurate => DEFAULT_TRANSLATION_MODEL_ID,
        }
    }
}

/// Policy for OCR regions that were flagged as low-quality / review-required by Task 006.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LowQualityOcrPolicy {
    /// Translate the region anyway, preserving `SuspiciousOcr` review flag on the translation unit.
    #[default]
    TranslateForReview,
    /// Skip low-quality OCR regions so they are resolved before translation.
    Skip,
}

/// Sampling and generation parameters sent to the LLM backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationSettings {
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: u32,
    pub repetition_penalty: f32,
    /// Upper ceiling on output tokens (dynamically scaled down per source length).
    pub max_output_tokens: u32,
    /// Optional fixed RNG seed for reproducible parity tests.
    pub seed: Option<i64>,
}

impl Default for GenerationSettings {
    fn default() -> Self {
        // Official Hy-MT3 recommended baseline from Tencent model card.
        Self {
            temperature: 0.7,
            top_p: 0.6,
            top_k: 20,
            repetition_penalty: 1.05,
            max_output_tokens: 1024,
            seed: None,
        }
    }
}

/// Runtime process configuration for local `llama-server`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRuntimeConfig {
    /// Optional explicit path to `llama-server.exe`.
    pub executable_path: Option<PathBuf>,
    /// Optional explicit loopback port (`None` allocates an ephemeral free port on `127.0.0.1`).
    pub port: Option<u16>,
    /// Context length (`-c`) passed to `llama-server` (capped at model's native context limit).
    pub context_size: u32,
    /// Number of GPU layers to offload (`None` = auto/all in CUDA mode; `Some(0)` = CPU-only).
    pub gpu_layers: Option<u32>,
    /// Main GPU device index (0-based).
    pub cuda_device_id: u32,
    /// Optional explicit CPU thread count (`None` = auto physical cores).
    pub cpu_threads: Option<u32>,
    /// Batch size (`-b`) for prompt evaluation.
    pub batch_size: u32,
    /// Parallel request slots (`-np`, default `1` to keep KV cache bounded).
    pub parallel_slots: u32,
    /// Enable Flash Attention (`-fa on`) when supported.
    pub flash_attention: bool,
    /// Maximum seconds to wait for model loading / `/health` readiness.
    pub startup_timeout_secs: u64,
    /// Maximum seconds to wait for a single inference HTTP call.
    pub request_timeout_secs: u64,
    /// Maximum bounded restarts after an unexpected child crash (never infinite).
    pub max_crash_restarts: u32,
}

impl Default for LocalRuntimeConfig {
    fn default() -> Self {
        Self {
            executable_path: None,
            port: None,
            context_size: 4096,
            gpu_layers: None,
            cuda_device_id: 0,
            cpu_threads: None,
            batch_size: 512,
            parallel_slots: 1,
            flash_attention: true,
            startup_timeout_secs: 180,
            request_timeout_secs: 180,
            max_crash_restarts: 1,
        }
    }
}

/// Opt-in external OpenAI-compatible HTTP endpoint configuration (DISABLED by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalApiConfig {
    /// Must be explicitly set `true` by the user; local fallback never activates this.
    pub enabled: bool,
    /// Explicit HTTPS base endpoint (e.g. `https://api.example.com/v1/chat/completions`).
    pub endpoint_url: String,
    /// Remote model identifier.
    pub model_name: String,
    /// Name of the environment variable holding the API key (never embed raw secrets in config/logs!).
    pub api_key_env_var: String,
    /// Request timeout in seconds.
    pub request_timeout_secs: u64,
    /// Maximum output tokens per request.
    pub max_output_tokens: u32,
    /// Minimum milliseconds between consecutive requests (simple client-side rate limiter).
    pub min_request_interval_ms: u64,
    /// Allow plain HTTP strictly on `127.0.0.1` for local mock-server unit tests ONLY.
    #[serde(default)]
    pub allow_insecure_loopback_for_tests: bool,
}

impl Default for ExternalApiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint_url: String::new(),
            model_name: String::new(),
            api_key_env_var: "RUHMANGA_TRANSLATION_API_KEY".to_owned(),
            request_timeout_secs: 60,
            max_output_tokens: 1024,
            min_request_interval_ms: 250,
            allow_insecure_loopback_for_tests: false,
        }
    }
}

/// Complete configuration for a translation engine session / run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranslationConfig {
    pub device: TranslationDevice,
    pub preset: TranslationPreset,
    pub profile: TranslationProfile,
    /// Optional custom profile text when `profile == TranslationProfile::Custom`.
    pub custom_profile_instructions: Option<String>,
    /// Explicit model ID override (otherwise derived from `preset`).
    pub model_id: Option<String>,
    /// Optional source language override (otherwise read from OCR result).
    pub source_language: TranslationLanguage,
    /// Target language (defaults to `Turkish`).
    pub target_language: TranslationLanguage,
    /// Generation sampling settings (model defaults may be merged if unchanged).
    pub generation: GenerationSettings,
    /// Local llama.cpp runtime settings.
    pub runtime: LocalRuntimeConfig,
    /// Policy for low-quality OCR regions.
    pub low_quality_ocr_policy: LowQualityOcrPolicy,
    /// Enable structured multi-region JSON batching when model supports it (safe single-region default for Hy-MT3).
    pub enable_batching: bool,
    /// Maximum regions per structured batch when batching is enabled.
    pub max_batch_regions: usize,
    /// Previous regions included as context window.
    pub context_prev_regions: usize,
    /// Following regions included as context window.
    pub context_next_regions: usize,
    /// Maximum additional retry attempts per translation unit (default: 2, capped at 3).
    pub max_retries_per_unit: usize,
    /// Enable optional source-aware second-pass AI editor (uses active model or `editor_model_id`).
    pub enable_editor_pass: bool,
    /// Optional separate verified model ID for second-pass editing (triggers controlled model switch).
    pub editor_model_id: Option<String>,
    /// Enable local context-sensitive translation cache.
    pub use_cache: bool,
    /// Optional explicit cache file/directory override.
    pub cache_dir: Option<PathBuf>,
    /// Maximum cached entries retained locally.
    pub cache_max_entries: usize,
    /// Opt-in external OpenAI-compatible API backend (disabled by default).
    pub external_api: ExternalApiConfig,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            device: TranslationDevice::Auto,
            preset: TranslationPreset::Balanced,
            profile: TranslationProfile::General,
            custom_profile_instructions: None,
            model_id: None,
            source_language: TranslationLanguage::Auto,
            target_language: TranslationLanguage::Turkish,
            generation: GenerationSettings::default(),
            runtime: LocalRuntimeConfig::default(),
            low_quality_ocr_policy: LowQualityOcrPolicy::TranslateForReview,
            enable_batching: false,
            max_batch_regions: 6,
            context_prev_regions: 3,
            context_next_regions: 1,
            max_retries_per_unit: 2,
            enable_editor_pass: false,
            editor_model_id: None,
            use_cache: true,
            cache_dir: None,
            cache_max_entries: 10_000,
            external_api: ExternalApiConfig::default(),
        }
    }
}

impl TranslationConfig {
    /// Resolves effective local model ID from explicit override or preset.
    #[must_use]
    pub fn effective_model_id(&self) -> &str {
        self.model_id
            .as_deref()
            .unwrap_or_else(|| self.preset.default_model_id())
    }

    /// Validates numeric bounds and safety invariants before touching runtime or network.
    pub fn validate(&self) -> TranslationResultError<()> {
        if self.target_language == TranslationLanguage::Auto {
            return Err(TranslationError::InvalidConfig {
                detail:
                    "target_language cannot be `auto`; specify `turkish` or another explicit target"
                        .to_owned(),
            });
        }
        if self.max_retries_per_unit > 3 {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "max_retries_per_unit capped at 3 to prevent unbounded loops, got {}",
                    self.max_retries_per_unit
                ),
            });
        }
        if self.runtime.context_size < 512 || self.runtime.context_size > 32_768 {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "runtime.context_size must be in 512..=32768, got {}",
                    self.runtime.context_size
                ),
            });
        }
        if self.runtime.parallel_slots == 0 || self.runtime.parallel_slots > 4 {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "runtime.parallel_slots must be in 1..=4, got {}",
                    self.runtime.parallel_slots
                ),
            });
        }
        if self.runtime.max_crash_restarts > 3 {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "runtime.max_crash_restarts capped at 3, got {}",
                    self.runtime.max_crash_restarts
                ),
            });
        }
        if self.max_batch_regions == 0 || self.max_batch_regions > 20 {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "max_batch_regions must be in 1..=20, got {}",
                    self.max_batch_regions
                ),
            });
        }
        if !(0.0..=2.0).contains(&self.generation.temperature)
            || !self.generation.temperature.is_finite()
        {
            return Err(TranslationError::InvalidConfig {
                detail: format!(
                    "generation.temperature must be finite in [0.0, 2.0], got {}",
                    self.generation.temperature
                ),
            });
        }
        if self.external_api.enabled {
            let ep = self.external_api.endpoint_url.trim();
            if ep.is_empty() || self.external_api.model_name.trim().is_empty() {
                return Err(TranslationError::InvalidConfig {
                    detail:
                        "external_api requires non-empty endpoint_url and model_name when enabled"
                            .to_owned(),
                });
            }
            let is_https = ep.starts_with("https://");
            let is_test_loopback = self.external_api.allow_insecure_loopback_for_tests
                && (ep.starts_with("http://127.0.0.1:") || ep.starts_with("http://localhost:"));
            if !is_https && !is_test_loopback {
                return Err(TranslationError::InvalidConfig {
                    detail: "external_api endpoint_url must use https://".to_owned(),
                });
            }
        }
        Ok(())
    }
}
