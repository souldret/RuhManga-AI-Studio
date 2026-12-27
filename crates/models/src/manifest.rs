//! Versioned, model-agnostic manifest schema for RuhManga AI Studio.

use std::collections::HashSet;
use std::path::Component;

use serde::{Deserialize, Serialize};

use crate::error::{ModelError, ModelResult};

/// Current model manifest JSON schema version.
pub const MODEL_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// High-level functional category of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    Detection,
    Segmentation,
    Ocr,
    Inpainting,
    Translation,
    Upscaling,
}

/// Binary serialization format of model weights (data-only formats; pickle forbidden).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFormat {
    Onnx,
    Gguf,
}

/// Numerical weight precision classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPrecision {
    Fp32,
    Fp16,
    Int8,
    Quantized,
}

/// Role of a file inside a multi-file model bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFileRole {
    PrimaryModel,
    DecoderModel,
    ExternalData,
    Tokenizer,
    Vocabulary,
    Config,
}

/// Single downloadable and verifiable file belonging to a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFileSpec {
    pub filename: String,
    pub role: ModelFileRole,
    pub source_url: String,
    pub file_size_bytes: u64,
    pub sha256: String,
}

/// Tensor metadata recorded in a model manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestTensorSpec {
    pub name: String,
    pub dtype: String,
    pub shape: Vec<String>,
    pub description: Option<String>,
}

/// Preprocessing contract recorded in a model manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestPreprocessingSpec {
    pub resize_mode: String,
    pub target_width: Option<u32>,
    pub target_height: Option<u32>,
    pub interpolation: Option<String>,
    pub channel_order: String,
    pub layout: String,
    pub normalization: String,
    pub auxiliary_inputs: Vec<String>,
}

/// Postprocessing contract recorded in a model manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestPostprocessingSpec {
    pub box_format: Option<String>,
    pub coordinate_space: Option<String>,
    pub default_confidence_threshold: Option<f32>,
    pub max_queries: Option<usize>,
    pub notes: Option<String>,
}

/// Class ID to canonical label mapping entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassMappingEntry {
    pub class_id: i64,
    pub label: String,
}

/// Recommended generation defaults for GGUF translation/LLM models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestLlmGenerationDefaults {
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: u32,
    pub repetition_penalty: f32,
    pub max_tokens: u32,
}

/// Optional GGUF LLM metadata for translation and editing models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestLlmMetadata {
    pub parameter_count: String,
    pub quantization: String,
    pub native_context_length: u32,
    pub min_llama_cpp_release: Option<String>,
    pub chat_template: String,
    pub model_family: String,
    pub recommended_generation: ManifestLlmGenerationDefaults,
}

/// Trusted versioned model manifest supporting single-file and multi-file models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub schema_version: u32,
    pub model_id: String,
    pub display_name: String,
    pub model_kind: ModelKind,
    pub architecture: String,
    pub version: String,
    pub revision: String,
    pub source_repository: String,
    pub source_url: String,
    pub license: String,
    pub model_format: ModelFormat,
    pub precision: ModelPrecision,
    pub file_size_bytes: u64,
    pub sha256: String,
    pub files: Vec<ModelFileSpec>,
    pub input_metadata: Vec<ManifestTensorSpec>,
    pub output_metadata: Vec<ManifestTensorSpec>,
    pub preprocessing: Option<ManifestPreprocessingSpec>,
    pub postprocessing: Option<ManifestPostprocessingSpec>,
    pub class_mapping: Vec<ClassMappingEntry>,
    pub supported_devices: Vec<String>,
    pub onnx_opset: Option<i64>,
    pub contract_verified: bool,
    #[serde(default)]
    pub supported_languages: Vec<String>,
    #[serde(default)]
    pub known_limitations: Vec<String>,
    #[serde(default)]
    pub llm_metadata: Option<ManifestLlmMetadata>,
}

impl ModelManifest {
    /// Parses and validates a JSON manifest string.
    pub fn from_json_str(raw: &str) -> ModelResult<Self> {
        let manifest: Self =
            serde_json::from_str(raw).map_err(|err| ModelError::InvalidManifest {
                detail: format!("failed to parse manifest JSON: {err}"),
            })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates schema version, identifiers, filenames, URLs, sizes, and SHA-256 formats.
    pub fn validate(&self) -> ModelResult<()> {
        if self.schema_version != MODEL_MANIFEST_SCHEMA_VERSION {
            return Err(ModelError::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: MODEL_MANIFEST_SCHEMA_VERSION,
            });
        }

        validate_model_id(&self.model_id)?;

        if self.display_name.trim().is_empty()
            || self.architecture.trim().is_empty()
            || self.revision.trim().is_empty()
            || self.license.trim().is_empty()
        {
            return Err(ModelError::InvalidManifest {
                detail: format!(
                    "manifest `{}` has empty display_name, architecture, revision, or license",
                    self.model_id
                ),
            });
        }

        validate_sha256_hex(&self.sha256, &self.model_id)?;
        if self.file_size_bytes == 0 {
            return Err(ModelError::InvalidManifest {
                detail: format!("manifest `{}` file_size_bytes must be > 0", self.model_id),
            });
        }

        if self.files.is_empty() {
            return Err(ModelError::InvalidManifest {
                detail: format!(
                    "manifest `{}` must declare at least one file",
                    self.model_id
                ),
            });
        }

        let mut seen_names = HashSet::with_capacity(self.files.len());
        let mut primary_count = 0_usize;

        for file in &self.files {
            validate_safe_filename(&file.filename)?;
            if !seen_names.insert(file.filename.to_ascii_lowercase()) {
                return Err(ModelError::InvalidManifest {
                    detail: format!(
                        "manifest `{}` contains duplicate filename `{}`",
                        self.model_id, file.filename
                    ),
                });
            }
            if file.file_size_bytes == 0 {
                return Err(ModelError::InvalidManifest {
                    detail: format!(
                        "manifest `{}` file `{}` size must be > 0",
                        self.model_id, file.filename
                    ),
                });
            }
            validate_sha256_hex(&file.sha256, &self.model_id)?;
            if file.source_url.trim().is_empty() {
                return Err(ModelError::InvalidManifest {
                    detail: format!(
                        "manifest `{}` file `{}` has empty source_url",
                        self.model_id, file.filename
                    ),
                });
            }
            if file.role == ModelFileRole::PrimaryModel {
                primary_count += 1;
            }
        }

        if primary_count != 1 {
            return Err(ModelError::InvalidManifest {
                detail: format!(
                    "manifest `{}` must declare exactly 1 primary_model file, found {primary_count}",
                    self.model_id
                ),
            });
        }

        Ok(())
    }

    /// Returns the primary model file specification.
    pub fn primary_file(&self) -> ModelResult<&ModelFileSpec> {
        self.files
            .iter()
            .find(|f| f.role == ModelFileRole::PrimaryModel)
            .ok_or_else(|| ModelError::InvalidManifest {
                detail: format!("manifest `{}` has no primary_model file", self.model_id),
            })
    }

    /// Computes total expected byte size across all registered files with checked arithmetic.
    pub fn total_expected_bytes(&self) -> ModelResult<u64> {
        let mut sum = 0_u64;
        for f in &self.files {
            sum =
                sum.checked_add(f.file_size_bytes)
                    .ok_or_else(|| ModelError::InvalidManifest {
                        detail: format!("total file size overflow in manifest `{}`", self.model_id),
                    })?;
        }
        Ok(sum)
    }
}

/// Validates a model ID against safe cross-platform directory naming rules.
pub fn validate_model_id(model_id: &str) -> ModelResult<()> {
    if model_id.len() < 2 || model_id.len() > 80 {
        return Err(ModelError::InvalidModelId {
            model_id: model_id.to_owned(),
            reason: "length must be between 2 and 80 characters".to_owned(),
        });
    }
    let first = model_id.as_bytes()[0];
    if !first.is_ascii_alphanumeric() {
        return Err(ModelError::InvalidModelId {
            model_id: model_id.to_owned(),
            reason: "must start with an ASCII letter or digit".to_owned(),
        });
    }
    if !model_id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(ModelError::InvalidModelId {
            model_id: model_id.to_owned(),
            reason: "only lowercase ASCII letters, digits, `-`, `_`, and `.` are allowed"
                .to_owned(),
        });
    }
    if model_id.contains("..") || is_windows_reserved_name(model_id) {
        return Err(ModelError::InvalidModelId {
            model_id: model_id.to_owned(),
            reason: "contains forbidden sequence or Windows reserved device name".to_owned(),
        });
    }
    Ok(())
}

/// Validates a single relative filename inside a model directory (no paths, no traversal, no reserved names).
pub fn validate_safe_filename(filename: &str) -> ModelResult<()> {
    if filename.trim().is_empty() || filename.contains('\0') {
        return Err(ModelError::InvalidFileName {
            filename: filename.to_owned(),
            reason: "filename is empty or contains NUL".to_owned(),
        });
    }
    if filename.contains('/') || filename.contains('\\') || filename.contains(':') {
        return Err(ModelError::InvalidFileName {
            filename: filename.to_owned(),
            reason: "filename must be a single path segment without separators or drive prefixes"
                .to_owned(),
        });
    }
    let p = std::path::Path::new(filename);
    let mut comps = p.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => {
            return Err(ModelError::InvalidFileName {
                filename: filename.to_owned(),
                reason: "filename must resolve to a single normal path component".to_owned(),
            });
        }
    }
    if filename.ends_with('.') || filename.ends_with(' ') || is_windows_reserved_name(filename) {
        return Err(ModelError::InvalidFileName {
            filename: filename.to_owned(),
            reason: "filename ends with dot/space or uses a Windows reserved device name"
                .to_owned(),
        });
    }
    Ok(())
}

fn validate_sha256_hex(hex: &str, model_id: &str) -> ModelResult<()> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ModelError::InvalidManifest {
            detail: format!(
                "manifest `{model_id}` has invalid SHA-256 hex digest `{hex}` (expected 64 hex chars)"
            ),
        });
    }
    Ok(())
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_model_ids_and_windows_reserved_names() {
        assert!(validate_model_id("comic-text-bubble-rtdetr-v2-fp32").is_ok());
        assert!(validate_model_id("../evil").is_err());
        assert!(validate_model_id("CON").is_err());
        assert!(validate_model_id("UPPER").is_err());
        assert!(validate_safe_filename("detector.onnx").is_ok());
        assert!(validate_safe_filename("../detector.onnx").is_err());
        assert!(validate_safe_filename("nul.onnx").is_err());
        assert!(validate_safe_filename(r"C:\detector.onnx").is_err());
    }
}
