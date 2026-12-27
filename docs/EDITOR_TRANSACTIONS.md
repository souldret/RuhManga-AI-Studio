# Revision-Checked Transactions & Stale AI Candidate Protection

## 1. Atomic Command Execution (`EditorService::apply_command`)

Every mutation from the React/Konva frontend carries `expected_revision`:

1. `EditorService` verifies `sess.document.revision == expected_revision`. On mismatch, it rejects with `EditorError::StaleRevision` (`code: "revision_conflict"`) without mutating state.
2. The command executes on a cloned candidate document (`next`). Any validation error, locked-layer violation, or invalid geometry aborts cleanly with zero half-committed state.
3. On success, `revision` increments monotonically, pending AI candidates with `base_revision < next.revision` are automatically flagged `stale = true`, and the transaction is pushed to `EditorHistory`.

## 2. Stale Asynchronous AI Protection

- Regional OCR, Turkish retranslation, and LaMa cleaning execute asynchronously on background threads tagged with `request_id` and `base_revision`.
- When the background task completes, `EditorService::stage_ai_candidate` checks `candidate.base_revision != current_revision` and flags stale candidates with an explicit Turkish warning (`stale_reason`).
- Locked manual translations (`translation.locked == true`) CANNOT be overwritten by `AcceptAiCandidate` unless `force_overwrite_locked = true` is explicitly confirmed by the user.
- On the frontend, `useEditorStore::handleAiEvent` ignores any `editor://ai-candidate` event whose `document_id` does not match the active open document.
