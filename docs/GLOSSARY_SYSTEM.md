# Intelligent Glossary System — RuhManga AI Studio

## Multi-Scope Hierarchy & Precedence (`crates/memory/src/glossary.rs`)

RuhManga's persistent glossary supports four explicit scopes:
1. `GlossaryScope::Global` (`series_id IS NULL`) — cross-series shared terminology.
2. `GlossaryScope::Series` — isolated to one series.
3. `GlossaryScope::Chapter` — scoped to a specific `chapter_id`.
4. `GlossaryScope::ContextSpecific` — scoped with explicit chapter order bounds (`effective_from_chapter_order`..`effective_to_chapter_order`).

When multiple entries match the same normalized source key during retrieval, resolution follows strict deterministic precedence:

`Locked` > `Chapter / ContextSpecific` > `Series` > `Global` > higher `priority` > higher `revision`.

## Categories

Supported structured categories (`GlossaryCategory`):
`character`, `title`, `organization`, `sect`, `location`, `skill`, `item`, `weapon`, `rank`, `cultivation_realm`, `system_term`, `monster`, `race`, `honorific`, `custom`.

## Locked Terms & Revision History

- Every glossary entry tracks `locked`, `approval_status`, `provenance`, and `revision`.
- Updating a locked entry without explicit `allow_locked_override = true` fails with `MemoryError::LockedEntryProtected`.
- Every value change appends an immutable row to `glossary_revisions` (`previous_turkish_term`, `new_turkish_term`, `reason`, timestamp) and triggers targeted invalidation of dependent `context_snapshots`.

## Turkish Agglutinative Suffix & Dotted/Dotless-I Validation

Turkish inflects proper nouns and terminology heavily (e.g., `Göksel İblis Tarikatı` -> `Göksel İblis Tarikatı'nın`, `Göksel İblis Tarikatına`, `İblis` vs `Iblis`).
`crates/memory/src/normalize.rs::turkish_term_matches` performs Unicode NFC + Turkish-aware case folding (`İ -> i`, `I -> ı`) and prefix/apostrophe-aware stem checks so valid Turkish suffixes are recognized without false-positive consistency alarms while still flagging wrong terminology or `i`/`ı` corruptions.

## Safe JSON & UTF-8 CSV Import / Export

- **JSON** format maintains compatibility with Task 007's `ruhmanga-translation` `Glossary` schema.
- **CSV** format uses UTF-8 with formula-injection neutralization (`=`, `+`, `-`, `@` prefixed on export; RFC-4180 quoting) and strict row/size bounds.
- **Dry-run preview (`preview_glossary_import`)**: reports `total_rows`, `new_entries`, `duplicate_entries`, `conflicting_entries`, `locked_conflicts`, and `invalid_rows` before touching the database.
- **Transactional import (`import_glossary`)**: supports four explicit policies (`skip_existing`, `merge_non_conflicting`, `review_conflicts`, `explicit_replace`). Locked entries are **never** silently overwritten by import; disagreements are routed into `memory_conflicts`.
