# RuhManga AI Studio — Desktop Security Model

## Least-Privilege Tauri 2 Capabilities

`apps/desktop/src-tauri/capabilities/default.json` grants only the minimum capabilities required:
- `core:default`
- `core:window:allow-close`, `allow-destroy`, `allow-set-focus`, `allow-unminimize`
- `core:event:default`
- `dialog:allow-open`, `dialog:allow-save`

**Explicitly NOT granted**: `tauri-plugin-shell`, `tauri-plugin-fs`, arbitrary command execution, or unrestricted filesystem access.

## Content Security Policy (CSP)

Configured in `apps/desktop/src-tauri/tauri.conf.json`:
```text
default-src 'self';
img-src 'self' http://ruhmanga-preview.localhost https://ruhmanga-preview.localhost asset: https://asset.localhost blob: data:;
style-src 'self' 'unsafe-inline';
font-src 'self';
script-src 'self';
connect-src 'self' ipc: http://ipc.localhost https://ipc.localhost
```

No remote scripts, remote stylesheets, remote fonts, or external telemetry endpoints are permitted.

## Input Validation & Path Containment

- **Opaque Preview IDs**: The custom `ruhmanga-preview://` handler validates every ID with `validate_opaque_id` (ASCII alphanumeric + `-`/`_`, max 96 chars), rejecting `..`, slashes, backslashes, and drive prefixes (`C:\...`).
- **Source File Immutability**: Original images are never modified in place; `save_job_output` rejects destinations matching the canonical source path.
- **Active Resource Guards**: `remove_job` rejects actively running jobs; `remove_model` rejects deletion during an active job or download; `create_and_start_job` rejects duplicate concurrent jobs.
- **Secret Redaction**: `error::redact_secrets` scrubs `sk-`, `Bearer `, `hf_`, `ghp_`, and `AIza` tokens before returning `DesktopError.technical_details` or exporting `export_diagnostics_report`.
- **Strict Offline Mode**: When `settings.offline_mode_strict` is enabled, even explicit model download commands are blocked.
