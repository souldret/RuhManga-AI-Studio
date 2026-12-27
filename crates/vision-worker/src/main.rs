//! Standalone isolated ONNX Runtime vision worker process for RuhManga AI Studio.
//!
//! Communicates with the parent supervisor exclusively via bounded length-prefixed JSON
//! frames over private stdin/stdout pipes. All diagnostic logging is routed strictly to
//! `stderr` so `stdout` remains a clean binary IPC channel.

mod dispatcher;
mod sessions;

use std::io::{self, BufReader, BufWriter};
use std::process::ExitCode;

use ruhmanga_worker_protocol::{
    DEFAULT_MAX_MESSAGE_BYTES, FramingError, WorkerRequestEnvelope, read_framed_message,
    write_framed_message,
};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::dispatcher::WorkerDispatcher;

fn main() -> ExitCode {
    // Route ALL tracing logs strictly to stderr so stdout carries ONLY framed IPC messages.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .with_ansi(false)
        .try_init();

    info!(pid = std::process::id(), "ruhmanga-vision-worker started");

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut dispatcher = WorkerDispatcher::new();

    loop {
        let req: WorkerRequestEnvelope =
            match read_framed_message(&mut reader, DEFAULT_MAX_MESSAGE_BYTES) {
                Ok(r) => r,
                Err(FramingError::CleanEof) => {
                    info!("parent IPC pipe closed cleanly; exiting worker");
                    break;
                }
                Err(err) => {
                    warn!(error = %err, "IPC framing error in vision worker; exiting");
                    return ExitCode::from(2);
                }
            };

        let resp = dispatcher.handle_request(req);
        if let Err(err) = write_framed_message(&mut writer, &resp, DEFAULT_MAX_MESSAGE_BYTES) {
            error!(error = %err, "failed to write IPC response to parent");
            return ExitCode::from(3);
        }

        if dispatcher.should_shutdown() {
            info!("graceful shutdown acknowledged; exiting worker");
            break;
        }
    }

    ExitCode::SUCCESS
}
