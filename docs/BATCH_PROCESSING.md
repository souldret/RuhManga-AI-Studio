# RuhManga AI Studio — Advanced Chapter Batch Processing (Task 015)

## Overview

`ruhmanga-batch` implements persistent multi-chapter manga, manhwa, and manhua translation orchestration built directly on top of the existing RuhManga workspace crates (`ruhmanga-pipeline`, `ruhmanga-resources`, `ruhmanga-memory`, `ruhmanga-storage`, `ruhmanga-editor`, `ruhmanga-image`).

It does **not** duplicate the pipeline engine, model registry, or isolated vision worker pool. Instead, it coordinates chapter discovery, archive security, natural ordering, transactional SQLite queueing, frozen series-memory snapshots, checkpoint recovery, chapter completeness validation, and verified Folder/ZIP/CBZ export.

## Architecture

```text
Desktop UI (Toplu İşlemler) / CLI (`ruhmanga batch`, `ruhmanga chapter`)
                              |
                BatchService (`ruhmanga-batch`)
       +----------------------+----------------------+
       |                      |                      |
 Import & Archive      SQLite Persistent      Validation & Export
 Security Engine         Batch Queue          (Folder / ZIP / CBZ)
       |                      |                      |
       +----------------------+----------------------+
                              |
          RealPipelinePageBackend (lock-free Arc<PipelineEngine>)
                              |
    Task 011 StudioBackendController + Isolated ruhmanga-vision-worker
                              |
      Task 014 Frozen SQLite Series Memory Snapshot & Task 013 Editor
```

## Core Guarantees

1. **Original Immutability**: Original user images, folders, and ZIP/CBZ archives are never modified or overwritten. Committed pages are copied atomically into an internal immutable staging store keyed by `batch_id` and `batch_chapter_id`.
2. **Idempotent Import & Commit**: Re-committing an already committed `ImportPlanId` returns the existing `BatchId` without duplicating chapters or pages.
3. **Zero Duplicate Active Claims**: Page claiming executes inside short SQLite `BEGIN IMMEDIATE` transactions with claim lease TTLs and editor-lock exclusion sets.
4. **Manual Edit Supremacy**: Pages open in the Task 013 Interactive Editor acquire an active editor page lock preventing background batch workers from claiming them. Retrying a page with saved manual edits requires explicit `allow_overwrite_manual_edits: true`. Export always prefers the latest verified editor composition when present.
5. **Honest Completion & Export Gating**: `Completed`, `CompletedWithReview`, `PartiallyCompleted`, `Failed`, `Blocked`, and `ChapterReadiness` (`Ready`, `ReviewRequired`, `Incomplete`, `Blocked`) are computed deterministically from verified page records. Standard export (`OnlyEligible`) blocks incomplete chapters; partial export requires explicit user policy and sets `publication_ready: false`.

## CLI & Desktop Integration

- **CLI**: `ruhmanga batch {import-plan, import, create, start, resume, retry, list, inspect, export, self-test}` and `ruhmanga chapter {verify, export}`.
- **Desktop (Tauri 2)**: 39 typed IPC commands in `apps/desktop/src-tauri/src/batch_bridge.rs`, live `batch://event` and `batch://finished` events, a 6-step Turkish Import Wizard, expandable chapter queue with lazy paginated thumbnails (12 pages/slice), Review tab with direct Editor jump + chapter page navigation bar, and a 3-choice safe shutdown dialog (`Kuyruğu Duraklat ve Kapat`, `İşlemleri İptal Et ve Kapat`, `Uygulamaya Dön`).

## Known Limitations

- RAR, CBR, 7z, and password-protected/encrypted archives are intentionally rejected rather than partially supported.
- Live pause/cancel across separate CLI OS processes is not claimed; CLI runs cooperatively in-process while the Desktop app provides live Pause/Resume/Cancel via its shared `BatchService` cancellation tokens.
- Watermarking, end-page insertion, site-specific WebP compression profiles, and Ruhmanga.net publishing are out of scope for Task 015 and reserved for Task 016.

## Task 016 — Multi-Chapter Publication Integration

`PublicationService::prepare_batch_publication` iterates over completed chapters in a Task 015 batch, builds versioned `PublicationPlan`s from verified translated masters, prepares checkpointed outputs with bounded concurrency, and exports clean per-chapter ZIP/Folder publication packages without re-running AI translation or touching batch staging files.
