# Vision Worker IPC Protocol — RuhManga AI Studio

`ruhmanga-worker-protocol` (`crates/worker-protocol/`) defines the versioned, bounded IPC protocol (`PROTOCOL_VERSION = 1`) shared between `WorkerSupervisor` and `ruhmanga-vision-worker`.

## 1. Transport & Framing

- **Transport**: Private anonymous `stdin`/`stdout` pipes owned by the parent process (no network sockets, no open localhost ports).
- **Framing**: 4-byte unsigned big-endian length prefix (`u32`) followed by UTF-8 JSON bytes (`write_framed_message` / `read_framed_message`).
- **Pre-Allocation Size Cap**: `DEFAULT_MAX_MESSAGE_BYTES = 4 MiB` (`4,194,304` bytes). Any frame header declaring `0` bytes or `> max_message_bytes` is rejected **before** allocating a payload buffer (verified with a 64 MiB adversarial header test).

## 2. Supported Operations (`WorkerOperation`)

`Handshake`, `Ping`, `GetCapabilities`, `LoadModel`, `UnloadModel`, `Detect`, `Segment`, `Recognize`, `Inpaint`, `Cancel`, `GetStatus`, `Shutdown`.

- Arbitrary shell execution and arbitrary binary spawning are strictly absent.
- Test-only fault operations are gated behind a non-default Cargo feature (`fault-injection`) that is **never** enabled in production binaries or CLI builds.

## 3. Correlation & Artifact Path Security

Every `WorkerRequestEnvelope` and `WorkerResponseEnvelope` enforces:
1. `protocol_version == PROTOCOL_VERSION` (`1`) — mismatches reject immediately.
2. `request_id` exact match between request and response.
3. `worker_generation` exact match (rejects stale responses from previous worker instances).
4. **File-Backed Large Payloads**: Images, masks, and patches are passed via staging directory files rather than Base64 JSON arrays; every worker-reported relative path passes `validate_staging_relative_path` (rejecting empty paths, NUL bytes, leading `/` or `\`, `:`, and `..` traversal).
