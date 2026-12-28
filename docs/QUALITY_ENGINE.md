# Quality Assurance Engine Architecture (`ruhmanga-quality`)

## Overview

`ruhmanga-quality` is the centralized, offline-first Quality Assurance Engine introduced in **Task 017** for **RuhManga AI Studio**. It validates every stage of the translation and publication pipeline without duplicating upstream inference code or loading ONNX Runtime in the main UI process:

```text
Original Source
   │
   ├─► Detection Quality Checks + Heuristic Missed-Text Candidate Finder
   ├─► Segmentation Quality Checks (Mask Geometry, Polarity, Protected Overlap)
   ├─► OCR Quality Checks + Controlled Secondary OCR Planning
   ├─► Translation Completeness, Numbers, Placeholders, Hallucination & Turkish Checks
   ├─► Series Memory & Locked Terminology Consistency (Task 014)
   ├─► Optional Local AI Semantic Verification (Independent LLM Only; Honest Unavailable)
   ├─► Cleaner Exact Pixel Integrity (`outside_mask_changed == 0`) & Residual Text Risk
   ├─► Authoritative Rust Typesetting Checks (Overflow, Glyphs, Collisions, Local Contrast)
   └─► Publication Completeness, Watermark Collision, Compression & ZIP Integrity (Task 016)
           │
           ▼
   Unified Revision-Aware QualityReport (SQLite Migration 0007)
           │
           ├─► Controlled Auto-Correction / Human-Approved Candidates (Task 013 Undo/Redo)
           └─► Mandatory Publication Quality Gate (`Ready | ReviewRequired | Incomplete | Blocked`)
```

## Core Design Principles

1. **Epistemic Separation**: `QualitySeverity` (`Critical`, `Major`, `Minor`, `Information`) is strictly orthogonal to `EvidenceKind` (`DeterministicViolation`, `MeasuredQualityRisk`, `HeuristicSuspicion`, `ModelAssessment`, `HumanConfirmed`). An AI model's opinion is NEVER upgraded to `DeterministicViolation`.
2. **Honest Check Coverage**: `CheckExecutionStatus` separates `Passed`, `IssueFound`, `NotApplicable`, `Skipped`, `Unavailable`, and `Failed`. `Unavailable` and `Skipped` checks are NEVER reported as `Passed`.
3. **Immutable Mandatory Rules**: Source identity, region mapping, mask alignment, protected overlap, missing translations, number/placeholder preservation, exact pixel integrity, typesetting overflow/glyph coverage, chapter completeness, and archive/manifest verification can NEVER be disabled in any profile.
4. **Zero Frontend Coupling**: The engine is pure Rust (`#![forbid(unsafe_code)]`) consumed identically by CLI (`ruhmanga quality`), Tauri 2 desktop IPC (`quality_bridge`), Task 013 Editor, Task 015 Batch, and Task 016 Publication.
5. **Incremental Rechecking & SQLite Persistence**: Rule dependency graphs (`ChangeScope`) and SHA-256 check caches avoid re-running OCR/Translation when only font or watermark settings change.
