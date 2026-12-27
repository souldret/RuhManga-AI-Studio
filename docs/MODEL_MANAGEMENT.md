# Model Management — RuhManga AI Studio

This document specifies the local AI model management subsystem (`ruhmanga-models`) implemented in **Task 004**. It is designed generically to serve detection now and future segmentation, OCR, inpainting, and translation models without coupling model registries to inference session caches.

## 1. Architecture & Responsibility Separation

| Concern | Owner | Scope |
|---------|-------|-------|
| Trusted Manifest Registry | `ruhmanga_models::ModelRegistry` | Loads versioned JSON manifests (`manifests/models/*.json`) embedded in the workspace; validates IDs, schema versions, SHA-256 format, URLs, and safe filenames. |
| Local Storage & Containment | `ruhmanga_models::ModelStorage` | Resolves controlled storage roots, prevents path traversal/reserved names, tracks local lifecycle states, and writes verification receipts. |
| Streaming HTTPS Downloader | `ruhmanga_models::download_model` | Explicitly invoked downloads via `ureq 3.6` (`native-tls` / Windows Schannel) with timeouts, redirect caps, size caps, temporary files, and SHA-256 gate before atomic publish. |
| Streaming Integrity Verification | `ruhmanga_models::verify_model` | Streams file bytes through `sha2::Sha256` (64 KiB buffer, never loads entire weights into RAM), rejects Git LFS pointers and HTML error pages, and validates expected byte length. |
| Active Session Lifecycle | `ruhmanga-inference` / `ruhmanga-detection` | Holds live ONNX Runtime sessions cleanly separated from model storage manifests. |

## 2. Model Manifest Schema (`schema_version = 1`)

Manifests live in `manifests/models/<model_id>.json` and are compiled into the trusted built-in registry. Required top-level fields:

- `schema_version` (`1`)
- `model_id` (lowercase ASCII slug `[a-z0-9][a-z0-9._-]{0,127}`)
- `display_name`, `model_kind` (`detection`, `segmentation`, `ocr`, `inpainting`, `translation`, `upscaling`)
- `architecture`, `version`, `revision` (pinned immutable upstream commit SHA)
- `source_repository`, `source_url`, `license`
- `model_format` (`onnx`, `gguf`), `precision` (`fp32`, `fp16`, `int8`, `q4_k_m`, `q8_0`, `mixed`)
- `file_size_bytes`, `sha256` (lowercase 64-hex SHA-256)
- `files[]` — supports multi-file models (future encoder/decoder/tokenizer/vocab assets) with per-file `filename`, `role`, `source_url`, `file_size_bytes`, `sha256`
- `input_metadata[]`, `output_metadata[]`, `preprocessing`, `postprocessing`, `class_mapping[]`
- `supported_devices[]`, `onnx_opset`, `contract_verified`

## 3. Registered Detection Models (Task 004)

| Model ID | Architecture | Precision | Pinned Revision | Size | SHA-256 | Contract Verified | Status |
|----------|--------------|-----------|-----------------|------|---------|-------------------|--------|
| `comic-text-bubble-rtdetr-v2-fp32` | RT-DETR-v2 (`r50vd`) | FP32 | `4269a0e53d40419f4746e8b3e30ae7faef3a26c6` | `168,481,531` bytes (`160.7 MiB`) | `065744e91c0594ad8663aa8b870ce3fb27222942eded5a3cc388ce23421bd195` | `true` | **Recommended (Default)** |
| `comic-text-bubble-rtdetr-int8` | RT-DETR-v2 (INT8) | INT8 | `16e8a622f91fabc6b5b65c96d32d1183f8843546` | `43,838,857` bytes (`41.8 MiB`) | `b5022ad46416b6fe4f88b0cc082cfd2ff5b1cfc624088c2f19879485493f5913` | `true` | **Not Recommended** (slower than FP32 on Zen 3 AVX2 CPU) |
| `comic-text-bubble-v4-small-int8` | RT-DETR-v4 Small | INT8 | `16e8a622f91fabc6b5b65c96d32d1183f8843546` | `11,120,765` bytes (`10.6 MiB`) | `5fe9e4f576e49d4e7e8b0e029d6d3cdc252abd4694113e1cae120e62c931ea79` | `true` | **Experimental** (~2.9× faster on CPU; 10.6 MiB) |

### Registered Segmentation Models (Task 005)

| Model ID | Architecture | Precision | Pinned Revision | Size | SHA-256 | License | Status |
|----------|--------------|-----------|-----------------|------|---------|---------|--------|
| `comic-text-mask-fp32` | UNet (ResNet-18, `model.onnx` + `tm_meta.json`) | FP32 | `5ca918781da8ebfecacb4fa6f515138c898d7f94` | `57,312,337` B (`54.7 MiB`) + `444` B | `39bc654215441407f2df02177af0143c176af338770ae0da6cd9fad3197dc853` | `MIT` | **Recommended (Default)** |
| `comic-text-mask-distill-int8` | UNet (ResNet-18 QDQ INT8, glyph strokes) | INT8 | `4211fd234d4522a25a04fb02df016a8545538edd` | `14,484,583` B (`13.8 MiB`) | `aa93b017e91caabefed67a3a47aca9cfbc60ff48ca011ba3664f1ae9404cab45` | `DINOv3 License` (NOT MIT) | **Experimental** |

### Registered OCR Models (Task 006 — Multi-File Verified Bundles)

| Model ID | Architecture | Languages | Pinned Revision | Bundle Size | Primary SHA-256 | License | Status |
|----------|--------------|-----------|-----------------|-------------|-----------------|---------|--------|
| `manga-ocr-base-onnx` | ViT + BERT Encoder-Decoder (5 files) | `japanese` | `24b12778d85800835e2ca409236de281b8ab7b9f` | `439.5 MiB` | `3d2a49460e8c68bf3d9f20be17bf471c6161306332f7d415f7c27c1182041f86` | `Apache-2.0` | **Recommended (Default JP)** |
| `manga-ocr-2025-onnx` | Compact ViT + BERT Encoder-Decoder (5 files) | `japanese` | `e8b27bbd3f424fe3877e0bda704d6a920e4f0a33` | `133.9 MiB` | `f87668ae0f62d6f032dac6b213e8c0fea84cd15895ac8cab624cc9a2f49d4a27` | Unspecified on HF card | **Experimental Opt-In** |
| `paddle-ocr-v5-korean` | PP-OCRv5 Mobile CTC `H=48` (3 files) | `korean` | `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65` | `12.8 MiB` | `d3020d87849c36d313507639a7d2e4d3aa84b18ab65031e42014c0052bf0915a` | `Apache-2.0` | **Recommended (Default KO)** |
| `paddle-ocr-v5-chinese` | PP-OCRv5 Mobile CTC `H=48` (3 files) | `chinese_simplified`, `chinese_traditional` | `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65` | `80.6 MiB` | `b49539a3b6447329c764e7809a1e3e6f715d0380a01c58705e1a05f3b6679d2a` | `Apache-2.0` | **Recommended (Default ZH-S/ZH-T)** |
| `paddle-ocr-v5-english` | PP-OCRv5 Mobile CTC `H=48` (3 files) | `english` | `7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65` | `7.5 MiB` | `9ef866c33c233a5e8f8145785168df017c8122f984ef81f29a89d6b34b08b28d` | `Apache-2.0` | **Recommended (Default EN)** |

All companion files (`decoder_model.onnx`, `vocab.txt`, `dict.txt`, `generation_config.json`, `preprocessor_config.json`, `config.json`) are resolved and SHA-256 verified individually via `ModelStorage::resolve_verified_file_path` under the same pinned model revision. Large `.onnx` weight files are strictly excluded from Git (`.gitignore`).

### Registered GGUF Translation Models (Task 007)

| Model ID | Architecture | Quantization | Pinned Revision | Size | SHA-256 | License | Status |
|----------|--------------|--------------|-----------------|------|---------|---------|--------|
| `hy-mt3-7b-q4-k-m` | Hy-MT3 7B (ctx `8192`) | `Q4_K_M` | `4447cb3fa166b0a9b7219fe942a7fa979ac46423` | `5,145,531,232` B (`4.79 GiB`) | `e08a5098918c6615e1a84fbe714637237bfdc832e17761bdde4bb65878eb17c9` | `Apache-2.0` | **Recommended (Primary Balanced)** |
| `hy-mt3-1.8b-q4-k-m` | Hy-MT3 1.8B (ctx `8192`) | `Q4_K_M` | `02969629feae5b30a9c084179517a5de188f8862` | `1,348,432,160` B (`1.26 GiB`) | `bae6e591103654ff43ef0de7d1492f6e6df1f955505f6bb2cc52e86fc399a942` | `Apache-2.0` | **Recommended (Fast Baseline)** |
| `qwen3.5-9b-q4-k-m` | Qwen 3.5 9B (`unsloth/Qwen3.5-9B-GGUF`) | `Q4_K_M` | `3885219b6810b007914f3a7950a8d1b469d598a5` | `5,680,522,464` B (`5.29 GiB`) | `03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8` | `Apache-2.0` | **Optional Context / Editor (Opt-In)** |

`ruhmanga-models` also provides pure-Rust streaming GGUF header inspection (`inspect_gguf_header`) validating `GGUF` magic, version `2`/`3`, tensor count, `general.architecture`, `*.context_length`, and embedded chat template presence without loading multi-GB weights into RAM.

## 4. Storage Resolution & Path Safety

`ModelStorage::resolve(override_dir)` resolves the model root in strict priority order:
1. Explicit CLI `--models-dir <DIR>` / configuration override.
2. `RUHMANGA_MODELS_DIR` environment variable.
3. Portable workspace `<workspace_root>/models/` when running inside a Cargo workspace (walking ancestors for `[workspace]` in `Cargo.toml` so member crates never collide with `crates/models`).
4. OS local data directory via `directories::ProjectDirs` (`%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\data\models` on Windows).

### Security Containment Rules
- Rejects `..`, `/`, `\`, NUL bytes, rooted paths, Windows drive prefixes, and Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) in both `model_id` and `filename`.
- Canonicalizes storage root and target directories before file operations to block symlink/junction escapes outside the controlled storage root.
- Deletion (`remove_model_files`, if invoked) only removes registered manifest files and receipts inside the model's directory.

## 5. Model Lifecycle States & Receipt Cache

`ModelStatus` distinguishes:
- `NotInstalled` — required file(s) missing locally.
- `Downloading` — temporary `.part` artifact present from an active or interrupted download.
- `Installed` / `VerificationRequired` — files exist on disk with matching byte size, but no valid verification receipt matches current `(sha256, size_bytes, modified_unix_secs)`.
- `Verified` — files exist, match manifest byte sizes, and match a valid `.verified.json` receipt tied to exact manifest revision, SHA-256, size, and mtime.
- `Corrupted` — file size mismatch, Git LFS pointer/HTML error page detected, or SHA-256 mismatch.
- `Incompatible` / `Unavailable` — unsupported format/contract or unreadable storage.

### Verification Receipt Security Boundary
- Running `ruhmanga detect` resolves verified models via `resolve_verified_primary_file` without re-hashing 168 MB on every invocation when `.verified.json` matches exact `(model_id, revision, sha256, size_bytes, modified_unix_secs)`.
- If a file's size or modification timestamp changes, the receipt is invalidated and a full streaming SHA-256 verification runs automatically before model load.
- Running `ruhmanga models verify --id <model-id>` **always** performs a fresh full streaming SHA-256 hash regardless of any cached receipt.
- Note: SHA-256 proves exact byte match with the pinned upstream commit; it does not prove semantic safety against adversarial weights or native runtime bugs.

## 6. Download Security & Offline Guarantees

- **Explicit Invocation Only**: `ruhmanga doctor`, `ruhmanga detect`, and `ruhmanga detection self-test` **never** initiate network connections or auto-download missing models. Missing models fail with an explicit error instructing the operator to run `ruhmanga models download --id <model-id>`.
- **HTTPS + OS TLS Verification**: `download_model` enforces `https://` URLs (with `allow_insecure_http_for_tests` available only for offline loopback integration tests) and uses `ureq` with `native-tls` (Windows Schannel certificate store verification).
- **Bounded Resources**: Connection timeout (`30s`), read/idle timeout (`120s`), max redirects (`10`), hard byte cap (`expected_size + 1 MiB`), and streaming writes into `<filename>.<pid>.part` (never buffering whole weights in RAM).
- **Atomic Publish & Preservation**: SHA-256 and exact byte count are verified on the `.part` file *before* atomic swap to the final destination. Failed/corrupted downloads remove `.part` and never overwrite an existing verified model file.
- **Content Sanity Checks**: Rejects Git LFS text pointers (`version https://git-lfs.github.com/spec/v1`) and HTML error pages (`<!DOCTYPE html>`, `<html`).

## 7. CLI Commands

```powershell
# List registered models and local installation/verification status
ruhmanga models list
ruhmanga models list --json

# Inspect manifest metadata, pinned revision, SHA-256, and ONNX contract
ruhmanga models info --id comic-text-bubble-rtdetr-v2-fp32
ruhmanga models info --id comic-text-bubble-rtdetr-v2-fp32 --json

# Explicitly download and SHA-256 verify a model from upstream
ruhmanga models download --id comic-text-bubble-rtdetr-v2-fp32

# Re-run full streaming SHA-256 verification on local files
ruhmanga models verify --id comic-text-bubble-rtdetr-v2-fp32

# Print verified local model path (fails if missing or corrupted)
ruhmanga models path --id comic-text-bubble-rtdetr-v2-fp32
```
