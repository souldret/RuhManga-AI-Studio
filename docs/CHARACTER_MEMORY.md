# Character Memory & Relationship Model — RuhManga AI Studio

## Domain Model (`crates/memory/src/characters.rs`)

Each series owns an isolated character database supporting manga, manhwa, manhua, and English comics:

- **Core identity**: `character_id`, `series_id`, `original_name`, `approved_turkish_name`.
- **Voice & Turkish translation guidance**:
  - `speaking_style` (e.g., archaic/formal, blunt, respectful, playful).
  - `preferred_forms_of_address` (explicit Turkish `sen` / `siz` / `Usta` / `Genç Efendi` register guidance).
  - `confirmed_gender` (nullable — never guessed when unknown).
  - `description` (concise role summary).
- **Chronological visibility**: `first_chapter_order` and `last_chapter_order` prevent future-chapter character spoilers from leaking into earlier chapters.
- **Protection & versioning**: `approval_status`, `locked` flag, `provenance`, and monotonic `revision`.

## Multilingual Aliases & Ambiguity Protection

Characters may be referenced across original scripts (Japanese kanji/kana, Korean Hangul, Simplified/Traditional Chinese), romanizations, Turkish variants, titles, nicknames, honorifics, and former names (`AliasKind`).

- `normalize_lookup_key` applies Unicode NFC normalization, zero-width stripping, whitespace collapsing, and Turkish-aware case folding (`İ -> i`, `I -> ı` for Latin/Turkish keys while preserving CJK/Hangul intact).
- **No silent auto-merging**: When two characters in the same series share an ambiguous alias (e.g., `"Genç Efendi"` or `"소교주"`), `add_character_alias` records the alias and returns `conflicting_character_ids` so the UI warns the user rather than silently merging distinct characters.
- During retrieval (`match_characters_in_texts`), ambiguous aliases are flagged as `ConsistencyReason::AmbiguousCharacter` instead of forcing an incorrect single-character assumption.

## Chapter-Scoped Character Relationships

Relationships (`CharacterRelationship`) connect `source_character_id -> target_character_id` strictly within the same `series_id`:
- Types: `family`, `master`, `disciple`, `friend`, `rival`, `enemy`, `ally`, `superior`, `subordinate`, `custom`.
- Chapter range (`first_chapter_order`, `last_confirmed_chapter_order`) ensures relationships that are only revealed in later chapters (e.g., a secret betrayal in Chapter 40) are **not** injected when translating Chapter 10.

## Locked Character Protection

When `locked = true`, `update_character` rejects modifications unless `allow_locked_override = true` is explicitly passed by a human action. AI suggestions targeting a locked character create an explicit `MemoryConflict` instead of overwriting the approved Turkish name.
