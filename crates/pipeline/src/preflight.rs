//! Offline-safe model, font, runtime, and hardware preflight verification (Phase H).
//!
//! Never loads heavy AI models into VRAM during preflight, never triggers automatic downloads,
//! and treats LaMa inpainting as lazy-optional unless strictly required by `CleaningMode::AiOnly`.

use std::collections::BTreeSet;
use std::path::Path;

use ruhmanga_cleaner::CleaningMode;
use ruhmanga_core::collect_system_information;
use ruhmanga_inference::{RuntimeConfig, collect_runtime_information};
use ruhmanga_models::{
    DEFAULT_CHINESE_OCR_MODEL_ID, DEFAULT_ENGLISH_OCR_MODEL_ID, DEFAULT_JAPANESE_OCR_MODEL_ID,
    DEFAULT_KOREAN_OCR_MODEL_ID, ModelRegistry, ModelStorage,
};
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_translation::collect_local_runtime_info;
use ruhmanga_typesetting::FontManager;

use crate::config::PipelineConfig;
use crate::stage::PipelineStage;
use crate::types::{PIPELINE_SCHEMA_VERSION, PreflightCheckItem, PreflightReport};

/// Runs comprehensive preflight checks without allocating VRAM or starting `llama-server`.
///
/// `stages_needed` allows resume/incremental runs to skip runtime/model checks for stages
/// already satisfied by verified checkpoints or cache!
pub fn run_preflight(
    config: &PipelineConfig,
    registry: &ModelRegistry,
    storage: &ModelStorage,
    runtime_config: &RuntimeConfig,
    stages_needed: &BTreeSet<PipelineStage>,
    _workspace_dir: &Path,
) -> PreflightReport {
    let hw = collect_system_information();
    let rt = collect_runtime_information(&hw, runtime_config);

    let mut checks = Vec::new();
    let mut blocking_issues = Vec::new();
    let mut warnings = Vec::new();

    let need_vision_ort = stages_needed.contains(&PipelineStage::Detect)
        || stages_needed.contains(&PipelineStage::Segment)
        || stages_needed.contains(&PipelineStage::Recognize)
        || (stages_needed.contains(&PipelineStage::Clean)
            && config.cleaner.mode == CleaningMode::AiOnly);

    // 1. ONNX Runtime readiness (only required if any vision ONNX stage will run).
    if need_vision_ort {
        let ort_ready = rt.onnxruntime_loaded;
        let remediation = if ort_ready {
            None
        } else {
            Some(
                "Place official onnxruntime.dll under `runtime/` or pass `--runtime-path`."
                    .to_owned(),
            )
        };
        if !ort_ready {
            blocking_issues
                .push("ONNX Runtime library (`onnxruntime.dll`) is not available.".to_owned());
        }
        checks.push(PreflightCheckItem {
            component: "onnx_runtime".to_owned(),
            required: true,
            ready: ort_ready,
            status: if ort_ready {
                "READY".to_owned()
            } else {
                "MISSING".to_owned()
            },
            detail: format!(
                "version={} cpu_ep={:?} cuda_ep={:?}",
                rt.onnxruntime_version.as_deref().unwrap_or("unavailable"),
                rt.cpu_provider.state,
                rt.cuda_provider.state
            ),
            remediation,
        });
    }

    // 2. Detection model check.
    if stages_needed.contains(&PipelineStage::Detect) {
        check_model_manifest(
            "detection_model",
            &config.detection_model_id,
            true,
            registry,
            storage,
            &mut checks,
            &mut blocking_issues,
            &mut warnings,
        );
    }

    // 3. Segmentation model check.
    if stages_needed.contains(&PipelineStage::Segment) {
        check_model_manifest(
            "segmentation_model",
            &config.segmentation_model_id,
            true,
            registry,
            storage,
            &mut checks,
            &mut blocking_issues,
            &mut warnings,
        );
    }

    // 4. Required OCR model(s) based on source_language.
    if stages_needed.contains(&PipelineStage::Recognize) {
        let ocr_ids = required_ocr_model_ids(config);
        for mid in ocr_ids {
            check_model_manifest(
                &format!("ocr_model:{mid}"),
                &mid,
                true,
                registry,
                storage,
                &mut checks,
                &mut blocking_issues,
                &mut warnings,
            );
        }
    }

    // 5. Translation runtime (llama.cpp) + GGUF model check.
    if stages_needed.contains(&PipelineStage::Translate) {
        let llama_info =
            collect_local_runtime_info(config.translation.runtime.executable_path.as_deref());
        let llama_ready = llama_info.installed;
        if !llama_ready {
            blocking_issues.push(
                "Local `llama-server` executable not found under `runtime/` or configured path."
                    .to_owned(),
            );
        }
        checks.push(PreflightCheckItem {
            component: "llama_cpp_runtime".to_owned(),
            required: true,
            ready: llama_ready,
            status: if llama_ready {
                "READY".to_owned()
            } else {
                "MISSING".to_owned()
            },
            detail: format!(
                "installed={} version={} cuda_backend={}",
                llama_info.installed,
                llama_info.version_banner.as_deref().unwrap_or("unknown"),
                llama_info.cuda_backend_present
            ),
            remediation: if llama_ready {
                None
            } else {
                Some("Install pinned official llama.cpp release under `runtime/`.".to_owned())
            },
        });

        let tr_model_id = config.translation.effective_model_id().to_owned();
        check_model_manifest(
            "translation_model",
            &tr_model_id,
            true,
            registry,
            storage,
            &mut checks,
            &mut blocking_issues,
            &mut warnings,
        );
    }

    // 6. LaMa cleaner model: LAZY-OPTIONAL in Auto/Classical modes, REQUIRED only in AiOnly!
    let lama_required = stages_needed.contains(&PipelineStage::Clean)
        && config.cleaner.mode == CleaningMode::AiOnly;
    if stages_needed.contains(&PipelineStage::Clean) {
        check_model_manifest(
            "cleaner_lama_model",
            &config.cleaner.inpainting.model_id,
            lama_required,
            registry,
            storage,
            &mut checks,
            &mut blocking_issues,
            &mut warnings,
        );
    }

    // 7. Turkish font package readiness (Typesetting).
    if stages_needed.contains(&PipelineStage::Typeset) {
        match FontManager::initialize(
            config.typesetting.custom_fonts_dir.as_deref(),
            config.typesetting.include_system_fonts,
        ) {
            Ok(fm) => {
                let tr_count = fm
                    .list_fonts()
                    .into_iter()
                    .filter(|f| f.coverage.turkish_core_complete)
                    .count();
                let ok = tr_count > 0;
                if !ok {
                    blocking_issues.push(
                        "No Turkish-complete font found in bundled or custom directories."
                            .to_owned(),
                    );
                }
                checks.push(PreflightCheckItem {
                    component: "turkish_fonts".to_owned(),
                    required: true,
                    ready: ok,
                    status: if ok {
                        "READY".to_owned()
                    } else {
                        "MISSING".to_owned()
                    },
                    detail: format!("{tr_count} Turkish-complete font face(s) ready"),
                    remediation: if ok {
                        None
                    } else {
                        Some(
                            "Ensure `assets/fonts/` starter pack is present or pass `--fonts-dir`."
                                .to_owned(),
                        )
                    },
                });
            }
            Err(err) => {
                blocking_issues.push(format!("Font initialization failed: {err}"));
                checks.push(PreflightCheckItem {
                    component: "turkish_fonts".to_owned(),
                    required: true,
                    ready: false,
                    status: "ERROR".to_owned(),
                    detail: err.to_string(),
                    remediation: Some("Verify `assets/fonts/manifest.json` integrity.".to_owned()),
                });
            }
        }
    }

    let first_gpu = hw.gpus.first();
    let vram_total = first_gpu.and_then(|g| g.vram_total_bytes);
    let vram_avail = first_gpu.and_then(|g| match (g.vram_total_bytes, g.vram_used_bytes) {
        (Some(t), Some(u)) => Some(t.saturating_sub(u)),
        _ => None,
    });

    let ready_to_run = blocking_issues.is_empty();
    PreflightReport {
        schema_version: PIPELINE_SCHEMA_VERSION,
        ready_to_run,
        offline_ready: ready_to_run,
        requested_device: format!("{:?}", config.compute_device),
        host_ram_total_bytes: hw.memory.total_bytes.unwrap_or(0),
        host_ram_available_bytes: hw.memory.available_bytes.unwrap_or(0),
        host_vram_total_bytes: vram_total,
        host_vram_available_bytes: vram_avail,
        free_disk_space_bytes: None,
        lama_policy_note: "LaMa inpainting is loaded lazily only when a non-solid/complex authorized region requires AI inpainting; solid-fill & classical pages run without loading LaMa.".to_owned(),
        checks,
        blocking_issues,
        warnings,
    }
}

#[allow(clippy::too_many_arguments)]
fn check_model_manifest(
    component: &str,
    model_id: &str,
    required: bool,
    registry: &ModelRegistry,
    storage: &ModelStorage,
    checks: &mut Vec<PreflightCheckItem>,
    blocking_issues: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let manifest = match registry.get(model_id) {
        Ok(m) => m,
        Err(err) => {
            let msg = format!("Model `{model_id}` not found in trusted registry: {err}");
            if required {
                blocking_issues.push(msg.clone());
            } else {
                warnings.push(msg.clone());
            }
            checks.push(PreflightCheckItem {
                component: component.to_owned(),
                required,
                ready: false,
                status: "UNKNOWN_MODEL".to_owned(),
                detail: msg,
                remediation: Some(
                    "Run `ruhmanga models list` to inspect registered model IDs.".to_owned(),
                ),
            });
            return;
        }
    };

    // Offline verification check via existing `ModelStorage` (uses verified receipt or checks presence).
    match storage.resolve_verified_primary_path(manifest) {
        Ok(path) => {
            checks.push(PreflightCheckItem {
                component: component.to_owned(),
                required,
                ready: true,
                status: "VERIFIED".to_owned(),
                detail: format!(
                    "model_id={} rev={} path={}",
                    manifest.model_id,
                    &manifest.revision[..12.min(manifest.revision.len())],
                    path.display()
                ),
                remediation: None,
            });
        }
        Err(err) => {
            let cmd = format!("ruhmanga models download --id {model_id}");
            let msg = format!("Model `{model_id}` missing or unverified: {err}");
            if required {
                blocking_issues.push(msg.clone());
            } else {
                warnings.push(format!(
                    "Optional/lazy model `{model_id}` not installed (will only fail if a complex region requires AI inpainting): {cmd}"
                ));
            }
            checks.push(PreflightCheckItem {
                component: component.to_owned(),
                required,
                ready: false,
                status: if required {
                    "MISSING".to_owned()
                } else {
                    "OPTIONAL_NOT_INSTALLED".to_owned()
                },
                detail: msg,
                remediation: Some(cmd),
            });
        }
    }
}

#[must_use]
pub fn required_ocr_model_ids(config: &PipelineConfig) -> Vec<String> {
    if let Some(ref explicit) = config.ocr.model_id_override {
        return vec![explicit.clone()];
    }
    match config.source_language {
        OcrLanguage::Japanese => vec![DEFAULT_JAPANESE_OCR_MODEL_ID.to_owned()],
        OcrLanguage::Korean => vec![DEFAULT_KOREAN_OCR_MODEL_ID.to_owned()],
        OcrLanguage::ChineseSimplified | OcrLanguage::ChineseTraditional => {
            vec![DEFAULT_CHINESE_OCR_MODEL_ID.to_owned()]
        }
        OcrLanguage::English => vec![DEFAULT_ENGLISH_OCR_MODEL_ID.to_owned()],
        OcrLanguage::Auto => vec![
            DEFAULT_ENGLISH_OCR_MODEL_ID.to_owned(),
            DEFAULT_KOREAN_OCR_MODEL_ID.to_owned(),
            DEFAULT_CHINESE_OCR_MODEL_ID.to_owned(),
            DEFAULT_JAPANESE_OCR_MODEL_ID.to_owned(),
        ],
    }
}
