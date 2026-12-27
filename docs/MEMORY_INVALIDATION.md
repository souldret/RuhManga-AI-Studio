# Granular Memory Cache Invalidation — RuhManga AI Studio

## Problem Statement

Naive series memory systems invalidate every cached translation across an entire series whenever any single glossary term, character note, or chapter summary changes. On a 100-chapter manhwa, editing one minor character's nickname in Chapter 80 should **never** invalidate Chapters 1–79 or unrelated pages.

## Dependency Graph Architecture (`context_snapshot_dependencies`)

Whenever `MemoryService::retrieve_context_and_snapshot()` constructs a `ContextSnapshotRecord`, it inserts one normalized dependency row per actually injected entity into `context_snapshot_dependencies`:

```sql
(snapshot_id, entity_kind, entity_id, entity_revision)
```

Indexed by `idx_snapshot_deps_entity (entity_kind, entity_id)`.

## Targeted Stale Marking (`mark_dependent_snapshots_stale`)

When a user edits or updates a memory entity (e.g., `update_glossary_entry`, `update_character`, `save_chapter_summary`, `update_translation_memory`, `resolve_memory_conflict`):
1. The entity's monotonic `revision` increments, and `series.memory_revision` increments.
2. `mark_dependent_snapshots_stale(entity_kind, entity_id, reason)` executes a single indexed `UPDATE` marking **only** `context_snapshots` that actually referenced `(entity_kind, entity_id)` as `stale = 1` with an explicit human-readable `stale_reason`.
3. Snapshots in other chapters that did **not** inject that entity remain `stale = 0`.
4. Snapshots in other series are completely untouched.

## Preservation of Manual Edits & Downstream Pipeline Behavior

- Marking a context snapshot `stale` **never** deletes or overwrites manual user translations, locked regions, OCR corrections, cleaning masks, or typesetting layers in Task 013 editor documents.
- Instead, the desktop **Bağlam Denetleyici** and consistency validator surface the stale indicator (`Güncel Değil`) and allow the operator to inspect or selectively re-translate only affected regions.
- When `ruhmanga-pipeline` executes a fresh `translate` stage with a `series_id`, the stage input fingerprint incorporates the retrieved `context_payload_hash`, so unaffected pages remain cache hits while pages whose active context changed cleanly re-run only `translate` (and downstream `clean`/`typeset` if needed), never re-running detection, segmentation, or OCR.
