# Human Approval Workflow & Conflict Resolution — RuhManga AI Studio

## Core Anti-Poisoning Rule

Unverified AI predictions are **never** allowed to silently enter trusted series memory. A single hallucinated character name or mistranslated sect title in Chapter 1 would otherwise propagate across hundreds of subsequent chapters.

## Approval Lifecycle (`ApprovalStatus`)

| Status | Injected into Translation Prompts? | Meaning |
|---|---|---|
| `pending_review` | **No** | Extracted by heuristics or AI, awaiting human inspection |
| `approved` | **Yes** | Confirmed by a human operator |
| `locked` | **Yes** (highest precedence) | Confirmed & locked; refuses automated or unconfirmed edits |
| `rejected` | **No** | Explicitly declined; deduplicated against future re-suggestions |
| `conflict` | **No** | Disagrees with existing approved/locked record |
| `superseded` | **No** | Replaced by a newer approved entry |
| `stale` | **No** | Marked outdated after upstream memory change |

Only `ApprovalStatus::is_trusted_for_retrieval()` (`Approved | Locked`) passes retrieval gates.

## Candidate Review Workflow

1. Extraction creates a `MemoryCandidate` (`glossary`, `character`, `summary`, or `story_fact`) with `status = 'pending_review'` and `evidence_regions`.
2. In Desktop (**Seri Detay -> AI Önerileri**), the operator can:
   - **Onayla** (`approve_memory_candidate(..., lock_entry=false)`): optionally edit the Turkish value first, then promote into the target table as `approved`.
   - **Onayla ve Kilitle** (`approve_memory_candidate(..., lock_entry=true)`): promote and immediately lock.
   - **Reddet** (`reject_memory_candidate`): mark `rejected` so identical suggestions are suppressed in future runs.

## Conflict Detection & Resolution

Conflicts (`MemoryConflict`) arise when:
- A glossary import (`GlossaryImportPolicy::ReviewConflicts` or any locked-term disagreement) proposes a different Turkish translation for an existing source term.
- A candidate suggestion contradicts an approved/locked glossary term or character name.

No silent overwrite occurs. The operator resolves each open conflict explicitly via `resolve_memory_conflict`:
- `KeepExisting` (`Mevcutu Koru`) — preserves the approved/locked value and closes the conflict.
- `AcceptProposed` (`Öneriyi Kabul Et`) — updates the entity (with audit revision) to the proposed value.
- `CustomValue` (`Özel Değer Uygula`) — writes an operator-authored compromise value (with audit revision).
