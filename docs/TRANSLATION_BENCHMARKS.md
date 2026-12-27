# Translation Benchmarks & Empirical Evaluation — RuhManga AI Studio

All measurements in this document were executed on real local hardware against SHA-256-verified GGUF weights and the official `ggml-org/llama.cpp b13721` Windows x64 CUDA 13.5 + CPU runtime (`version: 1.2.0-dev (build 13721, commit 9835ebd03)`).

> **Honest measurement disclaimer**: Automated quality checks verify deterministic invariants (region ID integrity, Turkish script compliance, numeric/placeholder preservation, locked glossary compliance with Turkish suffixes, repetition, truncation, and explanation-leakage absence). Automated checks do **not** equal human literary review; observed subtle linguistic imperfections are reported verbatim below.

---

## 1. Test Hardware & Runtime Environment

| Component | Verified Value |
| :--- | :--- |
| OS | Windows 11 Pro (`10.0.26300`, `x86_64`) |
| CPU | AMD Ryzen 5 5500 (6 physical / 12 logical cores, AVX2) |
| Host RAM | `15.87 GiB` total |
| GPU | NVIDIA GeForce RTX 3060 (`12288 MiB` VRAM, Driver `621.47`, CUDA 13.5 driver API) |
| Local LLM Runtime | `ggml-org/llama.cpp b13721` (`commit 9835ebd03`, `llama-server.exe` + `ggml-cuda.dll` + `cudart64_13.dll` + `cublas64_13.dll`, `MIT`) |
| Evaluated Models | `hy-mt3-1.8b-q4-k-m` (`1286.0 MiB`, rev `02969629feae`, `Apache-2.0`), `hy-mt3-7b-q4-k-m` (`4907.2 MiB`, rev `4447cb3fa166`, `Apache-2.0`) |
| Rust Build Profile | `--release` (`rustc` stable, Rust 2024 edition) |

---

## 2. Independent Direct `llama-server` Parity (Phase AC)

Verified `ruhmanga-translation` against an independent direct HTTP POST to `llama-server` (`/v1/chat/completions`, `seed=42`, `temperature=0.0`, `hy-mt3-7b-q4-k-m`, CUDA):

| Check | Result |
| :--- | :--- |
| Model | `hy-mt3-7b-q4-k-m` (`4447cb3fa166b0a9b7219fe942a7fa979ac46423`) |
| Source (`Japanese`) | `絶対に負けない！` |
| Rust `ruhmanga translate text` | `Asla kaybetmem!` |
| Direct `llama-server` HTTP POST | `Asla kaybetmem!` (`finish_reason = stop`, `7` completion tokens) |
| Exact Parity | **PASS (`100%` exact string match)** |

---

## 3. Release Performance Benchmarks (`translation_bench.exe`, Phase AG)

Executed via `target\release\examples\translation_bench.exe` using identical multilingual benchmark regions, context sliding window, and glossary rules, with NVIDIA GPU VRAM measured via `nvidia-smi` before start and while loaded:

| Model | Device | GPU Layers Offloaded | VRAM Before -> Loaded (Delta) | Host Rust RSS | 1 Unit Warm | 10 Units Warm (Throughput) | 25 Units (Mixed Cache: 20 Hits) | 25 Units (100% Cache Hit, 25/25) | Generation Speed |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `hy-mt3-1.8b-q4-k-m` | **CPU** | `0` | `1502 -> 1534 MiB` (`+32 MiB`) | `16.6 MiB` | `1249.3 ms` (`48.0 tr/min`) | `11673.1 ms` (`1167.3 ms/unit`, `51.4 tr/min`) | `5679.3 ms` (`264.1 tr/min`) | **`0.27 ms`** | `8.8–11.5 tok/s` |
| `hy-mt3-1.8b-q4-k-m` | **CUDA** | `33/33` | `1490 -> 3199 MiB` (`+1709 MiB`) | `17.0 MiB` | `119.8 ms` (`500.7 tr/min`) | `1036.5 ms` (`103.6 ms/unit`, **`578.9 tr/min`**) | `540.8 ms` (`2773.8 tr/min`) | **`0.17 ms`** | **`93.9–120.1 tok/s`** |
| `hy-mt3-7b-q4-k-m` | **CUDA** | `33/33` | `1479 -> 7107 MiB` (`+5628 MiB`) | `17.0 MiB` | `293.0 ms` (`204.8 tr/min`) | `2918.9 ms` (`291.9 ms/unit`, **`205.6 tr/min`**) | `1584.0 ms` (`947.0 tr/min`) | **`0.23 ms`** | **`37.9–43.8 tok/s`** |

- **VRAM release verification**: After child `llama-server` shutdown, RTX 3060 memory returned cleanly to `1490 MiB` used (`10626 MiB` free) with **`0`** orphan `llama-server` processes.
- **CUDA speedup (`1.8B`)**: `11.3×` faster per translated unit (`103.6 ms` vs `1167.3 ms`) and `11.4×` higher generation throughput (`116.4 tok/s` vs `10.2 tok/s`).
- **Host Rust process footprint**: Only `16.6–17.0 MiB` RSS because model weights and KV cache stay isolated inside the managed child `llama-server` process.

---

## 4. 5-Language 100-Unit Real Turkish Evaluation (Phase AD/AE)

Evaluated `hy-mt3-7b-q4-k-m` on CUDA (`33/33` layers offloaded) across **100 real diverse regions** (`20` per source language: normal dialogue, short shouts, long sentences, formal/informal speech, humor, sarcasm, anger, emotional lines, threats, questions, negations, dropped pronouns, Murim/cultivation glossary terms, system UI notifications, numbers/percentages/currency, mixed OCR text, and dramatic exclamations):

| Source Language | Regions | Translated | Review Flagged | Failed | Retries | Prompt / Completion Tokens | Cold Startup | Warm Inference | Mean per Region |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Japanese (`ja -> tr`) | 20 | `20/20` | `0` | `0` | `0` | `5391 / 366` | `3339.3 ms` | `8351.2 ms` | `417.6 ms` |
| Korean (`ko -> tr`) | 20 | `20/20` | `0` | `0` | `0` | `5641 / 362` | `3338.7 ms` | `8850.9 ms` | `442.6 ms` |
| Chinese Simplified (`zh-Hans -> tr`) | 20 | `20/20` | `0` | `0` | `0` | `4914 / 429` | `3333.7 ms` | `9587.0 ms` | `479.4 ms` |
| Chinese Traditional (`zh-Hant -> tr`) | 20 | `20/20` | `0` | `0` | `0` | `5057 / 395` | `3531.2 ms` | `8689.9 ms` | `434.5 ms` |
| English (`en -> tr`) | 20 | `20/20` | `0` | `0` | `0` | `4837 / 388` | `3745.0 ms` | `8782.4 ms` | `439.1 ms` |
| **Total (5 Languages)** | **100** | **`100/100`** | **`0`** | **`0`** | **`0`** | **`25840 / 1940`** | `3.33–3.75 s` | **`44.26 s`** | **`442.6 ms`** |

### Representative Successful Turkish Translations (`hy-mt3-7b-q4-k-m`)

- **Japanese**: `天魔の力が目覚めようとしている！` -> `Göksel İblis'in gücü uyanmak üzere!` (locked glossary `天魔 => Göksel İblis` + Turkish genitive apostrophe `'in`)
- **Japanese**: `剣聖の一撃は誰にも止められない。` -> `Kılıç Azizi'nin tek vuruşunu hiç kimse durduramaz.` (`剣聖 => Kılıç Azizi`)
- **Korean**: `무림맹의 명령을 거역할 셈인가?` -> `Murim İttifakı'nın emrine karşı gelmeyi mi düşünüyorsun?` (`무림맹 => Murim İttifakı`)
- **Korean**: `공격력 +500, 치명타 확률 85.5% 증가!` -> `Saldırı Gücü +500, Ölümcül Vuruş Olasılığı %85,5 artar!`
- **Chinese (Simplified)**: `武林盟已经下达了最高通缉令！` -> `Murim İttifakı en yüksek aranma emrini zaten yayımlamıştır!`
- **Chinese (Traditional)**: `無論敵人有多強大，我們都必須守護這座城鎮。` -> `Düşman ne kadar güçlü olursa olsun, bu kasabayı mutlaka korumalıyız.`
- **English**: `The Heavenly Demon has returned to the central plains!` -> `Göksel İblis merkezi ova bölgesine geri döndü!`

### Honestly Observed Linguistic Imperfections & Edge Cases

Even when deterministic automated checks pass (`0` hard failures), manual inspection of all 100 outputs revealed subtle Turkish imperfections that motivate future human/editor review:
1. **Lexical confusion (`ja-19`)**: `HP 1,500回復！` -> `HP 1.500 yenildi!` (`yenilendi` = restored vs `yenildi` = defeated/eaten).
2. **Question clitic placement (`ko-11`)**: `정말 괜찮은 거야?` -> `Gerçekten iyisin mi?` (more natural: `Gerçekten iyi misin?`).
3. **Case agreement (`zh-Hant-08`)**: `可惡！我絕對不會原諒你！` -> `Lanet olsun! Sana asla affetmeyeceğim!` (accusative `Seni` required instead of dative `Sana`).
4. **ALL-CAPS Turkish `İ` & register (`E2E en-02`)**: `DON'T MOVE!` -> `KIMSE HAREKET ETMESİN!` (dropped dotted `İ` in `KİMSE` and shifted singular imperative to `Nobody move`).

---

## 5. Model Comparison: `Hy-MT3-1.8B` vs `Hy-MT3-7B` (Phase AF)

Evaluated on an identical 10-region multilingual subset (Murim glossary + System UI + emotional/sarcastic dialogue across all 5 languages):

| Configuration | Cold Startup | Warm Inference (10 Regions) | Mean per Region | Tokens (Prompt / Completion) | Observed Quality Notes |
| :--- | :---: | :---: | :---: | :---: | :--- |
| `hy-mt3-1.8b-q4-k-m` (**CPU**) | `1928.4 ms` | `22287.7 ms` | `2228.8 ms` | `2511 / 203` | Usable on CPU-only machines; kept Japanese `【...】` brackets; less natural phrasing. |
| `hy-mt3-1.8b-q4-k-m` (**CUDA**) | `1528.4 ms` | **`1636.9 ms`** | **`163.7 ms`** | `2511 / 195` | `13.6×` faster than 1.8B CPU; showed Turkish vowel-harmony typo (`merkez ovalerine`), dropped `İ` (`Isabet`), and wrong grammatical person (`güçleneceksin` vs `güçleneceğim`) on Korean self-test. |
| `hy-mt3-7b-q4-k-m` (**CUDA**) | `3542.2 ms` | `5391.7 ms` | `539.2 ms` | `2610 / 221` | **Recommended default on >= 8 GiB VRAM GPUs**: cleanly localized `[Sistem Bildirimi]`, proper Turkish `İsabetlilik`, correct grammatical person (`Mutlaka güçleneceğim!`), and much smoother Turkish syntax while remaining `4.1×` faster than 1.8B on CPU. |

---

## 6. Full 5-Stage End-to-End Pipeline Verification (Phase AJ)

Verified end-to-end artifacts from `Original Image -> Detection (Task 004) -> Segmentation (Task 005) -> OCR (Task 006) -> Local Turkish Translation (Task 007)` with `hy-mt3-7b-q4-k-m` on CUDA:

| Pipeline Fixture | Input OCR Regions | Translated | Skipped (Empty Bubbles) | Review / Failed | Startup | Warm Translation | ID Traceability (`tr -> ocr -> det -> bubble`) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| English Manga Page (`outputs/task006_review/e2e_pipeline/ocr_result.json`) | 10 | 5 | 5 | `0 / 0` | `3539.1 ms` | `1940.0 ms` | **100% preserved** (`translation-0001..0005`) |
| Korean Webtoon Strip (`outputs/task006_review/e2e_webtoon_korean/ocr_result.json`) | 12 | 6 | 6 | `0 / 0` | `4146.6 ms` | `1726.2 ms` | **100% preserved** (`translation-0001..0006`) |

- **Offline / No-Auto-Download Audit**: Running `ruhmanga translation self-test --model-dir <empty_dir>` failed deterministically with exit code `1`, reported the exact missing model guidance, left `<empty_dir>` completely untouched, and left **`0`** orphan `llama-server` processes.
