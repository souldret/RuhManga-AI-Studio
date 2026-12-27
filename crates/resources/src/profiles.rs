//! Hardware-aware performance profiles decoupled from Task 010 quality presets.
//!
//! Quality presets (`Fast`, `Balanced`, `Accurate`) control translation/visual quality choices;
//! `HardwareProfile` controls *how* that workload executes on the host (device placement,
//! thread budgets, session retention, worker isolation, and conservative reserves).

use serde::{Deserialize, Serialize};

use crate::budget::{CpuThreadBudget, ResourceBudget};
use crate::hardware::ExtendedHardwareInfo;
use crate::telemetry::TelemetrySample;

const GIB: u64 = 1024 * 1024 * 1024;

/// Hardware execution profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HardwareProfile {
    #[default]
    Auto,
    CpuOnly,
    LowMemory,
    Balanced,
    HighPerformance,
    Custom,
}

impl std::fmt::Display for HardwareProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Auto => "auto",
            Self::CpuOnly => "cpu-only",
            Self::LowMemory => "low-memory",
            Self::Balanced => "balanced",
            Self::HighPerformance => "high-performance",
            Self::Custom => "custom",
        };
        f.write_str(s)
    }
}

/// Descriptive GPU VRAM tier (informational classification only — NOT a compatibility guarantee!).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VramClass {
    NoCompatibleGpu,
    Class4Gb,
    Class6Gb,
    Class8Gb,
    Class12Gb,
    Class16GbPlus,
}

impl VramClass {
    #[must_use]
    pub fn from_total_vram(total_vram_bytes: Option<u64>) -> Self {
        match total_vram_bytes {
            None | Some(0) => Self::NoCompatibleGpu,
            Some(b) if b < 5 * GIB => Self::Class4Gb,
            Some(b) if b < 7 * GIB => Self::Class6Gb,
            Some(b) if b < 10 * GIB => Self::Class8Gb,
            Some(b) if b < 15 * GIB => Self::Class12Gb,
            Some(_) => Self::Class16GbPlus,
        }
    }
}

/// Concrete hardware-calibrated execution recommendation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareRecommendation {
    pub requested_profile: HardwareProfile,
    pub effective_profile: HardwareProfile,
    pub vram_class: VramClass,
    pub available_ram_bytes: Option<u64>,
    pub available_vram_bytes: Option<u64>,
    pub recommended_vision_device: String,
    pub recommended_translation_device: String,
    pub keep_vision_worker_warm: bool,
    pub stop_translation_before_lama: bool,
    pub budget: ResourceBudget,
    pub thread_budget: CpuThreadBudget,
    pub rationale: Vec<String>,
    /// Advisory suggestions if selected quality model may exceed live free VRAM (never silently downgraded!).
    pub advisories: Vec<String>,
}

/// Resolves an effective hardware execution plan using ACTUAL *available* RAM and VRAM rather than
/// blind total hardware capacity.
#[must_use]
pub fn resolve_hardware_profile(
    hw: &ExtendedHardwareInfo,
    telemetry: &TelemetrySample,
    requested: HardwareProfile,
) -> HardwareRecommendation {
    let total_vram = telemetry
        .primary_gpu_total_vram_bytes()
        .or_else(|| hw.extended_gpus.first().and_then(|g| g.vram_total_bytes));
    let avail_vram = telemetry
        .primary_gpu_free_vram_bytes()
        .or_else(|| hw.extended_gpus.first().and_then(|g| g.vram_free_bytes));
    let avail_ram = telemetry
        .available_ram_bytes
        .or(hw.system.memory.available_bytes);
    let vram_class = VramClass::from_total_vram(total_vram);

    let mut rationale = Vec::new();
    let mut advisories = Vec::new();

    let effective_profile = match requested {
        HardwareProfile::Auto => {
            if !hw.cuda_readiness.gpu_detected {
                rationale.push(
                    "No compatible NVIDIA GPU detected -> selecting CpuOnly profile.".to_owned(),
                );
                HardwareProfile::CpuOnly
            } else if avail_ram.is_some_and(|r| r < 4 * GIB)
                || avail_vram.is_some_and(|v| v < 3 * GIB)
            {
                rationale.push(
                    "Live available RAM (<4 GiB) or available VRAM (<3 GiB) is constrained -> selecting LowMemory profile."
                        .to_owned(),
                );
                HardwareProfile::LowMemory
            } else if matches!(vram_class, VramClass::Class12Gb | VramClass::Class16GbPlus)
                && avail_vram.is_some_and(|v| v >= 7 * GIB)
                && avail_ram.is_some_and(|r| r >= 6 * GIB)
            {
                rationale.push(
                    "High available VRAM (>=7 GiB) and RAM (>=6 GiB) detected -> selecting Balanced profile with warm session reuse."
                        .to_owned(),
                );
                HardwareProfile::Balanced
            } else {
                rationale.push(
                    "Selecting Balanced hardware profile based on live available resources."
                        .to_owned(),
                );
                HardwareProfile::Balanced
            }
        }
        other => other,
    };

    let budget = match effective_profile {
        HardwareProfile::CpuOnly => {
            let mut b = ResourceBudget::from_hardware(hw);
            b.maximum_gpu_memory_budget_bytes = 0;
            b.onnx_cuda_arena_limit_bytes = None;
            b.maximum_active_gpu_models = 0;
            b
        }
        HardwareProfile::LowMemory => ResourceBudget::low_memory(hw),
        HardwareProfile::HighPerformance => ResourceBudget::high_performance(hw),
        HardwareProfile::Balanced | HardwareProfile::Auto | HardwareProfile::Custom => {
            ResourceBudget::from_hardware(hw)
        }
    };
    let thread_budget = budget.cpu_thread_budget(hw);

    // Vision models (ONNX Conv): ONLY recommend CUDA if cuDNN 9 + CUDA EP are actually present!
    let recommended_vision_device = if effective_profile == HardwareProfile::CpuOnly {
        "cpu".to_owned()
    } else if hw.cuda_readiness.onnx_vision_cuda_ready && avail_vram.is_some_and(|v| v >= 2 * GIB) {
        "auto".to_owned()
    } else {
        if hw.cuda_readiness.gpu_detected && !hw.cuda_readiness.cudnn9_available {
            rationale.push(
                "Avoiding futile ONNX CUDA init attempts because cuDNN 9 (cudnn64_9.dll) is absent on host; routing ONNX vision stages directly to CPU EP."
                    .to_owned(),
            );
        }
        "cpu".to_owned()
    };

    // Translation (llama.cpp): uses ggml-cuda without requiring cuDNN 9.
    let recommended_translation_device = if effective_profile == HardwareProfile::CpuOnly {
        "cpu".to_owned()
    } else if hw.cuda_readiness.llama_cpp_cuda_ready && avail_vram.is_some_and(|v| v >= 2 * GIB) {
        if avail_vram.is_some_and(|v| v < 6 * GIB) {
            advisories.push(
                "Available VRAM is below 6 GiB: Hy-MT3-1.8B fits fully in CUDA VRAM, whereas Hy-MT3-7B may require partial offload or CPU fallback (quality model is never silently downgraded)."
                    .to_owned(),
            );
        }
        "auto".to_owned()
    } else {
        "cpu".to_owned()
    };

    let keep_vision_worker_warm = effective_profile != HardwareProfile::LowMemory;
    let stop_translation_before_lama = true;

    HardwareRecommendation {
        requested_profile: requested,
        effective_profile,
        vram_class,
        available_ram_bytes: avail_ram,
        available_vram_bytes: avail_vram,
        recommended_vision_device,
        recommended_translation_device,
        keep_vision_worker_warm,
        stop_translation_before_lama,
        budget,
        thread_budget,
        rationale,
        advisories,
    }
}
