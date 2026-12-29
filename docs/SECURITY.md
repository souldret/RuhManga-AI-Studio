# Security & Privacy Architecture — RuhManga AI Studio

## 1. Local-First Data Privacy

RuhManga AI Studio is designed as a private, offline-capable desktop application:

- **No Silent Exfiltration**: User images, chapters, OCR outputs, glossaries, and project databases must **never** be transmitted to any remote server without explicit user configuration and action.
- **Offline Operation**: Once required model files are downloaded by the user, the entire translation studio must function fully offline with zero telemetry, analytics beacons, or background network calls.
- **Optional External Services**: If optional cloud translation APIs are ever introduced in a future phase, they must be disabled by default and clearly indicate which data leaves the local machine.

## 2. Model & Native Runtime Integrity Verification

AI model files (`.onnx`, `.gguf`, tokenizers, vocabularies) and native inference libraries (`onnxruntime.dll`, `onnxruntime_providers_cuda.dll`) are third-party artifacts loaded into native runtimes.

- **Cryptographic Verification (Implemented in Task 004 — `ruhmanga-models`)**: Every trusted model manifest under `manifests/models/*.json` pins an immutable upstream commit revision, exact byte size, and lowercase SHA-256 digest. `download_model` streams HTTPS responses (`ureq` with OS native TLS / Windows Schannel, TLS validation always enabled, bounded redirects/timeouts/max-bytes) to a sibling `.part` file and verifies exact byte length + streaming SHA-256 (`sha2`, 64 KiB chunks) *before* atomic publish. Git LFS pointers and HTML error pages are rejected explicitly; corrupted downloads never overwrite an existing verified model.
- **Verification Receipt Cache Boundary**: `.verified.json` receipts record `(model_id, revision, sha256, size_bytes, modified_unix_secs)` to avoid re-hashing 168 MB weights on every detection call while detecting file tampering via size/mtime drift; `ruhmanga models verify` always re-hashes the full file from disk.
- **Explicit Offline Policy**: `ruhmanga doctor`, `ruhmanga detect`, `ruhmanga detection self-test`, `ruhmanga segment`, `ruhmanga segmentation self-test`, `ruhmanga ocr`, `ruhmanga ocr recognize`, and `ruhmanga ocr self-test` never open network connections or download models implicitly. Only explicit `ruhmanga models download --id <id>` initiates HTTPS traffic.
- **Segmentation Source & Asset Path Integrity (Task 005)**: `ruhmanga-segmentation` verifies source image dimensions AND canonical pixel SHA-256 (`source_fingerprint`) against detection JSON by default (`SourceValidationPolicy::Strict`), rejects traversal/absolute/backslash paths in `result.json` asset references (`validate_relative_asset_path`), saves binary masks strictly as validated `0`/`255` lossless PNGs with overwrite protection, and never modifies original source images.
- **OCR Multi-File Companion Integrity & Privacy (Task 006)**: `ruhmanga-ocr` verifies every companion file (`encoder_model.onnx`, `decoder_model.onnx`, `vocab.txt`, `dict.txt`, `generation_config.json`, `preprocessor_config.json`, `config.json`) against the same pinned model revision SHA-256 before loading, validates ONNX output class dimensions against dictionary size to block silent vocabulary mismatches, validates source image pixel fingerprints against detection JSON, omits personal absolute file paths from `OcrResult` JSON, and never modifies original source images.
- **Local LLM Process Isolation, Loopback Auth & Opt-In External API Policy (Task 007)**:
  - `LocalLlamaCppBackend` spawns `llama-server` via discrete OS argv entries (zero shell concatenation), binds strictly to `127.0.0.1` (never `0.0.0.0`), protects the local endpoint with a 64-hex ephemeral Bearer token (redacted from logs/Debug), explicitly disables all OS/environment HTTP proxies (`Proxy::None`), validates GGUF v2/v3 headers + SHA-256 before launch, and kills/reaps the child process on `Drop`.
  - `OpenAiCompatibleBackend` is **disabled by default**, never invoked automatically on local failure, enforces `https://` with OS TLS validation, reads keys exclusively from environment variables (never CLI args or logs), and sends only explicitly selected text (never images).
  - Untrusted OCR text and context are escaped against closing prompt delimiters and model outputs are never interpreted as commands or file paths.
- **Avoiding Untrusted or Inbox DLL Hijacking**: On Windows x64, `ruhmanga-inference` uses `ort`'s `load-dynamic` backend and resolves `onnxruntime.dll` strictly from `--runtime-path`, `ORT_DYLIB_PATH`, `<exe_dir>`, or local `runtime/` — avoiding unintended loading of the incompatible Windows `System32\onnxruntime.dll` (WinML v1.17) or untrusted random third-party DLL mirrors.
- **Safe Model Formats Only**: Prefer data-only formats such as **ONNX** and **GGUF** (and safetensors for intermediate conversion). **Never** load Python `pickle` (`.pt`, `.pth`, `.ckpt`) checkpoints at runtime, as pickle deserialization permits arbitrary code execution.
- **Path Containment**: `ModelStorage` validates model IDs and filenames against `..`, separators, NUL bytes, rooted paths, and Windows reserved device names, and canonicalizes paths to block symlink/junction escapes outside the controlled storage directory.
- **Native Crash Limitation**: Rust's type system and `Result` error handling cannot recover from native C++/CUDA access violations, driver TDR resets, or `abort()` inside dynamically loaded libraries. That boundary is mitigated architecturally by isolating inference into dedicated worker processes in future tasks (see `docs/ARCHITECTURE.md`).

## 3. Safe Handling of Untrusted Input Files

Manga/manhwa archives and image files frequently originate from untrusted third-party sources.

- **Archive Safety (ZIP / CBZ)**:
  - Reject zip-slip path traversal (`../`, rooted paths, Windows drive prefixes, UNC paths, NUL bytes).
  - Enforce maximum uncompressed file size, total archive expansion ratio, and entry count limits to mitigate zip bombs.
- **Image Safety (PNG / JPG / WebP)**:
  - Format detection inspects magic bytes rather than trusting file extensions.
  - Configurable `ImageLimits` (default: 256 MiB file size, `16,384 × 100,000` max dims, 100 MP max pixels, 512 MiB decoded buffer, 512 max tiles) are validated via checked arithmetic before full pixel allocation, alongside `image::Limits` best-effort decoder caps.
  - Animated multi-frame containers (APNG `acTL` and animated WebP `VP8X`/`ANIM`) are explicitly rejected instead of silently dropping frames.
  - Safe file saving never overwrites the source file, rejects existing outputs by default (`overwrite = false`), writes via a sibling temporary file, and cleans up temp files on failure.
- **Untrusted Tile Manifest Safety (`manifest.json`)**:
  - `load_and_validate_manifest` enforces `schema_version == 1`, checks duplicate/missing tiles and bounds, rejects absolute paths, Windows prefixes, NUL bytes, and `..` traversal components, and verifies via `std::fs::canonicalize` that every referenced tile stays inside the manifest directory.
- **Unicode & Windows Path Safety**:
  - Handle Turkish and general Unicode paths via `Path`/`PathBuf` without shell interpolation.
  - Guard against Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) when deriving export filenames from chapter titles.

## 4. API Keys & Secrets Protection

- Never hardcode credentials, tokens, or private keys in source code, tests, logs, or documentation.
- `.gitignore` excludes `.env`, `.env.*`, `*.key`, `*.pem`, `*.pfx`, and `secrets/`.
- If optional API keys are supported in future phases, store them via the OS credential store (Windows Credential Manager / DPAPI) rather than plaintext project JSON or SQLite tables, and scrub secrets from `tracing` logs and diagnostic reports (`ruhmanga doctor`).

## 5. Worker Process Security & Lifecycle Management

When isolated AI worker processes are introduced in future tasks:

- **Minimal Privilege**: Workers run under the standard user account with no elevated privileges.
- **Explicit Binary Resolution**: The host must spawn only the verified sibling worker executable located relative to `std::env::current_exe()`, never resolving an untrusted binary from `PATH` or the current working directory.
- **Strict IPC Framing**: Communicate over local-only channels (anonymous pipes or per-user restricted Windows Named Pipes) with bounded message sizes and strict schema validation.
- **Lifecycle Guarantees**: Bind child worker processes to a Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so orphaned worker processes cannot linger or retain GPU VRAM if the host exits abnormally.
- **No Shell Injection**: Never pass user-supplied filenames, text strings, or prompts through `cmd.exe` or PowerShell command lines. Always pass arguments as discrete OS argv entries (`Command::arg`) or structured IPC payloads.

## 6. Cleaner Asset Path & Pixel-Integrity Controls (Task 008)

- **Mask & Patch Path Containment**: Every relative asset path read from upstream `SegmentationResult` or `CleaningPatchMetadata` is validated by `validate_safe_relative_asset_path` (rejecting absolute paths, drive prefixes, and `..` traversal) and canonicalized via `std::fs::canonicalize` to prevent symlink escape outside the artifact directory.
- **Canonical Source Identity**: Cleaning aborts with `SourceMismatch` if decoded pixel SHA-256 fingerprints or dimensions disagree across Detection, Segmentation, OCR, Translation, or saved Patches.
- **Immutable Originals & Overwrite Protection**: Original source images are never overwritten (`source_file_sha256` before == after); explicit `--overwrite` is required to replace existing files inside `--output-dir`.

## 7. Typesetting Font Safety, Asset Containment & Transactional Rollback (Task 009)

- **Bundled Font Integrity**: Every bundled SIL OFL-1.1 font in `assets/fonts/` carries a pinned SHA-256 checksum in `assets/fonts/manifest.json` and verbatim license text. System fonts are strictly read-only; `ruhmanga fonts import` writes only into local user app-data storage after validating font structure via isolated `fontdb` loading.
- **Corrupted Font & Bounds Protection**: Truncated/corrupted TTF/OTF files are skipped cleanly without panicking; `max_region_chars` (`1200`) bounds DP wrapping complexity against adversarial input text.
- **Layer & Patch Path Containment**: Every relative asset path in `TypesettingResult` and upstream `CleanerResult` is validated via `validate_safe_relative_asset_path` and canonicalized (`std::fs::canonicalize`) inside its base directory before reading.
- **Atomic Cleaning Rollback & Pixel Integrity**: Failed/overflowing typesetting layers atomically exclude their cleaning patch group (restoring original pixels verbatim) and every composed output is verified to have `outside_allowed_changed_pixels == 0` and `protected_pixels_changed == 0`.

## 8. Pipeline Orchestration, Checkpoints, Cache & Output Safety (Task 010)

- **Strict Offline Execution**: `ruhmanga run`, `ruhmanga pipeline {preflight, plan, verify, self-test}`, and `ruhmanga jobs *` never download models or open external network connections implicitly.
- **Secret Scrubbing Before Persistence**: `PipelineConfig::scrubbed_for_persistence()` strips external API credential references (`api_key_env_var`) before saving `jobs/<job_id>/config.json` or hashing configurations.
- **Job & Artifact Path Containment**: `JobId` rejects path separators, `..`, NUL bytes, and Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`); every checkpoint and cache entry path passes `validate_safe_relative_path` and SHA-256 verification before restoration.
- **Exclusive PID Lock & Atomic Writes**: `JobLockGuard` (`create_new(true)`) prevents concurrent corruption of a job directory; checkpoints (`commit.json`), `state.json`, and final outputs publish via `sync_all()` + atomic temp-file replacement.
- **Source Immutability & Destructive Command Guard**: `ruhmanga run` forbids writing output over the input image even with `--overwrite`, aborts resumed jobs with `SourceMismatch` if the source file SHA-256 changed, and requires explicit `--confirm` on `ruhmanga jobs remove` (which deletes only job workspace metadata and never touches the source image).

## 9. Native Vision Worker Isolation & Windows Job Object Controls (Task 011)

- **Sibling-Only Binary Resolution**: `WorkerSupervisor` spawns `ruhmanga-vision-worker.exe` strictly relative to `std::env::current_exe()` and never searches untrusted `PATH` or arbitrary working directories.
- **Bounded Private Pipe IPC**: Anonymous private `stdin`/`stdout` pipes carry versioned length-prefixed JSON (`v1`, `4 MiB` hard cap enforced before allocation); arbitrary shell commands and fault-injection operations are excluded from production builds.
- **Audited Localized Win32 FFI (`crates/resources/src/win32_job.rs`)**: All other workspace crates maintain `unsafe_code = "forbid"`; only the two audited Win32 functions (`ProcessJobObject` + `query_process_memory`) use localized `#[allow(unsafe_code)]` with explicit safety invariants. Only child handles directly spawned by RuhManga are ever assigned to the Job Object or terminated (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
- **Privacy Hygiene**: Machine-specific GPU UUIDs are never hardcoded or committed into tracked repository files or documentation.

## Task 012 — Desktop Application Security & Isolation

- **Least-Privilege Tauri 2 Capabilities** (`apps/desktop/src-tauri/capabilities/default.json`): Grants only window management, events, and native open/save dialogs — zero `shell` plugin, zero unrestricted `fs` plugin, zero generic file/command IPC handlers.
- **Strict CSP & Offline Assets**: `tauri.conf.json` restricts scripts, styles, fonts, and images strictly to `'self'` and the custom `ruhmanga-preview://` protocol; no remote CDNs or telemetry endpoints exist.
- **Opaque Preview Handles**: `PreviewService` validates every image on the Rust side and serves bounded PNG previews exclusively by validated opaque `preview_id`, preventing path traversal and Base64 IPC bloat.
- **Source Protection & Secret Redaction**: Export refuses overwriting original source files; diagnostics reports and `DesktopError.technical_details` redact API/Bearer/HF tokens via `redact_secrets`. See [DESKTOP_SECURITY.md](DESKTOP_SECURITY.md).


## Task 013 — Interactive Editor Security & Data Integrity Controls

- **Original Image Immutability**: `EditorService` verifies original image SHA-256 on open and before export; `validate_safe_export_path` strictly rejects overwriting the source file.
- **No Arbitrary Path Access**: All editor previews, viewport tiles, content-addressed assets, and RGBA mask overlays stream strictly via opaque `preview_id` handles on `ruhmanga-preview://`; relative asset paths undergo path-traversal validation.
- **Zero Weakening of Tauri Capabilities / CSP**: All 17 new editor IPC commands are narrow, typed Rust handlers; no generic filesystem or shell commands were added.
- **Stale & Locked Edit Protection**: Revision-checked commands (`expected_revision`) prevent race overwrites; stale AI candidates are flagged and locked manual translations cannot be overwritten without explicit `force_overwrite_locked = true`.

## Task 014 — Persistent SQLite Storage & Series Memory Security

- **Zero Generic SQL Execution**: All 45 Tauri memory IPC commands are strictly typed Rust handlers using parameterized SQL queries (`rusqlite::params!`). No generic SQL query or arbitrary filesystem execution channel is exposed to the frontend.
- **FTS5 Query Injection Neutralization**: All user-entered search terms pass through `fts5_escape_query` (token quoting + operator stripping) before hitting SQLite FTS5 `MATCH` clauses.
- **Strict Series Isolation & Locked Protection**: All series-scoped records enforce `series_id` foreign-key and domain-layer isolation (`MemoryError::SeriesIsolationViolation`); locked characters and glossary terms reject automated or import-driven overwrites (`MemoryError::LockedEntryProtected`).
- **CSV Formula Injection Neutralization**: Glossary CSV export escapes leading formula characters (`=`, `+`, `-`, `@`) to prevent spreadsheet formula execution if opened externally.
- **Transparent Unencrypted-at-Rest Disclosure**: The local SQLite file (`studio.sqlite3`) is intentionally unencrypted at rest (`encrypted_at_rest = false`), never stores API keys, tokens, images, or AI model weights, and discloses this clearly in `ruhmanga database status` and the desktop UI.

## Task 015 — Archive Extraction & Multi-Chapter Batch Security

- **Untrusted Archive Defense (`crates/batch/src/archive.rs`)**: Rejects `ZipFile::enclosed_name().is_none()` plus explicit Windows/NTFS checks (traversal, absolute/UNC/drive/ADS, reserved device names, trailing dots/spaces, symlinks, encrypted/empty archives, duplicate & case-insensitive/Unicode collisions). Enforces stream-capped read/write byte limits and bounded compression ratio limits so misleading ZIP headers cannot exhaust disk or memory; extracted images are stored under internal sanitized names strictly inside staging directories (`0` files created outside staging root). See [ARCHIVE_SECURITY.md](ARCHIVE_SECURITY.md).
- **Export & Source Protection**: Output folders overlapping original inputs or internal staging roots are rejected; existing outputs require explicit `overwrite_existing: true`; all exported ZIP/CBZ archives are re-opened and CRC/order-verified before atomic publication.
- **Editor Ownership Lock & Typed IPC**: 39 new Tauri batch IPC commands remain strictly typed with zero generic filesystem/shell access; active Task 013 editor pages acquire an exclusive lock preventing background batch workers from overwriting in-progress manual edits.

## Task 016 — Publication & Website Upload Security

- **Source & Master Immutability**: `guard_no_source_or_master_alias` blocks writing publication outputs over Original Source or Translated Master directories; SHA-256 digests are verified before and after preparation.
- **Branding Asset Hardening**: Magic-byte decoding (`<= 64 MiB`), relative path-traversal rejection, SHA-256 reload verification, and in-use deletion protection.
- **Zero Plaintext Credentials & Honest Offline Default**: No secrets are stored in SQLite, JSON, manifests, logs, or frontend stores (`NoPlaintextCredentialStore` rejects plaintext fallback); `redact_secret` and `redact_url_userinfo` scrub logs. Production defaults to `LocalExportOnlyAdapter` with zero unapproved network calls to `ruhmanga.net`. See `docs/UPLOAD_SECURITY.md`.

## Task 017 — Quality Assurance Integrity, Anti-Bypass & Privacy Controls

- **Non-Bypassable Mandatory Rules & Critical Violations**: Mandatory deterministic rules (source identity, region mapping, cleaner `outside_mask_changed == 0`, protected pixels, missing translation, numbers/placeholders, locked glossary, Rust typesetting overflow/glyphs, chapter completeness, slice coverage, archive/manifest) reject configuration disabling (`QualityError::MandatoryRuleCannotBeDisabled`), and deterministic `Critical` issues cannot be marked `FalsePositive` or `AcceptedWithWarning` (`QualityError::CriticalDeterministicCannotBeBypassed`).
- **Manual Edit & Stale Revision Protection**: Auto-correction defaults strictly to `SuggestOnly`, rejects stale editor revisions (`expected_revision`), never overwrites manual/locked translations, caps automatic attempts at `2`, and rolls back via Task 013 Editor Undo if a correction introduces any new Critical defect.
- **Strict Offline Verification & Typed IPC**: Quality checks run 100% offline with zero network calls and zero direct ONNX Runtime loading in the main desktop process; all 23 Tauri quality IPC commands are narrow typed handlers with zero generic SQL or arbitrary path exposure; visual evidence heatmaps stream exclusively through validated opaque `ruhmanga-preview://` handles.
- **Independent Local Semantic Verification Guard**: Rejects self-evaluation and specialized translation models (`hy-mt3-*`) and honestly reports `Unavailable` when no separate local general-purpose evaluator LLM is installed.

## Task 018 — Production Security & Dependency Audit Summary

- **Rust Safety Audit**: Verified zero production `unwrap()`/`expect()`/`panic!()`/`todo!()`/`unimplemented!()` and zero unbounded channels across all 22 workspace crates; only `crates/resources/src/win32_job.rs` contains localized audited `#[allow(unsafe_code)]` Win32 Job Object / memory query FFI.
- **Frontend Dependency Audit**: `npm audit --omit=dev` reported **`0` vulnerabilities** (`info: 0, low: 0, moderate: 0, high: 0, critical: 0`) across 16 production dependencies (`cargo-audit` not installed locally; reported honestly without unsolicited installs).
- **Storage Safety**: `Depolama Yönetimi` clears only regenerable caches (`previews/`, `cache/pipeline/`) with explicit user confirmation and never deletes models, original sources, translated masters, SQLite DBs, or backups.
