# RuhManga AI Studio — Native Desktop Application

## Overview

RuhManga AI Studio Desktop (`apps/desktop/`) is a native Windows x64 desktop application built with **Tauri 2**, **React 19**, **TypeScript 5.8**, **Vite 6**, **Zustand 5**, and **Konva.js 10 + React Konva 19**, backed directly by the existing 16-crate Rust workspace.

The standalone release executable (`target/release/ruhmanga-desktop.exe`, 20.08 MiB) embeds the compiled frontend bundle (`apps/desktop/dist`) via Tauri's `custom-protocol` feature and runs **100% offline** with zero local Python runtime, zero Electron runtime, and zero public web server.

## Implemented Screens (Turkish UI)

1. **Genel Bakış (`OverviewPage`)**: Live startup health checks (`ruhmanga-vision-worker.exe`, ONNX Runtime, `llama-server.exe`, verified models, bundled Turkish fonts), GPU summary, and recent jobs.
2. **Çeviri Stüdyosu (`StudioPage`)**: Native Windows file picker, native OS drag-and-drop, 4-mode comparison viewport (`Orijinal`, `Çevrilmiş`, `Yan Yana` synced zoom/pan, `Kaydırmalı` split slider), basic + collapsible advanced controls, real-time 9-stage progress, cooperative Pause/Resume/Cancel/Retry, one-click **"Editörde Aç"**, and lossless PNG/WebP/JPEG export.
3. **Görsel Editör (`EditorPage` — Task 013)**: Konva.js + React Konva interactive non-destructive manga editor backed by `ruhmanga-editor` (10 tools, `<Transformer>` dragging/resizing/rotation, full-resolution brush/eraser/protection/polygon/rectangle mask painting, clone stamp, isolated region OCR/retranslation/LaMa cleaning, layer stack, bounded undo/redo, debounced autosave, long-webtoon viewport tiling, and authoritative Rust pixel-integrity export).
4. **İşlem Geçmişi (`HistoryPage`)**: Search/filter disk-persisted jobs, reopen in studio or editor, resume/retry, reveal output in Explorer, export, and confirmation-protected artifact deletion (never touches original source images).
5. **Model Merkezi (`ModelsPage`)**: Lists all 14 pinned manifests (`ModelRegistry`), category filters, real streaming HTTPS download with cooperative cancellation, explicit SHA-256 verification, storage usage, and active-job deletion guard.
6. **Font Kütüphanesi (`FontsPage`)**: Lists `FontManager` faces with real TTF/OTF `cmap` Turkish glyph coverage (`ÇĞİÖŞÜ çğıöşü`), local `.ttf/.otf/.ttc` import, default font selection, and **real Rust `ruhmanga-typesetting` (Cosmic Text + Swash + tiny-skia) PNG preview**.
7. **Performans (`PerformancePage`)**: Real-time CPU, RAM, GPU VRAM, Rust process memory, isolated vision worker status, bounded 60-sample SVG sparklines, loaded model lifecycle, and honest Windows WDDM per-process VRAM `unavailable` disclosure.
8. **Ayarlar (`SettingsPage`)**: Versioned `DesktopSettings` (`schema_version = 1`) with backend validation, atomic save, corruption recovery, defaults reset, and shared CLI storage paths.
9. **Sorun Giderme (`DiagnosticsPage`)**: Live health matrix verifying zero in-process ONNX loading, CUDA/cuDNN 9 status, recoverable jobs, actionable navigation links, and secret-redacted JSON diagnostics export.

## Out-of-Scope Boundaries (Reserved for Later Tasks)

- Series/character/glossary SQLite database — **Task 014**.
- Batch chapter ZIP packaging, watermarks, and Windows MSI/NSIS installer — **Tasks 015–019**.

## Building & Running

```powershell
# Frontend validation & build
Set-Location apps\desktop
npm.cmd ci
npm.cmd run typecheck
npm.cmd run lint
npm.cmd run test
npm.cmd run build

# Native Windows release build (embeds apps/desktop/dist via custom-protocol)
Set-Location ..\..
cargo build --workspace --release --locked
.\target\release\ruhmanga-desktop.exe
```
