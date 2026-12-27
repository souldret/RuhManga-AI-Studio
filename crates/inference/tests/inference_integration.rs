//! Integration tests for `ruhmanga-inference`.
//!
//! Exercises real ONNX Runtime dynamic loading, model inspection, CPU inference,
//! Auto fallback, strict CUDA behavior, error paths, and repeated inference.

use std::path::PathBuf;

use ruhmanga_inference::{
    ComputeDevice, EffectiveProvider, InferenceError, InferenceSession, RuntimeConfig,
    SMOKE_TEST_EXPECTED, SMOKE_TEST_INPUT, SessionConfig, TensorDataType, TensorDimension,
    TensorInput, build_add_self_f32_onnx_bytes, initialize_runtime, inspect_model_file,
    run_self_test, validate_explicit_library_path,
};

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("add_self_f32.onnx")
}

#[test]
fn committed_onnx_fixture_matches_deterministic_builder() -> Result<(), Box<dyn std::error::Error>>
{
    let path = fixture_path();
    let on_disk = std::fs::read(&path)?;
    let generated = build_add_self_f32_onnx_bytes();
    assert_eq!(
        on_disk, generated,
        "committed ONNX fixture must match deterministic builder byte-for-byte"
    );
    Ok(())
}

#[test]
fn missing_runtime_library_path_returns_controlled_error() {
    let bogus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("does_not_exist_onnxruntime.dll");
    let result = validate_explicit_library_path(&bogus);
    assert!(matches!(
        result,
        Err(InferenceError::RuntimeUnavailable { .. })
    ));
}

#[test]
fn cpu_inference_inspect_and_error_paths() -> Result<(), Box<dyn std::error::Error>> {
    let runtime_cfg = RuntimeConfig::discover();
    let runtime = initialize_runtime(&runtime_cfg)?;

    // 1. Model metadata inspection (preserving dynamic symbolic dimension `N`)
    let model_path = fixture_path();
    let metadata = inspect_model_file(&runtime, &model_path)?;
    assert_eq!(metadata.inputs.len(), 1);
    assert_eq!(metadata.outputs.len(), 1);
    assert_eq!(metadata.inputs[0].name, "X");
    assert_eq!(metadata.inputs[0].data_type, Some(TensorDataType::Float32));
    assert_eq!(
        metadata.inputs[0].dimensions,
        vec![TensorDimension::Dynamic {
            symbol: Some("N".to_owned())
        }]
    );
    assert_eq!(metadata.outputs[0].name, "Y");
    assert_eq!(metadata.outputs[0].data_type, Some(TensorDataType::Float32));
    assert_eq!(
        metadata.outputs[0].dimensions,
        vec![TensorDimension::Dynamic {
            symbol: Some("N".to_owned())
        }]
    );

    // 2. Real CPU inference + repeated calls + dynamic shape flexibility
    let mut session = InferenceSession::from_file(
        &runtime,
        &model_path,
        &SessionConfig::for_device(ComputeDevice::Cpu),
    )?;
    assert_eq!(session.effective_provider(), &EffectiveProvider::Cpu);
    assert!(session.fallback_reason().is_none());

    for _ in 0..5 {
        let out = session.run_single_f32(TensorInput::Float32 {
            shape: &[4],
            data: &SMOKE_TEST_INPUT,
        })?;
        assert_eq!(out.output_name, "Y");
        assert_eq!(out.shape, vec![4]);
        assert_eq!(out.data, SMOKE_TEST_EXPECTED.to_vec());
    }

    // Dynamic shape test: 6 elements instead of 4
    let dyn_in = [0.5_f32, -1.5, 2.25, 10.0, 0.0, 3.5];
    let dyn_out = session.run_single_f32(TensorInput::Float32 {
        shape: &[6],
        data: &dyn_in,
    })?;
    assert_eq!(dyn_out.shape, vec![6]);
    assert_eq!(dyn_out.data, vec![1.0, -3.0, 4.5, 20.0, 0.0, 7.0]);

    // 3. Wrong tensor rank / shape
    let wrong_rank = session.run_single_f32(TensorInput::Float32 {
        shape: &[2, 2],
        data: &SMOKE_TEST_INPUT,
    });
    assert!(matches!(
        wrong_rank,
        Err(InferenceError::InvalidTensor { .. })
    ));

    // 4. Mismatched buffer length vs shape
    let wrong_len = session.run_single_f32(TensorInput::Float32 {
        shape: &[5],
        data: &SMOKE_TEST_INPUT,
    });
    assert!(matches!(
        wrong_len,
        Err(InferenceError::InvalidTensor { .. })
    ));

    // 5. Wrong input data type (Int64 into Float32 input)
    let int_data = [1_i64, 2, 3, 4];
    let wrong_dtype = session.run_single_f32(TensorInput::Int64 {
        shape: &[4],
        data: &int_data,
    });
    assert!(matches!(
        wrong_dtype,
        Err(InferenceError::UnsupportedDataType { .. })
    ));

    // 6. Missing model file
    let missing_model = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("missing_model.onnx");
    let missing_err = InferenceSession::from_file(
        &runtime,
        &missing_model,
        &SessionConfig::for_device(ComputeDevice::Cpu),
    );
    assert!(matches!(
        missing_err,
        Err(InferenceError::ModelNotFound { .. })
    ));

    // 7. Corrupted ONNX file
    let corrupt_path = std::env::temp_dir().join("ruhmanga_corrupt_test_model.onnx");
    std::fs::write(&corrupt_path, b"not a valid onnx protobuf payload")?;
    let corrupt_err = InferenceSession::from_file(
        &runtime,
        &corrupt_path,
        &SessionConfig::for_device(ComputeDevice::Cpu),
    );
    let _ = std::fs::remove_file(&corrupt_path);
    assert!(matches!(
        corrupt_err,
        Err(InferenceError::InvalidModel { .. })
    ));

    Ok(())
}

#[test]
fn self_test_cpu_and_auto_execute_real_inference() -> Result<(), Box<dyn std::error::Error>> {
    let runtime_cfg = RuntimeConfig::discover();
    let model_path = fixture_path();

    let cpu_report = run_self_test(&runtime_cfg, ComputeDevice::Cpu, 0, 10, Some(&model_path))?;
    assert_eq!(cpu_report.requested_device, ComputeDevice::Cpu);
    assert_eq!(cpu_report.effective_provider, EffectiveProvider::Cpu);
    assert!(cpu_report.output_matched);
    assert_eq!(cpu_report.actual_output, SMOKE_TEST_EXPECTED.to_vec());
    assert_eq!(cpu_report.timing.warm_iterations, 10);

    let auto_report = run_self_test(&runtime_cfg, ComputeDevice::Auto, 0, 10, Some(&model_path))?;
    assert_eq!(auto_report.requested_device, ComputeDevice::Auto);
    assert!(auto_report.output_matched);
    assert_eq!(auto_report.actual_output, SMOKE_TEST_EXPECTED.to_vec());
    if auto_report.effective_provider == EffectiveProvider::Cpu {
        assert!(
            auto_report.fallback_reason.is_some(),
            "Auto mode fallback to CPU must always record an explicit fallback reason"
        );
    }

    Ok(())
}

#[test]
fn strict_cuda_never_silently_falls_back_to_cpu() {
    let runtime_cfg = RuntimeConfig::discover();
    let model_path = fixture_path();

    match run_self_test(&runtime_cfg, ComputeDevice::Cuda, 0, 5, Some(&model_path)) {
        Ok(report) => {
            // If strict CUDA succeeds, it MUST be CUDAExecutionProvider, never CPU.
            assert!(
                matches!(report.effective_provider, EffectiveProvider::Cuda { .. }),
                "strict CUDA mode must never silently return CPUExecutionProvider"
            );
            assert!(report.output_matched);
            assert_eq!(report.actual_output, SMOKE_TEST_EXPECTED.to_vec());
        }
        Err(err) => {
            // Explicit provider failure is valid when CUDA/cuDNN dependencies are absent.
            assert!(
                matches!(
                    err,
                    InferenceError::ProviderUnavailable { .. }
                        | InferenceError::ProviderInitializationFailed { .. }
                        | InferenceError::RuntimeUnavailable { .. }
                ),
                "unexpected error type for strict CUDA failure: {err:?}"
            );
        }
    }

    // Invalid CUDA device index must fail strictly without silently falling back to CPU.
    let invalid_cuda = run_self_test(&runtime_cfg, ComputeDevice::Cuda, 99, 1, Some(&model_path));
    assert!(
        invalid_cuda.is_err(),
        "strict CUDA with invalid device_id=99 must error rather than fall back to CPU"
    );
}

#[test]
fn auto_mode_falls_back_to_cpu_with_explicit_reason_when_cuda_device_unavailable()
-> Result<(), Box<dyn std::error::Error>> {
    let runtime_cfg = RuntimeConfig::discover();
    let model_path = fixture_path();

    let report = run_self_test(&runtime_cfg, ComputeDevice::Auto, 99, 5, Some(&model_path))?;
    assert_eq!(report.requested_device, ComputeDevice::Auto);
    assert_eq!(report.effective_provider, EffectiveProvider::Cpu);
    assert!(
        report.fallback_reason.is_some(),
        "Auto fallback must record an explicit fallback reason"
    );
    assert!(report.output_matched);
    assert_eq!(report.actual_output, SMOKE_TEST_EXPECTED.to_vec());
    Ok(())
}
