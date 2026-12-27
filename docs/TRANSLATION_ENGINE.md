# Local AI Translation Engine (`ruhmanga-translation`) — RuhManga AI Studio

This document describes the architecture, verified GGUF models, backend interfaces, translation profiles, glossary system, context handling, structured validation, caching, and CLI interface of **RuhManga AI Studio's** local translation engine implemented in **Task 007**.

> **Scope Boundary**: `ruhmanga-translation` translates Japanese, Korean, Simplified Chinese, Traditional Chinese, and English source text (from Task 006 `OcrResult` JSON or standalone text) directly into natural Turkish while preserving region identities, source texts, numbers, placeholders, and approved terminology. Inpainting/cleaning (LaMa), typesetting, SQLite project persistence, and the desktop GUI remain later tasks.

## 1. Crate Architecture & Dependency Isolation

`ruhmanga-translation` lives at `crates/translation/` and depends **only** on `ruhmanga-core`, `ruhmanga-models`, and lightweight pure-Rust/workspace crates (`serde`, `serde_json`, `sha2`, `sysinfo`, `thiserror`, `tracing`, `unicode-normalization`, `ureq`, `directories`).

- **Zero ONNX / Image Coupling**: `ruhmanga-translation` consumes Task 006 `OcrResult` JSON via lightweight `OcrInputDocument` view types and **never** pulls in `ort`, `ruhmanga-inference`, `ruhmanga-image`, `ruhmanga-detection`, `ruhmanga-segmentation`, or `ruhmanga-ocr`. Translating an OCR JSON never reloads vision or OCR models.

| Module | Responsibility |
|--------|----------------|
| `config.rs` | `TranslationDevice` (`Auto`, `Cpu`, `Cuda`), `TranslationLanguage`, `TranslationProfile`, `TranslationPreset` (`Fast`, `Balanced`, `Accurate`), `GenerationSettings`, `LocalRuntimeConfig`, `ExternalApiConfig`, `TranslationConfig`. |
| `types.rs` | `TRANSLATION_SCHEMA_VERSION = 1`, `LocalRuntimeState`, `TranslationModelCapabilities`, `OcrInputDocument`, `SeriesContextFile`, `TranslationUnit`, `TranslationQualityReport`, `TranslationReviewReason`, `TranslationStatistics`, `TranslationTimingMs`, `TranslationResult`. |
| `local.rs` | `LocalLlamaCppBackend`, `llama-server` discovery, GGUF header inspection, loopback-only (`127.0.0.1`) process lifecycle, ephemeral auth token, proxy-disabled HTTP client, CPU/CUDA/Auto GPU offload & VRAM budgeting, crash detection, and guaranteed `Drop` cleanup. |
| `backend.rs` | Common `TranslationBackend` trait + opt-in, disabled-by-default `OpenAiCompatibleBackend` (HTTPS enforced, env API key, secret redaction, rate limiter, zero auto-fallback). |
| `prompt.rs` | Versioned embedded templates under `prompts/translation/`, SHA-256 `prompt_version`, Hy-MT3 (no system prompt) vs. Qwen/general LLM prompts, untrusted tag escaping, dynamic output token budgets, and progressive context trimming. |
| `glossary.rs` | Local JSON glossary (`schema_version = 1`), CJK/Hangul substring & Latin word-boundary longest-match lookup, duplicate/conflict detection, and Turkish agglutinative suffix + consonant-lenition aware locked-term validator. |
| `validation.rs` | Strict structured JSON batch parser (`deny_unknown_fields`), unique exact ID-set verification, single Markdown fence stripping, and deterministic single-region fallback. |
| `quality.rs` | Measurable quality checks (empty, untranslated, remaining CJK/Hangul, numbers/stats, placeholders, locked glossary, repetition, meta-explanation leakage, hallucination bloat, truncation) and retry candidate comparison. |
| `cache.rs` | Context-sensitive SHA-256 keyed local JSON cache (`TranslationCache`) with size cap, atomic flush, corruption recovery, and failure/review exclusion. |
| `normalization.rs` | Safe Turkish Unicode `NFC` normalization, `<think>...</think>` stripping, Turkish `İ/i`/`I/ı` case folding, number and placeholder extraction. |
| `engine.rs` | `TranslationEngine` orchestrating single-process session reuse, sliding-window context, glossary matching, single-region & optional structured-batch execution, bounded retries, optional source-aware 2nd-pass AI editor, and cache persistence. |

## 2. Verified GGUF Translation Models

| Model ID | Source Repository | Quantization | Size | License | Role |
|----------|-------------------|--------------|------|---------|------|
| `hy-mt3-7b-q4-k-m` | `tencent/Hy-MT3-7B-GGUF` (rev `4447cb3fa166b0a9b7219fe942a7fa979ac46423`) | `Q4_K_M` | `5,145,531,232` B (`4.79 GiB`) | `Apache-2.0` | **Primary Balanced Default** |
| `hy-mt3-1.8b-q4-k-m` | `tencent/Hy-MT3-1.8B-GGUF` (rev `02969629feae5b30a9c084179517a5de188f8862`) | `Q4_K_M` | `1,348,432,160` B (`1.26 GiB`) | `Apache-2.0` | **Primary Fast Default** |
| `qwen3.5-9b-q4-k-m` | `unsloth/Qwen3.5-9B-GGUF` (rev `3885219b6810b007914f3a7950a8d1b469d598a5`, from `Qwen/Qwen3.5-9B`) | `Q4_K_M` | `5,680,522,464` B (`5.29 GiB`) | `Apache-2.0` | **Optional General Context/Editor Model** |

All GGUF files are downloaded on demand via `ruhmanga models download --id <id>`, verified by streaming SHA-256 + GGUF v2/v3 header parsing, and never committed to Git.

## 3. Translation Profiles & Quality Presets

- **Profiles**: `general`, `murim`, `fantasy`, `system`, `modern`, `romance`, `custom`. Every profile guides Turkish register and genre terminology without altering source meaning or overriding series glossary entries.
- **Presets**:
  - `fast`: `hy-mt3-1.8b-q4-k-m`, compact context (`prev <= 1`, `next = 0`), `max_retries <= 1`, single-pass.
  - `balanced`: `hy-mt3-7b-q4-k-m` (overridable via `--model-id`), page sliding-window context (`prev = 3`, `next = 1`), glossary, quality checks, up to 2 retries.
  - `accurate`: `hy-mt3-7b-q4-k-m` + broader context, strict terminology checks, optional `--editor` / `--editor-model-id` source-aware 2nd-pass editing.

## 4. CLI Usage

```powershell
# Inspect local llama.cpp runtime & GPU VRAM readiness
ruhmanga translation runtime info

# Download verified GGUF models
ruhmanga models download --id hy-mt3-1.8b-q4-k-m
ruhmanga models download --id hy-mt3-7b-q4-k-m

# Real local translation self-tests (CPU, CUDA, Auto)
ruhmanga translation runtime self-test --device cpu
ruhmanga translation self-test --device auto

# Single manual text translation
ruhmanga translate text --source-language korean --target-language turkish --text "반드시 강해질 거야!"

# Translate a Task 006 OCR JSON file with glossary, profile, and context
ruhmanga translate --ocr ocr.json --output translation.json --profile murim --glossary glossary.json --context context.json --device auto

# Inspect saved TranslationResult JSON
ruhmanga translation inspect --result translation.json
```


## Task 014 — Persistent Series Memory Integration

`ruhmanga-translation` remains cleanly decoupled from SQLite (`ruhmanga-storage`). Instead, `ruhmanga-memory::MemoryService::retrieve_context_and_snapshot()` materializes a spoiler-safe, token-budgeted `ruhmanga_translation::Glossary` and `SeriesContextFile` directly from approved/locked SQLite records and feeds them into `TranslationEngine::translate_ocr_document`. Verified on real local `hy-mt3-7b-q4-k-m` across 5 languages (KO/EN/JA/ZH-S/ZH-T -> TR), improving locked terminology compliance from `60%` (Mode A, no memory) to `100%` (Modes B/C/D) with `0` cross-series contamination.
