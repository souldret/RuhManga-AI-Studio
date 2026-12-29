//! Centralized silent child-process builder for RuhManga AI Studio.
//!
//! On Windows, GUI-subsystem applications (`windows_subsystem = "windows"`) that spawn
//! console-subsystem child processes (`nvidia-smi.exe`, `nvcc.exe`, `ruhmanga-vision-worker.exe`,
//! `llama-server.exe`, etc.) without `CREATE_NO_WINDOW` cause Windows to allocate and flash a
//! visible console/CMD window for every invocation.
//!
//! All background process invocations across workspace crates MUST use [`silent_command`] or
//! [`configure_silent_command`] so no console window is ever created, while preserving full
//! `stdin`/`stdout`/`stderr` piping, IPC framing, timeouts, and Windows Job Object ownership.

use std::ffi::OsStr;
use std::process::Command;

/// Win32 process creation flag preventing console window allocation for child processes.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Configures an existing [`Command`] so it never creates a console window on Windows.
pub fn configure_silent_command(command: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Creates a [`Command`] pre-configured with `CREATE_NO_WINDOW` on Windows.
#[must_use]
pub fn silent_command<S: AsRef<OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    configure_silent_command(&mut cmd);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn silent_command_constant_matches_win32_create_no_window() {
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
    }

    #[test]
    fn silent_command_builds_and_captures_output_without_console() {
        #[cfg(target_os = "windows")]
        {
            let output = silent_command("where.exe")
                .arg("where.exe")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output();
            assert!(output.is_ok(), "silent_command should spawn cleanly");
            if let Ok(out) = output {
                assert!(out.status.success());
                assert!(!out.stdout.is_empty());
            }
        }
    }
}
