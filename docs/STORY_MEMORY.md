# Story Memory, Chapter Summaries & Facts — RuhManga AI Studio

## Purpose

Long-running manga and manhwa span dozens or hundreds of chapters. `crates/memory/src/story.rs` stores concise, structured, chronologically bounded story context so later chapters preserve plot continuity without overflowing local LLM context windows or leaking future spoilers.

## Chapter Summaries (`chapter_summaries`)

Each chapter may have a structured summary record:
- `summary_text` — concise Turkish narrative summary.
- `key_events` — bulleted canonical plot milestones.
- `mentioned_characters`, `new_terminology`, `confirmed_relationships`, `unresolved_questions`.
- `approval_status` — defaults to `pending_review` for AI-drafted summaries and `approved` only when explicitly confirmed by the user.
- `model_provenance` & monotonic `revision`.

Only summaries with `approval_status IN ('approved', 'locked')` and `chapter_order < current_chapter_order` (or `<=` when requested for the active chapter) are eligible for retrieval.

## Confirmed Story Facts (`story_facts`)

Atomic world-building or character-state facts that stay true across a chapter span:
- `statement` — concise factual statement.
- `related_characters`, `related_organizations`.
- `first_confirmed_chapter_order` (inclusive lower bound) and optional `effective_to_chapter_order` (inclusive upper bound for temporary states, e.g., before a character recovers their power or changes affiliation).
- Strictly gated by `approval_status.is_trusted_for_retrieval()`.

## Candidate Extraction & Rejection Deduplication

Heuristic or AI-assisted extractors propose new characters, glossary terms, summaries, or facts via `propose_memory_candidate()` into `memory_candidates` (`status = 'pending_review'`):
- **Never auto-approved**: Candidates remain completely invisible to the translation prompt until a human clicks `Onayla` / `Onayla ve Kilitle`.
- **Rejection memory**: If a candidate with the same `(series_id, candidate_kind, normalized source_term)` was previously rejected, subsequent extraction runs skip re-proposing the rejected term so the user is not repeatedly nagged.
- **Conflict creation**: If a proposed glossary or character entry disagrees with an existing approved/locked entry, `propose_memory_candidate` automatically opens a `MemoryConflict` record instead of overwriting trusted memory.
