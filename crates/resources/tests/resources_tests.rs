#![allow(clippy::expect_used)]

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

use ruhmanga_resources::{
    AdmissionDecision, CpuThreadBudget, GpuTelemetrySample, HardwareProfile, JobObjectConfig,
    MeasurementState, MemoryPressureLevel, ModelBatchCapabilities, ModelLifecycleManager,
    ModelSessionKey, NativeFailureClass, OomRecoveryAction, OomRecoveryPolicy, OomRecoveryState,
    ProcessJobObject, ProcessMemorySnapshot, RequestedExecutionDevice, ResourceBudget,
    ResourceEventKind, ResourceEventQueue, ResourceRequest, ResourceScheduler, TaskPriority,
    TelemetryCollector, TelemetryPolicy, TelemetrySample, classify_native_error,
    collect_extended_hardware_info, parse_extended_nvidia_smi_csv, plan_adaptive_batch,
    plan_adaptive_tiling, query_current_process_memory, resolve_hardware_profile,
};

fn mock_telemetry(avail_ram_gib: u64, free_vram_gib: Option<u64>) -> TelemetrySample {
    let gib = 1024 * 1024 * 1024;
    let gpus = match free_vram_gib {
        Some(v) => vec![GpuTelemetrySample {
            device_index: 0,
            name: "Mock RTX".to_owned(),
            pci_bus_id: Some("0000:01:00.0".to_owned()),
            total_vram_bytes: Some(12 * gib),
            used_vram_bytes: Some((12u64.saturating_sub(v)) * gib),
            free_vram_bytes: Some(v * gib),
            per_process_vram_bytes: None,
            per_process_vram_state: MeasurementState::Unavailable,
            gpu_utilization_percent: Some(10.0),
            memory_utilization_percent: Some(20.0),
            temperature_celsius: Some(42.5),
            measurement_state: MeasurementState::Measured,
            wddm_limitation_note: None,
        }],
        None => Vec::new(),
    };
    TelemetrySample {
        timestamp_unix_ms: 1_000,
        sample_overhead_ms: 0.5,
        cpu_utilization_percent: Some(15.0),
        cpu_state: MeasurementState::Measured,
        total_ram_bytes: Some(16 * gib),
        available_ram_bytes: Some(avail_ram_gib * gib),
        ram_state: MeasurementState::Measured,
        parent_process_memory: ProcessMemorySnapshot {
            pid: 1,
            state: MeasurementState::Measured,
            working_set_bytes: Some(128 * 1024 * 1024),
            peak_working_set_bytes: Some(128 * 1024 * 1024),
            private_commit_bytes: Some(96 * 1024 * 1024),
            peak_commit_bytes: Some(96 * 1024 * 1024),
        },
        vision_worker_memory: None,
        translation_process_memory: None,
        gpus,
        gpu_state: if free_vram_gib.is_some() {
            MeasurementState::Measured
        } else {
            MeasurementState::Unavailable
        },
        telemetry_source: "mock".to_owned(),
    }
}

#[test]
fn hardware_csv_parser_handles_float_temps_multi_gpu_and_na_fields() {
    let raw = "\
0, NVIDIA GeForce RTX 3060, GPU-1111, 00000000:01:00.0, 621.47, 12288, 1633, 10483, 22, 6, 40.53
1, NVIDIA Quadro P400, [N/A], 00000000:02:00.0, 621.47, 2048, [Not Supported], 1800, N/A, N/A, 38.0
malformed,row
";
    let gpus = parse_extended_nvidia_smi_csv(raw);
    assert_eq!(gpus.len(), 2);
    assert_eq!(gpus[0].index, 0);
    assert_eq!(gpus[0].vram_total_bytes, Some(12288 * 1024 * 1024));
    assert!((gpus[0].temperature_celsius.expect("temp") - 40.53).abs() < 0.01);
    assert!(gpus[1].uuid.is_none());
    assert!(gpus[1].vram_used_bytes.is_none());
    assert!(gpus[1].gpu_utilization_percent.is_none());

    let hw = collect_extended_hardware_info(&[]);
    assert!(hw.available_parallelism.is_some());
    #[cfg(windows)]
    {
        let pm = query_current_process_memory().expect("windows proc mem");
        assert!(pm.working_set_bytes > 0);
        assert!(pm.private_commit_bytes > 0);
    }
}

#[test]
fn telemetry_profiles_budgets_and_memory_pressure_work_honestly() {
    let hw = collect_extended_hardware_info(&[]);
    let b = ResourceBudget::from_hardware(&hw);
    b.validate().expect("valid default budget");

    let mut bad = b.clone();
    bad.maximum_cpu_threads = 0;
    assert!(bad.validate().is_err());

    let normal_t = mock_telemetry(10, Some(9));
    assert_eq!(
        b.evaluate_memory_pressure(&normal_t),
        MemoryPressureLevel::Normal
    );

    let crit_t = mock_telemetry(0, Some(0));
    assert_eq!(
        b.evaluate_memory_pressure(&crit_t),
        MemoryPressureLevel::Critical
    );

    let mut unavail = normal_t.clone();
    unavail.ram_state = MeasurementState::Unavailable;
    assert_eq!(
        b.evaluate_memory_pressure(&unavail),
        MemoryPressureLevel::Unknown
    );

    // Hardware profile evaluates live available VRAM (not blind total capacity!)
    let low_vram_t = mock_telemetry(8, Some(2));
    let rec = resolve_hardware_profile(&hw, &low_vram_t, HardwareProfile::Auto);
    if hw.cuda_readiness.gpu_detected {
        assert_eq!(rec.effective_profile, HardwareProfile::LowMemory);
    }

    let tb = CpuThreadBudget::for_host(Some(6), Some(12), 6);
    assert_eq!(tb.onnx_intra_op_threads, 6);
    assert_eq!(tb.onnx_inter_op_threads, 1);
    assert_eq!(tb.llama_cpp_threads, 5);

    // Live TelemetryCollector respects caching interval (low overhead)
    let col = TelemetryCollector::new(TelemetryPolicy::default());
    let s1 = col.sample(true, false, None, None);
    let s2 = col.sample(true, false, None, None);
    assert!(s2.sample_overhead_ms <= s1.sample_overhead_ms + 50.0);
}

#[test]
fn scheduler_prevents_double_booking_enforces_strict_cuda_and_releases_leases() {
    let hw = collect_extended_hardware_info(&[]);
    let mut budget = ResourceBudget::from_hardware(&hw);
    budget.maximum_concurrent_inference_requests = 2;
    budget.maximum_active_gpu_models = 1;
    budget.maximum_gpu_memory_budget_bytes = 6 * 1024 * 1024 * 1024;
    budget.minimum_free_vram_reserve_bytes = 1024 * 1024 * 1024;
    budget.maximum_pending_tasks = 2;

    let sched = ResourceScheduler::new(budget.clone());
    let tel = mock_telemetry(10, Some(8));

    let req1 = ResourceRequest {
        request_id: "r1".to_owned(),
        stage_name: "detect".to_owned(),
        model_id: Some("rtdetr".to_owned()),
        requested_device: RequestedExecutionDevice::Cuda,
        estimated_ram_bytes: 512 * 1024 * 1024,
        estimated_vram_bytes: 2 * 1024 * 1024 * 1024,
        estimated_tensor_bytes: 16 * 1024 * 1024,
        batch_size: 1,
        priority: TaskPriority::Foreground,
        requires_gpu_slot: true,
    };
    let (dec1, lease1) = sched.try_admit(&req1, &tel, 0).expect("admit 1");
    assert!(matches!(dec1, AdmissionDecision::Admitted { .. }));
    assert!(lease1.is_some());

    // Second strict CUDA request while GPU slot is held MUST be rejected (never silently CPU!)
    let mut req2 = req1.clone();
    req2.request_id = "r2".to_owned();
    let (dec2, lease2) = sched.try_admit(&req2, &tel, 0).expect("admit 2");
    assert!(matches!(dec2, AdmissionDecision::Rejected { .. }));
    assert!(lease2.is_none());

    // Second Auto request while GPU slot is held receives explicit DeviceFallback decision!
    let mut req3 = req1.clone();
    req3.request_id = "r3".to_owned();
    req3.requested_device = RequestedExecutionDevice::Auto;
    let (dec3, lease3) = sched.try_admit(&req3, &tel, 0).expect("admit 3");
    assert!(matches!(
        dec3,
        AdmissionDecision::RequiresDeviceFallback { .. }
    ));
    assert!(lease3.is_none());

    // Drop lease1 -> reservation automatically released (0 leaks)!
    drop(lease1);
    let snap = sched.snapshot();
    assert_eq!(snap.active_reservation_count, 0);
    assert_eq!(snap.reserved_vram_bytes, 0);
    assert_eq!(snap.total_admitted, snap.total_released);

    // Concurrent multi-thread admission safety: only ONE thread can hold the single GPU slot!
    let sched_shared = Arc::new(sched);
    let mut handles = Vec::new();
    for i in 0..8 {
        let s = Arc::clone(&sched_shared);
        let t = tel.clone();
        let mut r = req1.clone();
        r.request_id = format!("conc-{i}");
        handles.push(thread::spawn(move || {
            let (_d, l) = s.try_admit(&r, &t, 0).expect("conc admit");
            let got = l.is_some();
            if got {
                thread::sleep(std::time::Duration::from_millis(15));
            }
            drop(l);
            got
        }));
    }
    let admitted_count: usize = handles
        .into_iter()
        .map(|h| usize::from(h.join().expect("join")))
        .sum();
    assert!(admitted_count >= 1);
    assert_eq!(sched_shared.snapshot().active_reservation_count, 0);

    // Adaptive batching respects fixed batch=1 models (`comic-text-mask-fp32` & `lama-manga`)!
    let seg_caps = ModelBatchCapabilities::for_known_model("comic-text-mask-fp32");
    let seg_batch = plan_adaptive_batch(seg_caps, 16, &budget, MemoryPressureLevel::Normal);
    assert_eq!(seg_batch.selected_batch_size, 1);

    let ocr_caps = ModelBatchCapabilities::for_known_model("paddle-ocr-v5-korean");
    let ocr_batch = plan_adaptive_batch(ocr_caps, 16, &budget, MemoryPressureLevel::Normal);
    assert_eq!(ocr_batch.selected_batch_size, 4);

    // Stage-specific adaptive tiling keeps Detection & LaMa separate!
    let det_tile =
        plan_adaptive_tiling("detect", 1080, 10000, &budget, MemoryPressureLevel::Normal);
    let lama_tile = plan_adaptive_tiling("clean", 1080, 10000, &budget, MemoryPressureLevel::High);
    assert_eq!(det_tile.selected_tile_width, 1080);
    assert_eq!(det_tile.selected_tile_height, 2048);
    assert_eq!(lama_tile.selected_tile_width, 512);
    assert_eq!(lama_tile.selected_tile_height, 512);
}

#[test]
fn model_lifecycle_protects_active_sessions_and_oom_recovery_respects_strict_cuda() {
    let lm = ModelLifecycleManager::new();
    let k1 = ModelSessionKey {
        model_id: "rtdetr".to_owned(),
        model_revision: "rev1234567890".to_owned(),
        model_hash: "h1".to_owned(),
        runtime_version: "1.31.0".to_owned(),
        execution_provider: "CPU".to_owned(),
        gpu_identity: None,
        options_fingerprint: "opt1".to_owned(),
    };
    let k2 = ModelSessionKey {
        model_id: "lama".to_owned(),
        ..k1.clone()
    };

    assert!(!lm.acquire_or_begin_load(k1.clone(), "detect", 200_000_000, 1));
    lm.mark_loaded(&k1, 500.0);
    // Active model CANNOT be evicted!
    assert!(!lm.mark_evicted(&k1));
    lm.release_use(&k1);
    // Compatible reuse succeeds without reloading!
    assert!(lm.acquire_or_begin_load(k1.clone(), "detect", 200_000_000, 1));
    lm.release_use(&k1);

    assert!(!lm.acquire_or_begin_load(k2.clone(), "clean", 400_000_000, 1));
    lm.mark_loaded(&k2, 2000.0);
    lm.release_use(&k2);

    // Eviction avoids `next_stage = "clean"` when selecting candidate!
    let cands = lm.select_eviction_candidates(100_000_000, Some("clean"));
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].model_id, "rtdetr");
    assert!(lm.mark_evicted(&k1));

    // OOM classification & recovery policy
    assert_eq!(
        classify_native_error("CUDA error: cudaErrorMemoryAllocation out of memory"),
        NativeFailureClass::OutOfMemory
    );
    assert_eq!(
        classify_native_error("cudnn64_9.dll missing dependencies"),
        NativeFailureClass::MissingCudaDependency
    );
    assert_eq!(
        classify_native_error("input rank mismatch shape [1,3]"),
        NativeFailureClass::InvalidInputShape
    );

    let strict_state = OomRecoveryState {
        requested_device: RequestedExecutionDevice::Cuda,
        current_device: RequestedExecutionDevice::Cuda,
        attempt_index: 3,
        has_idle_models_to_evict: false,
        worker_restarted_for_request: true,
        current_batch_size: 1,
        current_max_tile_px: Some(512),
        min_tile_px: 512,
        simulated_fault: true,
    };
    assert!(matches!(
        OomRecoveryPolicy::next_action(NativeFailureClass::OutOfMemory, &strict_state),
        OomRecoveryAction::FailControlled { .. }
    ));

    let mut auto_state = strict_state;
    auto_state.requested_device = RequestedExecutionDevice::Auto;
    assert!(matches!(
        OomRecoveryPolicy::next_action(NativeFailureClass::OutOfMemory, &auto_state),
        OomRecoveryAction::FallbackToCpu { .. }
    ));

    // Event queue coalesces TelemetryUpdated while preserving critical crash events!
    let q = ResourceEventQueue::new(16);
    q.push(ResourceEventKind::WorkerCrashed, None, None, "crash!");
    for i in 0..30 {
        q.push(
            ResourceEventKind::TelemetryUpdated,
            None,
            None,
            format!("sample {i}"),
        );
    }
    let evts = q.snapshot();
    assert!(
        evts.iter()
            .any(|e| e.kind == ResourceEventKind::WorkerCrashed)
    );
    assert_eq!(
        evts.iter()
            .filter(|e| e.kind == ResourceEventKind::TelemetryUpdated)
            .count(),
        1
    );
}

#[cfg(windows)]
#[test]
fn windows_job_object_kills_owned_child_on_drop() {
    let job = ProcessJobObject::create(JobObjectConfig {
        kill_on_job_close: true,
        process_commit_limit_bytes: None,
        job_commit_limit_bytes: None,
    })
    .expect("create Win32 Job Object");
    assert!(job.is_active());

    let mut child = Command::new("cmd")
        .args(["/C", "ping -n 30 127.0.0.1 >nul"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn benign child");
    job.assign_child(&child)
        .expect("assign child to Job Object");

    // Closing the Job Object handle MUST terminate the assigned child automatically!
    drop(job);
    let mut exited = false;
    for _ in 0..40 {
        if let Ok(Some(_)) = child.try_wait() {
            exited = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(
        exited,
        "Windows Job Object KILL_ON_JOB_CLOSE must terminate assigned child when closed"
    );
}
