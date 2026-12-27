//! Phase AG release-mode benchmark harness for `ruhmanga-translation`.
//!
//! Run with:
//! `cargo run --release --locked -p ruhmanga-translation --example translation_bench`

use std::time::Instant;

use ruhmanga_core::collect_system_information;
use ruhmanga_models::{
    DEFAULT_TRANSLATION_MODEL_ID, FAST_TRANSLATION_MODEL_ID, ModelRegistry, ModelStatus,
    ModelStorage,
};
use ruhmanga_translation::{
    GenerationSettings, Glossary, GlossaryEntry, GlossaryTermType, LocalRuntimeConfig,
    OcrInputDocument, OcrInputImageIdentity, OcrInputLanguageSummary, OcrInputRegion,
    TranslationConfig, TranslationDevice, TranslationEngine, TranslationLanguage,
    TranslationPreset, TranslationProfile,
};
use sysinfo::{Pid, ProcessesToUpdate, System};

fn current_rss_mib() -> f64 {
    let mut sys = System::new();
    let pid = Pid::from_u32(std::process::id());
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    sys.process(pid)
        .map(|p| (p.memory() as f64) / (1024.0 * 1024.0))
        .unwrap_or(0.0)
}

fn current_vram_used_mib() -> Option<f64> {
    let info = collect_system_information();
    info.gpus
        .first()
        .and_then(|g| g.vram_used_bytes)
        .map(|b| (b as f64) / (1024.0 * 1024.0))
}

fn build_synthetic_ocr_doc(count: usize) -> OcrInputDocument {
    let lines = [
        "지금 당장 가야 해!",
        "여기가 던전 입구야.",
        "시스템 알림: 레벨이 99로 상승했습니다!",
        "조심해! 뒤에 적이 있어!",
        "절대 포기하지 마!",
        "무림맹의 명령을 따르라.",
        "HP +500 회복되었습니다.",
        "내 이름은 진우다.",
        "시간이 별로 없어!",
        "최강의 스킬을 발동한다!",
    ];
    let mut regions = Vec::with_capacity(count);
    for i in 0..count {
        let txt = lines[i % lines.len()];
        regions.push(OcrInputRegion {
            ocr_region_id: format!("ocr-{:04}", i + 1),
            source_detection_id: format!("region-{:04}", i + 1),
            source_segmentation_id: None,
            parent_bubble_id: None,
            source_class: "text_in_bubble".to_owned(),
            status: "recognized".to_owned(),
            requested_language: "korean".to_owned(),
            effective_language: "korean".to_owned(),
            raw_text: txt.to_owned(),
            normalized_text: txt.to_owned(),
            quality: None,
            reading_order_index: Some(i),
            error: None,
        });
    }
    OcrInputDocument {
        schema_version: 1,
        image: OcrInputImageIdentity {
            width: 1080,
            height: 6000,
            pixel_format: "rgb8".to_owned(),
            image_fingerprint_sha256: "b".repeat(64),
            detection_fingerprint_verified: true,
        },
        language: OcrInputLanguageSummary {
            requested: "korean".to_owned(),
            effective: "korean".to_owned(),
        },
        regions,
    }
}

fn bench_model(
    reg: &ModelRegistry,
    storage: &ModelStorage,
    model_id: &str,
    device: TranslationDevice,
) -> Result<(), Box<dyn std::error::Error>> {
    let manifest = reg.get(model_id)?;
    if storage.inspect_status(manifest) != ModelStatus::Verified {
        println!("\n[SKIP] Model `{model_id}` not installed/verified locally.");
        return Ok(());
    }

    let vram_before = current_vram_used_mib();
    let cfg = TranslationConfig {
        device,
        preset: TranslationPreset::Balanced,
        profile: TranslationProfile::Murim,
        model_id: Some(model_id.to_owned()),
        source_language: TranslationLanguage::Korean,
        target_language: TranslationLanguage::Turkish,
        generation: GenerationSettings {
            temperature: 0.0,
            seed: Some(42),
            max_output_tokens: 160,
            ..GenerationSettings::default()
        },
        runtime: LocalRuntimeConfig {
            context_size: 4096,
            ..LocalRuntimeConfig::default()
        },
        use_cache: true,
        cache_dir: Some(std::env::temp_dir().join(format!(
            "ruhmanga_bench_cache_{model_id}_{}_{}",
            device.as_str(),
            std::process::id()
        ))),
        max_retries_per_unit: 0,
        ..TranslationConfig::default()
    };

    let mut engine = TranslationEngine::start_local(reg.clone(), storage.clone(), cfg)?;
    let sum = engine.model_summary();
    let vram_after = current_vram_used_mib();
    println!(
        "\n=== Model: {} ({}) | requested={} effective={} gpu_layers={:?} ===",
        sum.id,
        sum.quantization.as_deref().unwrap_or("?"),
        device.as_str(),
        sum.effective_device,
        sum.gpu_layers_offloaded
    );
    println!(
        "    VRAM before={:?} MiB | after={:?} MiB | host proc RSS={:.1} MiB",
        vram_before.map(|v| (v * 10.0).round() / 10.0),
        vram_after.map(|v| (v * 10.0).round() / 10.0),
        current_rss_mib()
    );

    let glossary = Glossary {
        schema_version: 1,
        series_id: "bench".to_owned(),
        entries: vec![GlossaryEntry {
            source: "무림맹".to_owned(),
            target: "Murim İttifakı".to_owned(),
            language: Some(TranslationLanguage::Korean),
            locked: true,
            term_type: GlossaryTermType::Organization,
            case_sensitive: false,
            context_note: None,
        }],
    };

    // 1. Cold single unit + warm 10 units + cache hit 10 units + 25 units
    for count in [1usize, 10, 25] {
        let doc = build_synthetic_ocr_doc(count);
        let t0 = Instant::now();
        let res = engine.translate_ocr_document(&doc, Some(&glossary), None)?;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let tpm = if elapsed_ms > 0.0 {
            (count as f64) / (elapsed_ms / 60_000.0)
        } else {
            0.0
        };
        let tok_s = if res.timing_ms.inference_ms > 0.0 {
            (res.statistics.total_tokens.completion_tokens as f64)
                / (res.timing_ms.inference_ms / 1000.0)
        } else {
            0.0
        };
        println!(
            "    {:>2} units: total={:.1}ms ({:.1}ms/unit, {:.1} tr/min) | tokens={}/{} ({:.1} gen tok/s) | cache_hits={}",
            count,
            elapsed_ms,
            elapsed_ms / (count as f64),
            tpm,
            res.statistics.total_tokens.prompt_tokens,
            res.statistics.total_tokens.completion_tokens,
            tok_s,
            res.statistics.cache_hits
        );
    }

    // Immediate cache-hit re-run on 25 units:
    let doc25 = build_synthetic_ocr_doc(25);
    let t_cache = Instant::now();
    let res_cached = engine.translate_ocr_document(&doc25, Some(&glossary), None)?;
    println!(
        "    25 units (100% cache hit): total={:.2}ms | cache_hits={}/25",
        t_cache.elapsed().as_secs_f64() * 1000.0,
        res_cached.statistics.cache_hits
    );

    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let reg = ModelRegistry::load_builtin()?;
    let storage = ModelStorage::resolve(None)?;
    println!("=== RuhManga Task 007 Release Translation Benchmarks ===");
    bench_model(
        &reg,
        &storage,
        FAST_TRANSLATION_MODEL_ID,
        TranslationDevice::Cpu,
    )?;
    bench_model(
        &reg,
        &storage,
        FAST_TRANSLATION_MODEL_ID,
        TranslationDevice::Cuda,
    )?;
    bench_model(
        &reg,
        &storage,
        DEFAULT_TRANSLATION_MODEL_ID,
        TranslationDevice::Cuda,
    )?;
    Ok(())
}
