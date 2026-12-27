# Candidate AI Models & Technical References

> **Status Update (Task 010)**: All core pipeline AI model families are now verified, registered in `manifests/models/*.json` (14 trusted manifests), and orchestrated end-to-end by `ruhmanga-pipeline` via single-command `ruhmanga run`: Detection (`ogkalu/comic-text-and-bubble-detector`), pixel-level text segmentation (`DeWoke/comic-text-mask-onnx` MIT primary + `cinderella233/comic-text-mask-distill` DINOv3 experimental), 5-language local OCR (`mayocream/manga-ocr-onnx`, `l0wgear/manga-ocr-2025-onnx`, `monkt/paddleocr-onnx`), local GGUF Turkish AI translation (`tencent/Hy-MT3-7B-GGUF`, `tencent/Hy-MT3-1.8B-GGUF`, `unsloth/Qwen3.5-9B-GGUF` manifest via `ggml-org/llama.cpp b13721`), and artwork-preserving dynamic LaMa inpainting (`ogkalu/lama-manga-onnx-dynamic`, lazy-loaded only on complex backgrounds). Every model is verified via pinned revision + streaming SHA-256 before execution and loaded sequentially (load -> run -> drop/release) per stage.

## 1. Candidate Models by Pipeline Stage

### 1.1 Text & Speech Bubble Detection

| Candidate | Source URL | Intended Role | Integration Status |
|-----------|------------|---------------|--------------------|
| `comic-text-bubble-rtdetr-v2-fp32` (`ogkalu/comic-text-and-bubble-detector`, `detector.onnx`) | https://huggingface.co/ogkalu/comic-text-and-bubble-detector | Primary RT-DETR-v2 (`r50vd`) speech bubble, bubble text, and free text detector (`Apache-2.0`, rev `4269a0e53d40419f4746e8b3e30ae7faef3a26c6`) | **Integrated & Verified (CPU); CUDA Blocked by Missing cuDNN 9** |
| `comic-text-bubble-v4-small-int8` (`detector-v4-s_int8.onnx`) | https://huggingface.co/ogkalu/comic-text-and-bubble-detector | Lightweight INT8 v4-small detector (`10.6 MiB`, ~2.9× faster on CPU, rev `16e8a622f91fabc6b5b65c96d32d1183f8843546`) | **Experimental (Contract & CPU Verified)** |
| `comic-text-bubble-rtdetr-int8` (`detector_int8.onnx`) | https://huggingface.co/ogkalu/comic-text-and-bubble-detector | Quantized RT-DETR-v2 INT8 (`41.8 MiB`, rev `16e8a622f91fabc6b5b65c96d32d1183f8843546`) | **Not Recommended on Zen 3 AVX2 CPU** (slower than FP32 without AVX-512 VNNI) |
| `comic-text-detector` (dmMaze) | https://github.com/dmMaze/comic-text-detector | Alternative comic text/mask detector | Candidate — Not Verified |

See [docs/MODEL_MANAGEMENT.md](MODEL_MANAGEMENT.md), [docs/DETECTION_ENGINE.md](DETECTION_ENGINE.md), and [docs/DETECTION_BENCHMARKS.md](DETECTION_BENCHMARKS.md) for verified SHA-256 hashes, I/O contracts, Python-vs-Rust parity (`<= 0.01 px`), and variant comparisons.

**Attributes to Verify Before Adoption**:
- Exact ONNX opset version and dynamic vs. static input resolution (e.g., `640x640`, `1024x1024`).
- Output tensor structure (class IDs, bounding box format `xyxy` vs `xywh`, confidence scores, NMS inclusion).
- Preprocessing expectations (RGB vs. BGR, letterbox padding, normalization `[0, 1]` vs. mean/std).
- License of model weights and training data constraints.
- VRAM usage and latency on RTX 3060 (12 GB) and CPU fallback.

---

### 1.2 Text Segmentation & Masking

| Candidate | Source URL | Intended Role | Integration Status |
|-----------|------------|---------------|--------------------|
| `comic-text-mask-fp32` (`DeWoke/comic-text-mask-onnx`, `model.onnx` + `tm_meta.json`) | https://huggingface.co/DeWoke/comic-text-mask-onnx | Primary UNet-ResNet18 binary text segmentation (`MIT`, opset 17, `UInt8 [1,3,384,384]` top-left letterbox, rev `5ca918781da8ebfecacb4fa6f515138c898d7f94`) | **Integrated & Verified (CPU); CUDA Blocked by Missing cuDNN 9** |
| `comic-text-mask-distill-int8` (`cinderella233/comic-text-mask-distill`) | https://huggingface.co/cinderella233/comic-text-mask-distill | Alternative distilled QDQ INT8 per-stroke glyph mask (`DINOv3 License` — NOT MIT, `UInt8 [1,3,256,256]` center letterbox, rev `4211fd234d4522a25a04fb02df016a8545538edd`) | **Experimental (Contract & CPU Verified; Custom DINOv3 License)** |
| `comic-text-mask` (TareHimself) | https://huggingface.co/TareHimself/comic-text-mask | Upstream PyTorch/TorchScript weights (`MIT`, rev `ebd37f1a9ae9298519678fb96a796573fb602977`) used by `DeWoke/comic-text-mask-onnx` | Upstream Reference (ONNX variant integrated) |

See [docs/SEGMENTATION_ENGINE.md](SEGMENTATION_ENGINE.md), [docs/MASK_REFINEMENT.md](MASK_REFINEMENT.md), and [docs/SEGMENTATION_BENCHMARKS.md](SEGMENTATION_BENCHMARKS.md) for verified hashes, Python parity (`IoU = 0.99964`), ground-truth comparison, and benchmarks.

**Attributes to Verify Before Adoption**:
- Exact ONNX export fidelity compared to upstream weights.
- Dynamic input dimensions vs. fixed tile size and required padding/dilation postprocessing.
- Output logit vs. probability mask thresholding behavior on screentones, halftones, and SFX over artwork.
- Model weight license and attribution requirements.

---

### 1.3 Multi-Language OCR (JA / KO / ZH-S / ZH-T / EN)

| Candidate | Source URL | Intended Role | Integration Status |
|-----------|------------|---------------|--------------------|
| `manga-ocr-base-onnx` (`mayocream/manga-ocr-onnx`, export of `kha-white/manga-ocr-base`) | https://huggingface.co/mayocream/manga-ocr-onnx | Primary Japanese manga OCR (`Apache-2.0`, ViT + BERT encoder-decoder, rev `24b12778d85800835e2ca409236de281b8ab7b9f`) | **Integrated & Verified (CPU); CUDA Blocked by Missing cuDNN 9** |
| `manga-ocr-2025-onnx` (`l0wgear/manga-ocr-2025-onnx`) | https://huggingface.co/l0wgear/manga-ocr-2025-onnx | Compact Japanese alternative (`133.9 MiB`, ~`2×` faster CPU, rev `e8b27bbd3f424fe3877e0bda704d6a920e4f0a33`, license unspecified on HF card) | **Experimental Opt-In (Contract & CPU Verified)** |
| `paddle-ocr-v5-korean` (`monkt/paddleocr-onnx`) | https://huggingface.co/monkt/paddleocr-onnx | Primary Korean manhwa/webtoon OCR (`Apache-2.0`, PP-OCRv5 Mobile CTC `H=48`, 11,945-entry `dict.txt`, rev `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65`) | **Integrated & Verified (CPU); CUDA Blocked by Missing cuDNN 9** |
| `paddle-ocr-v5-chinese` (`monkt/paddleocr-onnx`) | https://huggingface.co/monkt/paddleocr-onnx | Primary Simplified & Traditional Chinese manhua OCR (`Apache-2.0`, PP-OCRv5 Mobile CTC `H=48`, 18,383-entry `dict.txt`, rev `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65`) | **Integrated & Verified (CPU); CUDA Blocked by Missing cuDNN 9** |
| `paddle-ocr-v5-english` (`monkt/paddleocr-onnx`) | https://huggingface.co/monkt/paddleocr-onnx | Primary English comic OCR (`Apache-2.0`, PP-OCRv5 Mobile CTC `H=48`, 436-entry `dict.txt`, rev `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65`) | **Integrated & Verified (CPU); CUDA Blocked by Missing cuDNN 9** |
| `PP-OCRv6` (`PaddlePaddle/PP-OCRv6_*`) | https://www.paddleocr.ai/latest/en/version3.x/algorithm/PP-OCRv6/PP-OCRv6.html | Evaluated next-gen candidate (`safetensors` `en`/`zh` only; no Korean, no official ONNX export) | **Not Adopted — Not Verified for ONNX / Korean** |
| `oar-ocr` (GreatV) | https://github.com/GreatV/oar-ocr | Rust ONNX OCR architectural reference (not added as crate dep to avoid duplicating `ort` runtime/downloading) | Study Reference Only |

See [docs/OCR_ENGINE.md](OCR_ENGINE.md), [docs/OCR_LANGUAGE_ROUTING.md](OCR_LANGUAGE_ROUTING.md), [docs/OCR_QUALITY_CONTROL.md](OCR_QUALITY_CONTROL.md), and [docs/OCR_BENCHMARKS.md](OCR_BENCHMARKS.md) for verified SHA-256 digests, Python parity (7/7), 5-language accuracy evaluation, and benchmarks.

**Attributes to Verify Before Adoption**:
- Pure Rust / ONNX exportability without Python dependencies at runtime.
- Required external assets: vocabulary files, BPE/WordPiece/SentencePiece tokenizers, character dictionaries, and decoder loop (autoregressive encoder-decoder vs. CTC decoding).
- Language coverage accuracy across Japanese (vertical/furigana), Korean (manhwa fonts), Simplified/Traditional Chinese (manhua), and English.
- License compatibility for both model weights and tokenizer/dictionary files.

---

### 1.4 Artwork-Preserving Inpainting / Cleaning

| Candidate | Source URL | Intended Role | Integration Status |
|-----------|------------|---------------|--------------------|
| `lama-manga-dynamic-fp32` (`ogkalu/lama-manga-onnx-dynamic`, fine-tuned from `dreMaz/AnimeMangaInpainting`) | https://huggingface.co/ogkalu/lama-manga-onnx-dynamic | Primary manga-adapted LaMa dynamic ONNX model (`Apache-2.0`, `206,291,843` B, rev `ee4ed4a8447b6730fc41d34f90876b6c48af925a`, opset 18, `image`/`mask` Float32 NCHW -> `inpainted` `[0,1]`, symmetric pad mod-8) | **Integrated & Verified (CPU, bit-exact parity); CUDA Blocked by Missing cuDNN 9** |
| `lama` (advimman) | https://github.com/advimman/lama | Upstream Large Mask Inpainting architecture reference | Study Reference Only |

See [docs/CLEANER_ENGINE.md](CLEANER_ENGINE.md) and [docs/CLEANER_BENCHMARKS.md](CLEANER_BENCHMARKS.md) for verified SHA-256 digests, Python parity (`max_diff = 0`), ground-truth metrics, and scaling benchmarks.

**Attributes to Verify Before Adoption**:
- Whether ONNX Runtime handles FFT / Fourier convolution operators natively on CUDA and CPU providers (LaMa relies on FFC layers that can fail on certain ONNX opsets or execution providers).
- Maximum safe tile size before RTX 3060 12 GB VRAM exhaustion; overlap/feathering strategy for large pages.
- Exact image/mask tensor value ranges (`[0, 1]` vs. `[0, 255]`, `NCHW` float32, binary mask polarity).
- Model weight and upstream architecture license terms.

---

### 1.5 Local Contextual Translation (GGUF / `llama.cpp`)

| Candidate | Source URL | Intended Role | Integration Status |
|-----------|------------|---------------|--------------------|
| `hy-mt3-7b-q4-k-m` (`tencent/Hy-MT3-7B-GGUF`) | https://huggingface.co/tencent/Hy-MT3-7B-GGUF | Primary balanced 7B `Q4_K_M` translation model (`Apache-2.0`, `4.79 GiB`, rev `4447cb3fa166b0a9b7219fe942a7fa979ac46423`, native ctx `8192`) | **Integrated & Verified (CPU & CUDA)** |
| `hy-mt3-1.8b-q4-k-m` (`tencent/Hy-MT3-1.8B-GGUF`) | https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF | Fast lightweight 1.8B `Q4_K_M` translation model (`Apache-2.0`, `1.26 GiB`, rev `02969629feae5b30a9c084179517a5de188f8862`, native ctx `8192`) | **Integrated & Verified (CPU & CUDA)** |
| `qwen3.5-9b-q4-k-m` (`unsloth/Qwen3.5-9B-GGUF`, from `Qwen/Qwen3.5-9B`) | https://huggingface.co/unsloth/Qwen3.5-9B-GGUF | Optional general-purpose context/editing LLM (`Apache-2.0`, `5.29 GiB`, rev `3885219b6810b007914f3a7950a8d1b469d598a5`, non-thinking mode) | **Manifest Registered (Not Downloaded Yet — Opt-In)** |
| `google/translategemma-4b-it` | https://huggingface.co/google/translategemma-4b-it | Evaluated research candidate (Gemma Terms of Use — non-Apache custom license) | Candidate — Not Integrated |

See [docs/TRANSLATION_ENGINE.md](TRANSLATION_ENGINE.md), [docs/LLM_RUNTIME.md](LLM_RUNTIME.md), and [docs/TRANSLATION_BENCHMARKS.md](TRANSLATION_BENCHMARKS.md) for verified hashes, parity, 5-language evaluation, and CPU/CUDA benchmarks.

**Attributes to Verify Before Adoption**:
- Exact GGUF file availability, architecture tag supported by pinned `llama.cpp` version, and quantization variants (e.g., `Q4_K_M`, `Q5_K_M`, `Q8_0`).
- Real Turkish translation quality from Japanese, Korean, Chinese, and English manga dialogue (natural tone, honorific handling, glossary adherence, no hallucinated notes).
- Prompt template / chat format, context window length, and structured JSON/line-aligned batch output reliability.
- Exact model license (commercial/personal terms, attribution, redistribution limits).

---

## 2. Technical Reference Repositories (Study Only — No Direct Code Copying)

The following open-source repositories are recorded strictly as architectural and domain references for understanding problem spaces (bubble geometry, reading order, mask dilation, and pipeline ergonomics). **Direct code copying is prohibited.**

| Reference Project | Source URL | Domain Focus | License Status |
|-------------------|------------|--------------|----------------|
| `manga-image-translator` | https://github.com/zyddnys/manga-image-translator | End-to-end manga translation pipeline design | Unverified (Check before any review) |
| `comic-translate` | https://github.com/ogkalu2/comic-translate | Comic/manga multi-stage translation workflow | Unverified (Check before any review) |
| `BallonsTranslator` | https://github.com/dmMaze/BallonsTranslator | Interactive manga translation & editing UX | Unverified (Check before any review) |
| `koharu` | https://github.com/koharu-rs/koharu | Rust-based manga tooling architecture | Unverified (Check before any review) |

## 3. Model Verification Checklist (Gate Before Integration)

Before any candidate moves from `Candidate — Not Verified` to `Approved`:

1. Source URL, exact commit/revision hash, and file SHA-256 checksum recorded.
2. License file read directly from upstream and logged in `docs/LICENSES.md`.
3. Input/output tensor shapes, dtypes, and preprocessing/postprocessing specs verified programmatically (via `ruhmanga inference inspect --model <path>`).
4. Tokenizer / dictionary / config files verified to run in pure Rust without Python.
5. Cold-start load time, warm inference latency, peak RAM, and peak VRAM measured on both CUDA and CPU fallback and logged in `docs/PERFORMANCE.md`.

---

## 4. Future Model Manifest Schema (Design Specification — Task 002)

A dedicated model manager and downloader will be built in a future task. Every future model manifest entry (stored as structured JSON/TOML in the model registry) **must** record the following fields with verified values only (never fabricated placeholders):

| Field | Type | Description |
|-------|------|-------------|
| `model_id` | `string` | Unique stable slug (e.g., `smoke-add-self-f32`, future `comic-detector-v1`). |
| `model_version` | `string` | Upstream release tag, semantic version, or immutable commit SHA. |
| `source_url` | `string` | Official upstream download URL or repository origin. |
| `license` | `string` | Verified SPDX identifier or exact custom model license name + URL. |
| `file_format` | `enum` | Data-only model format (`onnx`, `gguf`). Pickle formats (`.pt`/`.pth`) are forbidden. |
| `sha256` | `string` | Lowercase hex SHA-256 digest verified before any runtime load. |
| `input_names` | `string[]` | Exact ordered input tensor names exposed by the model graph. |
| `input_shapes` | `shape[]` | Exact fixed dimensions and named/unnamed dynamic axes per input. |
| `input_data_types` | `dtype[]` | Element data types per input (`float32`, `uint8`, `int64`, etc.). |
| `output_metadata` | `object[]` | Per-output name, element data type, shape (including dynamic dims), and semantic meaning. |
| `preprocessing_requirements` | `object` | Color space (`RGB`/`BGR`), resize/letterbox policy (`ruhmanga_image::ResizeMode`, `Interpolation`), normalization (`ruhmanga_image::Normalization`), layout (`NCHW`/`NHWC`), `AlphaPolicy`, or tokenizer rules. |
| `postprocessing_requirements` | `object` | NMS thresholds, sigmoid/softmax activation, mask thresholding/dilation, CTC/BPE decoding, or coordinate un-letterboxing. |
| `compatible_execution_providers` | `string[]` | Verified providers (`CPUExecutionProvider`, `CUDAExecutionProvider`) and minimum native dependency notes (e.g., `cuDNN 9`). |
| `required_external_data_files` | `object[]` | Any companion files (`.onnx_data`, `vocab.txt`, `tokenizer.json`, dictionary files) with individual SHA-256 digests. |
| `estimated_disk_size_bytes` | `uint64 \| null` | Verified exact or measured byte size on disk (`null` until verified). |

### Verified Smoke-Test Fixture Record (Non-Production Test Asset)

| Field | Verified Value |
|-------|----------------|
| `model_id` | `smoke-add-self-f32` |
| `model_version` | `0.1.0` (ONNX IR 9, opset 17) |
| `source_url` | Generated locally via `cargo run -p ruhmanga-inference --example generate_smoke_fixture` |
| `license` | Project internal test fixture |
| `file_format` | `onnx` |
| `sha256` | `9b68865157194b057af426113be5b59635991ea84fd9181af8805b048d253df6` |
| `input_names` | `["X"]` |
| `input_shapes` | `[["dynamic(N)"]]` |
| `input_data_types` | `["float32"]` |
| `output_metadata` | `[{ name: "Y", data_type: "float32", shape: ["dynamic(N)"], semantics: "Y = X + X" }]` |
| `preprocessing_requirements` | None (raw 1D `float32` vector) |
| `postprocessing_requirements` | None (raw 1D `float32` vector) |
| `compatible_execution_providers` | `CPUExecutionProvider` (Verified), `CUDAExecutionProvider` (Verified on CUDA 13 RTX 3060) |
| `required_external_data_files` | `[]` |
| `estimated_disk_size_bytes` | `194` |
