# Immutable Context Snapshots — RuhManga AI Studio

## Reproducibility & Auditability

Every memory-assisted translation run (whether triggered through `ruhmanga-pipeline`, `ruhmanga memory inspect-context`, or Desktop **Bağlam Denetleyici**) records an immutable `ContextSnapshotRecord` in SQLite (`context_snapshots` + `context_snapshot_dependencies`) and persists a companion `memory_snapshot.json` artifact alongside the job's translate stage outputs.

## Snapshot Contents

- `snapshot_id` (`snap-<uuid>`) — unique immutable identifier.
- Scope identifiers: `series_id`, `chapter_id`, `chapter_order`, `page_id`.
- Component revisions at retrieval time:
  - `glossary_revision`
  - `character_memory_revision`
  - `story_memory_revision`
  - `translation_memory_revision`
- `retrieved_entries` — exact ordered list of every injected glossary term, character, relationship, TM pair, summary, story fact, and note, including each entry's `entity_kind`, `entity_id`, `revision`, `locked` flag, `reason`, and `estimated_tokens`.
- `context_payload_hash` — deterministic SHA-256 digest of the canonicalized retrieved payload.
- `dependency_fingerprint` — deterministic SHA-256 digest of the `(entity_kind, entity_id, revision)` dependency list.
- `prompt_version`, `token_budget`, `estimated_tokens_used`.
- `stale` (`bool`) and `stale_reason` (`Option<String>`).

## Why Snapshots Matter

1. **Historical faithfulness**: Re-opening a translated chapter weeks later shows *exactly* which glossary terms, character aliases, and story summaries were active when that chapter was translated.
2. **Safe cache & staleness detection**: When a glossary term or character name is later updated, only snapshots depending on that specific entity are flagged `stale = true`, letting the user see which chapters/pages may need review without forcing blind full-series re-translation.
3. **Standalone zero-overhead**: Standalone jobs without a `series_id` create no snapshots and maintain identical behavior to Tasks 010–013.
4. **Frozen Multi-Chapter Batch Snapshots (Task 015)**: When running a series-bound multi-chapter batch in `ruhmanga-batch`, `ensure_frozen_memory_snapshot` creates a consistent point-in-time SQLite snapshot (`frozen_memory.sqlite3`) at batch start so mid-batch glossary edits never mutate in-flight page translations, and records per-page `context_snapshot_id` links in `batch_context_snapshots`. See [CHAPTER_CONTEXT.md](CHAPTER_CONTEXT.md).
