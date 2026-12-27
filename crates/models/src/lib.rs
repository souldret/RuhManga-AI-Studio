//! Trusted model manifest registry, secure local storage, streaming HTTPS download,
//! and SHA-256 integrity verification for RuhManga AI Studio.

pub mod download;
pub mod error;
pub mod manifest;
pub mod registry;
pub mod storage;
pub mod verification;

pub use download::{DownloadOptions, DownloadProgress, DownloadReport, download_model};
pub use error::{ModelError, ModelResult};
pub use manifest::{
    ClassMappingEntry, MODEL_MANIFEST_SCHEMA_VERSION, ManifestLlmGenerationDefaults,
    ManifestLlmMetadata, ManifestPostprocessingSpec, ManifestPreprocessingSpec, ManifestTensorSpec,
    ModelFileRole, ModelFileSpec, ModelFormat, ModelKind, ModelManifest, ModelPrecision,
    validate_model_id, validate_safe_filename,
};
pub use registry::{
    ALT_JAPANESE_OCR_2025_MODEL_ID, ALT_TRANSLATION_QWEN_MODEL_ID, DEFAULT_CHINESE_OCR_MODEL_ID,
    DEFAULT_DETECTOR_MODEL_ID, DEFAULT_ENGLISH_OCR_MODEL_ID, DEFAULT_INPAINTING_MODEL_ID,
    DEFAULT_JAPANESE_OCR_MODEL_ID, DEFAULT_KOREAN_OCR_MODEL_ID, DEFAULT_SEGMENTATION_MODEL_ID,
    DEFAULT_TRANSLATION_MODEL_ID, DISTILL_SEGMENTATION_MODEL_ID, FAST_TRANSLATION_MODEL_ID,
    ModelRegistry,
};
pub use storage::{ModelStatus, ModelStorage};
pub use verification::{
    FileVerificationReport, GgufHeaderInfo, ModelVerificationReport, bytes_to_lower_hex,
    compute_file_sha256_streaming, inspect_gguf_header, reject_pointer_or_html_header,
    verify_model_file,
};
