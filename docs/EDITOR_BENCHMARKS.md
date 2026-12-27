# Editor Performance Benchmarks (Task 013 — Real Measured Results)

All measurements below were collected on Windows x64 (`release` profile) via `cargo test --release -p ruhmanga-editor --test editor_tests real_editor_12_scenarios_and_benchmarks -- --ignored --nocapture` using real completed job `job-1798320173332-58f5718b-001` (`outputs/task004_eval/türkçe_örnek_ğüşöçİ_800x1200.png`, `800×1200`), real verified local AI models, and synthetic `1080×5000` / `1080×10000` / `1080×30000` long webtoons.

Source artifact: `outputs/task013_review/editor_benchmarks.json`.

## 1. Core Interactive Editing Operations

| Operation | Measured Latency | Notes |
|---|---:|---|
| Document open (from real completed job) | `201.87 ms` | Imports regions, masks, cleaning patches & text layers |
| Manual Turkish translation edit + Cosmic Text re-render | `400.28 ms` | `ocr_invocations = 0`, `cleaner_invocations = 0` |
| Mask brush stroke (`18 px`, Round, interpolated) | `11.51 ms` | Full-resolution region-local mask + SHA-256 asset |
| Mask polygon selection (scanline rasterization) | `13.19 ms` | Deterministic even-odd pixel-center scanline |
| Non-destructive Clone Stamp (`ImmutableOriginal`) | `18.11 ms` | Compact RGBA patch, `protected_pixels_changed = 0` |
| Full authoritative Rust composition + pixel integrity | `449.25 ms` | `outside_allowed_changed_pixels = 0` |
| Verified lossless PNG export (`60,342` bytes) | `128.18 ms` | Source SHA-256 verified unchanged |

## 2. Undo / Redo & Text Layer Scaling

| Benchmark | Total | Per-Op |
|---|---:|---:|
| 50 consecutive Undo operations | `9.05 ms` | `0.18 ms/op` |
| 50 consecutive Redo operations | `5.52 ms` | `0.11 ms/op` |
| 10 text layers full Rust composition | `38.36 ms` | — |
| 50 text layers full Rust composition | `125.28 ms` | — |
| 100 text layers full Rust composition | `206.63 ms` | — |

## 3. Long Webtoon Viewport Tile Rendering (`1080×1024` Bounded Tile, `3.32 MiB`)

| Webtoon Dimensions | Document Open | Viewport Tile (`1080×1024`) | Tile Memory |
|---|---:|---:|---:|
| `1080 × 5,000` | `95.15 ms` | `99.51 ms` | `3,317,760` B |
| `1080 × 10,000` | `162.91 ms` | `179.21 ms` | `3,317,760` B |
| `1080 × 30,000` | `411.40 ms` | `578.22 ms` | `3,317,760` B |

## 4. Real Isolated Region AI Reprocessing (Local Offline Models)

| AI Operation | Model / Runtime | Measured Latency | Real Output |
|---|---|---:|---|
| Region OCR (isolated worker) | `paddle-ocr-v5-english` (CPU EP) | `349.73 ms` | `"WAIT!\nDON'T MOVE!"` |
| Region Turkish Retranslation | `hy-mt3-7b-q4-k-m` (`llama-server`, cold start) | `15,889.23 ms` | `"BEKLE!\nKIMSE HAREKET ETMESİN!"` |
| Region LaMa AI Cleaning (isolated worker) | `lama-manga-dynamic-fp32` (CPU EP, cold load) | `25,030.29 ms` | `la_ma_ai`, `0` outside-mask changes |
