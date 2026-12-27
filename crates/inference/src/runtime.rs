//! Centralized, once-per-process ONNX Runtime dynamic library initialization.
//!
//! Uses `ort`'s `load-dynamic` backend so the main binary has no load-time DLL
//! dependency on `onnxruntime.dll`. Basic CLI commands (`--help`, `--version`,
//! `doctor`) remain operational even when the native ONNX Runtime library is absent.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ort::environment::Environment;
#[cfg(feature = "cuda")]
use ort::ep::ExecutionProvider as _;
use tracing::{error, info, warn};

use crate::config::{RuntimeConfig, SessionTuning};
use crate::error::{InferenceError, InferenceResult};

/// Pin-aligned `ort` crate version compiled into `ruhmanga-inference`.
pub const ORT_CRATE_VERSION: &str = "2.0.0-rc.15";

/// Target ONNX Runtime C API version requested via `ort`'s `api-31` feature.
pub const TARGET_ORT_API_VERSION: u32 = 31;

/// Immutable handle to the process-wide initialized ONNX Runtime environment.
#[derive(Debug)]
pub struct InitializedRuntime {
    environment: Environment,
    library_path: PathBuf,
    build_info: String,
    parsed_version: Option<String>,
    init_duration: Duration,
    default_tuning: SessionTuning,
    cudnn9_detected: bool,
}

impl InitializedRuntime {
    /// Returns the default process-wide session tuning captured at runtime init.
    #[must_use]
    pub fn default_tuning(&self) -> &SessionTuning {
        &self.default_tuning
    }

    /// Returns whether `cudnn64_9.dll` (cuDNN 9) was detected at runtime init.
    #[must_use]
    pub const fn cudnn9_detected(&self) -> bool {
        self.cudnn9_detected
    }
    /// Returns the shared `ort::Environment` handle.
    #[must_use]
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// Returns the resolved path of the loaded ONNX Runtime dynamic library.
    #[must_use]
    pub fn library_path(&self) -> &Path {
        &self.library_path
    }

    /// Returns the directory containing the loaded ONNX Runtime dynamic library.
    #[must_use]
    pub fn library_dir(&self) -> Option<&Path> {
        self.library_path.parent()
    }

    /// Returns the raw build info string reported by ONNX Runtime.
    #[must_use]
    pub fn build_info(&self) -> &str {
        &self.build_info
    }

    /// Returns the parsed ONNX Runtime semantic version (e.g. `1.31.0`), if present.
    #[must_use]
    pub fn version(&self) -> Option<&str> {
        self.parsed_version.as_deref()
    }

    /// Returns how long initial runtime library loading and environment creation took.
    #[must_use]
    pub fn init_duration(&self) -> Duration {
        self.init_duration
    }

    /// Queries whether ONNX Runtime reports `CUDAExecutionProvider` in its provider list.
    #[must_use]
    pub fn is_cuda_ep_available_in_runtime(&self) -> Option<bool> {
        #[cfg(feature = "cuda")]
        {
            ort::ep::CUDA::is_available().ok()
        }
        #[cfg(not(feature = "cuda"))]
        {
            None
        }
    }
}

static PROCESS_RUNTIME: OnceLock<Arc<InitializedRuntime>> = OnceLock::new();

/// Returns the already-initialized process runtime, if initialization succeeded earlier.
#[must_use]
pub fn current_runtime() -> Option<Arc<InitializedRuntime>> {
    PROCESS_RUNTIME.get().cloned()
}

/// Initializes ONNX Runtime once for the current process, or returns the existing handle.
///
/// Reloading a different ONNX Runtime shared library within the same process is not
/// supported by ONNX Runtime's C API and returns `InferenceError::RuntimeAlreadyInitialized`.
pub fn initialize_runtime(config: &RuntimeConfig) -> InferenceResult<Arc<InitializedRuntime>> {
    if let Some(existing) = PROCESS_RUNTIME.get() {
        if let Some(ref requested) = config.library_path
            && !paths_refer_to_same_file(&existing.library_path, requested)
        {
            return Err(InferenceError::RuntimeAlreadyInitialized {
                active_path: existing.library_path.clone(),
                requested_path: requested.clone(),
            });
        }
        return Ok(Arc::clone(existing));
    }

    let resolved_path = resolve_runtime_library_path(config)?;
    info!(
        library_file = %resolved_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "onnxruntime".to_owned()),
        "initializing ONNX Runtime dynamically"
    );

    let started = Instant::now();
    let builder = ort::init_from(&resolved_path).map_err(|err| {
        error!(error = %err, "failed to load ONNX Runtime dynamic library");
        InferenceError::runtime_unavailable(
            format!(
                "failed to load ONNX Runtime dynamic library ({err}). Ensure the DLL matches ONNX Runtime API v{TARGET_ORT_API_VERSION} (1.31+) and that Visual C++ 2019+ runtime is installed."
            ),
            Some(resolved_path.clone()),
        )
    })?;

    let environment = builder
        .with_name("ruhmanga-ai-studio")
        .build()
        .map_err(|err| {
            error!(error = %err, "failed to build ONNX Runtime environment");
            InferenceError::runtime_unavailable(
                format!("ONNX Runtime environment initialization failed: {err}"),
                Some(resolved_path.clone()),
            )
        })?;

    let init_duration = started.elapsed();
    let build_info = ort::info().to_owned();
    let parsed_version = resolve_ort_version(&build_info, &resolved_path);

    info!(
        ort_version = parsed_version.as_deref().unwrap_or("unknown"),
        init_ms = init_duration.as_secs_f64() * 1000.0,
        "ONNX Runtime initialized"
    );

    let extra_dirs: Vec<PathBuf> = resolved_path
        .parent()
        .map(|d| vec![d.to_path_buf()])
        .unwrap_or_default();
    let probes = ruhmanga_core::probe_native_libraries(&extra_dirs);
    let cudnn9_detected = crate::provider::is_cudnn9_present(&probes);

    let runtime = Arc::new(InitializedRuntime {
        environment,
        library_path: resolved_path,
        build_info,
        parsed_version,
        init_duration,
        default_tuning: config.default_tuning.clone(),
        cudnn9_detected,
    });

    if PROCESS_RUNTIME.set(Arc::clone(&runtime)).is_err() {
        warn!("concurrent ONNX Runtime initialization detected; reusing winning instance");
        if let Some(existing) = PROCESS_RUNTIME.get() {
            return Ok(Arc::clone(existing));
        }
    }

    Ok(runtime)
}

/// Validates and resolves the ONNX Runtime shared library path without loading it.
///
/// Search order:
/// 1. Explicit `config.library_path` (strict: fails if missing).
/// 2. `ORT_DYLIB_PATH` environment variable (strict: fails if set to a missing path).
/// 3. Adjacent to the current executable (`<exe_dir>/onnxruntime.dll`).
/// 4. Local workspace `runtime/onnxruntime*/lib/onnxruntime.dll` (walking up parent dirs).
pub fn resolve_runtime_library_path(config: &RuntimeConfig) -> InferenceResult<PathBuf> {
    if let Some(ref explicit) = config.library_path {
        return validate_explicit_library_path(explicit);
    }

    if let Some(env_path) = std::env::var_os("ORT_DYLIB_PATH")
        && !env_path.is_empty()
    {
        return validate_explicit_library_path(&PathBuf::from(env_path));
    }

    let lib_name = runtime_library_filename();

    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let sibling = exe_dir.join(lib_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    for candidate in discover_local_runtime_candidates(lib_name) {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(InferenceError::runtime_unavailable(
        format!(
            "could not locate `{lib_name}` in ORT_DYLIB_PATH, executable directory, or local `runtime/` folder. Set `ORT_DYLIB_PATH` or pass `--runtime-path` pointing to an official ONNX Runtime 1.31+ dynamic library (do not rely on Windows System32 inbox WinML DLL)."
        ),
        None,
    ))
}

/// Validates an explicitly supplied runtime library path.
pub fn validate_explicit_library_path(path: &Path) -> InferenceResult<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(InferenceError::runtime_unavailable(
            "configured ONNX Runtime library path is empty",
            None,
        ));
    }

    if !path.exists() {
        return Err(InferenceError::runtime_unavailable(
            format!(
                "configured ONNX Runtime library does not exist: `{}`",
                path.display()
            ),
            Some(path.to_path_buf()),
        ));
    }

    if !path.is_file() {
        return Err(InferenceError::runtime_unavailable(
            format!(
                "configured ONNX Runtime library path is not a regular file: `{}`",
                path.display()
            ),
            Some(path.to_path_buf()),
        ));
    }

    Ok(path.to_path_buf())
}

/// Returns candidate local runtime library directories for native DLL probing.
#[must_use]
pub fn discover_runtime_search_dirs(config: &RuntimeConfig) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(ref explicit) = config.library_path
        && let Some(parent) = explicit.parent()
    {
        dirs.push(parent.to_path_buf());
    }
    if let Some(env_path) = std::env::var_os("ORT_DYLIB_PATH") {
        let p = PathBuf::from(env_path);
        if let Some(parent) = p.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    if let Some(rt) = current_runtime()
        && let Some(parent) = rt.library_dir()
    {
        dirs.push(parent.to_path_buf());
    }
    for file in discover_local_runtime_candidates(runtime_library_filename()) {
        if let Some(parent) = file.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    dirs
}

fn discover_local_runtime_candidates(lib_name: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        let mut cursor: Option<&Path> = Some(cwd.as_path());
        for _ in 0..5 {
            if let Some(dir) = cursor {
                roots.push(dir.to_path_buf());
                cursor = dir.parent();
            } else {
                break;
            }
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let mut cursor: Option<&Path> = Some(exe_dir);
        for _ in 0..5 {
            if let Some(dir) = cursor {
                roots.push(dir.to_path_buf());
                cursor = dir.parent();
            } else {
                break;
            }
        }
    }

    let mut found = Vec::new();
    for root in roots {
        let runtime_dir = root.join("runtime");
        if !runtime_dir.is_dir() {
            continue;
        }
        let direct = runtime_dir.join(lib_name);
        if direct.is_file() {
            found.push(direct);
        }
        if let Ok(entries) = std::fs::read_dir(&runtime_dir) {
            let mut subdirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            // Prefer GPU-capable bundles when multiple local runtime folders exist.
            subdirs.sort_by_key(|p| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                !name.contains("gpu")
            });
            for sub in subdirs {
                let in_lib = sub.join("lib").join(lib_name);
                if in_lib.is_file() {
                    found.push(in_lib);
                }
                let in_sub = sub.join(lib_name);
                if in_sub.is_file() {
                    found.push(in_sub);
                }
            }
        }
    }
    found
}

fn runtime_library_filename() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "onnxruntime.dll"
    }
    #[cfg(target_os = "macos")]
    {
        "libonnxruntime.dylib"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "libonnxruntime.so"
    }
}

fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Resolves the ONNX Runtime semantic version from `ort::info()` or the official
/// package `VERSION_NUMBER` file adjacent to the loaded dynamic library.
#[must_use]
pub fn resolve_ort_version(build_info: &str, library_path: &Path) -> Option<String> {
    if let Some(version) = parse_ort_version_from_build_info(build_info) {
        return Some(version);
    }

    let lib_dir = library_path.parent()?;
    let candidates = [
        lib_dir.join("VERSION_NUMBER"),
        lib_dir
            .parent()
            .map(|p| p.join("VERSION_NUMBER"))
            .unwrap_or_default(),
    ];

    for candidate in candidates {
        if !candidate.as_os_str().is_empty()
            && candidate.is_file()
            && let Ok(raw) = std::fs::read_to_string(&candidate)
        {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return Some(trimmed.to_owned());
            }
        }
    }

    None
}

/// Extracts the ONNX Runtime semantic version from `ort::info()` output.
///
/// Example input: `"ORT Build Info: git-branch=rel-1.31.0, git-commit-id=..., build type=Release"`
#[must_use]
pub fn parse_ort_version_from_build_info(build_info: &str) -> Option<String> {
    for marker in ["git-branch=rel-", "version=", "ORT "] {
        if let Some(pos) = build_info.find(marker) {
            let after = &build_info[pos + marker.len()..];
            let token: String = after
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if token.contains('.') && !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_nonexistent_explicit_runtime_path_cleanly() {
        let missing = PathBuf::from("nonexistent_dir_12345/onnxruntime.dll");
        let err = validate_explicit_library_path(&missing);
        assert!(matches!(
            err,
            Err(InferenceError::RuntimeUnavailable { .. })
        ));
    }

    #[test]
    fn parses_ort_version_from_build_info_string() {
        let sample =
            "ORT Build Info: git-branch=rel-1.31.0, git-commit-id=abcdef, build type=Release";
        assert_eq!(
            parse_ort_version_from_build_info(sample).as_deref(),
            Some("1.31.0")
        );
        assert_eq!(parse_ort_version_from_build_info("unknown build"), None);
    }
}
