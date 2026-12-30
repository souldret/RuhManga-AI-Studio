//! Local GGUF / `llama.cpp` AI translation engine, context-aware Turkish fansub translation,
//! glossary management, structured validation, quality control, and caching for RuhManga AI Studio.

pub mod backend;
pub mod cache;
pub mod config;
pub mod engine;
pub mod error;
pub mod glossary;
pub mod local;
pub mod normalization;
pub mod prompt;
pub mod quality;
pub mod types;
pub mod validation;

pub use backend::{
    BackendRequest, BackendResponse, ChatMessage, OpenAiCompatibleBackend, TranslationBackend,
};
pub use cache::{CacheKeyInputs, CachedTranslationEntry, TranslationCache, compute_cache_key};
pub use config::{
    ExternalApiConfig, GenerationSettings, LocalRuntimeConfig, LowQualityOcrPolicy,
    TranslationConfig, TranslationDevice, TranslationLanguage, TranslationPreset,
    TranslationProfile,
};
pub use engine::TranslationEngine;
pub use error::{TranslationError, TranslationResultError};
pub use glossary::{
    GLOSSARY_SCHEMA_VERSION, Glossary, GlossaryDiagnostics, GlossaryEntry, GlossaryTermType,
    turkish_term_present,
};
pub use local::{
    LocalLlamaCppBackend, LocalLlamaRuntimeInfo, allocate_loopback_port,
    collect_local_runtime_info, discover_llama_server_executable,
};
pub use normalization::{
    TRANSLATION_CONTEXT_POLICY_VERSION, extract_numeric_tokens, extract_placeholders,
    is_punctuation_only_silence, normalize_turkish_output, prepare_source_for_translation,
    strip_thinking_blocks, turkish_lowercase,
};
pub use prompt::{
    BuiltPrompt, PromptModelFamily, TranslationContextSlice, build_editing_prompt,
    build_single_region_prompt, build_structured_batch_prompt, compute_dynamic_output_budget,
    compute_prompt_version, escape_untrusted_delimiters, estimate_token_count_conservative,
    profile_instructions_text,
};
pub use quality::{evaluate_translation_quality, prefer_translation_b};
pub use types::{
    CharacterNote, LocalRuntimeState, OcrInputDocument, OcrInputImageIdentity,
    OcrInputLanguageSummary, OcrInputQuality, OcrInputRegion, RetryRecord, SeriesContextFile,
    TRANSLATION_SCHEMA_VERSION, TokenUsage, TranslationModelCapabilities, TranslationModelSummary,
    TranslationQualityReport, TranslationResult, TranslationReviewReason, TranslationSourceRef,
    TranslationStatistics, TranslationTimingMs, TranslationUnit, TranslationUnitStatus,
};
pub use validation::{
    ValidatedBatchOutput, parse_and_validate_batch_response, strip_single_markdown_json_fence,
};
