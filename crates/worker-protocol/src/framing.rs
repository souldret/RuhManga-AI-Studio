//! Bounded length-prefixed binary framing (`u32` big-endian length + UTF-8 JSON body)
//! over private stdin/stdout pipes.
//!
//! Rejects oversized messages *before* allocating payload buffers, and handles clean EOF,
//! truncated streams, and malformed JSON deterministically.

use std::io::{Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

/// Default maximum IPC frame size (`4 MiB`). Large images and masks are exchanged via
/// verified file-based staging artifacts rather than Base64/JSON byte arrays.
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Errors produced during IPC message framing or serialization.
#[derive(Debug, Error)]
pub enum FramingError {
    #[error("IPC stream closed cleanly (EOF)")]
    CleanEof,
    #[error("IPC frame truncated mid-message: expected {expected} bytes, stream ended early")]
    Truncated { expected: usize },
    #[error("IPC message length {actual} bytes exceeds maximum allowed {max_allowed} bytes")]
    MessageTooLarge { actual: usize, max_allowed: usize },
    #[error("IPC message header declared zero-length frame")]
    EmptyFrame,
    #[error("IPC JSON serialization/deserialization failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Writes a length-prefixed JSON message and flushes the stream.
pub fn write_framed_message<W: Write, T: Serialize>(
    writer: &mut W,
    message: &T,
    max_message_bytes: usize,
) -> Result<usize, FramingError> {
    let payload = serde_json::to_vec(message)?;
    if payload.is_empty() {
        return Err(FramingError::EmptyFrame);
    }
    if payload.len() > max_message_bytes {
        return Err(FramingError::MessageTooLarge {
            actual: payload.len(),
            max_allowed: max_message_bytes,
        });
    }
    let len_u32 = u32::try_from(payload.len()).map_err(|_| FramingError::MessageTooLarge {
        actual: payload.len(),
        max_allowed: max_message_bytes,
    })?;
    writer.write_all(&len_u32.to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(4 + payload.len())
}

/// Reads and deserializes one length-prefixed JSON message with strict pre-allocation size cap.
pub fn read_framed_message<R: Read, T: DeserializeOwned>(
    reader: &mut R,
    max_message_bytes: usize,
) -> Result<T, FramingError> {
    let mut header = [0u8; 4];
    match read_exact_or_clean_eof(reader, &mut header)? {
        ReadHeaderOutcome::CleanEof => return Err(FramingError::CleanEof),
        ReadHeaderOutcome::Complete => {}
    }

    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(FramingError::EmptyFrame);
    }
    if len > max_message_bytes {
        return Err(FramingError::MessageTooLarge {
            actual: len,
            max_allowed: max_message_bytes,
        });
    }

    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            FramingError::Truncated { expected: len }
        } else {
            FramingError::Io(err)
        }
    })?;

    let decoded = serde_json::from_slice(&buf)?;
    Ok(decoded)
}

enum ReadHeaderOutcome {
    CleanEof,
    Complete,
}

fn read_exact_or_clean_eof<R: Read>(
    reader: &mut R,
    buf: &mut [u8; 4],
) -> Result<ReadHeaderOutcome, FramingError> {
    let mut read_so_far = 0usize;
    while read_so_far < 4 {
        match reader.read(&mut buf[read_so_far..]) {
            Ok(0) => {
                if read_so_far == 0 {
                    return Ok(ReadHeaderOutcome::CleanEof);
                }
                return Err(FramingError::Truncated { expected: 4 });
            }
            Ok(n) => read_so_far += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FramingError::Io(err)),
        }
    }
    Ok(ReadHeaderOutcome::Complete)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::messages::{
        PROTOCOL_VERSION, WorkerOperation, WorkerRequestEnvelope, validate_staging_relative_path,
    };

    #[test]
    fn framing_round_trip_and_oversized_and_truncated_rejection() {
        let req = WorkerRequestEnvelope {
            protocol_version: PROTOCOL_VERSION,
            request_id: "req-001".to_owned(),
            worker_generation: 1,
            job_id: Some("job-001".to_owned()),
            operation: WorkerOperation::Ping,
        };
        let mut wire = Vec::new();
        let written =
            write_framed_message(&mut wire, &req, DEFAULT_MAX_MESSAGE_BYTES).expect("write framed");
        assert!(written > 4);

        let mut cur = Cursor::new(wire.clone());
        let decoded: WorkerRequestEnvelope =
            read_framed_message(&mut cur, DEFAULT_MAX_MESSAGE_BYTES).expect("read framed");
        assert_eq!(decoded.request_id, "req-001");

        // Oversized header rejected BEFORE allocation!
        let mut huge = Vec::new();
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        let mut huge_cur = Cursor::new(huge);
        let err = read_framed_message::<_, WorkerRequestEnvelope>(&mut huge_cur, 1024)
            .expect_err("must reject huge frame");
        assert!(matches!(err, FramingError::MessageTooLarge { .. }));

        // Truncated payload rejected cleanly!
        let truncated = wire[..wire.len() - 5].to_vec();
        let mut trunc_cur = Cursor::new(truncated);
        let err2 = read_framed_message::<_, WorkerRequestEnvelope>(
            &mut trunc_cur,
            DEFAULT_MAX_MESSAGE_BYTES,
        )
        .expect_err("must reject truncated");
        assert!(matches!(err2, FramingError::Truncated { .. }));

        // Path validation guards
        assert!(validate_staging_relative_path("artifacts/detect/gen-0001/result.json").is_ok());
        assert!(validate_staging_relative_path("../escape.json").is_err());
        assert!(validate_staging_relative_path("/etc/passwd").is_err());
        assert!(validate_staging_relative_path("C:\\Windows\\system.ini").is_err());
    }
}
