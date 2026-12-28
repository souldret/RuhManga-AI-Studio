# Translation Quality, Terminology Consistency & Semantic Verification

## Deterministic Checks
- **Completeness & Mapping**: Missing translations, empty targets, duplicate region IDs, wrong `source_region_id`, and wrong page assignment are flagged as `Critical` `DeterministicViolation`.
- **Number & Placeholder Preservation**: Extracts signs (`+`/`-`), decimal values (`,` and `.` normalized), percentages (accepting Turkish `%80` for English `80%`), and placeholders (`{var}`, `%s`, `%d`). Catches `+25` -> `+52` deterministically while flagging CJK written-word numbers for human review instead of false-alarming.
- **Turkish Unicode Integrity**: Enforces NFC normalization and checks for `U+FFFD`, decomposed `I + U+0307`, and broken ASCII `.to_uppercase()` (`i` inside all-caps Turkish words). Preserves `Ç Ğ İ Ö Ş Ü ç ğ ı ö ş ü`.
- **Locked Series Memory (Task 014)**: Verifies locked glossary terms and approved character names/aliases with Turkish agglutinative suffix awareness (`Göksel İblis'in`, `Göksel İblis'e` pass cleanly). Enforces strict cross-series isolation and detects stale or future-chapter (spoiler-leaking) context snapshots.

## Heuristic Checks
- Hallucination heuristics: leaked LLM commentary (`Translation:`, `(çevirmen notu...)`), invented numbers absent from source, degenerate repetition, and extreme bloat (`> 12x` and `> 240` chars).
- Turkish fluency/punctuation heuristics are explicitly tagged `HeuristicSuspicion` and NEVER claim deterministic grammatical proof. Murim/system/preserved terms and natural fragmented manga speech are respected.

## Independent Local AI Semantic Verification
- Uses `LocalLlamaSemanticEvaluator` over local `llama-server` ONLY when a genuinely separate general-purpose local LLM is installed.
- **Hard Epistemic Rule**: Specialized translation models (`hy-mt3-*`) and the same model that generated the translation are explicitly rejected as independent evaluators. On hosts with only `hy-mt3-1.8b`/`hy-mt3-7b` installed, `translation.semantic_verification` honestly reports `CheckExecutionStatus::Unavailable` (never `Passed`).
- **Prompt-Injection Hardening**: Untrusted source/target dialogue is wrapped in escaped `<UNTRUSTED_SOURCE>` / `<UNTRUSTED_TARGET>` blocks; the evaluator has zero tool/filesystem/SQL access; cited `source_evidence` spans are verified against actual source text; invalid JSON is rejected; findings are strictly `EvidenceKind::ModelAssessment` and never auto-committed.
