# Chapter Completeness Validation & Verified Export (`crates/batch/src/validation.rs`, `export.rs`)

## Chapter Completeness Validation (`validate_chapter_completeness`)

Before export, every page in a chapter is verified against:
- Expected vs actual page counts and duplicate `page_order` detection.
- Immutable staged source file existence and SHA-256 match.
- Task 013 Editor revision freshness: if `jobs/<job_id>/editor/document.json` has `dirty == true` or a higher revision than recorded on `batch_page_tasks`, the page is marked `Stale` rather than silently exporting outdated automatic output. When `composed_latest.png` exists for a clean saved revision, export uses that latest editor composition.
- Final output file existence, valid image header dimensions (`ruhmanga_image::inspect_image_file`), and SHA-256 match.

Per-page eligibility (`Eligible`, `EligibleWithReview`, `MissingOutput`, `Failed`, `Stale`, `Invalid`) rolls up into `ChapterReadiness`:
- `Ready`: all pages technically valid and eligible with zero review flags.
- `ReviewRequired`: all pages technically valid, one or more carry review notices.
- `Incomplete`: missing, failed, or stale pages remain.
- `Blocked`: zero exportable pages or invalid source/integrity failure.

## Folder, ZIP & CBZ Export

- **Safe Output Paths**: Rejects destination directories that overlap original input sources or staged batch assets; never overwrites existing files unless `overwrite_existing: true`.
- **Filename Policies**: `Sequential` (`001.png`, width auto-scaled for 1000+ pages), `Original`, or `PrefixSequential`.
- **Compression**: Defaults to `ArchiveCompression::Stored` for PNG/JPEG/WebP (avoids wasted CPU on already-compressed images; `Deflate` remains selectable).
- **CBZ Cleanliness**: CBZ/ZIP archives contain **only** the ordered manga images — never internal job logs or manifests.
- **Post-Write Re-Open Integrity Verification**: Every archive is written to a temporary sibling file, re-opened with `ZipArchive::new`, verified for exact entry count, exact ordered entry names, and full byte-stream CRC readability, SHA-256 hashed, and atomically promoted to the final destination.

## Partial Export Policy & Task 016 Manifest

- `OnlyEligible` (default): blocks incomplete chapters with `BatchError::ExportBlocked`.
- `SuccessfulPagesOnly` / `FailedPagesAsOriginal`: allowed only via explicit user selection; always writes `partial: true` and `publication_ready: false` into the versioned `ExportManifest` JSON (`schema_version = 1`) saved alongside the output and recorded in `export_manifests` for Task 016 integration.

## Task 016 Publication Pipeline Handoff

Task 016 (`ruhmanga-publication`) consumes completed Task 015 batch chapters and verified translated masters without mutating them:
- Validates batch chapter completeness and live translated master SHA-256 before planning or preparation.
- Detects editor revision updates (`editor_revision` / `master_sha256`) and marks superseded publications `stale`.
- Produces separate web-optimized publication outputs (watermarked, resized/sliced, WebP/PNG/JPEG) and clean image-only publication ZIPs with `PublicationManifest` (`schema_version = 1`), keeping Task 015 translated masters and exports untouched.
