# Spoiler-Aware Context Retrieval & Token Budgeting — RuhManga AI Studio

## Overview (`crates/memory/src/retrieval.rs`)

When translating a page belonging to a series, `MemoryService::retrieve_context_and_snapshot()` assembles a deterministic, bounded `TranslationMemoryContextBundle` tailored to the exact source lines on the current page.

## Hard Guarantees

1. **Strict Series Isolation**: Every query filters by `series_id = ?1` (plus `scope = 'global'` for global glossary fallback only).
2. **Approved-Only Injection**: Only records with `approval_status IN ('approved', 'locked')` are retrieved. Pending AI suggestions, rejected items, and unresolved conflicts never enter prompts.
3. **Spoiler Protection by Default**: When `chapter_order` is provided and `series_settings.allow_future_chapter_context == false` (the default):
   - Chapter summaries with `chapter_order >= current_chapter_order` (or `>` for current-chapter references) are excluded.
   - Story facts with `first_confirmed_chapter_order > current_chapter_order` or `effective_to_chapter_order < current_chapter_order` are excluded.
   - Characters whose `first_chapter_order > current_chapter_order` and relationships whose `first_chapter_order > current_chapter_order` are excluded.
   - Translation memory entries with `chapter_order > current_chapter_order` are excluded.
   - Excluded future records are counted in `TranslationMemoryContextBundle.excluded_future_chapters`.
4. **Priority-Ordered Token Budgeting**:
   Entries are packed into `series_settings.context_token_budget` (default `1536` tokens) in strict priority order:
   1. Locked glossary terms matched in the page's source text (mandatory — returns `MemoryError::TokenBudgetExceeded` only if locked terms alone exceed the budget).
   2. Matched approved characters (names, speaking style, preferred Turkish forms of address, chapter-valid relationships).
   3. Matched unlocked approved glossary terms (precedence: `Chapter > Series > Global`).
   4. Matched Translation Memory references (`ExactContext > ExactSource > Normalized > conservative Fuzzy`).
   5. Recent approved chapter summaries (most recent preceding chapters first).
   6. Approved active story facts.
   7. Series notes.

## Explainability

Every included record is logged as a `RetrievedEntryInfo` inside the resulting immutable `ContextSnapshotRecord` with:
- `entity_kind`, `entity_id`, `revision`, `label`, `value`, `locked`, `reason` (e.g., `locked_term_matched_in_source`, `character_alias_matched`, `tm_exact_source_match`, `recent_chapter_summary`), and `estimated_tokens`.

Users can inspect this exact breakdown in the Desktop **Bağlam Denetleyici (Context Inspector)** or via `ruhmanga memory inspect-context`.
