//! Local trusted model manifest registry.
//!
//! Loads curated manifests bundled in `manifests/models/` (with optional extra
//! local manifest directory support) without contacting any remote model hub.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{ModelError, ModelResult};
use crate::manifest::ModelManifest;

/// Default primary manga text & speech bubble detector model ID.
pub const DEFAULT_DETECTOR_MODEL_ID: &str = "comic-text-bubble-rtdetr-v2-fp32";

/// Default primary comic/manga pixel-level text segmentation model ID.
pub const DEFAULT_SEGMENTATION_MODEL_ID: &str = "comic-text-mask-fp32";

/// Alternative distilled INT8 glyph-stroke segmentation model ID (DINOv3 License).
pub const DISTILL_SEGMENTATION_MODEL_ID: &str = "comic-text-mask-distill-int8";

/// Default primary Japanese manga OCR model ID (`mayocream/manga-ocr-onnx`, Apache-2.0).
pub const DEFAULT_JAPANESE_OCR_MODEL_ID: &str = "manga-ocr-base-onnx";

/// Alternative lightweight Japanese Manga OCR 2025 model ID (`l0wgear/manga-ocr-2025-onnx`).
pub const ALT_JAPANESE_OCR_2025_MODEL_ID: &str = "manga-ocr-2025-onnx";

/// Default Korean recognition OCR model ID (`monkt/paddleocr-onnx`, PP-OCRv5 Korean).
pub const DEFAULT_KOREAN_OCR_MODEL_ID: &str = "paddle-ocr-v5-korean";

/// Default English recognition OCR model ID (`monkt/paddleocr-onnx`, PP-OCRv5 English).
pub const DEFAULT_ENGLISH_OCR_MODEL_ID: &str = "paddle-ocr-v5-english";

/// Default Chinese (Simplified + Traditional) recognition OCR model ID (`monkt/paddleocr-onnx`, PP-OCRv5 Chinese).
pub const DEFAULT_CHINESE_OCR_MODEL_ID: &str = "paddle-ocr-v5-chinese";

/// Default primary balanced local translation model ID (`tencent/Hy-MT3-7B-GGUF`, Q4_K_M, Apache-2.0).
pub const DEFAULT_TRANSLATION_MODEL_ID: &str = "hy-mt3-7b-q4-k-m";

/// Default fast lightweight local translation model ID (`tencent/Hy-MT3-1.8B-GGUF`, Q4_K_M, Apache-2.0).
pub const FAST_TRANSLATION_MODEL_ID: &str = "hy-mt3-1.8b-q4-k-m";

/// Alternative general-purpose context/editing LLM ID (`unsloth/Qwen3.5-9B-GGUF`, Q4_K_M, Apache-2.0).
pub const ALT_TRANSLATION_QWEN_MODEL_ID: &str = "qwen3.5-9b-q4-k-m";

/// Default primary manga AI inpainting model ID (`ogkalu/lama-manga-onnx-dynamic`, FP32, Apache-2.0).
pub const DEFAULT_INPAINTING_MODEL_ID: &str = "lama-manga-dynamic-fp32";

const BUILTIN_MANIFESTS: &[&str] = &[
    include_str!("../../../manifests/models/comic-text-bubble-rtdetr-v2-fp32.json"),
    include_str!("../../../manifests/models/comic-text-bubble-rtdetr-int8.json"),
    include_str!("../../../manifests/models/comic-text-bubble-v4-small-int8.json"),
    include_str!("../../../manifests/models/comic-text-mask-fp32.json"),
    include_str!("../../../manifests/models/comic-text-mask-distill-int8.json"),
    include_str!("../../../manifests/models/manga-ocr-base-onnx.json"),
    include_str!("../../../manifests/models/manga-ocr-2025-onnx.json"),
    include_str!("../../../manifests/models/paddle-ocr-v5-korean.json"),
    include_str!("../../../manifests/models/paddle-ocr-v5-english.json"),
    include_str!("../../../manifests/models/paddle-ocr-v5-chinese.json"),
    include_str!("../../../manifests/models/hy-mt3-1.8b-q4-k-m.json"),
    include_str!("../../../manifests/models/hy-mt3-7b-q4-k-m.json"),
    include_str!("../../../manifests/models/qwen3.5-9b-q4-k-m.json"),
    include_str!("../../../manifests/models/lama-manga-dynamic-fp32.json"),
];

/// In-memory catalog of validated trusted model manifests.
#[derive(Debug, Clone)]
pub struct ModelRegistry {
    manifests: BTreeMap<String, ModelManifest>,
}

impl ModelRegistry {
    /// Loads the built-in trusted manifests bundled with the application.
    pub fn load_builtin() -> ModelResult<Self> {
        let mut manifests = BTreeMap::new();
        for raw in BUILTIN_MANIFESTS {
            let manifest = ModelManifest::from_json_str(raw)?;
            manifests.insert(manifest.model_id.clone(), manifest);
        }
        Ok(Self { manifests })
    }

    /// Loads built-in manifests plus any additional `.json` manifests from `dir`.
    pub fn load_with_extra_dir(dir: &Path) -> ModelResult<Self> {
        let mut registry = Self::load_builtin()?;
        if dir.is_dir() {
            let entries = std::fs::read_dir(dir).map_err(|err| ModelError::io(dir, err))?;
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    let raw =
                        std::fs::read_to_string(&path).map_err(|err| ModelError::io(&path, err))?;
                    let manifest = ModelManifest::from_json_str(&raw)?;
                    registry
                        .manifests
                        .insert(manifest.model_id.clone(), manifest);
                }
            }
        }
        Ok(registry)
    }

    /// Registers a validated manifest programmatically (useful in tests).
    pub fn register(&mut self, manifest: ModelManifest) -> ModelResult<()> {
        manifest.validate()?;
        self.manifests.insert(manifest.model_id.clone(), manifest);
        Ok(())
    }

    /// Lists all registered manifests sorted deterministically by `model_id`.
    #[must_use]
    pub fn list(&self) -> Vec<&ModelManifest> {
        self.manifests.values().collect()
    }

    /// Looks up a manifest by exact `model_id`, returning available IDs on error.
    pub fn get(&self, model_id: &str) -> ModelResult<&ModelManifest> {
        self.manifests.get(model_id).ok_or_else(|| {
            let available = self
                .manifests
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            ModelError::UnknownModel {
                model_id: model_id.to_owned(),
                available,
            }
        })
    }
}
