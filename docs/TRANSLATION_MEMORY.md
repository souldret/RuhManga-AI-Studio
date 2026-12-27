# Translation Memory (TM) — RuhManga AI Studio

## Strict Separation from Inference Cache

RuhManga maintains a strict architectural boundary between:
1. **Task 007 Translation Inference Cache (`crates/translation/src/cache.rs`)**: Ephemeral speed cache keyed by exact model ID, prompt hash, glossary hash, and raw request payload to avoid redundant LLM calls.
2. **Task 014 Persistent Translation Memory (`crates/memory/src/translation_memory.rs`)**: Curated, human-approved `source_text -> approved_translation` database isolated per `series_id`, designed for cross-chapter consistency and translator assistance.

Raw unreviewed AI output is **never** automatically written into Translation Memory. Entries enter TM only through explicit user approval (Desktop UI, Editor `Çeviri Hafızasına Kaydet`, CLI, or explicit import).

## Matching Strategy & Short-Text Guard

When retrieving TM references for a page's source lines (`match_translation_memory`), only `approved` / `locked` entries from the **same `series_id`** (and `chapter_order <= current_chapter_order` unless future context is explicitly allowed) are considered.

Match tiers (`TmMatchKind`):
1. `ExactContextMatch` (`similarity = 1.0`) — exact normalized source text + matching `context_signature`.
2. `ExactSourceMatch` (`similarity = 0.99`) — exact source text match.
3. `NormalizedSourceMatch` (`similarity = 0.97`) — match after NFC/whitespace/punctuation normalization.
4. `FuzzyMatch` (`similarity >= 0.84`) — conservative character-bigram Dice similarity across FTS5-narrowed candidates.

**Short-text false-positive guard**: Short utterances (fewer than 6 normalized characters, such as `"뭐?"`, `"なに?"`, `"Wait"`, `"Huh?"`) are **excluded from fuzzy matching** and only match via exact/context tiers, preventing unrelated short exclamations from polluting translation prompts.

## Indexing & Scale

- Exact/normalized lookups use the composite B-Tree index `idx_tm_series_norm (series_id, normalized_source_text, approval_status)`.
- Full-text search uses `translation_memory_fts` (SQLite FTS5 `unicode61`) with sanitized query tokens (`fts5_escape_query`) plus indexed fallback for short CJK/Hangul substrings strictly scoped by `series_id`.
- See `docs/MEMORY_BENCHMARKS.md` for measured 100,000-row query latency and `EXPLAIN QUERY PLAN` proofs.
