# RuhManga AI Studio — Desktop IPC Commands & Events

All commands live in `apps/desktop/src-tauri/src/commands.rs`, validate all inputs on the Rust side, and return `Result<T, DesktopError>` (boxed payload keeping `Result` compact for Clippy).

## Command Surface

| Category | Commands |
| --- | --- |
| Application | `get_app_info`, `get_startup_args`, `get_startup_status`, `get_app_paths`, `get_capabilities` |
| Files & Previews | `import_input_images`, `get_image_metadata`, `get_image_preview`, `save_job_output`, `reveal_job_output` |
| Pipeline & Jobs | `preflight_job`, `create_and_start_job`, `get_job`, `list_jobs`, `request_job_pause`, `request_job_cancel`, `resume_job`, `retry_job`, `get_job_result`, `get_job_artifacts`, `remove_job` |
| Model Center | `list_models`, `get_model_info`, `download_model`, `cancel_model_download`, `verify_model`, `remove_model`, `get_model_storage_usage` |
| Font Library | `list_fonts`, `inspect_font`, `import_font`, `check_font_coverage`, `render_font_preview` |
| Hardware & Diagnostics | `get_hardware_info`, `get_resource_status`, `get_worker_status`, `get_runtime_status`, `get_diagnostics`, `export_diagnostics_report` |
| Settings | `get_settings`, `validate_settings`, `update_settings`, `reset_settings`, `get_effective_pipeline_config` |
| Lifecycle | `has_active_job`, `shutdown_application` |

## Backend-to-Frontend Events

| Event | Payload | Purpose |
| --- | --- | --- |
| `pipeline://event` | `PipelineEvent` | Live stage/region/checkpoint progress (stale job IDs filtered in store) |
| `job://finished` | `JobFinishedEvent` | Final job status, `PipelineResult`, preview handle, or structured `DesktopError` |
| `model://download-progress` | `ModelDownloadProgressEvent` | Throttled (120 ms) streaming byte progress |
| `model://download-finished` | `ModelDownloadFinishedEvent` | Completion, cancellation, or SHA-256/network error |
| `telemetry://update` | `PerformanceDiagnosticsSnapshot` | Periodic live CPU/RAM/VRAM/worker/pressure snapshot |
| `worker://status` | `WorkerSupervisorSnapshot` | Isolated vision worker health & PID updates |
| `app://close-requested` | `{ active_job_id }` | Prompts `ShutdownModal` when closing during an active job |

## Structured Error Contract (`DesktopError`)

```json
{
  "code": "not_found",
  "message": "Seçilen görsel dosyası bulunamadı.",
  "technical_details": "file does not exist: ...",
  "job_id": null,
  "stage": null,
  "model_id": null,
  "recoverable": true,
  "suggested_action": null
}
```
