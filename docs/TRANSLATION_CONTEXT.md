# Context Management, Glossary Matching & Caching — RuhManga AI Studio

This document describes how `ruhmanga-translation` constructs bounded translation context, matches multilingual terminology, trims prompts safely within native token limits, and keys the local translation cache.

## 1. Bounded Context Construction

For each eligible OCR region, `TranslationEngine` assembles a `TranslationContextSlice`:
- **Previous dialogue**: Up to `context_prev_regions` (default `3`, `Fast` preset `1`) preceding recognized regions in reading order (or `previous_page_dialogues` from `--context` on the first region of a page).
- **Following dialogue**: Up to `context_next_regions` (default `1`, `Fast` preset `0`) upcoming recognized regions on the same page.
- **Series/Chapter Context (`SeriesContextFile`)**: Optional `chapter_summary`, `series_notes`, and `character_notes` (name, speech style, notes).
- **Relevant Glossary Only**: Never dumps the entire glossary file into every bubble. Matches only entries present in the current region or its immediate dialogue window (`max 16` entries, longest-match-first, locked terms prioritized).

All context is explicitly labeled as non-translatable background so the model translates only the active target region.

## 2. Token Budgeting & Progressive Trimming

1. Before generating a prompt, `build_single_region_prompt` reserves space for `recommended_max_output_tokens + 64` inside `runtime.context_size`.
2. If the estimated prompt exceeds the available budget, trimming runs progressively in deterministic priority order:
   - Level 1: Trim older previous dialogues to `2` and following to `1`.
   - Level 2: Keep `1` previous dialogue; drop following dialogue, chapter summary, and series notes.
   - Level 3: Drop all surrounding dialogue/notes; keep **locked** glossary entries only.
   - Level 4: Direct source text only (never truncates the source text silently).
3. On live `llama-server`, `count_tokens` calls `POST /tokenize` to verify exact token count; if the source text alone exceeds `context_size`, returns `TranslationError::ContextOverflow`.

## 3. Multilingual Glossary & Turkish Agglutinative Suffix Validation

- **CJK / Hangul Matching**: Japanese, Simplified/Traditional Chinese, and Korean terms match via NFC-normalized substring search (never forcing ASCII whitespace word boundaries).
- **Latin Matching**: Pure ASCII Latin terms enforce alphanumeric word boundaries (so `"Ki"` never falsely matches `"King"`).
- **Turkish Suffix Tolerance (`turkish_term_present`)**: Uses Turkish-aware lowercase (`İ -> i`, `I -> ı`) and validates locked target stems allowing Turkish apostrophe inflections (`Göksel İblis'in`, `Murim İttifakı'na`) and final-stop consonant softening (`k -> ğ`, `p -> b`, `t -> d`, `ç -> c`, e.g., `Kutsal Kılıç` -> `Kutsal Kılıcı`) without blind string replacement that would break grammar.

## 4. Context-Sensitive Translation Cache

`TranslationCache` persists clean, non-review-flagged translations locally (`%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio\cache\translation_cache.json` or `--cache-dir`) keyed by `SHA-256` of:
- `source_text`, `source_language`, `target_language`
- `model_id`, `model_revision`, `prompt_version`
- `generation_settings` (`temperature`, `top_p`, `top_k`, `repetition_penalty`, `max_output_tokens`, `seed`)
- `profile`, `glossary_identity`, `context_signature`, and `editor_model_id`

**Safety Policies**:
- Failed, truncated, or review-flagged translations are **never** written to cache.
- Corrupted cache files recover cleanly to an empty cache without panicking.
- Bypassed cleanly with `--no-cache`.
- **Privacy Notice**: Cache files contain translated text strings locally on disk; they are stored strictly inside user-local app data (excluded from Git) and can be deleted via `TranslationCache::clear()`.


## Task 014 — Cross-Chapter Persistent Context & Spoiler Protection

Task 014 extends Task 007's single-page sliding-window context with persistent cross-chapter series memory (`ruhmanga-memory`):
- **Chronological spoiler guard**: By default (`allow_future_chapter_context = false`), only characters, relationships, approved chapter summaries, story facts, and TM entries with `chapter_order <= current_chapter_order` enter the translation prompt.
- **Priority token budgeting**: Locked glossary terms -> matched characters & speaking styles -> unlocked glossary terms -> approved TM matches -> recent chapter summaries -> confirmed story facts -> series notes.
- **Immutable audit trail**: Every retrieval writes a `ContextSnapshotRecord` (`context_payload_hash`, `dependency_fingerprint`, per-entry selection reasons & token counts) inspectable in CLI and Desktop. See [MEMORY_RETRIEVAL.md](MEMORY_RETRIEVAL.md) and [CONTEXT_SNAPSHOTS.md](CONTEXT_SNAPSHOTS.md).
