# Incremental Processing & Invalidation — RuhManga AI Studio

`ruhmanga-pipeline` computes exact minimal invalidation sets (`InvalidationPlan`) using `DependencyGraph` so editing a font, correcting a Turkish translation, or fixing an OCR line never wastes compute re-running unaffected upstream AI models.

## 1. Change-to-Invalidation Matrix

| Change Type | Preserved Stages | Invalidated & Re-Executed Stages | Manual Provenance Protected |
|-------------|------------------|----------------------------------|-----------------------------|
| **Font / Style Change** (`jobs edit-font` or typesetting config diff) | `ValidateInput`, `Detect`, `Segment`, `Recognize`, `Translate`, `Clean` | `Typeset`, `ValidateOutput`, `Finalize` | Yes (zero AI models loaded) |
| **Manual Translation Edit** (`jobs edit-translation --region-id <id> --text ...`) | `ValidateInput`, `Detect`, `Segment`, `Recognize`, `Translate` *(updated in-place as next generation with `manual_provenance = true`)* | `Clean` *(re-verifies cleaning authorization)*, `Typeset`, `ValidateOutput`, `Finalize` | Yes — AI translator will **not** overwrite the manual edit on `resume` |
| **Manual OCR Edit** (`apply_manual_ocr_edit`) | `ValidateInput`, `Detect`, `Segment`, `Recognize` *(updated in-place as next generation with `manual_provenance = true`)* | `Translate` *(incl. context-affected neighboring regions)*, `Clean`, `Typeset`, `ValidateOutput`, `Finalize` | Yes — OCR is preserved; `context_affected_region_ids` records neighbors within sliding context window |
| **Glossary / Profile / Translation Model Change** | `ValidateInput`, `Detect`, `Segment`, `Recognize` | `Translate`, `Clean`, `Typeset`, `ValidateOutput`, `Finalize` | Explicit `jobs invalidate --stage translate` also matches this path |
| **Segmentation Parameter Change** (`ocr_uses_segmentation_masks == true`) | `ValidateInput`, `Detect` | `Segment`, `Recognize`, `Translate`, `Clean`, `Typeset`, `ValidateOutput`, `Finalize` | — |
| **Segmentation Parameter Change** (`ocr_uses_segmentation_masks == false`) | `ValidateInput`, `Detect`, `Recognize`, `Translate` | `Segment`, `Clean`, `Typeset`, `ValidateOutput`, `Finalize` | — |
| **Detection Parameter Change** | `ValidateInput` | All downstream stages (`Detect` through `Finalize`) | — |

## 2. Config Diff Safety (`scrubbed_for_persistence`)

When comparing an existing job's persisted `config.json` against a new `PipelineConfig`, `update_job_config_and_invalidate` compares **secret-scrubbed** configurations so stripped fields like `translation.external_api.api_key_env_var` never cause false-positive invalidation of `Translate` during a pure font edit.

## 3. Manual Edit Provenance Semantics

When `apply_manual_translation_edit(job_id, region_id, new_turkish_text)` runs:
1. Loads the latest committed `TranslationResult` generation.
2. Updates the matching `source_detection_id` unit (`edited_translation = Some(text)`, `translated_text = Some(text)`, `status = TranslationUnitStatus::Success`, `requires_review = false`, `ready_for_downstream_typesetting = true`).
3. Writes a brand-new committed generation (`gen-000N+1`) for `Translate` with `manual_provenance = true` without modifying `gen-000N`.
4. Invalidates `Clean`, `Typeset`, `ValidateOutput`, and `Finalize`.
5. On `ruhmanga jobs resume`, `Translate` stays at its original AI `invocation_count`, preserving the human translation verbatim.

## 4. Real Measured Incremental Speedups (`800×1200` English Balanced Job)

| Operation | CLI Wall Time | Stage Invocations After Resume | Speedup vs Cold Balanced (`88.78 s`) |
|-----------|---------------|--------------------------------|--------------------------------------|
| Cold Balanced Run (`Hy-MT3-7B` + LaMa) | `88,781.98 ms` | `Det=1, Seg=1, OCR=1, Tr=1, Cln=1, Ts=1` | `1.0×` |
| Incremental Font Edit (`Patrick Hand`) | **`797.70 ms`** | `Det=1, Seg=1, OCR=1, Tr=1, Cln=1, Ts=2` | **`111.3×`** |
| Incremental Manual Translation Edit (`region-0003`) | `22,229.76 ms` *(re-ran LaMa Clean on CPU)* | `Det=1, Seg=1, OCR=1, Tr=1 [manual], Cln=2, Ts=3` | **`4.0×`** *(zero Detect/Seg/OCR/LLM)* |
| Explicit Invalidate `Translate` + Resume | `21,847.72 ms` | `Det=1, Seg=1, OCR=1, Tr=1 [cached/reused], Cln=3, Ts=4` | **`4.1×`** *(zero Detect/Seg/OCR)* |

Note: On solid-bubble pages (like the `1080×6000` Korean webtoon where `Clean` takes `949.96 ms` with `0 ms` LaMa load), a manual translation edit completes in `~1.8 s` total (`Clean + Typeset + Validate + Finalize`).


## Task 013 — Interactive Region-Level Incremental Editing

The interactive editor (`ruhmanga-editor`) enforces strict region-local incremental updates tracked via `EditorStageMetrics`:
- Editing Turkish translation text, font family, size, color, stroke, shadow, or rotation re-renders **only** the affected `EditableTextLayer` via `ruhmanga-typesetting` (`ocr_invocations = 0`, `cleaner_invocations = 0`, measured `400.3 ms` including font lookup + atomic asset store).
- Editing a region's mask marks only that region's cleaning patches stale (`cleaning_stale = true`) without clearing upstream OCR/translation or mutating other regions.
- Regional OCR, Turkish retranslation, and LaMa cleaning execute strictly on the selected single region and stage reviewable candidates without overwriting other regions on the page.


## Task 014 — Entity-Level Memory Dependency Invalidation

In addition to Task 010's DAG stage-level invalidation and Task 013's region-level editor invalidation, Task 014 tracks exact entity dependencies in `context_snapshot_dependencies(snapshot_id, entity_kind, entity_id, entity_revision)`. Updating a glossary term, character, summary, or TM entry marks **only** snapshots referencing that entity as `stale = true`, leaving unrelated chapters, unrelated series, and manual editor overrides completely untouched. See [MEMORY_INVALIDATION.md](MEMORY_INVALIDATION.md).
