# Before-and-After Performance Comparison (Task 011) — RuhManga AI Studio

Identical host hardware, identical test fixtures, identical `Fast` preset, identical verified model revisions, and `--no-cache` (stage cache disabled) — full JSON in `outputs/task011_review/before_after_comparison.json`.

## 1. Single-Page B&W Manga (`800 × 1200`, `Fast`, `Auto`, `--no-cache`, incl. LaMa AI)

| Metric | Baseline (Task 010 In-Process) | Optimized (Task 011 Isolated Worker) | Difference | Speedup / Reduction |
|--------|--------------------------------|--------------------------------------|------------|---------------------|
| **Total Wall Time** | `35,397.38 ms` | **`24,984.42 ms`** | `-10,412.96 ms` | **`1.42×`** (`-29.42%`) |
| **Detection Time** | `4,796.22 ms` | **`2,359.33 ms`** | `-2,436.89 ms` | **`2.03×`** (`-50.81%`) |
| **Segmentation Time** | `985.63 ms` | **`838.60 ms`** | `-147.03 ms` | **`1.18×`** (`-14.92%`) |
| **OCR Time** | `755.41 ms` | **`404.45 ms`** | `-350.96 ms` | **`1.87×`** (`-46.46%`) |
| **Translation Time** (`Hy-MT3-1.8B` CUDA) | `5,821.94 ms` | **`4,488.48 ms`** | `-1,333.46 ms` | **`1.30×`** (`-22.90%`) |
| **Cleaning Time** (`LaMa` CPU EP) | `21,866.17 ms` | **`15,380.00 ms`** | `-6,486.17 ms` | **`1.42×`** (`-29.66%`) |
| **Typesetting Time** | `206.90 ms` | **`165.26 ms`** | `-41.64 ms` | **`1.25×`** (`-20.13%`) |
| **Parent Peak Working Set** | `772.53 MiB` | **`35.66 MiB`** | `-736.87 MiB` | **`-95.38%`** |
| **Parent Peak Private Commit** | `929.75 MiB` | **`21.25 MiB`** | `-908.50 MiB` | **`-97.71%`** |
| **IPC Isolation Overhead** (vs opt. in-process `23,334.23 ms`) | N/A | **`+1,650.19 ms`** | — | Trade-off for crash isolation & `-95.4%` parent RAM |
| **Final PNG Parity (`SHA-256`)** | `bad4e66708c9af30...` | **`bad4e66708c9af30...`** | **`0` bit diff** | **100% Bit-Exact** |

## 2. Long Korean Webtoon (`1080 × 6000`, `Fast`, `Auto`, `--no-cache`)

| Metric | Baseline | Optimized (Isolated Worker) | Difference | Speedup / Reduction |
|--------|----------|-----------------------------|------------|---------------------|
| **Total Wall Time** | `11,707.75 ms` | **`9,820.17 ms`** | `-1,887.58 ms` | **`1.19×`** (`-16.12%`) |
| **Detection Time** | `5,526.89 ms` | **`3,793.91 ms`** | `-1,732.98 ms` | **`1.46×`** (`-31.36%`) |
| **Parent Peak Working Set** | `629.64 MiB` | **`93.77 MiB`** | `-535.87 MiB` | **`-85.11%`** |
| **Parent Peak Private Commit** | `791.77 MiB` | **`79.85 MiB`** | `-711.92 MiB` | **`-89.92%`** |
| **Outside-Allowed Changed Pixels** | `0` | **`0`** | `0` | Pass |

## 3. Consecutive 3-Page Korean Manhwa Run (`--no-cache`, Pure Real Inference)

| Metric | Baseline (Cold Per Page) | Optimized (Warm Isolated Worker + Warm LLM) | Difference | Speedup / Reduction |
|--------|--------------------------|---------------------------------------------|------------|---------------------|
| **Total Wall Time (3 Pages)** | `26,379.82 ms` | **`10,949.56 ms`** | `-15,430.26 ms` | **`2.41×`** (`-58.49%`) |
| **Model Initializations** | `12` | **`4`** | `-8` | **`3.00×`** (`-66.67%`) |
| **Total Model Load Time** | `17,457.96 ms` | **`3,663.12 ms`** | `-13,794.84 ms` | **`4.77×`** (`-79.02%`) |
| **Warm Page 2 / Page 3 Wall Time** | `8,841 / 8,571 ms` | **`1,841.75 / 1,843.46 ms`** | `-6,999 / -6,728 ms` | **`~4.7×` warm page speedup** |
| **Parent Peak Working Set / Private** | `614.12 / 776.36 MiB` | **`36.32 / 21.84 MiB`** | `-577.8 / -754.5 MiB` | **`-94.1%` / `-97.2%`** |
| **Orphan Processes After Exit** | `0` | **`0`** | `0` | Verified (`Job Object` active) |
