# Licensing & Compliance Policy — RuhManga AI Studio

## 1. Separation of Code Licenses and Model Weight Licenses

RuhManga AI Studio strictly evaluates **software source/dependency licenses** and **AI model weight licenses** as separate legal domains:

1. **Software Code & Crate Dependencies**: Governed by traditional open-source software licenses (e.g., MIT, Apache-2.0, BSD-2/3-Clause, MPL-2.0, GPL/LGPL/AGPL).
2. **AI Model Weights, Tokenizers & Dictionaries**: Often governed by specialized or custom licenses (e.g., Apache-2.0, MIT, CC-BY-NC, Tencent/Qwen custom model licenses, OpenRAIL) that may carry non-commercial clauses, redistribution restrictions, output use clauses, or mandatory attribution notices.

A permissive license on an inference runtime (e.g., MIT/Apache-2.0 on `ort` or `llama.cpp`) **never** implies permissive licensing on the model weights loaded by that runtime.

## 2. Copyleft (GPL / AGPL / LGPL) Usage Rules

- **No Direct Code Copying**: Source code from GPL, AGPL, or other strong-copyleft repositories must **never** be copied, translated, or adapted into RuhManga AI Studio without explicit project-level legal approval and intentional license alignment.
- **Technical Reference Boundaries**: Reference repositories listed in `docs/MODELS.md` (such as `manga-image-translator`, `comic-translate`, `BallonsTranslator`, `koharu`) may contain GPL or other copyleft code. They are strictly external domain references; all RuhManga AI Studio implementations must be written cleanly from scratch.
- **Dynamic / Process Boundaries**: If a future task ever evaluates an LGPL or copyleft external binary or library, it requires explicit written approval from the project manager and full compliance documentation before integration.

## 3. Current Workspace License Status

- **RuhManga AI Studio Workspace**: Currently marked `UNLICENSED` in `Cargo.toml` pending final license selection by the project owner.
- **Direct Rust Dependencies (Tasks 001–007 — zero new crates added in Task 007)**:

| Crate | Requested / Locked Version | Declared License (to be audited in CI) | Purpose |
|-------|----------------------------|----------------------------------------|---------|
| `thiserror` | `2.0` (`2.0.24` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | Typed error derivation |
| `clap` | `4.5` (`4.6.10` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | CLI argument parsing |
| `serde` | `1.0` (`1.0.230` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | Serialization for `--json`, manifests, and detection schema |
| `serde_json` | `1.0` (`1.0.157` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | JSON CLI output, manifests, and ORT profiling trace parsing |
| `sysinfo` | `0.36` (`0.36.1` in `Cargo.lock`, `system` feature only) | `MIT` | Host CPU model, physical cores, RAM, and process memory bytes |
| `tracing` | `0.1` (`0.1.45` in `Cargo.lock`) | `MIT` | Structured runtime, model, and detection diagnostics logging |
| `tracing-subscriber` | `0.3` (`0.3.24` in `Cargo.lock`) | `MIT` | CLI log subscriber routed to `stderr` |
| `ort` | `=2.0.0-rc.15` (`2.0.0-rc.15` in `Cargo.lock`, `load-dynamic`) | Dual `MIT OR Apache-2.0` | Safe Rust wrapper for ONNX Runtime (`api-31`) |
| `ort-sys` | transitive via `ort` (`2.0.0-rc.15` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | C-ABI definitions for ONNX Runtime (`api-31`) |
| `image` | `0.25.10` (`0.25.10` in `Cargo.lock`, features: `png`, `jpeg`, `webp`) | Dual `MIT OR Apache-2.0` | Pure-Rust image decoding, encoding, EXIF orientation, and resizing |
| `imageproc` | `0.27.0` (`0.27.0` in `Cargo.lock`, `default-features = false`) | `MIT` | Pure-Rust morphological mask dilation and erosion |
| `ureq` | `3.6` (`3.6.0` in `Cargo.lock`, `default-features = false`, `native-tls`) | Dual `MIT OR Apache-2.0` | Synchronous streaming HTTPS model downloader using OS native TLS (Windows Schannel) |
| `sha2` | `0.11` (`0.11.3` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | Streaming SHA-256 integrity verification for model files |
| `directories` | `6.0` (`6.0.0` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | OS-standard local application data directory resolution for model storage |
| `unicode-normalization` | `0.1` (`0.1.26` in `Cargo.lock`) | Dual `MIT OR Apache-2.0` | Safe Unicode NFC (and opt-in NFKC) normalization for multilingual OCR output |

- **Verified Model Weight Licenses (Downloaded On Demand, Never Committed to Git)**:
  - **`ogkalu/comic-text-and-bubble-detector`** (`detector.onnx` rev `4269a0e53d40419f4746e8b3e30ae7faef3a26c6`, `detector_int8.onnx` and `detector-v4-s_int8.onnx` rev `16e8a622f91fabc6b5b65c96d32d1183f8843546`): **`Apache-2.0`** (verified from upstream Hugging Face model card metadata).
  - **`DeWoke/comic-text-mask-onnx`** (ONNX export of `TareHimself/comic-text-mask`, rev `5ca918781da8ebfecacb4fa6f515138c898d7f94`): **`MIT`** (verified from upstream `LICENSE` and model card).
  - **`cinderella233/comic-text-mask-distill`** (`comic-text-mask-distill-int8.onnx`, rev `4211fd234d4522a25a04fb02df016a8545538edd`, distilled from `muscgab/manga-text-mask-birefnet`): **`DINOv3 License` (Meta — NOT MIT)**; custom Meta DINOv3 license terms apply and `LICENSE` must accompany any redistribution. Kept strictly opt-in (`Experimental`), never default.
  - **`mayocream/manga-ocr-onnx`** (ONNX export of `kha-white/manga-ocr-base`, rev `24b12778d85800835e2ca409236de281b8ab7b9f`): **`Apache-2.0`** (verified from upstream Hugging Face metadata & `kha-white/manga-ocr` repository).
  - **`monkt/paddleocr-onnx`** (`paddle-ocr-v5-{english,korean,chinese}` ONNX exports + `dict.txt` dictionaries of PaddlePaddle PP-OCRv5, rev `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65`): **`Apache-2.0`** (verified from upstream repository & PaddleOCR upstream license).
  - **`l0wgear/manga-ocr-2025-onnx`** (rev `e8b27bbd3f424fe3877e0bda704d6a920e4f0a33`): **License Unspecified on Hugging Face card** (derived from `kha-white/manga-ocr` Apache-2.0 lineage, but lacks an explicit license file on the HF repo; kept strictly opt-in `Experimental` and never default).
  - **`tencent/Hy-MT3-1.8B-GGUF`** (rev `02969629feae5b30a9c084179517a5de188f8862`) and **`tencent/Hy-MT3-7B-GGUF`** (rev `4447cb3fa166b0a9b7219fe942a7fa979ac46423`): **`Apache-2.0`** (verified directly from upstream Hugging Face model cards).
  - **`unsloth/Qwen3.5-9B-GGUF`** (rev `3885219b6810b007914f3a7950a8d1b469d598a5`, GGUF conversion of `Qwen/Qwen3.5-9B`): **`Apache-2.0`** (verified directly from upstream Hugging Face metadata).

- **Native Runtime Dependencies (Loaded/Spawned Locally, Not Committed to Git)**:
  - **Microsoft ONNX Runtime** (`v1.31.0`, `onnxruntime-win-x64-gpu_cuda13-1.31.0.zip`): `MIT` License (https://github.com/microsoft/onnxruntime/blob/main/LICENSE).
  - **ggml-org `llama.cpp`** (`b13721`, commit `9835ebd03ce75497e8c6ab04397d1ef4a5c47ebe`, `llama-b13721-bin-win-cuda-13.5-x64.zip`): `MIT` License (https://github.com/ggml-org/llama.cpp/blob/master/LICENSE).
  - **NVIDIA CUDA Runtime / cuBLAS / cuDNN** (`cudart-llama-bin-win-cuda-13.5-x64.zip` and host drivers): Proprietary NVIDIA EULA — never committed to this Git repository.

*(Note: Transitive dependency licenses must be audited automatically in future CI using `cargo-deny` or `cargo-about`.)*

## 4. Unverified Licenses Registry

The following candidate models, runtimes, and reference repositories remain **UNVERIFIED** as of Task 008 and must be verified directly from their upstream repositories before any download, bundling, or integration:

| Asset | Category | License Status |
|-------|----------|----------------|
| `dmMaze/comic-text-detector` | Code + Model weights | **UNVERIFIED** |
| `l0wgear/manga-ocr-2025-onnx` | Model weights (opt-in experimental) | **UNSPECIFIED ON HF CARD** |
| `PaddlePaddle/PP-OCRv6_*` | Model weights (safetensors) | **UNVERIFIED** |
| `GreatV/oar-ocr` | Code + Model weights | **UNVERIFIED** |
| `advimman/lama` | Code + Model weights (upstream study reference) | **Apache-2.0 (code); model weights verified separately via `ogkalu/lama-manga-onnx-dynamic` (`Apache-2.0`)** |
| `google/translategemma-4b-it` | Model weights | **CUSTOM GEMMA TERMS — NOT INTEGRATED** |
| `zyddnys/manga-image-translator` | Reference repo | **UNVERIFIED** |
| `ogkalu2/comic-translate` | Reference repo (GPL-3.0; study reference only — zero code copied) | **GPL-3.0 (STUDY ONLY)** |
| `dmMaze/BallonsTranslator` | Reference repo | **UNVERIFIED** |
| `koharu-rs/koharu` | Reference repo | **UNVERIFIED** |

> **Task 008 Verified Model License**: `lama-manga-dynamic-fp32` (`ogkalu/lama-manga-onnx-dynamic`, rev `ee4ed4a8447b6730fc41d34f90876b6c48af925a`, `206,291,843` B) — **Apache-2.0** (verified via HF API `cardData.license = apache-2.0`). Zero new third-party Rust crates were added in Task 008.

## 5. Third-Party Dependency Registration Procedure

Every future PR/task that introduces a Rust crate, JS/TS package, native DLL, font, or model artifact must:

1. Record the dependency name, exact pinned version/commit, source URL, and SPDX license identifier in this document (or a generated `THIRD_PARTY_LICENSES` ledger once automated).
2. Confirm that `Cargo.lock` (and future `package-lock.json`) is updated solely by the package manager.
3. Verify compatibility between the new dependency's license and RuhManga AI Studio's chosen license.
4. Preserve required copyright notices and license texts in distribution packages.
5. Never bundle model weights directly inside the Git repository; download them on demand with license disclosure shown to the user.

## Task 009 Typography Crates & Bundled Starter Font Licenses

### Direct Rust Dependencies Added in Task 009 (`ruhmanga-typesetting`)
| Crate | Pinned Version | License | Purpose |
|---|---|---|---|
| `cosmic-text` | `0.19.0` | `MIT OR Apache-2.0` | HarfBuzz (`harfrust`) text shaping, `fontdb`, `skrifa`, `swash` rasterization |
| `tiny-skia` | `0.12.0` | `BSD-3-Clause` | Pure-Rust bilinear layer rotation (`Pixmap`, `Transform`) |
| `unicode-segmentation` | `1.14.0` | `MIT OR Apache-2.0` | Grapheme-cluster safe Turkish word splitting & completeness verification |

### Bundled Open-License Starter Fonts (`assets/fonts/`)
All 7 bundled `.ttf` faces were retrieved from official `google/fonts` (`commit d50d12f162efc7bde4ce60f64b03949c56c9f317`) and redistributed under **SIL Open Font License 1.1 (`OFL-1.1`)** with verbatim license files (`OFL-BalsamiqSans.txt`, `OFL-PatrickHand.txt`, `OFL-Bangers.txt`, `OFL-RobotoCondensed.txt`) and SHA-256 checksums recorded in `assets/fonts/manifest.json`:
- `Balsamiq Sans` (`Regular`, `Bold`, `Italic`, `BoldItalic`) — `OFL-1.1`
- `Patrick Hand` (`Regular`) — `OFL-1.1`
- `Bangers` (`Regular`) — `OFL-1.1`
- `Roboto Condensed` (`Variable [wght]`) — `OFL-1.1`

Commercial or OS system fonts (e.g. Windows `C:\Windows\Fonts`) are **never** copied into the Git repository or redistributed. User-imported fonts remain strictly inside local user app-data storage.
