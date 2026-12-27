# Pre-Optimization Performance Baseline (Task 011 Phase C) — RuhManga AI Studio

Captured **before** any Task 011 code changes using the unmodified Task 010 `--release` binary (`target/release/ruhmanga.exe`) with `--no-cache` (stage cache explicitly disabled) — full JSON stored in `outputs/task011_review/baseline_report.json`.

## 1. Host Baseline Snapshot
- **OS**: Windows 11 Pro x64 (`10.0.26300`)
- **CPU**: AMD Ryzen 5 5500 (`6` physical / `12` logical cores, AVX / AVX2)
- **RAM**: `15.87 GiB` total
- **GPU**: NVIDIA GeForce RTX 3060 (`12,288 MiB` VRAM, Driver `621.47`)
- **Runtimes**: ONNX Runtime `1.31.0` (CPU EP; `cudnn64_9.dll` absent), `llama.cpp b13721` (CUDA 13.5 + CPU)
- **Models**: `comic-text-bubble-rtdetr-v2-fp32`, `comic-text-mask-fp32`, `paddle-ocr-v5-{english,korean}`, `hy-mt3-1.8b-q4-k-m`, `lama-manga-dynamic-fp32`

## 2. Measured Pre-Optimization Results (`--no-cache`)

| Scenario | Dimensions | Wall Time | Detect | Segment | OCR | Translate | Clean | Typeset | Peak WS | Peak Private | Model Loads | Load Time |
|----------|------------|-----------|--------|---------|-----|-----------|-------|---------|---------|--------------|-------------|-----------|
| B&W Manga (`Fast`, `Auto`) | `800×1200` | `35,397.38 ms` | `4,796.22 ms` | `985.63 ms` | `755.41 ms` | `5,821.94 ms` | `21,866.17 ms` | `206.90 ms` | `772.53 MiB` | `929.75 MiB` | `5` | `29,779.79 ms` |
| B&W Manga (`Fast`, `CPU`) | `800×1200` | `26,729.72 ms` | `2,548.09 ms` | `800.45 ms` | `446.50 ms` | `2,996.75 ms` | `19,250.26 ms` | `181.48 ms` | `505.44 MiB` | `485.15 MiB` | `5` | `22,183.81 ms` |
| Colored Manhwa (`Fast`, `Auto`) | `800×1200` | `8,852.64 ms` | `3,708.25 ms` | `681.21 ms` | `343.55 ms` | `3,408.31 ms` | `201.46 ms` | `159.26 ms` | `613.77 MiB` | `774.85 MiB` | `4` | `5,794.88 ms` |
| Long Webtoon (`Fast`, `Auto`) | `1080×6000` | `11,707.75 ms` | `5,526.89 ms` | `921.09 ms` | `425.25 ms` | `3,520.25 ms` | `526.04 ms` | `293.08 ms` | `629.64 MiB` | `791.77 MiB` | `4` | `5,846.25 ms` |
| 3 Consecutive Manhwa Pages | `3 × 800×1200` | `26,379.82 ms` | `~3,793 ms/p` | `~652 ms/p` | `~342 ms/p` | `~3,000 ms/p` | `~166 ms/p` | `~173 ms/p` | `614.12 MiB` | `776.36 MiB` | **`12`** | **`17,457.96 ms`** |

## 3. Root Bottlenecks Uncovered by Baseline
1. `Auto` mode wasted **`+8.67 s`** and **`+444 MiB`** private RAM on `sample_page.png` attempting doomed ONNX CUDA uploads without `cudnn64_9.dll`.
2. Consecutive multi-page runs spent **`66.2%`** (`17.46 s / 26.38 s`) reloading identical models `12` times.
3. Parent process retained `614–773 MiB` working set (`775–930 MiB` private commit) with zero native crash isolation.
