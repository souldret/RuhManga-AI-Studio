//! Dynamic resource budgets (distinguishing OS-enforced hard limits from advisory budgets),
//! memory pressure classification, and coordinated CPU thread budgeting.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::hardware::ExtendedHardwareInfo;
use crate::telemetry::{MeasurementState, TelemetrySample};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// Validation errors for `ResourceBudget`.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BudgetValidationError {
    #[error("invalid resource budget: {0}")]
    Invalid(String),
}

/// Memory pressure levels evaluated from real telemetry against configured reserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPressureLevel {
    Normal,
    Moderate,
    High,
    Critical,
    Unknown,
}

/// Coordinated CPU thread allocation preventing oversubscription across Rayon, ONNX Runtime,
/// `llama.cpp`, and image encoding/decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuThreadBudget {
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub onnx_intra_op_threads: usize,
    pub onnx_inter_op_threads: usize,
    pub llama_cpp_threads: usize,
    pub rayon_worker_threads: usize,
    pub background_io_threads: usize,
}

impl CpuThreadBudget {
    /// Computes a balanced, oversubscription-free thread budget from host core counts.
    #[must_use]
    pub fn for_host(
        physical_cores: Option<usize>,
        logical_cores: Option<usize>,
        max_threads: usize,
    ) -> Self {
        let logical = logical_cores.unwrap_or(4).max(1);
        let physical = physical_cores
            .unwrap_or((logical / 2).max(1))
            .clamp(1, logical);
        let cap = max_threads.max(1).min(logical);

        // ONNX Runtime Conv/MatMul kernels perform best near physical core count (avoiding SMT thrash)
        // while leaving headroom for the OS, UI, and IPC I/O threads.
        let ort_intra = physical.min(cap).max(1);
        let ort_inter = 1;
        // llama.cpp CPU decoding also favors physical cores (leaving 1 logical thread free on <=8C hosts).
        let llama_threads = if physical > 2 {
            (physical - 1).min(cap).max(1)
        } else {
            physical.min(cap).max(1)
        };
        let rayon_threads = physical.min(cap).max(1);

        Self {
            physical_cores: physical,
            logical_cores: logical,
            onnx_intra_op_threads: ort_intra,
            onnx_inter_op_threads: ort_inter,
            llama_cpp_threads: llama_threads,
            rayon_worker_threads: rayon_threads,
            background_io_threads: 1,
        }
    }
}

/// Unified resource budget separating OS-enforced **hard limits** from **advisory budgets**.
///
/// Important semantics:
/// - `onnx_cuda_arena_limit_bytes` maps to ONNX Runtime `gpu_mem_limit`, which bounds only the
///   CUDA EP memory arena — NOT total VRAM (model weights, CUDA context, cuDNN workspace still
///   allocate outside the arena).
/// - `maximum_worker_committed_memory_bytes` maps to Windows `JOB_OBJECT_LIMIT_PROCESS_MEMORY`
///   when Job Objects are enabled (committed virtual bytes, NOT physical working set or VRAM).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudget {
    /// Advisory ceiling on RuhManga system RAM consumption.
    pub maximum_system_memory_usage_bytes: u64,
    /// Minimum free system RAM reserve kept for Windows desktop & user apps.
    pub minimum_available_system_memory_bytes: u64,
    /// Optional OS-enforced Windows Job Object committed memory limit for the vision worker.
    pub maximum_worker_committed_memory_bytes: Option<u64>,
    /// Advisory ceiling on simultaneously resident AI model footprints.
    pub maximum_estimated_model_memory_bytes: u64,
    /// Advisory GPU VRAM budget for RuhManga models (always leaves desktop reserve).
    pub maximum_gpu_memory_budget_bytes: u64,
    /// Minimum free VRAM reserve kept for Windows DWM, browsers, and CUDA driver overhead.
    pub minimum_free_vram_reserve_bytes: u64,
    /// Optional advisory ONNX Runtime CUDA arena limit (`gpu_mem_limit`).
    pub onnx_cuda_arena_limit_bytes: Option<u64>,
    /// Maximum heavy GPU models allowed resident concurrently (default: `1` conservative).
    pub maximum_active_gpu_models: usize,
    /// Maximum CPU threads usable by compute pools.
    pub maximum_cpu_threads: usize,
    /// Maximum concurrent pipeline jobs.
    pub maximum_concurrent_jobs: usize,
    /// Maximum concurrent heavy inference requests (default: `1`).
    pub maximum_concurrent_inference_requests: usize,
    /// Bounded pending queue capacity for backpressure.
    pub maximum_pending_tasks: usize,
    /// Hard upper bound on a single tensor allocation.
    pub maximum_tensor_bytes: u64,
    /// Hard upper bound on single image pixel count (`100 MP` supports `1080 × 50,000` webtoons).
    pub maximum_inference_pixels: u64,
    /// Maximum adaptive batch size candidate (models with fixed batch=1 always run at batch=1).
    pub maximum_batch_size: usize,
    /// Maximum translation context window tokens requested from `llama-server`.
    pub maximum_translation_context: u32,
    /// Hard upper bound on a single IPC message frame.
    pub maximum_ipc_message_bytes: usize,
}

impl ResourceBudget {
    /// Derives a safe hardware-calibrated default budget from real host specs.
    #[must_use]
    pub fn from_hardware(hw: &ExtendedHardwareInfo) -> Self {
        let total_ram = hw.system.memory.total_bytes.unwrap_or(8 * GIB);
        let ram_reserve = (2 * GIB).min(total_ram / 4).max(512 * MIB);
        let max_sys_ram = total_ram.saturating_sub(ram_reserve).max(2 * GIB);

        let total_vram = hw
            .extended_gpus
            .first()
            .and_then(|g| g.vram_total_bytes)
            .or_else(|| hw.system.gpus.first().and_then(|g| g.vram_total_bytes))
            .unwrap_or(0);
        let vram_reserve = if total_vram >= 8 * GIB {
            1536 * MIB
        } else if total_vram >= 4 * GIB {
            1024 * MIB
        } else if total_vram > 0 {
            512 * MIB
        } else {
            0
        };
        let max_gpu_budget = total_vram.saturating_sub(vram_reserve);
        let arena_limit = if max_gpu_budget >= 2 * GIB {
            Some(max_gpu_budget.saturating_sub(512 * MIB))
        } else {
            None
        };

        let logical = hw.system.cpu.logical_processors.unwrap_or(4).max(1);
        let physical = hw
            .system
            .cpu
            .physical_cores
            .unwrap_or((logical / 2).max(1))
            .max(1);

        Self {
            maximum_system_memory_usage_bytes: max_sys_ram,
            minimum_available_system_memory_bytes: ram_reserve,
            maximum_worker_committed_memory_bytes: Some((max_sys_ram).clamp(2 * GIB, 8 * GIB)),
            maximum_estimated_model_memory_bytes: (max_sys_ram / 2).max(2 * GIB),
            maximum_gpu_memory_budget_bytes: max_gpu_budget,
            minimum_free_vram_reserve_bytes: vram_reserve,
            onnx_cuda_arena_limit_bytes: arena_limit,
            maximum_active_gpu_models: 1,
            maximum_cpu_threads: physical.min(logical),
            maximum_concurrent_jobs: 1,
            maximum_concurrent_inference_requests: 1,
            maximum_pending_tasks: 16,
            maximum_tensor_bytes: 512 * MIB,
            maximum_inference_pixels: 100_000_000,
            maximum_batch_size: 4,
            maximum_translation_context: if total_vram >= 10 * GIB || total_ram >= 14 * GIB {
                4096
            } else {
                2048
            },
            maximum_ipc_message_bytes: 4 * 1024 * 1024,
        }
    }

    /// Low-memory conservative budget suitable for 8 GB RAM / <= 4 GB VRAM or tight multitasking.
    #[must_use]
    pub fn low_memory(hw: &ExtendedHardwareInfo) -> Self {
        let mut b = Self::from_hardware(hw);
        b.maximum_estimated_model_memory_bytes =
            (2 * GIB).min(b.maximum_estimated_model_memory_bytes);
        b.maximum_active_gpu_models = 1;
        b.maximum_batch_size = 1;
        b.maximum_pending_tasks = 4;
        b.maximum_translation_context = 2048;
        b.maximum_cpu_threads = b.maximum_cpu_threads.clamp(1, 4);
        b.maximum_worker_committed_memory_bytes = Some(3 * GIB);
        b
    }

    /// High-performance budget for >= 12 GB VRAM / >= 16 GB RAM hosts (still keeping desktop reserve).
    #[must_use]
    pub fn high_performance(hw: &ExtendedHardwareInfo) -> Self {
        let mut b = Self::from_hardware(hw);
        let logical = hw.system.cpu.logical_processors.unwrap_or(4).max(1);
        b.maximum_cpu_threads = logical.saturating_sub(2).max(b.maximum_cpu_threads);
        b.maximum_pending_tasks = 32;
        b.maximum_batch_size = 8;
        b.maximum_translation_context = 4096;
        b
    }

    /// Validates budget invariants and rejects invalid zero/overflow parameters.
    pub fn validate(&self) -> Result<(), BudgetValidationError> {
        if self.maximum_system_memory_usage_bytes == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_system_memory_usage_bytes must be > 0".to_owned(),
            ));
        }
        if self.maximum_cpu_threads == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_cpu_threads must be >= 1".to_owned(),
            ));
        }
        if self.maximum_concurrent_jobs == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_concurrent_jobs must be >= 1".to_owned(),
            ));
        }
        if self.maximum_concurrent_inference_requests == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_concurrent_inference_requests must be >= 1".to_owned(),
            ));
        }
        if self.maximum_pending_tasks == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_pending_tasks must be >= 1".to_owned(),
            ));
        }
        if self.maximum_tensor_bytes < 4 * MIB {
            return Err(BudgetValidationError::Invalid(
                "maximum_tensor_bytes must be >= 4 MiB".to_owned(),
            ));
        }
        if self.maximum_inference_pixels == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_inference_pixels must be > 0".to_owned(),
            ));
        }
        if self.maximum_batch_size == 0 {
            return Err(BudgetValidationError::Invalid(
                "maximum_batch_size must be >= 1".to_owned(),
            ));
        }
        if self.maximum_translation_context < 512 {
            return Err(BudgetValidationError::Invalid(
                "maximum_translation_context must be >= 512".to_owned(),
            ));
        }
        if self.maximum_ipc_message_bytes < 64 * 1024 {
            return Err(BudgetValidationError::Invalid(
                "maximum_ipc_message_bytes must be >= 64 KiB".to_owned(),
            ));
        }
        Ok(())
    }

    /// Evaluates current system RAM and GPU VRAM pressure against this budget's reserves.
    #[must_use]
    pub fn evaluate_memory_pressure(&self, sample: &TelemetrySample) -> MemoryPressureLevel {
        if sample.ram_state != MeasurementState::Measured {
            return MemoryPressureLevel::Unknown;
        }
        let Some(avail_ram) = sample.available_ram_bytes else {
            return MemoryPressureLevel::Unknown;
        };

        let ram_level = if avail_ram < self.minimum_available_system_memory_bytes / 2 {
            MemoryPressureLevel::Critical
        } else if avail_ram < self.minimum_available_system_memory_bytes {
            MemoryPressureLevel::High
        } else if avail_ram < self.minimum_available_system_memory_bytes.saturating_mul(2) {
            MemoryPressureLevel::Moderate
        } else {
            MemoryPressureLevel::Normal
        };

        let gpu_level = if self.minimum_free_vram_reserve_bytes > 0
            && let Some(free_vram) = sample.primary_gpu_free_vram_bytes()
        {
            if free_vram < self.minimum_free_vram_reserve_bytes / 2 {
                MemoryPressureLevel::Critical
            } else if free_vram < self.minimum_free_vram_reserve_bytes {
                MemoryPressureLevel::High
            } else if free_vram < self.minimum_free_vram_reserve_bytes.saturating_mul(2) {
                MemoryPressureLevel::Moderate
            } else {
                MemoryPressureLevel::Normal
            }
        } else {
            MemoryPressureLevel::Normal
        };

        ram_level.max(gpu_level)
    }

    /// Computes a coordinated `CpuThreadBudget` constrained by `self.maximum_cpu_threads`.
    #[must_use]
    pub fn cpu_thread_budget(&self, hw: &ExtendedHardwareInfo) -> CpuThreadBudget {
        CpuThreadBudget::for_host(
            hw.system.cpu.physical_cores,
            hw.system.cpu.logical_processors,
            self.maximum_cpu_threads,
        )
    }
}
