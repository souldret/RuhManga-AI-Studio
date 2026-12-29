//! Audited Windows Job Objects and Win32 Process Memory FFI helpers.
//!
//! This module is the ONLY place in `ruhmanga-resources` where `unsafe` is permitted.
//! Every FFI call validates handles, zero-initializes Win32 structs, checks return codes,
//! never touches processes not owned by RuhManga, and releases OS handles deterministically
//! via RAII `Drop`.
//!
//! Windows semantics note:
//! - `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` guarantees owned child processes assigned to the
//!   job terminate automatically when the parent process exits or crashes.
//! - `JOB_OBJECT_LIMIT_PROCESS_MEMORY` / `JOB_OBJECT_LIMIT_JOB_MEMORY` enforce **committed
//!   virtual memory** limits (pagefile/commit charge), NOT physical working set or GPU VRAM.
//! - `PROCESS_MEMORY_COUNTERS_EX.WorkingSetSize` is physical resident working set;
//!   `PrivateUsage` is private committed bytes. The two are explicitly separated.

#![allow(unsafe_code)]

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Exact per-process memory snapshot distinguishing physical working set from private commit bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsProcessMemory {
    pub pid: u32,
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    pub private_commit_bytes: u64,
    pub peak_commit_bytes: u64,
}

/// Configuration for a Windows Job Object wrapping owned worker child processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobObjectConfig {
    /// Terminate all assigned child processes automatically if the parent handle closes or crashes.
    pub kill_on_job_close: bool,
    /// Optional per-process **committed memory** hard limit in bytes (`JOB_OBJECT_LIMIT_PROCESS_MEMORY`).
    pub process_commit_limit_bytes: Option<usize>,
    /// Optional job-wide **committed memory** hard limit in bytes (`JOB_OBJECT_LIMIT_JOB_MEMORY`).
    pub job_commit_limit_bytes: Option<usize>,
}

impl Default for JobObjectConfig {
    fn default() -> Self {
        Self {
            kill_on_job_close: true,
            process_commit_limit_bytes: None,
            job_commit_limit_bytes: None,
        }
    }
}

/// Errors returned when managing OS Job Objects.
#[derive(Debug, Error)]
pub enum JobObjectError {
    #[error("Windows Job Objects are not supported on this operating system")]
    UnsupportedPlatform,
    #[error("CreateJobObjectW failed with Win32 error code {0}")]
    CreateFailed(u32),
    #[error("SetInformationJobObject failed with Win32 error code {0}")]
    ConfigureFailed(u32),
    #[error("AssignProcessToJobObject failed with Win32 error code {0}")]
    AssignFailed(u32),
    #[error("OpenProcess({pid}) failed with Win32 error code {code}")]
    OpenProcessFailed { pid: u32, code: u32 },
}

/// RAII handle to an OS Job Object governing owned child worker processes.
#[derive(Debug)]
pub struct ProcessJobObject {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    config: JobObjectConfig,
    active: bool,
}

#[cfg(windows)]
// SAFETY: A Win32 Job Object HANDLE is kernel-thread-safe for `AssignProcessToJobObject`
// and `CloseHandle`; ownership is strictly unique in `ProcessJobObject`.
unsafe impl Send for ProcessJobObject {}
#[cfg(windows)]
// SAFETY: `AssignProcessToJobObject` on a valid Job Object HANDLE is synchronized by the Windows kernel.
unsafe impl Sync for ProcessJobObject {}

impl ProcessJobObject {
    /// Creates and configures a new Windows Job Object.
    pub fn create(config: JobObjectConfig) -> Result<Self, JobObjectError> {
        #[cfg(windows)]
        {
            use std::mem::{size_of, zeroed};
            use std::ptr::{null, null_mut};
            use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
            use windows_sys::Win32::System::JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            };

            // SAFETY: Passing null security attributes and null name creates an anonymous
            // private Job Object owned exclusively by this process.
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() {
                // SAFETY: `GetLastError` reads thread-local Win32 error status.
                return Err(JobObjectError::CreateFailed(unsafe { GetLastError() }));
            }

            // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a plain Win32 C POD struct.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            let mut flags: u32 = 0;
            if config.kill_on_job_close {
                flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            }
            if let Some(proc_mem) = config.process_commit_limit_bytes {
                flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.ProcessMemoryLimit = proc_mem;
            }
            if let Some(job_mem) = config.job_commit_limit_bytes {
                flags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
                info.JobMemoryLimit = job_mem;
            }
            info.BasicLimitInformation.LimitFlags = flags;

            let info_size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .unwrap_or(u32::MAX);
            // SAFETY: `handle` is a valid non-null Job Object handle and `info` is properly
            // sized and aligned for `JobObjectExtendedLimitInformation`.
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    info_size,
                )
            };
            if ok == 0 {
                // SAFETY: `GetLastError` and `CloseHandle` on the freshly created valid handle.
                let code = unsafe { GetLastError() };
                unsafe {
                    let _ = CloseHandle(handle);
                }
                let _ = null_mut::<u8>();
                return Err(JobObjectError::ConfigureFailed(code));
            }

            Ok(Self {
                handle,
                config,
                active: true,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = config;
            Err(JobObjectError::UnsupportedPlatform)
        }
    }

    /// Returns whether this Job Object is actively enforcing limits on the host OS.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Returns the configured Job Object parameters.
    #[must_use]
    pub const fn config(&self) -> JobObjectConfig {
        self.config
    }

    /// Assigns an owned child `std::process::Child` to this Job Object using its owned OS handle
    /// (avoiding PID-reuse races completely!).
    pub fn assign_child(&self, child: &std::process::Child) -> Result<(), JobObjectError> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
            use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

            let proc_handle: HANDLE = child.as_raw_handle();
            // SAFETY: Both `self.handle` (owned Job Object) and `proc_handle` (borrowed from
            // a live owned `std::process::Child`) are valid kernel handles.
            let ok = unsafe { AssignProcessToJobObject(self.handle, proc_handle) };
            if ok == 0 {
                // SAFETY: Thread-local Win32 error code.
                return Err(JobObjectError::AssignFailed(unsafe { GetLastError() }));
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Err(JobObjectError::UnsupportedPlatform)
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJobObject {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if !self.handle.is_null() {
            // SAFETY: `self.handle` was created by `CreateJobObjectW` and is closed exactly once.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
            self.active = false;
        }
    }
}

/// Queries exact Working Set and Private Commit Bytes for a given PID on Windows
/// (`K32GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX`), returning `None`
/// if the process has exited or access is denied.
#[must_use]
pub fn query_process_memory(pid: u32) -> Option<OsProcessMemory> {
    #[cfg(windows)]
    {
        use std::mem::{size_of, zeroed};
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` requests read-only
        // memory counter metadata for `pid`.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }

        // SAFETY: `PROCESS_MEMORY_COUNTERS_EX` is a Win32 C POD struct; `cb` is set to exact size.
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
        pmc.cb = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).ok()?;
        let ok = unsafe { K32GetProcessMemoryInfo(handle, (&raw mut pmc).cast(), pmc.cb) };
        // SAFETY: `handle` is non-null and closed unconditionally.
        unsafe {
            let _ = CloseHandle(handle);
        }
        if ok == 0 {
            return None;
        }
        Some(OsProcessMemory {
            pid,
            working_set_bytes: pmc.WorkingSetSize as u64,
            peak_working_set_bytes: pmc.PeakWorkingSetSize as u64,
            private_commit_bytes: pmc.PrivateUsage as u64,
            peak_commit_bytes: pmc.PeakPagefileUsage as u64,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        None
    }
}

/// Queries exact memory counters for the current process.
#[must_use]
pub fn query_current_process_memory() -> Option<OsProcessMemory> {
    query_process_memory(std::process::id())
}

/// Registers an application-local runtime library directory (e.g., containing `onnxruntime.dll`
/// and `cudnn64_9.dll`) into the current process's Windows DLL search path via `SetDllDirectoryW`.
///
/// Never modifies global `PATH` or `System32`. Returns `true` on success.
pub fn register_process_dll_directory(dir: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;

        if !dir.is_dir() {
            return false;
        }
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 path string for the duration of the call.
        unsafe { SetDllDirectoryW(wide.as_ptr()) != 0 }
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        false
    }
}
