# Publication Engine Architecture (`ruhmanga-publication`)

## 1. Purpose & Layer Separation

`ruhmanga-publication` implements the **Task 016** non-destructive publication pipeline targeting **https://ruhmanga.net**. It enforces strict three-layer separation:

```text
Original Source (immutable)
    -> Translated Master (immutable Task 010/013/015 output)
        -> Publication Output (watermarked, resized/sliced, web-optimized Folder / ZIP)
```

Key guarantees enforced in code (`#![forbid(unsafe_code)]`, zero panics in production paths):

- **Zero AI Model Initialization**: Publication never initializes ONNX Runtime, `ruhmanga-vision-worker`, or `llama-server` (`integrity.ai_pipeline_stages_executed == 0`).
- **Source & Master Protection**: Original Source and Translated Master SHA-256 digests are captured before preparation and re-verified before committing the generation. Export alias guards refuse writing over any source or master path.
- **No Double Watermarking**: Changing watermark, profile, format, or branding assets always recomputes from the clean Translated Master.
- **Single Revision Authority**: Preview (`render_publication_preview`) and preparation (`prepare_publication`) execute against the same versioned `PublicationPlan` (`plan_id`, `revision`, `plan_fingerprint`).

## 2. Module Layout

| Module | Responsibility |
|---|---|
| `config.rs` | Versioned profile, watermark, chapter-asset, resize, slice, merge, optimization, and naming configs |
| `types.rs` | `PublicationPlan`, `PublicationManifest` (v1), `PublicationRecord`, `PublicationEvent`, `QualityGate` |
| `profiles.rs` | 5 built-in profiles, 6 seasonal templates, deterministic precedence resolution |
| `assets.rs` | Managed Branding Asset Library, magic-byte validation, alpha detection, SHA-256 dedup, delete protection |
| `watermark.rs` | Straight/premultiplied-alpha PNG compositing and Task 009 `ruhmanga-typesetting` text watermarks |
| `placement.rs` | Protected-region collision avoidance, edge-density heuristic scoring, distribution policies, manual image-space coordinates |
| `chapter_assets.rs` | `ChapterStart`, `ChapterEnd` (`AppendAsSeparatePage` / `AppendToLastPage`), credits provenance |
| `resize.rs` | Aspect-ratio-preserving Lanczos3 resize with coordinate transform tracking |
| `slicing.rs` | `FixedHeight`, `SmartBoundary`, `EncoderAware` webtoon slicing + lossless reassembly verification |
| `optimization.rs` | Real `libwebp` (lossy & lossless WebP), optimized PNG (`image-png`), configurable JPEG + bounded adaptive search |
| `quality.rs` | Full-page, text-region, and high-edge PSNR/SSIM + lossless exact pixel equality |
| `naming.rs` | Deterministic Windows/Unicode-safe sequential, original-stem, prefix, and chapter-page filenames |
| `validation.rs` | Batch completeness checks, live master SHA-256, branding asset checks, extensible `QualityGate` trait |
| `export.rs` | Atomic generation staging, clean image-only ZIP & Folder export, post-write reopen verification |
| `store.rs` | SQLite Migration `0006_publication_pipeline.sql` persistence |
| `website.rs` | `WebsiteAdapter` trait, honest `LocalExportOnlyAdapter`, OS credential store boundary, idempotency |
| `service.rs` | `PublicationService` orchestration, checkpoint resume, cancellation, batch publication, offline self-test |

## 3. Pipeline Execution Order

1. **Validate Readiness** (`TechnicalReadinessGate` + batch completeness + live master SHA-256 + branding assets).
2. **Resize** (aspect-preserving Lanczos3, never upscales unless `allow_upscale = true`).
3. **Watermark** (evaluated on translated source pages BEFORE slicing to prevent slice duplication).
4. **Slice** (contiguous `[0, height)` coverage verified; respects real encoder max dimension e.g. WebP 16,383 px).
5. **Append / Order Chapter Assets** (`ChapterStart` -> translated/sliced pages -> optional credits -> `ChapterEnd`).
6. **Optimize & Decode-Verify** (every output decoded back to verify format, dimensions, lossless equality / PSNR / SSIM).
7. **Checkpoint & Atomic Commit** (per-page SQLite checkpoints + staging-to-generation atomic rename + master/source SHA-256 re-check).
8. **Export & Verify** (clean image-only Folder/ZIP + sibling `publication-manifest.json` + reopen CRC/SHA-256/decode verification).

## 4. Task 017 Quality Gate Integration

`PublicationService::prepare_publication` accepts `PublicationQualityGateAdapter` (`crates/quality/src/gates.rs`) implementing Task 016's `QualityGate` trait:
- Evaluates the latest revision-matched `QualityReport` against the active publication policy (`Strict` blocks on unresolved Critical + Major; `Balanced` blocks on unresolved Critical; `Relaxed` warns on non-Critical while still enforcing non-bypassable deterministic Critical blockers).
- Prevents stale or unverified chapters from being marked publication-ready, and guarantees deterministic Critical violations (e.g., `outside_mask_changed > 0`, missing translation, corrupted ZIP, missing page) cannot be bypassed via `FalsePositive` or `AcceptedWithWarning`. See [PUBLICATION_QUALITY_GATES.md](PUBLICATION_QUALITY_GATES.md).
