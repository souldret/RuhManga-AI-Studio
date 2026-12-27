# RuhManga AI Studio — Desktop UI Design System

## Visual Identity

RuhManga AI Studio uses an original dark-first studio palette tailored for prolonged manga/manhwa reading and side-by-side image inspection without visual fatigue:

| Token | Value | Role |
| --- | --- | --- |
| `--bg-canvas` | `#101116` | Main application canvas |
| `--bg-sidebar` | `#15161D` | Navigation rail & studio control rail |
| `--bg-surface` | `#1B1D25` | Cards, panels, tables |
| `--bg-elevated` | `#222531` | Buttons, modals, toasts |
| `--accent` | `#8958E8` | Primary actions & active navigation highlight |
| `--ok` / `--warn` / `--err` / `--info` | `#38B778` / `#E09F3E` / `#E05A68` / `#4EA1F3` | Semantic status badges & progress indicators |

## Typography & Offline Assets

- System-native `Segoe UI` (UI) and `Cascadia Code` / `Consolas` (monospace paths, SHA-256, dimensions) with zero external Google Fonts or CDN dependencies.
- Full Turkish localization (`apps/desktop/src/locales/tr.json`) covering all navigation items, 9 pipeline stages, 14 job states, 8 model states, and memory pressure levels.
- Font previews in `Font Kütüphanesi` are rendered via the real Rust `ruhmanga-typesetting` engine (Cosmic Text + Swash + tiny-skia) and streamed as PNGs rather than CSS browser fonts.

## Comparison Viewport & Accessibility

- Four comparison modes (`Orijinal`, `Çevrilmiş`, `Yan Yana` with synchronized pan/zoom, and `Kaydırmalı` split slider).
- Keyboard shortcuts: `Ctrl+O` (open image), `Ctrl+Enter` (start translation), `Ctrl+S` (export translated image), `Ctrl+0` / `Ctrl+1` / `Ctrl++` / `Ctrl+-` (viewport zoom/reset), `Esc` (close dialog).
- Visible `:focus-visible` outlines, `role="alert"` / `role="dialog"` / `role="progressbar"` semantics, and `prefers-reduced-motion` support.
