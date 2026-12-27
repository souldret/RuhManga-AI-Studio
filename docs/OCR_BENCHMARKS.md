# OCR Evaluation, Python Parity & Release Benchmarks — RuhManga AI Studio

All numbers in this document were **empirically measured** on the host machine during **Task 006** using `--release` builds (`cargo build --release --locked`). No numbers are estimated or extrapolated.

## 1. Measurement Environment

- **Host OS**: Windows 11 Pro (`10.0.26300`, `x86_64`)
- **CPU**: AMD Ryzen 5 5500 (6 physical / 12 logical cores, AVX2, no AVX-512F)
- **System RAM**: `15.87 GiB`
- **GPU**: NVIDIA GeForce RTX 3060 (`12 GiB` VRAM, Driver `621.47`, CUDA Toolkit `13.0`)
- **ONNX Runtime**: `v1.31.0` (`ort = "=2.0.0-rc.15"`, `load-dynamic`, `api-31`)
- **Effective Execution Provider**: `CPUExecutionProvider`
- **CUDA OCR Status**: **Blocked on Host (`Not Verified`)** because **cuDNN 9 (`cudnn64_9.dll`)** is not installed on the host. Verified that `--device cuda` fails cleanly with an explicit cuDNN 9 diagnostic and never silently falls back, while `--device auto` logs the fallback reason and executes on `CPUExecutionProvider`.

---

## 2. Independent Python ONNX Runtime vs. Rust CLI Parity (Phase W)

Every primary OCR model was executed independently in Python `3.11` (`onnxruntime 1.23.1`) and via `target\release\ruhmanga.exe ocr recognize --preset fast --device cpu --json` on identical text crops (`outputs/task006_review/phase_w_parity/`):

| Model | Case | Ground Truth | Python ORT Output | Rust CLI Output | Exact Text Parity | Python Conf | Rust Conf | Abs Diff |
|-------|------|--------------|-------------------|-----------------|-------------------|-------------|-----------|----------|
| `manga-ocr-base-onnx` | `jp_horiz.png` | `大丈夫ですか！？` | `大丈夫ですか!?` | `大丈夫ですか!?` | **PASS** | `0.99997` | `0.99996` | `0.000004` |
| `manga-ocr-base-onnx` | `jp_vert.png` | `本当にありがとう` | `本当にありがとう` | `本当にありがとう` | **PASS** | `1.00000` | `1.00000` | `0.000000` |
| `manga-ocr-base-onnx` | `jp_kanji.png` | `魔法の力を解放しろ！` | `魔法の力を解放しろ!` | `魔法の力を解放しろ!` | **PASS** | `0.99986` | `0.99985` | `0.000014` |
| `paddle-ocr-v5-english` | `en_line.png` | `HELLO WORLD! LV.99` | `HELLO WORLD! LV.99` | `HELLO WORLD! LV.99` | **PASS** | `0.98525` | `0.99798` | `0.012731` |
| `paddle-ocr-v5-korean` | `ko_line.png` | `지금 당장 가야 해!` | `지금 당장 가야 해!` | `지금 당장 가야 해!` | **PASS** | `0.99781` | `0.95618` | `0.041637` |
| `paddle-ocr-v5-chinese` | `zh_s_line.png` | `这是我的最终绝招！` | `这是我的最终绝招！` | `这是我的最终绝招！` | **PASS** | `0.99607` | `0.98669` | `0.009373` |
| `paddle-ocr-v5-chinese` | `zh_t_line.png` | `這就是傳說中的劍！` | `這就是傳說中的劍！` | `這就是傳說中的劍！` | **PASS** | `0.99834` | `0.99104` | `0.007308` |

- **Result**: **7 / 7 (`100.0%`) exact text parity** across both autoregressive encoder-decoder (`manga-ocr-base-onnx`, probability diff `<= 1.4e-5`) and CTC recognizers (`paddle-ocr-v5-{english,korean,chinese}`; slight confidence variance on PaddleOCR comes solely from Rust's line-tightening crop box vs. Python's raw image bounds, with 100% identical decoded text).

---

## 3. Five-Language Ground-Truth Accuracy Evaluation (Phase X)

> **Dataset Disclosure**: Evaluation used **100 deterministic synthetic multi-style labeled text regions** (20 per language across horizontal, vertical right-to-left, multi-line, light-on-dark, dark-on-light, colored, outlined, small font, numbers, and punctuation using Windows CJK/Latin fonts: `Meiryo`, `Malgun Gothic`, `Microsoft YaHei`, `MingLiU`, `Arial`) plus blank/adversarial and `Auto` routing probes. These fixtures are **not** real copyrighted manga/manhwa scans; real-world scan accuracy will be lower under heavy screentones, stylized SFX, and hand-lettering.

| Language | Model | Samples | Exact Match | Strict CER | Subs / Ins / Dels | WER (EN only) | Key Error Pattern |
|----------|-------|---------|-------------|------------|-------------------|---------------|-------------------|
| **Japanese** | `manga-ocr-base-onnx` | 20 | `10 / 20` (`50.0%`) | `0.1631` (`16.31%`) | `15 / 8 / 0` | N/A | **0 Kanji/Kana errors across all 141 chars!** 100% of edits are model-native fullwidth-to-ASCII punctuation (`！`->`!`, `？`->`?`, `……`->`......`), matching upstream Python identically. |
| **Korean** | `paddle-ocr-v5-korean` | 20 | `14 / 20` (`70.0%`) | `0.0575` (`5.75%`) | `0 / 0 / 10` | N/A | **0 Hangul substitutions!** 7 omitted spaces around digits/punctuation (`HP+500회복`, `공격력250증가`) + 1 dropped trailing `...` (`ko09`). |
| **Simplified Chinese** | `paddle-ocr-v5-chinese` | 20 | `19 / 20` (`95.0%`) | `0.0148` (`1.48%`) | `0 / 0 / 2` | N/A | **0 Han substitutions!** Single failure: dropped trailing `……` in `zhs07` (`怎么可能`). |
| **Traditional Chinese** | `paddle-ocr-v5-chinese` | 20 | `19 / 20` (`95.0%`) | `0.0068` (`0.68%`) | `1 / 0 / 0` | N/A | **0 Traditional-to-Simplified corruptions!** Single edit: `？` -> `?` in `zht06`. |
| **English** | `paddle-ocr-v5-english` | 20 | `19 / 20` (`95.0%`) | `0.0034` (`0.34%`) | `0 / 0 / 1` | **`0.0172` (`1.72%`)** | Single edit across 295 chars / 58 words: `No way...` -> `No way..` (`en12`). |

### Hallucination Guard & `Auto` Language Routing Checks
- `blank_white_manga_ocr` (`#FFFFFF`): `""` (**0 hallucinated chars**, flagged `[empty_recognition, blank_or_text_free_crop]`).
- `blank_gray_paddle_ocr` (`#BEBEBE`): `""` (**0 hallucinated chars**, flagged `[empty_recognition, blank_or_text_free_crop]`).
- `auto_jp` -> `effective_language = japanese`, `detected_script = japanese_kana_han`, `"おはよう!"`, `review = []`.
- `auto_ko` -> `effective_language = korean`, `detected_script = hangul`, `"지금 당장 가야 해!"`, `review = []`.
- `auto_en` -> `effective_language = english`, `detected_script = latin`, `"WATCH OUT!"`, `review = []`.
- `auto_han` -> `effective_language = chinese_simplified`, `detected_script = han_only`, `"你没事吧？"`, `review = [ambiguous_language]` (ambiguity honestly surfaced).

---

## 4. Japanese Model Variant Comparison: Base vs. 2025 Compact (Phase Y)

Evaluated on the exact same 20 Japanese ground-truth crops (per-CLI-process timings include model load):

| Metric | `manga-ocr-base-onnx` (Default) | `manga-ocr-2025-onnx` (Experimental) |
|--------|----------------------------------|--------------------------------------|
| Total Bundle Size on Disk | `439.5 MiB` (`327.5 MiB` enc + `112.0 MiB` dec) | `133.9 MiB` (`21.3 MiB` enc + `112.6 MiB` dec) |
| Encoder Hidden Dim | `[B, 197, 768]` | `[B, 197, 192]` |
| License | `Apache-2.0` (verified) | **Unspecified on HF card** (requires verification) |
| Exact Match (20 JP crops) | `10 / 20` (`50.0%`) | `10 / 20` (`50.0%`) |
| Strict CER (141 chars) | `0.1631` (`23` punctuation edits, `0` Kana/Kanji errors) | `0.1418` (`20` punctuation edits, `0` Kana/Kanji errors) |
| Median End-to-End CLI Region Time | `1024.48 ms` | `514.83 ms` (~`1.99×` faster cold CLI) |
| Recommendation | **Primary Default** (clear `Apache-2.0` license) | **Experimental Opt-In** (`--model-id manga-ocr-2025-onnx`) |

---

## 5. Release Performance Benchmarks (`ocr_bench.exe`, Phase Z)

Measured with `cargo run --release --locked -p ruhmanga-ocr --example ocr_bench` (CPU only, single-process session reuse):

### 5.1 Single-Model Cold vs. Warm Throughput

| Model | Load Time | Cold Pass | Warm Median | Warm p95 | Throughput | Measured RSS |
|-------|-----------|-----------|-------------|----------|------------|--------------|
| `manga-ocr-base-onnx` (JP) | `1069.03 ms` | `209.28 ms` (`enc=162.41`, `dec=45.17`) | `224.13 ms` (`enc=150.62`, `dec=63.28`) | `352.41 ms` | `83.9 tok/s` | `479.1 MiB` |
| `paddle-ocr-v5-english` (EN) | `315.10 ms` | `14.77 ms` | `10.98 ms` | `13.72 ms` | `91.1 lines/s` | `46.5 MiB` |
| `paddle-ocr-v5-korean` (KO) | `326.04 ms` | `13.09 ms` | `10.49 ms` | `13.69 ms` | `95.3 lines/s` | `54.5 MiB` |
| `paddle-ocr-v5-chinese` (ZH) | `427.61 ms` | `84.94 ms` | `33.08 ms` | `34.43 ms` | `30.2 lines/s` | `122.7 MiB` |

### 5.2 Multi-Region Page Scaling (English PP-OCRv5, Fast Preset, Reused Session)

| Regions | Page Resolution | Total Time | Time / Region | Lines Recognized | Measured Process RSS |
|---------|-----------------|------------|---------------|------------------|----------------------|
| `1` | `1080 × 600` | `8.07 ms` | `8.07 ms/reg` | `1` | `50.5 MiB` |
| `10` | `1080 × 600` | `63.41 ms` | `6.34 ms/reg` | `10` | `50.5 MiB` |
| `25` | `1080 × 728` | `179.23 ms` | `7.17 ms/reg` | `25` | `50.9 MiB` |
| `50` | `1080 × 1456` | `381.22 ms` | `7.62 ms/reg` | `50` | `53.1 MiB` |
| `100` | `1080 × 2856` | `684.31 ms` | `6.84 ms/reg` | `100` | `57.5 MiB` |

### 5.3 Long Webtoon & Mixed-Language Session Reuse
- **Long Webtoon (`1080 × 6000`, 30 regions, Korean PP-OCRv5)**: Load `325.31 ms`, OCR total `272.83 ms` (`9.09 ms/region`), Process RSS `84.8 MiB`.
- **Mixed-Language Switching (`EN -> KO -> ZH -> JP -> EN -> KO`)**: Confirmed `0.00 ms` reload on already-loaded models; peak process RSS with all 4 models simultaneously resident = `616.1 MiB`.

---

## 6. End-to-End Full Pipeline Verification (`Original -> Detection -> Segmentation -> OCR`)

1. **Multi-Bubble Page (`800 × 1200`, 5 speech bubbles, 10 text lines, English + Task 005 mask projection)**:
   - Detection (`comic-text-bubble-rtdetr-v2-fp32`): `666.39 ms` (`5` bubbles, `5` text regions, `5` associated).
   - Segmentation (`comic-text-mask-fp32`): `490.70 ms` (`5` segmented, `5` auto-clean eligible).
   - OCR (`paddle-ocr-v5-english` with projected Task 005 masks): `443.54 ms` (`load=230.56ms`, `ctc=147.80ms`), **5 / 5 regions & 10 / 10 lines recognized verbatim (`conf 0.987–1.000`, `0` retries, `0` review flags)**.
2. **Long Webtoon (`1080 × 6000`, 4 vertical tiles, 6 Korean bubbles, detection-only without segmentation)**:
   - Detection: `2334.58 ms` (`4` tiles, `2` cross-tile duplicates removed, `6` bubbles + `6` text regions).
   - OCR (`paddle-ocr-v5-korean`): `496.13 ms` (`load=250.42ms`, `ctc=152.79ms`), **6 / 6 regions & 7 / 7 lines recognized cleanly (`conf 0.955–0.996`, `0` review flags)**.
