# RuhManga AI Studio — Desktop Testing Strategy & Results

## 1. Frontend Automated Verification (`apps/desktop`)

- `npm.cmd run typecheck` (`tsc --noEmit` with strict mode + `noUncheckedIndexedAccess`): **0 errors**.
- `npm.cmd run lint` (`eslint src --max-warnings=0`): **0 warnings, 0 errors**.
- `npm.cmd run test` (Vitest 3 + React Testing Library 16): **4 passed, 0 failed**:
  - Turkish navigation, overview readiness, GPU card, and status bar rendering.
  - Full 8-screen navigation verification (`Genel Bakış` through `Sorun Giderme`).
  - Stale `pipeline://event` filtering for non-active job IDs + `ShutdownModal` rendering.
  - Actionable Turkish error recovery alert & Model Center routing.
- `npm.cmd run build`: Clean Vite production bundle (`9.90 kB` CSS, `338.59 kB` JS / `97.55 kB` gzip).

## 2. Rust Desktop Backend Integration Tests (`apps/desktop/src-tauri/tests/desktop_backend_tests.rs`)

- **Default suite (`4 passed; 0 failed; 1 ignored`)**:
  - `settings_validation_atomic_save_and_corruption_recovery`: Invalid bounds rejected, valid settings persisted atomically, corrupt JSON recovered with `.corrupted.bak`.
  - `security_rejects_path_traversal_and_source_overwrite`: Rejects `../`, drive paths, and source-overwrite export paths.
  - `preview_service_bounds_long_webtoon_and_preserves_source_sha256`: Imports a Unicode-named `1080×5400` webtoon PNG, bounds preview to `<= 2048 px`, validates PNG magic bytes via opaque `preview_id`, verifies source SHA-256 unchanged.
  - `real_turkish_font_preview_and_redacted_diagnostics_and_zero_inproc_onnx`: Verifies `!onnx_loaded_in_main_process`, real Cosmic Text Turkish PNG rendering (`Balsamiq Sans`), diagnostics JSON export, and secret redaction.
- **Real E2E Model Integration (`--ignored`, executed in release mode)**:
  - `real_desktop_backend_end_to_end_turkish_translation`: Executed full 9-stage Turkish translation on `türkçe_örnek_ğüşöçİ_800x1200.png` through `DesktopAppState::start_job` with isolated `ruhmanga-vision-worker.exe` + `llama-server.exe` in **25.22 s** (`30` live progress events, `validation.passed = true`, `outside_allowed_changed_pixels = 0`, `source_unchanged = true`, duplicate concurrent start rejected cleanly).

## 3. Live Windows 11 Desktop Window Verification

Executed standalone `target/release/ruhmanga-desktop.exe` on Windows 11 with WebView2 `159.0.4402.78`, capturing and visually inspecting **12 real screenshots** under `outputs/task012_review/screenshots/01-overview.png` through `12-error-recovery.png` and confirming `ORPHAN_WORKERS=0`.
