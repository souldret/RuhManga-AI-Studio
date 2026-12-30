//! Minimal ONNX model session management, metadata inspection, tensor validation,
//! and typed inference execution.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(feature = "cuda")]
use ort::ep::ExecutionProvider as _;
use ort::session::Session;
use ort::value::{Outlet, TensorElementType, TensorRef, ValueType};
use ruhmanga_core::ExecutionProviderState;
#[cfg(feature = "cuda")]
use ruhmanga_core::probe_native_libraries;
use serde::Serialize;
use tracing::{debug, error, info, warn};

use crate::config::{CudaArenaStrategy, CudnnAlgoSearch, GraphOptLevel, SessionConfig};
use crate::error::{InferenceError, InferenceResult};
#[cfg(feature = "cuda")]
use crate::provider::diagnose_missing_cuda_dependencies;
use crate::provider::{ComputeDevice, EffectiveProvider, is_cuda_compiled};
use crate::runtime::InitializedRuntime;

/// Supported ONNX tensor element data types exposed in metadata and validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TensorDataType {
    Float32,
    Float64,
    Float16,
    BFloat16,
    Int8,
    Int16,
    Int32,
    Int64,
    Uint8,
    Uint16,
    Uint32,
    Uint64,
    Bool,
    String,
    Other(String),
}

impl TensorDataType {
    fn from_ort(ty: TensorElementType) -> Self {
        match ty {
            TensorElementType::Float32 => Self::Float32,
            TensorElementType::Float64 => Self::Float64,
            TensorElementType::Float16 => Self::Float16,
            TensorElementType::Bfloat16 => Self::BFloat16,
            TensorElementType::Int8 => Self::Int8,
            TensorElementType::Int16 => Self::Int16,
            TensorElementType::Int32 => Self::Int32,
            TensorElementType::Int64 => Self::Int64,
            TensorElementType::Uint8 => Self::Uint8,
            TensorElementType::Uint16 => Self::Uint16,
            TensorElementType::Uint32 => Self::Uint32,
            TensorElementType::Uint64 => Self::Uint64,
            TensorElementType::Bool => Self::Bool,
            TensorElementType::String => Self::String,
            other => Self::Other(format!("{other:?}")),
        }
    }
}

/// Single tensor dimension preserving dynamic/symbolic dimensions without turning them into zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TensorDimension {
    Fixed { size: u64 },
    Dynamic { symbol: Option<String> },
}

/// Metadata describing a single model input or output tensor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TensorMetadata {
    pub name: String,
    pub value_kind: String,
    pub data_type: Option<TensorDataType>,
    pub dimensions: Vec<TensorDimension>,
}

/// Model-level metadata extracted from a loaded ONNX session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelMetadataInfo {
    pub path: Option<PathBuf>,
    pub file_size_bytes: Option<u64>,
    pub producer_name: Option<String>,
    pub graph_name: Option<String>,
    pub description: Option<String>,
    pub domain: Option<String>,
    pub version: Option<i64>,
    pub inputs: Vec<TensorMetadata>,
    pub outputs: Vec<TensorMetadata>,
}

/// Typed tensor input supported by the foundation inference runner.
#[derive(Debug, Clone)]
pub enum TensorInput<'a> {
    Float32 { shape: &'a [usize], data: &'a [f32] },
    Int64 { shape: &'a [usize], data: &'a [i64] },
    UInt8 { shape: &'a [usize], data: &'a [u8] },
}

impl TensorInput<'_> {
    /// Returns the element data type of this input tensor.
    #[must_use]
    pub const fn data_type(&self) -> TensorDataType {
        match self {
            Self::Float32 { .. } => TensorDataType::Float32,
            Self::Int64 { .. } => TensorDataType::Int64,
            Self::UInt8 { .. } => TensorDataType::Uint8,
        }
    }

    /// Returns the shape slice of this input tensor.
    #[must_use]
    pub const fn shape(&self) -> &[usize] {
        match self {
            Self::Float32 { shape, .. } | Self::Int64 { shape, .. } | Self::UInt8 { shape, .. } => {
                shape
            }
        }
    }

    /// Returns the number of elements in the backing buffer.
    #[must_use]
    pub const fn len(&self) -> usize {
        match self {
            Self::Float32 { data, .. } => data.len(),
            Self::Int64 { data, .. } => data.len(),
            Self::UInt8 { data, .. } => data.len(),
        }
    }

    /// Returns true if the input buffer has zero elements.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Output tensor returned from float32 inference along with measured duration.
#[derive(Debug, Clone, PartialEq)]
pub struct Float32InferenceOutput {
    pub output_name: String,
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
    pub duration: Duration,
}

/// Typed owned output tensor extracted from a multi-output ONNX session run.
#[derive(Debug, Clone, PartialEq)]
pub enum OwnedTensorOutput {
    Float32 {
        name: String,
        shape: Vec<usize>,
        data: Vec<f32>,
    },
    Int64 {
        name: String,
        shape: Vec<usize>,
        data: Vec<i64>,
    },
    Int32 {
        name: String,
        shape: Vec<usize>,
        data: Vec<i32>,
    },
}

impl OwnedTensorOutput {
    /// Returns the output tensor name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Float32 { name, .. } | Self::Int64 { name, .. } | Self::Int32 { name, .. } => {
                name
            }
        }
    }

    /// Returns the output tensor shape.
    #[must_use]
    pub fn shape(&self) -> &[usize] {
        match self {
            Self::Float32 { shape, .. } | Self::Int64 { shape, .. } | Self::Int32 { shape, .. } => {
                shape
            }
        }
    }
}

/// Result of a multi-input / multi-output ONNX Runtime session run.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiOutputInferenceResult {
    pub outputs: Vec<OwnedTensorOutput>,
    pub duration: Duration,
}

impl MultiOutputInferenceResult {
    /// Looks up a named `float32` output tensor.
    pub fn get_f32(&self, name: &str) -> InferenceResult<(&[usize], &[f32])> {
        let found = self
            .outputs
            .iter()
            .find(|o| o.name() == name)
            .ok_or_else(|| InferenceError::InferenceFailed {
                reason: format!("expected output `{name}` missing from session outputs"),
            })?;
        match found {
            OwnedTensorOutput::Float32 { shape, data, .. } => Ok((shape, data)),
            other => Err(InferenceError::UnsupportedDataType {
                detail: format!(
                    "output `{name}` expected float32, got shape {:?} with non-float32 dtype",
                    other.shape()
                ),
            }),
        }
    }

    /// Looks up a named `int64` output tensor.
    pub fn get_i64(&self, name: &str) -> InferenceResult<(&[usize], &[i64])> {
        let found = self
            .outputs
            .iter()
            .find(|o| o.name() == name)
            .ok_or_else(|| InferenceError::InferenceFailed {
                reason: format!("expected output `{name}` missing from session outputs"),
            })?;
        match found {
            OwnedTensorOutput::Int64 { shape, data, .. } => Ok((shape, data)),
            other => Err(InferenceError::UnsupportedDataType {
                detail: format!(
                    "output `{name}` expected int64, got shape {:?} with non-int64 dtype",
                    other.shape()
                ),
            }),
        }
    }

    /// Looks up a named `int32` output tensor.
    pub fn get_i32(&self, name: &str) -> InferenceResult<(&[usize], &[i32])> {
        let found = self
            .outputs
            .iter()
            .find(|o| o.name() == name)
            .ok_or_else(|| InferenceError::InferenceFailed {
                reason: format!("expected output `{name}` missing from session outputs"),
            })?;
        match found {
            OwnedTensorOutput::Int32 { shape, data, .. } => Ok((shape, data)),
            other => Err(InferenceError::UnsupportedDataType {
                detail: format!(
                    "output `{name}` expected int32, got shape {:?} with non-int32 dtype",
                    other.shape()
                ),
            }),
        }
    }
}

/// Operator execution provider trace extracted from ONNX Runtime profiling output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeExecutionTrace {
    pub node_name: String,
    pub op_name: Option<String>,
    pub provider: String,
}

/// Active ONNX Runtime model session with explicit provider tracking.
#[derive(Debug)]
pub struct InferenceSession {
    session: Session,
    requested_device: ComputeDevice,
    effective_provider: EffectiveProvider,
    fallback_reason: Option<String>,
    metadata: ModelMetadataInfo,
    session_creation_duration: Duration,
    profiling_enabled: bool,
}

impl InferenceSession {
    /// Loads a local ONNX model file and creates a session according to `config`.
    pub fn from_file(
        runtime: &Arc<InitializedRuntime>,
        model_path: impl AsRef<Path>,
        config: &SessionConfig,
    ) -> InferenceResult<Self> {
        let path = model_path.as_ref();
        validate_model_file(path)?;

        let file_size = std::fs::metadata(path)
            .map_err(|source| InferenceError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .len();

        let started = Instant::now();
        let (session, effective_provider, fallback_reason) =
            create_session_with_policy(runtime, ModelSource::File(path), config)?;
        let session_creation_duration = started.elapsed();

        let metadata = extract_model_metadata(&session, Some(path.to_path_buf()), Some(file_size));

        info!(
            requested_device = %config.device,
            effective_provider = %effective_provider,
            fallback_reason = fallback_reason.as_deref().unwrap_or("none"),
            session_init_ms = session_creation_duration.as_secs_f64() * 1000.0,
            inputs = metadata.inputs.len(),
            outputs = metadata.outputs.len(),
            "model session initialized"
        );

        Ok(Self {
            session,
            requested_device: config.device,
            effective_provider,
            fallback_reason,
            metadata,
            session_creation_duration,
            profiling_enabled: config.enable_profiling,
        })
    }

    /// Loads an ONNX model from an in-memory byte slice.
    pub fn from_memory(
        runtime: &Arc<InitializedRuntime>,
        model_bytes: &[u8],
        config: &SessionConfig,
    ) -> InferenceResult<Self> {
        if model_bytes.is_empty() {
            return Err(InferenceError::InvalidModel {
                path: PathBuf::from("<in-memory>"),
                reason: "model byte buffer is empty".to_owned(),
            });
        }

        let started = Instant::now();
        let (session, effective_provider, fallback_reason) =
            create_session_with_policy(runtime, ModelSource::Memory(model_bytes), config)?;
        let session_creation_duration = started.elapsed();

        let metadata = extract_model_metadata(&session, None, Some(model_bytes.len() as u64));

        Ok(Self {
            session,
            requested_device: config.device,
            effective_provider,
            fallback_reason,
            metadata,
            session_creation_duration,
            profiling_enabled: config.enable_profiling,
        })
    }

    /// Returns the requested compute device policy.
    #[must_use]
    pub const fn requested_device(&self) -> ComputeDevice {
        self.requested_device
    }

    /// Returns the execution provider actually bound to this session.
    #[must_use]
    pub fn effective_provider(&self) -> &EffectiveProvider {
        &self.effective_provider
    }

    /// Returns the fallback reason if `Auto` mode fell back from CUDA to CPU.
    #[must_use]
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    /// Returns extracted model input/output and graph metadata.
    #[must_use]
    pub fn metadata(&self) -> &ModelMetadataInfo {
        &self.metadata
    }

    /// Returns how long session creation took.
    #[must_use]
    pub const fn session_creation_duration(&self) -> Duration {
        self.session_creation_duration
    }

    /// Runs single-input -> single-output `float32` inference with strict shape and dtype validation.
    ///
    /// Uses `TensorRef::from_array_view` to avoid unnecessary input buffer copies.
    pub fn run_single_f32(
        &mut self,
        input: TensorInput<'_>,
    ) -> InferenceResult<Float32InferenceOutput> {
        let first_input =
            self.metadata
                .inputs
                .first()
                .ok_or_else(|| InferenceError::InvalidTensor {
                    reason: "model defines no inputs".to_owned(),
                })?;
        let first_output =
            self.metadata
                .outputs
                .first()
                .ok_or_else(|| InferenceError::InvalidTensor {
                    reason: "model defines no outputs".to_owned(),
                })?;

        validate_tensor_input(first_input, &input)?;

        let input_name = first_input.name.clone();
        let output_name = first_output.name.clone();

        let started = Instant::now();
        let outputs = match input {
            TensorInput::Float32 { shape, data } => {
                let tensor_ref = TensorRef::from_array_view((shape, data)).map_err(|err| {
                    error!(error = %err, "failed to construct float32 TensorRef");
                    InferenceError::invalid_tensor(format!(
                        "failed to build float32 input tensor: {err}"
                    ))
                })?;
                self.session
                    .run(ort::inputs![input_name.as_str() => tensor_ref])
                    .map_err(|err| {
                        error!(error = %err, "ONNX Runtime inference execution failed");
                        InferenceError::InferenceFailed {
                            reason: err.to_string(),
                        }
                    })?
            }
            TensorInput::Int64 { .. } | TensorInput::UInt8 { .. } => {
                return Err(InferenceError::unsupported_data_type(
                    "run_single_f32 expects a float32 input tensor",
                ));
            }
        };
        let duration = started.elapsed();

        let output_value =
            outputs
                .get(output_name.as_str())
                .ok_or_else(|| InferenceError::InferenceFailed {
                    reason: format!("expected output `{output_name}` missing from session outputs"),
                })?;

        let (raw_shape, slice) = output_value.try_extract_tensor::<f32>().map_err(|err| {
            InferenceError::UnsupportedDataType {
                detail: format!("failed to extract float32 output `{output_name}`: {err}"),
            }
        })?;

        let mut out_shape = Vec::with_capacity(raw_shape.len());
        for &dim in raw_shape.iter() {
            let dim_usize = usize::try_from(dim).map_err(|_| InferenceError::InferenceFailed {
                reason: format!("output tensor reported negative or overflowing dimension `{dim}`"),
            })?;
            out_shape.push(dim_usize);
        }

        debug!(
            effective_provider = %self.effective_provider,
            inference_us = duration.as_secs_f64() * 1_000_000.0,
            "inference completed"
        );

        Ok(Float32InferenceOutput {
            output_name,
            shape: out_shape,
            data: slice.to_vec(),
            duration,
        })
    }

    /// Runs a general multi-input, multi-output inference pass with strict named input
    /// validation and typed output extraction (`Float32`, `Int64`, `Int32`).
    pub fn run_named(
        &mut self,
        named_inputs: &[(&str, TensorInput<'_>)],
    ) -> InferenceResult<MultiOutputInferenceResult> {
        if named_inputs.len() != self.metadata.inputs.len() {
            return Err(InferenceError::InvalidTensor {
                reason: format!(
                    "model expects {} input(s), got {}",
                    self.metadata.inputs.len(),
                    named_inputs.len()
                ),
            });
        }

        let mut ort_inputs: Vec<(&str, ort::session::SessionInputValue<'_>)> =
            Vec::with_capacity(named_inputs.len());

        for &(name, ref input) in named_inputs {
            let expected = self
                .metadata
                .inputs
                .iter()
                .find(|m| m.name == name)
                .ok_or_else(|| InferenceError::InvalidTensor {
                    reason: format!("model has no input named `{name}`"),
                })?;
            validate_tensor_input(expected, input)?;

            let value: ort::session::SessionInputValue<'_> = match *input {
                TensorInput::Float32 { shape, data } => {
                    let tensor_ref = TensorRef::from_array_view((shape, data)).map_err(|err| {
                        InferenceError::invalid_tensor(format!(
                            "failed to build float32 input `{name}`: {err}"
                        ))
                    })?;
                    tensor_ref.into()
                }
                TensorInput::Int64 { shape, data } => {
                    let tensor_ref = TensorRef::from_array_view((shape, data)).map_err(|err| {
                        InferenceError::invalid_tensor(format!(
                            "failed to build int64 input `{name}`: {err}"
                        ))
                    })?;
                    tensor_ref.into()
                }
                TensorInput::UInt8 { shape, data } => {
                    let tensor_ref = TensorRef::from_array_view((shape, data)).map_err(|err| {
                        InferenceError::invalid_tensor(format!(
                            "failed to build uint8 input `{name}`: {err}"
                        ))
                    })?;
                    tensor_ref.into()
                }
            };
            ort_inputs.push((name, value));
        }

        let started = Instant::now();
        let outputs = self.session.run(ort_inputs).map_err(|err| {
            error!(error = %err, "ONNX Runtime multi-IO inference execution failed");
            InferenceError::InferenceFailed {
                reason: err.to_string(),
            }
        })?;
        let duration = started.elapsed();

        let mut extracted = Vec::with_capacity(self.metadata.outputs.len());
        for out_meta in &self.metadata.outputs {
            let out_val = outputs.get(out_meta.name.as_str()).ok_or_else(|| {
                InferenceError::InferenceFailed {
                    reason: format!(
                        "expected output `{}` missing from session outputs",
                        out_meta.name
                    ),
                }
            })?;

            let owned = match out_meta.data_type {
                Some(TensorDataType::Float32) => {
                    let (raw_shape, slice) =
                        out_val.try_extract_tensor::<f32>().map_err(|err| {
                            InferenceError::UnsupportedDataType {
                                detail: format!(
                                    "failed to extract float32 output `{}`: {err}",
                                    out_meta.name
                                ),
                            }
                        })?;
                    OwnedTensorOutput::Float32 {
                        name: out_meta.name.clone(),
                        shape: convert_ort_shape(raw_shape)?,
                        data: slice.to_vec(),
                    }
                }
                Some(TensorDataType::Int64) => {
                    let (raw_shape, slice) =
                        out_val.try_extract_tensor::<i64>().map_err(|err| {
                            InferenceError::UnsupportedDataType {
                                detail: format!(
                                    "failed to extract int64 output `{}`: {err}",
                                    out_meta.name
                                ),
                            }
                        })?;
                    OwnedTensorOutput::Int64 {
                        name: out_meta.name.clone(),
                        shape: convert_ort_shape(raw_shape)?,
                        data: slice.to_vec(),
                    }
                }
                Some(TensorDataType::Int32) => {
                    let (raw_shape, slice) =
                        out_val.try_extract_tensor::<i32>().map_err(|err| {
                            InferenceError::UnsupportedDataType {
                                detail: format!(
                                    "failed to extract int32 output `{}`: {err}",
                                    out_meta.name
                                ),
                            }
                        })?;
                    OwnedTensorOutput::Int32 {
                        name: out_meta.name.clone(),
                        shape: convert_ort_shape(raw_shape)?,
                        data: slice.to_vec(),
                    }
                }
                ref other => {
                    return Err(InferenceError::UnsupportedDataType {
                        detail: format!(
                            "output `{}` uses unsupported data type {:?}",
                            out_meta.name, other
                        ),
                    });
                }
            };
            extracted.push(owned);
        }

        debug!(
            effective_provider = %self.effective_provider,
            outputs = extracted.len(),
            inference_ms = duration.as_secs_f64() * 1000.0,
            "multi-IO inference completed"
        );

        Ok(MultiOutputInferenceResult {
            outputs: extracted,
            duration,
        })
    }

    /// Finalizes ONNX Runtime profiling (when enabled) and extracts per-node execution providers.
    pub fn collect_node_execution_traces(&mut self) -> InferenceResult<Vec<NodeExecutionTrace>> {
        if !self.profiling_enabled {
            return Ok(Vec::new());
        }

        let profile_path_str =
            self.session
                .end_profiling()
                .map_err(|err| InferenceError::InferenceFailed {
                    reason: format!("failed to finalize ONNX Runtime profiling: {err}"),
                })?;

        let profile_path = PathBuf::from(&profile_path_str);
        let raw_json =
            std::fs::read_to_string(&profile_path).map_err(|source| InferenceError::Io {
                path: profile_path.clone(),
                source,
            })?;

        // Best-effort cleanup of the temporary profiling trace file.
        let _ = std::fs::remove_file(&profile_path);

        parse_ort_profiling_providers(&raw_json)
    }
}

/// Inspects an ONNX model file's metadata using a lightweight CPU session.
pub fn inspect_model_file(
    runtime: &Arc<InitializedRuntime>,
    model_path: impl AsRef<Path>,
) -> InferenceResult<ModelMetadataInfo> {
    let config = SessionConfig::for_device(ComputeDevice::Cpu);
    let session = InferenceSession::from_file(runtime, model_path, &config)?;
    Ok(session.metadata().clone())
}

/// Validates tensor rank, fixed dimensions, element count overflow, and data type.
pub fn validate_tensor_input(
    expected: &TensorMetadata,
    input: &TensorInput<'_>,
) -> InferenceResult<()> {
    if let Some(ref expected_dtype) = expected.data_type
        && *expected_dtype != input.data_type()
    {
        return Err(InferenceError::unsupported_data_type(format!(
            "input `{}` expects {:?}, got {:?}",
            expected.name,
            expected_dtype,
            input.data_type()
        )));
    }

    let shape = input.shape();
    if shape.len() != expected.dimensions.len() {
        return Err(InferenceError::invalid_tensor(format!(
            "input `{}` rank mismatch: model expects {} dimension(s), got {} ({:?})",
            expected.name,
            expected.dimensions.len(),
            shape.len(),
            shape
        )));
    }

    for (axis, (dim_spec, &actual)) in expected.dimensions.iter().zip(shape.iter()).enumerate() {
        if let TensorDimension::Fixed { size } = dim_spec
            && (actual as u64) != *size
        {
            return Err(InferenceError::invalid_tensor(format!(
                "input `{}` axis {axis} mismatch: model expects fixed size {size}, got {actual}",
                expected.name
            )));
        }
    }

    let expected_elements = checked_element_count(shape)?;
    if input.len() != expected_elements {
        return Err(InferenceError::invalid_tensor(format!(
            "input `{}` element count mismatch: shape {:?} requires {} element(s), got {}",
            expected.name,
            shape,
            expected_elements,
            input.len()
        )));
    }

    Ok(())
}

/// Computes the total element count for a tensor shape with integer overflow protection.
pub fn checked_element_count(shape: &[usize]) -> InferenceResult<usize> {
    let mut total: usize = 1;
    for &dim in shape {
        total = total.checked_mul(dim).ok_or_else(|| {
            InferenceError::invalid_tensor(format!(
                "tensor shape {:?} overflows usize element count",
                shape
            ))
        })?;
    }
    Ok(total)
}

/// Parses ONNX Runtime Chrome-trace JSON profiling output to identify which
/// execution provider actually ran each graph operator (`Node` category).
pub fn parse_ort_profiling_providers(raw_json: &str) -> InferenceResult<Vec<NodeExecutionTrace>> {
    let events: Vec<serde_json::Value> =
        serde_json::from_str(raw_json).map_err(|err| InferenceError::InferenceFailed {
            reason: format!("failed to parse ONNX Runtime profiling JSON: {err}"),
        })?;

    let mut traces = Vec::new();
    for event in events {
        let cat = event.get("cat").and_then(serde_json::Value::as_str);
        if cat != Some("Node") {
            continue;
        }
        let Some(args) = event.get("args") else {
            continue;
        };
        let Some(provider) = args.get("provider").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let node_name = event
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("<unnamed>")
            .to_owned();
        let op_name = args
            .get("op_name")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned);

        traces.push(NodeExecutionTrace {
            node_name,
            op_name,
            provider: provider.to_owned(),
        });
    }

    Ok(traces)
}

enum ModelSource<'a> {
    File(&'a Path),
    Memory(&'a [u8]),
}

fn convert_ort_shape(raw_shape: &ort::value::Shape) -> InferenceResult<Vec<usize>> {
    let mut out_shape = Vec::with_capacity(raw_shape.len());
    for &dim in raw_shape.iter() {
        let dim_usize = usize::try_from(dim).map_err(|_| InferenceError::InferenceFailed {
            reason: format!("output tensor reported negative or overflowing dimension `{dim}`"),
        })?;
        out_shape.push(dim_usize);
    }
    Ok(out_shape)
}

fn validate_model_file(path: &Path) -> InferenceResult<()> {
    if !path.exists() {
        return Err(InferenceError::ModelNotFound {
            path: path.to_path_buf(),
        });
    }
    if !path.is_file() {
        return Err(InferenceError::InvalidModel {
            path: path.to_path_buf(),
            reason: "path exists but is not a regular file".to_owned(),
        });
    }
    Ok(())
}

fn create_session_with_policy(
    runtime: &Arc<InitializedRuntime>,
    source: ModelSource<'_>,
    config: &SessionConfig,
) -> InferenceResult<(Session, EffectiveProvider, Option<String>)> {
    match config.device {
        ComputeDevice::Cpu => {
            let session = build_cpu_session(runtime, source, config)?;
            Ok((session, EffectiveProvider::Cpu, None))
        }
        ComputeDevice::Cuda => {
            // `cuda_ep.error_on_failure()` strictly enforces CUDA provider initialization (never
            // silently falling back to CPU-only if CUDA/cuDNN is unavailable), while allowing
            // standard ONNX Runtime graph partitioning for tiny scalar Shape/ConstantOfShape ops
            // required by real vision models (RT-DETR, PP-OCRv5, Manga OCR, LaMa).
            let session = build_cuda_session(runtime, source, config, false)?;
            Ok((
                session,
                EffectiveProvider::Cuda {
                    device_id: config.cuda_device_id,
                },
                None,
            ))
        }
        ComputeDevice::Auto => {
            // Fast-path optimization verified against Task 011 baseline:
            // Large Conv vision models (>1 MiB, e.g., RT-DETR, Comic Text Mask, OCR, LaMa) require
            // cuDNN 9 on CUDA EP. Skipping futile CUDA context/weight upload when `cudnn64_9.dll`
            // is absent avoids multi-second startup stalls and hundreds of MiB of wasted private RAM
            // while preserving exact strict-CUDA failure semantics for `ComputeDevice::Cuda` and
            // keeping small non-Conv models (such as the Task 002 `Add` smoke test) eligible for CUDA!
            if is_large_vision_model(&source) && !runtime.cudnn9_detected() {
                let reason = "cuDNN 9 (cudnn64_9.dll) not detected on host — skipped futile CUDA session upload for vision model and routed directly to CPUExecutionProvider".to_owned();
                warn!(
                    fallback_reason = %reason,
                    "Auto mode: fast-pathing vision model directly to CPUExecutionProvider"
                );
                let session = build_cpu_session(runtime, source, config)?;
                return Ok((session, EffectiveProvider::Cpu, Some(reason)));
            }
            // In Auto mode, allow ONNX Runtime hybrid CUDA+CPU partitioning so heavy Conv/MatMul
            // operators execute on GPU while tiny scalar Shape/ConstantOfShape ops run on CPU EP.
            match build_cuda_session(runtime, source_ref(&source), config, false) {
                Ok(session) => Ok((
                    session,
                    EffectiveProvider::Cuda {
                        device_id: config.cuda_device_id,
                    },
                    None,
                )),
                Err(cuda_err) => {
                    let reason = cuda_err.to_string();
                    warn!(
                        fallback_reason = %reason,
                        "Auto mode: CUDA unavailable or failed initialization; falling back to CPUExecutionProvider"
                    );
                    let session = build_cpu_session(runtime, source, config)?;
                    Ok((session, EffectiveProvider::Cpu, Some(reason)))
                }
            }
        }
    }
}

fn source_ref<'a>(source: &'a ModelSource<'a>) -> ModelSource<'a> {
    match source {
        ModelSource::File(p) => ModelSource::File(p),
        ModelSource::Memory(b) => ModelSource::Memory(b),
    }
}

fn is_large_vision_model(source: &ModelSource<'_>) -> bool {
    const ONE_MIB: u64 = 1024 * 1024;
    match source {
        ModelSource::File(p) => std::fs::metadata(p).is_ok_and(|m| m.len() >= ONE_MIB),
        ModelSource::Memory(b) => (b.len() as u64) >= ONE_MIB,
    }
}

fn build_cpu_session(
    runtime: &Arc<InitializedRuntime>,
    source: ModelSource<'_>,
    config: &SessionConfig,
) -> InferenceResult<Session> {
    let mut builder = configure_common_builder(runtime, config)?;
    let use_arena = config
        .enable_cpu_mem_arena
        .unwrap_or(runtime.default_tuning().enable_cpu_mem_arena);
    let cpu_ep = ort::ep::CPU::default()
        .with_arena_allocator(use_arena)
        .build();
    builder = builder.with_execution_providers([cpu_ep]).map_err(|err| {
        InferenceError::ProviderInitializationFailed {
            provider: "CPUExecutionProvider",
            reason: err.to_string(),
        }
    })?;

    commit_session(builder, source)
}

fn build_cuda_session(
    runtime: &Arc<InitializedRuntime>,
    source: ModelSource<'_>,
    config: &SessionConfig,
    strict_no_cpu_fallback: bool,
) -> InferenceResult<Session> {
    if !is_cuda_compiled() {
        return Err(InferenceError::ProviderUnavailable {
            provider: "CUDAExecutionProvider",
            state: ExecutionProviderState::NotCompiled,
            reason: "ruhmanga-inference was compiled without the `cuda` feature".to_owned(),
        });
    }

    #[cfg(feature = "cuda")]
    {
        let extra_dirs: Vec<PathBuf> = runtime
            .library_dir()
            .map(|d| vec![d.to_path_buf()])
            .unwrap_or_default();
        let probes = probe_native_libraries(&extra_dirs);
        let missing = diagnose_missing_cuda_dependencies(&probes);

        let ep_available = ort::ep::CUDA::is_available().unwrap_or(false);
        if !ep_available {
            let detail = if missing.is_empty() {
                "loaded ONNX Runtime binary does not expose CUDAExecutionProvider".to_owned()
            } else {
                format!(
                    "CUDAExecutionProvider is not available; missing dependencies: {}",
                    missing.join("; ")
                )
            };
            return Err(InferenceError::ProviderUnavailable {
                provider: "CUDAExecutionProvider",
                state: if missing.is_empty() {
                    ExecutionProviderState::RegistrationFailed
                } else {
                    ExecutionProviderState::DependenciesMissing
                },
                reason: detail,
            });
        }

        let mut builder = configure_common_builder(runtime, config)?;
        if strict_no_cpu_fallback {
            // Enforce strict CUDA execution: fail session commit if any operator falls back to CPU.
            builder = builder.with_disable_cpu_fallback().map_err(|err| {
                InferenceError::ProviderInitializationFailed {
                    provider: "CUDAExecutionProvider",
                    reason: format!("failed to disable CPU fallback: {err}"),
                }
            })?;
        }

        let tuning = runtime.default_tuning();
        let mut cuda_builder = ort::ep::CUDA::default()
            .with_device_id(config.cuda_device_id)
            .with_arena_extend_strategy(match tuning.cuda_arena_extend_strategy {
                CudaArenaStrategy::NextPowerOfTwo => ort::ep::ArenaExtendStrategy::NextPowerOfTwo,
                CudaArenaStrategy::SameAsRequested => ort::ep::ArenaExtendStrategy::SameAsRequested,
            })
            .with_conv_algorithm_search(match tuning.cudnn_conv_algo_search {
                CudnnAlgoSearch::Default => ort::ep::cuda::ConvAlgorithmSearch::Default,
                CudnnAlgoSearch::Heuristic => ort::ep::cuda::ConvAlgorithmSearch::Heuristic,
                CudnnAlgoSearch::Exhaustive => ort::ep::cuda::ConvAlgorithmSearch::Exhaustive,
            });
        if let Some(limit) = config
            .cuda_memory_limit_bytes
            .or(tuning.cuda_memory_limit_bytes)
        {
            cuda_builder = cuda_builder.with_memory_limit(limit);
        }
        let cuda_ep = cuda_builder.build().error_on_failure();
        let providers = if strict_no_cpu_fallback {
            vec![cuda_ep]
        } else {
            let use_arena = config
                .enable_cpu_mem_arena
                .unwrap_or(runtime.default_tuning().enable_cpu_mem_arena);
            let cpu_ep = ort::ep::CPU::default()
                .with_arena_allocator(use_arena)
                .build();
            vec![cuda_ep, cpu_ep]
        };

        builder = builder.with_execution_providers(providers).map_err(|err| {
            let extra = if missing.is_empty() {
                String::new()
            } else {
                format!(" (missing dependencies detected: {})", missing.join("; "))
            };
            InferenceError::ProviderInitializationFailed {
                provider: "CUDAExecutionProvider",
                reason: format!("{err}{extra}"),
            }
        })?;

        commit_session(builder, source).map_err(|err| match err {
            InferenceError::InvalidModel { reason, .. } => {
                let mut notes = Vec::new();
                if !missing.is_empty() {
                    notes.push(format!("missing dependencies: {}", missing.join("; ")));
                }
                if !crate::provider::is_cudnn9_present(&probes) {
                    notes.push(
                        "cuDNN 9 (cudnn64_9.dll) not detected — required for Conv/vision models on CUDA EP"
                            .to_owned(),
                    );
                }
                let extra = if notes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", notes.join("; "))
                };
                InferenceError::ProviderInitializationFailed {
                    provider: "CUDAExecutionProvider",
                    reason: format!("{reason}{extra}"),
                }
            }
            other => other,
        })
    }

    #[cfg(not(feature = "cuda"))]
    {
        let _ = (runtime, source, config);
        Err(InferenceError::ProviderUnavailable {
            provider: "CUDAExecutionProvider",
            state: ExecutionProviderState::NotCompiled,
            reason: "ruhmanga-inference was compiled without the `cuda` feature".to_owned(),
        })
    }
}

fn configure_common_builder(
    runtime: &Arc<InitializedRuntime>,
    config: &SessionConfig,
) -> InferenceResult<ort::session::builder::SessionBuilder> {
    let mut builder =
        Session::builder(runtime.environment()).map_err(|err| InferenceError::InferenceFailed {
            reason: format!("failed to create ONNX Runtime SessionBuilder: {err}"),
        })?;
    let tuning = runtime.default_tuning();

    let opt_level = config
        .graph_optimization_level
        .unwrap_or(tuning.graph_optimization_level);
    builder = builder
        .with_optimization_level(match opt_level {
            GraphOptLevel::Disable => ort::session::builder::GraphOptimizationLevel::Disable,
            GraphOptLevel::Level1 => ort::session::builder::GraphOptimizationLevel::Level1,
            GraphOptLevel::Level2 => ort::session::builder::GraphOptimizationLevel::Level2,
            GraphOptLevel::Level3 => ort::session::builder::GraphOptimizationLevel::Level3,
        })
        .map_err(|err| InferenceError::InferenceFailed {
            reason: format!("failed to configure graph optimization level: {err}"),
        })?;

    let mem_pattern = config
        .enable_memory_pattern
        .unwrap_or(tuning.enable_memory_pattern);
    builder = builder.with_memory_pattern(mem_pattern).map_err(|err| {
        InferenceError::InferenceFailed {
            reason: format!("failed to configure memory_pattern={mem_pattern}: {err}"),
        }
    })?;

    if let Some(intra) = config.intra_threads.or(tuning.intra_threads) {
        builder =
            builder
                .with_intra_threads(intra)
                .map_err(|err| InferenceError::InferenceFailed {
                    reason: format!("failed to configure intra_threads={intra}: {err}"),
                })?;
    }

    if let Some(inter) = config.inter_threads.or(tuning.inter_threads) {
        builder =
            builder
                .with_inter_threads(inter)
                .map_err(|err| InferenceError::InferenceFailed {
                    reason: format!("failed to configure inter_threads={inter}: {err}"),
                })?;
    }

    if let Some(spin) = tuning.intra_op_spinning {
        builder = builder.with_intra_op_spinning(spin).map_err(|err| {
            InferenceError::InferenceFailed {
                reason: format!("failed to configure intra_op_spinning={spin}: {err}"),
            }
        })?;
    }

    if config.enable_profiling {
        let profile_prefix = unique_profiling_prefix();
        builder = builder.with_profiling(profile_prefix).map_err(|err| {
            InferenceError::InferenceFailed {
                reason: format!("failed to enable ONNX Runtime profiling: {err}"),
            }
        })?;
    }

    Ok(builder)
}

fn commit_session(
    mut builder: ort::session::builder::SessionBuilder,
    source: ModelSource<'_>,
) -> InferenceResult<Session> {
    match source {
        ModelSource::File(path) => {
            builder
                .commit_from_file(path)
                .map_err(|err| InferenceError::InvalidModel {
                    path: path.to_path_buf(),
                    reason: err.to_string(),
                })
        }
        ModelSource::Memory(bytes) => {
            builder
                .commit_from_memory(bytes)
                .map_err(|err| InferenceError::InvalidModel {
                    path: PathBuf::from("<in-memory>"),
                    reason: err.to_string(),
                })
        }
    }
}

fn unique_profiling_prefix() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("ruhmanga_ort_profile_{pid}_{nanos}"))
}

fn extract_model_metadata(
    session: &Session,
    path: Option<PathBuf>,
    file_size_bytes: Option<u64>,
) -> ModelMetadataInfo {
    let ort_meta = session.metadata().ok();

    let producer_name = ort_meta.as_ref().and_then(|m| m.producer());
    let graph_name = ort_meta.as_ref().and_then(|m| m.name());
    let description = ort_meta.as_ref().and_then(|m| m.description());
    let domain = ort_meta.as_ref().and_then(|m| m.domain());
    let version = ort_meta.as_ref().and_then(|m| m.version());

    let inputs = session.inputs().iter().map(outlet_to_metadata).collect();
    let outputs = session.outputs().iter().map(outlet_to_metadata).collect();

    ModelMetadataInfo {
        path,
        file_size_bytes,
        producer_name,
        graph_name,
        description,
        domain,
        version,
        inputs,
        outputs,
    }
}

fn outlet_to_metadata(outlet: &Outlet) -> TensorMetadata {
    match outlet.dtype() {
        ValueType::Tensor {
            ty,
            shape,
            dimension_symbols,
        } => {
            let dimensions = shape
                .iter()
                .enumerate()
                .map(|(idx, &dim)| {
                    if dim < 0 {
                        let symbol = dimension_symbols
                            .get(idx)
                            .filter(|s| !s.is_empty())
                            .cloned();
                        TensorDimension::Dynamic { symbol }
                    } else {
                        TensorDimension::Fixed { size: dim as u64 }
                    }
                })
                .collect();

            TensorMetadata {
                name: outlet.name().to_owned(),
                value_kind: "tensor".to_owned(),
                data_type: Some(TensorDataType::from_ort(*ty)),
                dimensions,
            }
        }
        ValueType::Sequence(_) => TensorMetadata {
            name: outlet.name().to_owned(),
            value_kind: "sequence".to_owned(),
            data_type: None,
            dimensions: Vec::new(),
        },
        ValueType::Map { .. } => TensorMetadata {
            name: outlet.name().to_owned(),
            value_kind: "map".to_owned(),
            data_type: None,
            dimensions: Vec::new(),
        },
        ValueType::Optional(_) => TensorMetadata {
            name: outlet.name().to_owned(),
            value_kind: "optional".to_owned(),
            data_type: None,
            dimensions: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_element_count_catches_overflow() {
        assert_eq!(checked_element_count(&[2, 3, 4]).ok(), Some(24));
        assert!(checked_element_count(&[usize::MAX, 2]).is_err());
    }

    #[test]
    fn validates_dynamic_and_fixed_dimensions_correctly() {
        let meta = TensorMetadata {
            name: "X".to_owned(),
            value_kind: "tensor".to_owned(),
            data_type: Some(TensorDataType::Float32),
            dimensions: vec![
                TensorDimension::Dynamic {
                    symbol: Some("N".to_owned()),
                },
                TensorDimension::Fixed { size: 4 },
            ],
        };

        let ok_data = [1.0_f32; 8];
        assert!(
            validate_tensor_input(
                &meta,
                &TensorInput::Float32 {
                    shape: &[2, 4],
                    data: &ok_data,
                }
            )
            .is_ok()
        );

        // Wrong fixed axis size
        assert!(
            validate_tensor_input(
                &meta,
                &TensorInput::Float32 {
                    shape: &[2, 3],
                    data: &[1.0_f32; 6],
                }
            )
            .is_err()
        );

        // Wrong rank
        assert!(
            validate_tensor_input(
                &meta,
                &TensorInput::Float32 {
                    shape: &[8],
                    data: &ok_data,
                }
            )
            .is_err()
        );

        // Wrong dtype
        let int_data = [1_i64; 8];
        assert!(matches!(
            validate_tensor_input(
                &meta,
                &TensorInput::Int64 {
                    shape: &[2, 4],
                    data: &int_data,
                }
            ),
            Err(InferenceError::UnsupportedDataType { .. })
        ));
    }

    #[test]
    fn parses_ort_profiling_json_node_providers() -> InferenceResult<()> {
        let sample = r#"[
            {"cat": "Session", "name": "model_run", "args": {}},
            {"cat": "Node", "name": "add_self_kernel_time", "args": {"op_name": "Add", "provider": "CUDAExecutionProvider"}}
        ]"#;
        let traces = parse_ort_profiling_providers(sample)?;
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].op_name.as_deref(), Some("Add"));
        assert_eq!(traces[0].provider, "CUDAExecutionProvider");
        Ok(())
    }
}
