# Human Quality Review Workflow & Editor Integration

## Issue Lifecycle (`IssueStatus`)
```text
Open ──► UnderReview ──► CorrectionProposed ──► CorrectionApplied ──(recheck pass)──► Resolved
  │                                                                                       ▲
  ├──► FalsePositive (ONLY non-deterministic / non-critical issues)                       │
  ├──► AcceptedWithWarning (ONLY non-deterministic / non-critical issues)                 │
  └──► Stale (automatically marked when document or master revision advances)             │
```

## Mandatory Invariants
- Viewing an issue NEVER marks it `Resolved`.
- `CorrectionApplied` transitions to `Resolved` ONLY after an actual targeted recheck confirms the issue no longer reproduces.
- **Zero Bypass of Deterministic Critical Violations**: Attempting to mark a deterministic `Critical` issue (`deterministic_blocking == true`) as `FalsePositive`, `AcceptedWithWarning`, or direct `Resolved` is rejected by both Rust (`QualityError::DeterministicBypassForbidden`) and the Desktop UI (buttons disabled).
- All review decisions are persisted in `quality_review_decisions` with timestamp, previous/new status, revision, and note.

## Desktop Quality Control Center & Editor Integration
- **Sidebar**: `Kalite Kontrol` screen (`QualityPage.tsx`) featuring Series/Chapter/Profile toolbar, KPI strip, paginated/filtered issue list, visual evidence preview panel (`ruhmanga-preview://`), editable correction candidates, and live Publication Gate banner.
- **Editor Integration (`EditorPage.tsx`)**: Embedded `Kalite Kontrol` navigation bar with `Önceki Sorun`, `Sonraki Sorun`, `Yeniden Kontrol Et`, and `Sayfayı Denetle`, selecting the affected region while preserving all manual edits and Task 013 Undo/Redo transactions.
