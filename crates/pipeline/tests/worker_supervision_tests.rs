#![allow(clippy::expect_used)]

//! Real OS-process worker supervision, crash isolation, watchdog timeout, protocol validation,
//! oversized frame rejection, circuit-breaker restart, and GUI backend integration tests (Phase AD).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ruhmanga_inference::RuntimeConfig;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_pipeline::{
    CancellationToken, PipelineErrorCode, PipelineWorkspacePaths, StudioBackendController,
    WorkerHealthState, WorkerSupervisor, WorkerSupervisorConfig, resolve_vision_worker_executable,
};
use ruhmanga_resources::{HardwareProfile, ResourceEventQueue};
use ruhmanga_worker_protocol::{
    DEFAULT_MAX_MESSAGE_BYTES, WorkerOperation, validate_staging_relative_path,
};

fn temp_test_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "ruhmanga_t011_worker_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Writes a tiny test-only Windows `.cmd` wrapper launching Python to simulate specific
/// adversarial/crashing worker behaviors WITHOUT adding any fault commands to production binaries.
#[cfg(windows)]
fn write_fault_worker_cmd(dir: &std::path::Path, name: &str, py_body: &str) -> PathBuf {
    let py_path = dir.join(format!("{name}.py"));
    let cmd_path = dir.join(format!("{name}.cmd"));
    fs::write(&py_path, py_body).expect("write py");
    fs::write(
        &cmd_path,
        format!("@echo off\r\npython -u \"{}\"\r\n", py_path.display()),
    )
    .expect("write cmd");
    cmd_path
}

#[test]
fn missing_worker_executable_fails_cleanly_without_crashing_parent() {
    let dir = temp_test_dir("missing_exe");
    let mut cfg = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg.explicit_worker_executable = Some(dir.join("does_not_exist_worker.exe"));
    let sup = WorkerSupervisor::new(cfg, ResourceEventQueue::new(32));
    let err = sup.ensure_started().expect_err("must fail cleanly");
    assert_eq!(err.code, PipelineErrorCode::InferenceFailed);
    assert_eq!(sup.snapshot().state, WorkerHealthState::Failed);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn real_vision_worker_process_isolation_crash_recovery_and_clean_shutdown() {
    let Some(worker_exe) = resolve_vision_worker_executable(None) else {
        // When running `cargo test -p ruhmanga-pipeline` before `cargo build --workspace`,
        // ensure workspace build has produced `ruhmanga-vision-worker.exe`.
        return;
    };
    let dir = temp_test_dir("real_worker");
    let mut cfg = WorkerSupervisorConfig::for_models_root(dir.join("models"));
    cfg.explicit_worker_executable = Some(worker_exe);
    let sup = WorkerSupervisor::new(cfg, ResourceEventQueue::new(64));

    let parent_pid = std::process::id();
    let hs1 = sup.ensure_started().expect("start real worker");
    assert_ne!(
        hs1.worker_pid, parent_pid,
        "vision worker MUST be a separate OS process, not an in-process thread!"
    );
    let snap1 = sup.snapshot();
    assert_eq!(snap1.state, WorkerHealthState::Ready);
    #[cfg(windows)]
    assert!(snap1.job_object_active, "Windows Job Object must be active");

    let (_up, loaded) = sup.ping().expect("ping live worker");
    assert_eq!(loaded, 0);

    // Simulate REAL abrupt external process death (SIGKILL / TerminateProcess) of worker PID!
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &hs1.worker_pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        thread::sleep(Duration::from_millis(150));
    }

    // Parent process survived! Next request detects the dead worker, restarts a fresh generation,
    // and succeeds cleanly with a brand-new OS PID!
    let resp2 = sup
        .send_request(
            None,
            WorkerOperation::Ping,
            Duration::from_secs(5),
            &CancellationToken::new(),
            true,
        )
        .expect("supervisor must recover from real worker crash");
    assert!(resp2.ok);
    assert_ne!(resp2.worker_pid, hs1.worker_pid);
    assert_ne!(resp2.worker_pid, parent_pid);
    assert!(resp2.worker_generation >= 2);

    let snap2 = sup.snapshot();
    assert!(snap2.crash_count >= 1);

    sup.shutdown().expect("graceful shutdown");
    assert_eq!(sup.snapshot().state, WorkerHealthState::Stopped);
    assert!(sup.snapshot().active_pid.is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn fault_injection_protocol_mismatch_invalid_json_oversized_hang_cancel_and_circuit_breaker() {
    let dir = temp_test_dir("faults");

    // 1. Protocol version mismatch (worker returns protocol_version = 999)
    let proto_cmd = write_fault_worker_cmd(
        &dir,
        "bad_proto",
        r#"import sys, struct, json
hdr = sys.stdin.buffer.read(4)
n = struct.unpack(">I", hdr)[0]
req = json.loads(sys.stdin.buffer.read(n).decode("utf-8"))
resp = json.dumps({"protocol_version": 999, "request_id": req["request_id"], "worker_generation": 1, "worker_pid": 123, "job_id": None, "ok": True, "payload": None, "error": None, "elapsed_ms": 0.1}).encode("utf-8")
sys.stdout.buffer.write(struct.pack(">I", len(resp)) + resp)
sys.stdout.buffer.flush()
"#,
    );
    let mut cfg = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg.explicit_worker_executable = Some(proto_cmd);
    cfg.startup_timeout_ms = 4000;
    let sup = WorkerSupervisor::new(cfg, ResourceEventQueue::new(32));
    assert!(
        sup.ensure_started().is_err(),
        "protocol v999 must be rejected"
    );

    // 2. Invalid JSON response
    let bad_json_cmd = write_fault_worker_cmd(
        &dir,
        "bad_json",
        r#"import sys, struct
hdr = sys.stdin.buffer.read(4)
n = struct.unpack(">I", hdr)[0]
_ = sys.stdin.buffer.read(n)
bad = b"{not_valid_json_at_all"
sys.stdout.buffer.write(struct.pack(">I", len(bad)) + bad)
sys.stdout.buffer.flush()
"#,
    );
    let mut cfg2 = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg2.explicit_worker_executable = Some(bad_json_cmd);
    let sup2 = WorkerSupervisor::new(cfg2, ResourceEventQueue::new(32));
    assert!(
        sup2.ensure_started().is_err(),
        "malformed JSON must be rejected"
    );

    // 3. Oversized frame header (declares 64 MiB > 4 MiB max — rejected BEFORE allocation!)
    let huge_cmd = write_fault_worker_cmd(
        &dir,
        "oversized",
        r#"import sys, struct
hdr = sys.stdin.buffer.read(4)
n = struct.unpack(">I", hdr)[0]
_ = sys.stdin.buffer.read(n)
sys.stdout.buffer.write(struct.pack(">I", 64 * 1024 * 1024))
sys.stdout.buffer.flush()
"#,
    );
    let mut cfg3 = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg3.explicit_worker_executable = Some(huge_cmd);
    cfg3.max_message_bytes = DEFAULT_MAX_MESSAGE_BYTES;
    let sup3 = WorkerSupervisor::new(cfg3, ResourceEventQueue::new(32));
    assert!(
        sup3.ensure_started().is_err(),
        "oversized frame must be rejected cleanly"
    );

    // 4. Hung worker -> watchdog timeout terminates hung child cleanly & parent survives!
    let hang_cmd = write_fault_worker_cmd(
        &dir,
        "hang_after_hs",
        r#"import sys, struct, json, time, os
hdr = sys.stdin.buffer.read(4)
n = struct.unpack(">I", hdr)[0]
req = json.loads(sys.stdin.buffer.read(n).decode("utf-8"))
resp = json.dumps({
    "protocol_version": 1,
    "request_id": req["request_id"],
    "worker_generation": req["worker_generation"],
    "worker_pid": os.getpid(),
    "job_id": None,
    "ok": True,
    "payload": {
        "kind": "handshake",
        "worker_pid": os.getpid(),
        "worker_version": "test",
        "protocol_version": 1,
        "onnxruntime_version": None,
        "cpu_provider_ready": False,
        "cuda_provider_compiled": False,
        "cudnn9_detected": False
    },
    "error": None,
    "elapsed_ms": 0.1
}).encode("utf-8")
sys.stdout.buffer.write(struct.pack(">I", len(resp)) + resp)
sys.stdout.buffer.flush()
# Now hang silently on next request
time.sleep(30)
"#,
    );
    let mut cfg4 = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg4.explicit_worker_executable = Some(hang_cmd.clone());
    cfg4.startup_timeout_ms = 5000;
    cfg4.max_restarts = 1;
    let sup4 = WorkerSupervisor::new(cfg4, ResourceEventQueue::new(32));
    sup4.ensure_started().expect("handshake ok");
    let hang_err = sup4
        .send_request(
            None,
            WorkerOperation::Ping,
            Duration::from_millis(400),
            &CancellationToken::new(),
            false,
        )
        .expect_err("watchdog must catch hung worker");
    assert!(hang_err.message.contains("timed out"));
    assert_eq!(sup4.snapshot().timeout_count, 1);

    // 5. Cooperative cancellation during hung worker terminates promptly!
    let mut cfg5 = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg5.explicit_worker_executable = Some(hang_cmd);
    cfg5.startup_timeout_ms = 5000;
    let sup5 = WorkerSupervisor::new(cfg5, ResourceEventQueue::new(32));
    sup5.ensure_started().expect("handshake ok");
    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        cancel_bg.request_cancel();
    });
    let cancel_err = sup5
        .send_request(
            None,
            WorkerOperation::Ping,
            Duration::from_secs(10),
            &cancel,
            false,
        )
        .expect_err("cancel must interrupt hung worker");
    assert_eq!(cancel_err.code, PipelineErrorCode::Cancelled);

    // 6. Repeated crash circuit breaker (never enters infinite restart loop!)
    let crash_cmd = write_fault_worker_cmd(
        &dir,
        "always_crash",
        r#"import sys, struct, json, os
hdr = sys.stdin.buffer.read(4)
n = struct.unpack(">I", hdr)[0]
req = json.loads(sys.stdin.buffer.read(n).decode("utf-8"))
resp = json.dumps({
    "protocol_version": 1,
    "request_id": req["request_id"],
    "worker_generation": req["worker_generation"],
    "worker_pid": os.getpid(),
    "job_id": None,
    "ok": True,
    "payload": {
        "kind": "handshake",
        "worker_pid": os.getpid(),
        "worker_version": "test",
        "protocol_version": 1,
        "onnxruntime_version": None,
        "cpu_provider_ready": False,
        "cuda_provider_compiled": False,
        "cudnn9_detected": False
    },
    "error": None,
    "elapsed_ms": 0.1
}).encode("utf-8")
sys.stdout.buffer.write(struct.pack(">I", len(resp)) + resp)
sys.stdout.buffer.flush()
# Exit abruptly on first real request (simulating native abort!)
_ = sys.stdin.buffer.read(4)
os._exit(134)
"#,
    );
    let mut cfg6 = WorkerSupervisorConfig::for_models_root(dir.clone());
    cfg6.explicit_worker_executable = Some(crash_cmd);
    cfg6.max_restarts = 2;
    let sup6 = WorkerSupervisor::new(cfg6, ResourceEventQueue::new(32));
    sup6.ensure_started().expect("hs ok");
    let cb_err = sup6
        .send_request(
            None,
            WorkerOperation::Ping,
            Duration::from_secs(5),
            &CancellationToken::new(),
            true,
        )
        .expect_err("circuit breaker must stop after max_restarts");
    assert!(cb_err.message.contains("exited") || cb_err.message.contains("circuit breaker"));
    assert_eq!(sup6.snapshot().state, WorkerHealthState::Failed);
    assert_eq!(sup6.snapshot().restart_count, 2);

    // 7. Path traversal rejection for untrusted worker artifacts
    assert!(validate_staging_relative_path("../escape/result.json").is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gui_backend_controller_diagnostics_budget_update_and_clean_shutdown() {
    let dir = temp_test_dir("gui_backend");
    let reg = ModelRegistry::load_builtin().expect("reg");
    let st = ModelStorage::with_root(dir.join("models")).expect("st");
    let mut ctrl = StudioBackendController::new(
        PipelineWorkspacePaths::under_root(&dir),
        reg,
        st,
        RuntimeConfig::discover(),
        HardwareProfile::Auto,
        false,
    );
    let snap = ctrl.diagnostics_snapshot(None, None);
    assert!(snap.budget.validate().is_ok());
    let mut updated = snap.budget.clone();
    updated.maximum_pending_tasks = 24;
    ctrl.update_resource_budget(updated).expect("update budget");
    assert_eq!(
        ctrl.diagnostics_snapshot(None, None)
            .budget
            .maximum_pending_tasks,
        24
    );
    ctrl.shutdown().expect("clean shutdown");
    let _ = fs::remove_dir_all(&dir);
}
