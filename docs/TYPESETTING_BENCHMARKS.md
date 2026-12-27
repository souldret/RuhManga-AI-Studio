# Typesetting Performance Benchmarks (Task 009)

All measurements below were collected on **Windows x64** (`AMD Ryzen 5 5500`, 32 GiB RAM, pure-Rust CPU release build, **zero GPU / ONNX Runtime / llama.cpp overhead**) using `target\release\examples\typesetting_bench.exe` and `target\release\ruhmanga.exe` (`outputs/task009_review/eval_summary.json`).

## 1. Cold Initialization & Standalone Effect Rendering

| Operation | Measured Time (ms) | Notes |
|---|---:|---|
| `FontManager::initialize` (7 bundled OFL-1.1 faces + SHA-256 + `skrifa` Turkish `cmap`) | **7.39 ms** | Reused across entire page/session |
| `ruhmanga typesetting self-test` (engine internal) | **39.61 ms** | Full Turkish casing + Effect + Rollback + Integrity + JSON round-trip (`291.46 ms` CLI wall) |
| Standalone Effect (`Bangers`, stroke 3.5 px, Gaussian shadow, `-6°` rotation, `440×180`) | **9.27 ms** | 10-iteration average |

## 2. Standard Manga Page (`1600×2400`, 3.84 MP) Scaling

| Layers | Layout (ms) | Rendering (ms) | Compose & Rollback (ms) | Total (ms) | ms / Layer | Outside-Mask Changed |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 9.25 | 2.83 | 15.77 | **53.20** | 53.20 | `0` |
| 10 | 47.23 | 20.91 | 21.83 | **138.37** | 13.84 | `0` |
| 25 | 79.39 | 27.37 | 22.56 | **204.99** | 8.20 | `0` |
| 50 | 142.87 | 47.40 | 25.85 | **277.57** | 5.55 | `0` |
| 100 | 287.22 | 66.01 | 12.01 | **448.67** | 4.49 | `0` |

## 3. Long Vertical Webtoon Scaling (`1080` Width)

| Resolution (Pixels) | Layers | Layout (ms) | Rendering (ms) | Compose (ms) | Total (ms) | ms / Layer | Outside-Mask Changed |
|---|---:|---:|---:|---:|---:|---:|---:|
| `1080×10000` (10.8 MP) | 15 | 39.60 | 31.42 | 44.50 | **199.84** | 13.32 | `0` |
| `1080×30000` (32.4 MP) | 40 | 103.83 | 58.94 | 128.72 | **525.99** | 13.15 | `0` |
| `1080×50000` (54.0 MP) | 65 | 245.99 | 127.44 | 263.86 | **1,124.01** | 17.29 | `0` |

*Optimization Note*: Replacing per-patch/per-layer full-canvas buffer clones with a single caller-owned pixel slice in `compose_final_from_original` reduced `1080×50000` composition time from `6,857.27 ms` down to `263.86 ms` (**26× faster**).

## 4. Incremental Single-Layer Edit vs Full Render (With Disk PNG I/O)

| Benchmark | Full Render (ms) | Incremental 1-Layer Update (ms) | Speedup |
|---|---:|---:|---:|
| 50-layer `1600×2400` synthetic page (including disk layer PNGs + final PNG) | 1,011.47 | **477.56** | **2.12×** |
| Real 5-bubble E2E `800×1200` manga page (engine time) | 219.74 | **72.15** | **3.05×** |

## 5. Real 8-Stage E2E Turkish Pages (Including Debug Overlays & Disk I/O)

| Real E2E Page | Dimensions | Regions | Layout + Render (ms) | Total Engine (ms) | CLI Wall (ms) | Outside-Allowed Changed |
|---|---|---:|---:|---:|---:|---:|
| English Manga -> Turkish | `800×1200` | 5 / 5 | 25.47 | **219.74** | 250.94 | `0` (`recompose_bit_exact: true`) |
| Korean Webtoon -> Turkish | `1080×6000` | 6 / 6 | 48.04 | **626.16** | 663.69 | `0` |
