# Publication Pipeline Benchmarks (Release Build — Measured)

**Hardware**: Windows 11 Pro x64 · AMD Ryzen 5 5500 (6c/12t, AVX2) · 15.87 GiB RAM · NVIDIA GeForce RTX 3060 12 GiB (unused during publication — **0 AI model initializations**).
**Source artifact**: `outputs/task016_review/performance_and_size_benchmark.json` (`cargo run --release -p ruhmanga-publication --example task016_benchmark`).

## 1. Format & Quality Comparison (Same Resolution, No Resize)

### A. Real Translated Master (`Chapter_101/001.png`, `800×1000`, Input PNG = `35,701 B`)

| Format | Quality | Output Size | Size vs PNG | Encode (ms) | Decode Verify (ms) | PSNR (dB) | SSIM | Lossless Exact |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| PNG (Default) | — | 35,701 B | 0.00% | 9.05 | 1.57 | 100.00 | 1.0000 | Yes |
| Optimized PNG (Best) | — | 35,897 B | +0.55% | 17.42 | 1.46 | 100.00 | 1.0000 | Yes |
| **Lossless WebP** | — | **13,420 B** | **-62.41%** | 27.01 | 3.23 | 100.00 | 1.0000 | **Yes** |
| WebP q75 | 75 | 18,486 B | -48.22% | 33.49 | 8.36 | 45.13 | 0.9997 | No |
| WebP q80 | 80 | 20,350 B | -43.00% | 34.42 | 8.58 | 46.36 | 0.9998 | No |
| WebP q85 | 85 | 22,410 B | -37.23% | 34.55 | 8.92 | 47.46 | 0.9999 | No |
| WebP q90 | 90 | 25,434 B | -28.76% | 34.75 | 7.30 | 50.74 | 0.9999 | No |
| WebP q95 | 95 | 31,044 B | -13.04% | 37.28 | 5.93 | 52.92 | 1.0000 | No |
| JPEG q85 | 85 | 72,925 B | +104.27% | 12.51 | 1.85 | 44.38 | 0.9998 | No |

### B. Colored Manhwa Artwork (`1080×1600`, Input PNG = `2,032,142 B`)

| Format | Quality | Output Size | Size vs PNG | Encode (ms) | Decode Verify (ms) | PSNR (dB) | SSIM |
|---|---:|---:|---:|---:|---:|---:|---:|
| PNG (Default) | — | 2,032,142 B | 0.00% | 456.37 | 11.69 | 100.00 | 1.0000 |
| Optimized PNG (Best) | — | 1,999,073 B | -1.63% | 784.71 | 11.43 | 100.00 | 1.0000 |
| Lossless WebP | — | 1,419,238 B | -30.16% | 953.74 | 17.25 | 100.00 | 1.0000 |
| WebP q75 | 75 | 7,250 B | -99.64% | 78.62 | 18.01 | 35.45 | 0.9884 |
| WebP q80 | 80 | 13,678 B | -99.33% | 84.04 | 23.08 | 35.51 | 0.9886 |
| **WebP q85** | 85 | **30,724 B** | **-98.49%** | 88.59 | 27.10 | 35.66 | 0.9886 |
| WebP q90 | 90 | 67,304 B | -96.69% | 94.92 | 29.52 | 36.01 | 0.9884 |
| WebP q95 | 95 | 137,866 B | -93.22% | 114.88 | 34.87 | 36.23 | 0.9880 |
| JPEG q85 | 85 | 127,644 B | -93.72% | 28.12 | 3.41 | 36.07 | 0.9884 |

### C. Key Empirical Finding

Lossy WebP is **not** universally smaller than Lossless WebP on every image type: on flat/screentone B&W manga (`1080×1600`), **Lossless WebP** achieved `326 B` (`-97.74%` vs PNG, bit-exact) whereas lossy WebP q85 was `134,892 B`; conversely, on noisy colored manhwa artwork, **WebP q85** reduced `2.03 MB -> 30.7 KB` (`-98.49%`).

## 2. Stress Benchmarks & Long Webtoon Slicing (`0` AI Model Loads)

| Scenario | Pages / Slices | Total Output | Total Time | Per-Page Mean | AI Models Init |
|---|---:|---:|---:|---:|---:|
| 10-page Chapter (`800×1200` WebP q85 + verify) | 10 | 185,420 B | 811.25 ms | 81.13 ms | 0 |
| 30-page Chapter (`800×1200` WebP q85 + verify) | 30 | 556,260 B | 2,446.67 ms | 81.56 ms | 0 |
| 100-page Chapter (`800×1200` WebP q85 + verify) | 100 | 1,854,200 B | 8,167.34 ms | 81.67 ms | 0 |
| 300-page Chapter (`800×1200` WebP q85 + verify) | 300 | 5,562,600 B | 24,434.84 ms | 81.45 ms | 0 |
| **Long Webtoon `1080×50,000`** (`EncoderAware` -> 5 WebP slices <= 16,383 px) | 1 -> 5 slices | 3,719,920 B | 5,009.17 ms | 5,009.17 ms | 0 |

## 3. Real Chapter Publication (`Task 015` Verified Translated Masters)

| Chapter | Source Pages | Output Images | Branding | Master Total | Final Total | ZIP Size | Size Reduction | Duration | Verified | Masters/Originals Unchanged |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|
| `Chapter_101` | 2 | 3 | 1 | 60,607 B | 47,782 B | 48,080 B | -21.16% | 183 ms | Yes | Yes (`0` AI stages) |
| `Chapter_102` | 2 | 3 | 1 | 69,435 B | 51,422 B | 51,720 B | -25.94% | 175 ms | Yes | Yes (`0` AI stages) |
