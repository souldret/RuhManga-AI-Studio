# Batch Processing Benchmarks & Stability Results (Task 015)

All measurements below were collected locally on Windows 11 Pro x64 (`AMD Ryzen 5 5500`, `15.87 GiB RAM`, `NVIDIA GeForce RTX 3060 12 GiB`, ONNX Runtime `1.31.0` CPU for vision + `llama.cpp b13721` CUDA 13.5 for translation). Real AI inference benchmarks and synthetic scheduler stress tests are strictly separated.

---

## 1. Real Multi-Chapter Offline AI Benchmark — Standalone vs Batch (`--no-cache`)

Source artifact: `outputs/task015_review/real_batch_vs_standalone_benchmark.json`
Workload: **2 chapters, 4 real multilingual pages** (`Chapter 101`: Japanese manga + Complex Artwork LaMa; `Chapter 102`: Simplified Chinese + Traditional Chinese), `Fast` preset, `Auto` device, `cache_enabled = false`, real isolated `ruhmanga-vision-worker.exe` + `llama-server.exe` + frozen SQLite Series Memory snapshot.

| Metric | Standalone (4 cold jobs) | Batch (`ruhmanga-batch`) | Difference |
|---|---:|---:|---:|
| Total wall-clock duration | `54,613.26 ms` (`54.61 s`) | `46,328.56 ms` (`46.33 s`) | **`-15.17%` (`1.18×`)** |
| First completed page latency | `18,190.08 ms` (`18.19 s`) | `14,958.11 ms` (`14.96 s`) | `-17.77%` |
| Average page duration | `13,653.32 ms` (`13.65 s`) | `11,582.14 ms` (`11.58 s`) | `-15.17%` |
| Throughput (pages/min) | `4.39 pages/min` | `5.18 pages/min` | `+17.88%` |
| Lifecycle model loads | `4` | `1` | **`-75.00%`** |
| Lifecycle session reuses | `0` | `3` | `+3` |
| Processed text regions | `12` | `12` | Parity |
| Worker restarts | `0` | `0` | `0` |
| Failed pages | `0` | `0` | `0` |
| Source files unchanged (SHA-256) | `true` | `true` | Bit-exact |
| Verified ZIP + CBZ exports | N/A | `2 ZIP` + `2 CBZ` (`0` errors) | Deterministic SHA-256 |

---

## 2. Large Synthetic Scheduler & Export Stress Benchmark (300 Pages / 10 Chapters)

Source artifact: `outputs/task015_review/synthetic_stress_300pages.json`
**Disclosure:** Explicitly synthetic page executor (`real_ai_inference = false`). Measures SQLite WAL queue claiming, persistence, checkpointing, event logging, and ZIP export throughput — **not** 300 real AI-translated pages.

| Metric | Measured Value |
|---|---:|
| Chapters / Pages | `10` chapters / `300` pages |
| Completed / Failed pages | `300` / `0` |
| Recursive folder scan & natural sort | `257.25 ms` |
| Idempotent staging & SQLite commit | `1,755.78 ms` |
| Transactional claim + checkpoint + complete (300 pages) | `14,287.89 ms` (`~21.0 pages/s`) |
| Export 10 verified ZIP archives (`Stored`) | `1,084.50 ms` |
| Export 10 verified ZIP archives (`Deflate`) | `1,101.56 ms` |
| SQLite DB file size (`studio.sqlite3`) | `2.12 MiB` (`2,224,128` B) |
| SQLite WAL file size | `3.97 MiB` (`4,161,232` B) |

**Compression takeaway:** `Stored` is slightly faster than `Deflate` (`1,084.5 ms` vs `1,101.6 ms`) on already-compressed PNG pages and avoids wasted CPU overhead, validating `ArchiveCompression::Stored` as the default for manga ZIP/CBZ archives.
