//! Thread-safe central GPU & CPU resource scheduler with RAII leases, bounded pending queue
//! backpressure, adaptive batch planning, and stage-specific adaptive tile planning.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::budget::{MemoryPressureLevel, ResourceBudget};
use crate::telemetry::TelemetrySample;

/// Priority classes for resource admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Background = 0,
    Normal = 1,
    Foreground = 2,
    Interactive = 3,
}

/// Device target requested by a resource request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestedExecutionDevice {
    Auto,
    Cpu,
    Cuda,
}

/// Explicit resource declaration submitted before executing an inference operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceRequest {
    pub request_id: String,
    pub stage_name: String,
    pub model_id: Option<String>,
    pub requested_device: RequestedExecutionDevice,
    pub estimated_ram_bytes: u64,
    pub estimated_vram_bytes: u64,
    pub estimated_tensor_bytes: u64,
    pub batch_size: usize,
    pub priority: TaskPriority,
    pub requires_gpu_slot: bool,
}

/// Admission outcome produced by `ResourceScheduler`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum AdmissionDecision {
    Admitted {
        reservation_id: u64,
        granted_device: RequestedExecutionDevice,
        granted_batch_size: usize,
    },
    Queued {
        queue_position: usize,
    },
    RequiresModelEviction {
        needed_vram_bytes: u64,
        needed_ram_bytes: u64,
    },
    RequiresSmallerBatch {
        recommended_batch_size: usize,
    },
    RequiresSmallerTile {
        reason: String,
    },
    RequiresDeviceFallback {
        target_device: RequestedExecutionDevice,
        reason: String,
    },
    Rejected {
        reason: String,
    },
}

/// Active resource reservation recorded inside the scheduler.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceReservation {
    pub reservation_id: u64,
    pub request_id: String,
    pub stage_name: String,
    pub model_id: Option<String>,
    pub device: RequestedExecutionDevice,
    pub reserved_ram_bytes: u64,
    pub reserved_vram_bytes: u64,
    pub gpu_slot_held: bool,
}

/// Errors returned by scheduler queue operations.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SchedulerError {
    #[error("scheduler queue is full ({capacity} pending tasks) — backpressure applied")]
    QueueFull { capacity: usize },
    #[error("scheduler lock poisoned")]
    LockPoisoned,
}

#[derive(Debug)]
struct SchedulerInner {
    budget: ResourceBudget,
    next_id: u64,
    active_reservations: HashMap<u64, ResourceReservation>,
    pending_queue: VecDeque<ResourceRequest>,
    total_admitted: u64,
    total_released: u64,
    total_rejected: u64,
    total_fallbacks: u64,
}

/// Thread-safe resource scheduler preventing concurrent double-booking of RAM/VRAM and
/// bounding active GPU slots and pending task queues.
#[derive(Debug, Clone)]
pub struct ResourceScheduler {
    inner: Arc<Mutex<SchedulerInner>>,
}

/// RAII lease releasing a `ResourceReservation` automatically on `Drop` (zero leaked reservations).
#[derive(Debug)]
pub struct ResourceLease {
    scheduler: ResourceScheduler,
    reservation: ResourceReservation,
    released: bool,
}

impl ResourceLease {
    #[must_use]
    pub fn reservation(&self) -> &ResourceReservation {
        &self.reservation
    }

    #[must_use]
    pub const fn reservation_id(&self) -> u64 {
        self.reservation.reservation_id
    }

    /// Explicitly releases the reservation early (idempotent).
    pub fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if !self.released {
            self.scheduler
                .release_reservation(self.reservation.reservation_id);
            self.released = true;
        }
    }
}

impl Drop for ResourceLease {
    fn drop(&mut self) {
        self.release_inner();
    }
}

/// Summary snapshot of live scheduler accounting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerSnapshot {
    pub active_reservation_count: usize,
    pub active_gpu_slots: usize,
    pub reserved_ram_bytes: u64,
    pub reserved_vram_bytes: u64,
    pub pending_queue_len: usize,
    pub maximum_pending_tasks: usize,
    pub total_admitted: u64,
    pub total_released: u64,
    pub total_rejected: u64,
    pub total_fallbacks: u64,
}

impl ResourceScheduler {
    #[must_use]
    pub fn new(budget: ResourceBudget) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SchedulerInner {
                budget,
                next_id: 1,
                active_reservations: HashMap::new(),
                pending_queue: VecDeque::new(),
                total_admitted: 0,
                total_released: 0,
                total_rejected: 0,
                total_fallbacks: 0,
            })),
        }
    }

    /// Updates the scheduler's dynamic budget (for GUI/runtime preference updates).
    pub fn update_budget(&self, new_budget: ResourceBudget) -> Result<(), SchedulerError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| SchedulerError::LockPoisoned)?;
        guard.budget = new_budget;
        Ok(())
    }

    /// Evaluates admission and acquires an RAII `ResourceLease` atomically if admitted.
    pub fn try_admit(
        &self,
        req: &ResourceRequest,
        telemetry: &TelemetrySample,
        idle_evictable_vram_bytes: u64,
    ) -> Result<(AdmissionDecision, Option<ResourceLease>), SchedulerError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| SchedulerError::LockPoisoned)?;
        let budget = guard.budget.clone();

        // Hard tensor cap check (may be resolved by smaller batch or smaller tile).
        if req.estimated_tensor_bytes > budget.maximum_tensor_bytes {
            if req.batch_size > 1 {
                let rec = (req.batch_size / 2).max(1);
                return Ok((
                    AdmissionDecision::RequiresSmallerBatch {
                        recommended_batch_size: rec,
                    },
                    None,
                ));
            }
            return Ok((
                AdmissionDecision::RequiresSmallerTile {
                    reason: format!(
                        "estimated tensor {} bytes exceeds hard limit {} bytes",
                        req.estimated_tensor_bytes, budget.maximum_tensor_bytes
                    ),
                },
                None,
            ));
        }

        // Check memory pressure against live telemetry.
        let pressure = budget.evaluate_memory_pressure(telemetry);
        if pressure == MemoryPressureLevel::Critical && req.priority < TaskPriority::Interactive {
            guard.total_rejected += 1;
            return Ok((
                AdmissionDecision::Rejected {
                    reason: "host memory pressure is Critical; refusing new heavy inference task to keep system responsive"
                        .to_owned(),
                },
                None,
            ));
        }

        // Concurrency gate.
        let active_count = guard.active_reservations.len();
        if active_count >= budget.maximum_concurrent_inference_requests {
            if guard.pending_queue.len() >= budget.maximum_pending_tasks {
                guard.total_rejected += 1;
                return Ok((
                    AdmissionDecision::Rejected {
                        reason: format!(
                            "bounded task queue full ({}/{})",
                            guard.pending_queue.len(),
                            budget.maximum_pending_tasks
                        ),
                    },
                    None,
                ));
            }
            guard.pending_queue.push_back(req.clone());
            let pos = guard.pending_queue.len();
            return Ok((
                AdmissionDecision::Queued {
                    queue_position: pos,
                },
                None,
            ));
        }

        let reserved_ram: u64 = guard
            .active_reservations
            .values()
            .map(|r| r.reserved_ram_bytes)
            .sum();
        let reserved_vram: u64 = guard
            .active_reservations
            .values()
            .map(|r| r.reserved_vram_bytes)
            .sum();
        let active_gpu_slots = guard
            .active_reservations
            .values()
            .filter(|r| r.gpu_slot_held)
            .count();

        let total_ram_need = req
            .estimated_ram_bytes
            .saturating_add(req.estimated_tensor_bytes);
        if reserved_ram.saturating_add(total_ram_need) > budget.maximum_system_memory_usage_bytes {
            if req.batch_size > 1 {
                return Ok((
                    AdmissionDecision::RequiresSmallerBatch {
                        recommended_batch_size: (req.batch_size / 2).max(1),
                    },
                    None,
                ));
            }
            guard.total_rejected += 1;
            return Ok((
                AdmissionDecision::Rejected {
                    reason: format!(
                        "RAM reservation {} + {} exceeds budget {}",
                        reserved_ram, total_ram_need, budget.maximum_system_memory_usage_bytes
                    ),
                },
                None,
            ));
        }

        // Evaluate GPU VRAM admission if CUDA or Auto+GPU requested.
        let granted_device = req.requested_device;
        let wants_gpu = req.requires_gpu_slot
            && matches!(
                req.requested_device,
                RequestedExecutionDevice::Cuda | RequestedExecutionDevice::Auto
            );

        if wants_gpu {
            let live_free_vram = telemetry.primary_gpu_free_vram_bytes();
            let usable_live_vram = live_free_vram
                .map(|free| free.saturating_sub(budget.minimum_free_vram_reserve_bytes))
                .unwrap_or(0);
            let effective_vram_ceiling =
                budget
                    .maximum_gpu_memory_budget_bytes
                    .min(if live_free_vram.is_some() {
                        usable_live_vram.saturating_add(reserved_vram)
                    } else {
                        budget.maximum_gpu_memory_budget_bytes
                    });

            let gpu_slot_busy = active_gpu_slots >= budget.maximum_active_gpu_models;
            let vram_exceeded =
                reserved_vram.saturating_add(req.estimated_vram_bytes) > effective_vram_ceiling;

            if gpu_slot_busy || vram_exceeded {
                if idle_evictable_vram_bytes > 0
                    && reserved_vram.saturating_add(req.estimated_vram_bytes)
                        <= effective_vram_ceiling.saturating_add(idle_evictable_vram_bytes)
                {
                    return Ok((
                        AdmissionDecision::RequiresModelEviction {
                            needed_vram_bytes: req.estimated_vram_bytes,
                            needed_ram_bytes: 0,
                        },
                        None,
                    ));
                }
                if req.batch_size > 1 {
                    return Ok((
                        AdmissionDecision::RequiresSmallerBatch {
                            recommended_batch_size: (req.batch_size / 2).max(1),
                        },
                        None,
                    ));
                }
                if req.requested_device == RequestedExecutionDevice::Auto {
                    guard.total_fallbacks += 1;
                    // Return explicit fallback decision so caller logs & adapts cleanly.
                    return Ok((
                        AdmissionDecision::RequiresDeviceFallback {
                            target_device: RequestedExecutionDevice::Cpu,
                            reason: format!(
                                "insufficient free GPU VRAM (need {} bytes, usable ceiling {} bytes after reserve); Auto mode falling back to CPU",
                                req.estimated_vram_bytes, effective_vram_ceiling
                            ),
                        },
                        None,
                    ));
                }
                // Strict CUDA must NEVER silently fall back to CPU!
                guard.total_rejected += 1;
                return Ok((
                    AdmissionDecision::Rejected {
                        reason: format!(
                            "strict CUDA request rejected: need {} bytes VRAM, usable ceiling {} bytes after reserve (no silent CPU fallback)",
                            req.estimated_vram_bytes, effective_vram_ceiling
                        ),
                    },
                    None,
                ));
            }
        }

        let id = guard.next_id;
        guard.next_id += 1;
        let gpu_slot_held = wants_gpu && granted_device != RequestedExecutionDevice::Cpu;
        let res = ResourceReservation {
            reservation_id: id,
            request_id: req.request_id.clone(),
            stage_name: req.stage_name.clone(),
            model_id: req.model_id.clone(),
            device: granted_device,
            reserved_ram_bytes: total_ram_need,
            reserved_vram_bytes: if gpu_slot_held {
                req.estimated_vram_bytes
            } else {
                0
            },
            gpu_slot_held,
        };
        guard.active_reservations.insert(id, res.clone());
        guard.total_admitted += 1;

        let lease = ResourceLease {
            scheduler: self.clone(),
            reservation: res,
            released: false,
        };
        Ok((
            AdmissionDecision::Admitted {
                reservation_id: id,
                granted_device,
                granted_batch_size: req.batch_size.min(guard.budget.maximum_batch_size).max(1),
            },
            Some(lease),
        ))
    }

    /// Enqueues a task onto the bounded pending queue with explicit backpressure.
    pub fn enqueue(&self, req: ResourceRequest) -> Result<usize, SchedulerError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| SchedulerError::LockPoisoned)?;
        if guard.pending_queue.len() >= guard.budget.maximum_pending_tasks {
            return Err(SchedulerError::QueueFull {
                capacity: guard.budget.maximum_pending_tasks,
            });
        }
        guard.pending_queue.push_back(req);
        Ok(guard.pending_queue.len())
    }

    /// Pops the highest-priority pending request (FIFO within equal priority to prevent starvation).
    pub fn pop_next_pending(&self) -> Result<Option<ResourceRequest>, SchedulerError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| SchedulerError::LockPoisoned)?;
        if guard.pending_queue.is_empty() {
            return Ok(None);
        }
        let mut best_idx = 0usize;
        let mut best_prio = guard.pending_queue[0].priority;
        for (idx, item) in guard.pending_queue.iter().enumerate().skip(1) {
            if item.priority > best_prio {
                best_prio = item.priority;
                best_idx = idx;
            }
        }
        Ok(guard.pending_queue.remove(best_idx))
    }

    /// Removes a cancelled request from the pending queue.
    pub fn cancel_pending(&self, request_id: &str) -> bool {
        if let Ok(mut guard) = self.inner.lock() {
            let before = guard.pending_queue.len();
            guard.pending_queue.retain(|r| r.request_id != request_id);
            return guard.pending_queue.len() < before;
        }
        false
    }

    fn release_reservation(&self, reservation_id: u64) {
        if let Ok(mut guard) = self.inner.lock()
            && guard.active_reservations.remove(&reservation_id).is_some()
        {
            guard.total_released += 1;
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> SchedulerSnapshot {
        match self.inner.lock() {
            Ok(guard) => SchedulerSnapshot {
                active_reservation_count: guard.active_reservations.len(),
                active_gpu_slots: guard
                    .active_reservations
                    .values()
                    .filter(|r| r.gpu_slot_held)
                    .count(),
                reserved_ram_bytes: guard
                    .active_reservations
                    .values()
                    .map(|r| r.reserved_ram_bytes)
                    .sum(),
                reserved_vram_bytes: guard
                    .active_reservations
                    .values()
                    .map(|r| r.reserved_vram_bytes)
                    .sum(),
                pending_queue_len: guard.pending_queue.len(),
                maximum_pending_tasks: guard.budget.maximum_pending_tasks,
                total_admitted: guard.total_admitted,
                total_released: guard.total_released,
                total_rejected: guard.total_rejected,
                total_fallbacks: guard.total_fallbacks,
            },
            Err(_) => SchedulerSnapshot {
                active_reservation_count: 0,
                active_gpu_slots: 0,
                reserved_ram_bytes: 0,
                reserved_vram_bytes: 0,
                pending_queue_len: 0,
                maximum_pending_tasks: 0,
                total_admitted: 0,
                total_released: 0,
                total_rejected: 0,
                total_fallbacks: 0,
            },
        }
    }
}

/// Verified model batching capability metadata preventing invalid batching on fixed-batch-1 models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelBatchCapabilities {
    pub dynamic_batch_axis: bool,
    pub dynamic_spatial_axes: bool,
    pub verified_max_batch: usize,
    pub per_item_tensor_bytes: u64,
}

impl ModelBatchCapabilities {
    /// Verified capabilities for our real Task 004–008 ONNX models:
    /// - `comic-text-bubble-rtdetr-v2-fp32`: dynamic batch `[N, 3, 640, 640]`, sequential tile batch=1 safe default
    /// - `comic-text-mask-fp32`: **FIXED batch = 1** (`[1, 3, 384, 384]`) — NEVER batch > 1!
    /// - `manga-ocr-base-onnx`: autoregressive encoder-decoder, batch = 1 safe default
    /// - `paddle-ocr-v5-*`: dynamic batch & dynamic width `[N, 3, 48, W]`, batch up to 4 when similar widths
    /// - `lama-manga-dynamic-fp32`: dynamic H/W, **batch = 1** (`[1, 3, H, W]`)
    #[must_use]
    pub fn for_known_model(model_id: &str) -> Self {
        if model_id.contains("comic-text-mask") {
            Self {
                dynamic_batch_axis: false,
                dynamic_spatial_axes: false,
                verified_max_batch: 1,
                per_item_tensor_bytes: 3 * 384 * 384,
            }
        } else if model_id.contains("lama-manga") {
            Self {
                dynamic_batch_axis: false,
                dynamic_spatial_axes: true,
                verified_max_batch: 1,
                per_item_tensor_bytes: 4 * 3 * 512 * 512,
            }
        } else if model_id.contains("rtdetr") || model_id.contains("comic-text-bubble") {
            Self {
                dynamic_batch_axis: true,
                dynamic_spatial_axes: false,
                verified_max_batch: 4,
                per_item_tensor_bytes: 4 * 3 * 640 * 640,
            }
        } else if model_id.contains("paddle-ocr") {
            Self {
                dynamic_batch_axis: true,
                dynamic_spatial_axes: true,
                verified_max_batch: 4,
                per_item_tensor_bytes: 4 * 3 * 48 * 320,
            }
        } else {
            Self {
                dynamic_batch_axis: false,
                dynamic_spatial_axes: false,
                verified_max_batch: 1,
                per_item_tensor_bytes: 4 * 3 * 224 * 224,
            }
        }
    }
}

/// Adaptive batch decision with rationale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveBatchDecision {
    pub selected_batch_size: usize,
    pub reason: String,
}

/// Selects a safe batch size respecting model fixed-batch constraints, memory pressure, and budget.
#[must_use]
pub fn plan_adaptive_batch(
    caps: ModelBatchCapabilities,
    item_count: usize,
    budget: &ResourceBudget,
    pressure: MemoryPressureLevel,
) -> AdaptiveBatchDecision {
    if item_count <= 1 || !caps.dynamic_batch_axis || caps.verified_max_batch <= 1 {
        return AdaptiveBatchDecision {
            selected_batch_size: 1,
            reason: if !caps.dynamic_batch_axis {
                "model has fixed batch dimension = 1 (batching disabled safely)".to_owned()
            } else {
                "single item or verified max batch = 1".to_owned()
            },
        };
    }
    if matches!(
        pressure,
        MemoryPressureLevel::High | MemoryPressureLevel::Critical
    ) {
        return AdaptiveBatchDecision {
            selected_batch_size: 1,
            reason: format!("memory pressure is {pressure:?}; clamping batch size to 1"),
        };
    }
    let max_by_budget = budget
        .maximum_tensor_bytes
        .checked_div(caps.per_item_tensor_bytes)
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(1);
    let cap = caps
        .verified_max_batch
        .min(budget.maximum_batch_size)
        .min(max_by_budget)
        .min(item_count)
        .max(1);
    let selected = if pressure == MemoryPressureLevel::Moderate {
        cap.min(2)
    } else {
        cap
    };
    AdaptiveBatchDecision {
        selected_batch_size: selected,
        reason: format!(
            "adaptive batch={selected} (dynamic_axis=true, pressure={pressure:?}, max_budget={max_by_budget})"
        ),
    }
}

/// Stage-specific adaptive tile plan (never conflating Detection tiling with LaMa crop tiling!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveTileDecision {
    pub stage: String,
    pub selected_tile_width: u32,
    pub selected_tile_height: u32,
    pub overlap_px: u32,
    pub estimated_tile_count: usize,
    pub estimated_peak_tensor_bytes: u64,
    pub selection_reason: String,
    pub quality_note: Option<String>,
}

/// Computes stage-specific adaptive tile dimensions preserving original global coordinates.
#[must_use]
pub fn plan_adaptive_tiling(
    stage: &str,
    image_width: u32,
    image_height: u32,
    budget: &ResourceBudget,
    pressure: MemoryPressureLevel,
) -> AdaptiveTileDecision {
    match stage {
        "clean" | "inpaint" | "lama" => {
            let max_dim: u32 = match pressure {
                MemoryPressureLevel::Critical | MemoryPressureLevel::High => 512,
                MemoryPressureLevel::Moderate => 768,
                MemoryPressureLevel::Normal | MemoryPressureLevel::Unknown => {
                    if budget.maximum_estimated_model_memory_bytes <= 2 * 1024 * 1024 * 1024 {
                        512
                    } else {
                        1024
                    }
                }
            };
            let tile_w = image_width.min(max_dim).max(64);
            let tile_h = image_height.min(max_dim).max(64);
            let overlap = 64u32.min(tile_w / 4).min(tile_h / 4);
            let step_x = tile_w.saturating_sub(overlap).max(1);
            let step_y = tile_h.saturating_sub(overlap).max(1);
            let cols = image_width.div_ceil(step_x) as usize;
            let rows = image_height.div_ceil(step_y) as usize;
            let tensor_bytes = u64::from(tile_w) * u64::from(tile_h) * 4 * 4;
            AdaptiveTileDecision {
                stage: stage.to_owned(),
                selected_tile_width: tile_w,
                selected_tile_height: tile_h,
                overlap_px: overlap,
                estimated_tile_count: cols.saturating_mul(rows).max(1),
                estimated_peak_tensor_bytes: tensor_bytes,
                selection_reason: format!(
                    "LaMa bounded tile cap={max_dim}px under pressure={pressure:?} (original coordinates preserved)"
                ),
                quality_note: if max_dim < 1024 {
                    Some("Reduced LaMa tile size under memory pressure may narrow global inpainting context.".to_owned())
                } else {
                    None
                },
            }
        }
        _ => {
            // Detection vertical strip tiling for tall webtoons (keeping full width for bubble context!).
            let tile_w = image_width.max(1);
            let tile_h = if image_height > image_width.saturating_mul(2) {
                match pressure {
                    MemoryPressureLevel::Critical | MemoryPressureLevel::High => 1600,
                    _ => 2048,
                }
                .min(image_height)
            } else {
                image_height.max(1)
            };
            let overlap = if tile_h < image_height { 256 } else { 0 };
            let step_y = tile_h.saturating_sub(overlap).max(1);
            let count = if tile_h < image_height {
                image_height.div_ceil(step_y) as usize
            } else {
                1
            };
            let tensor_bytes = 640u64 * 640 * 3 * 4;
            AdaptiveTileDecision {
                stage: stage.to_owned(),
                selected_tile_width: tile_w,
                selected_tile_height: tile_h,
                overlap_px: overlap,
                estimated_tile_count: count.max(1),
                estimated_peak_tensor_bytes: tensor_bytes,
                selection_reason: format!(
                    "Detection tile {tile_w}x{tile_h} (overlap={overlap}px, tiles={count}) preserving full width & coordinates"
                ),
                quality_note: None,
            }
        }
    }
}
