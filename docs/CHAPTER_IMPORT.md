# Chapter Import Architecture (`ruhmanga-batch`)

## Supported Input Sources

- Single image or multi-selected images (`.png`, `.jpg`, `.jpeg`, `.webp`).
- Single chapter folder or recursive multi-chapter series directory trees.
- Single or multiple `.zip` and `.cbz` archives (including archives nested inside discovered folders).

## Two-Phase Preview & Commit Workflow

1. **Discovery & Inspection (`scan_import_sources`)**:
   - Traverses folders with bounded depth (`max_depth: 16`), bounded file count (`max_files: 10,000`), symlink/junction cycle protection, and system-junk filtering (`Thumbs.db`, `desktop.ini`, `.DS_Store`, `__MACOSX`, `._*`).
   - Validates every candidate image using `ruhmanga_image::inspect_image_file` (header magic bytes + `ImageLimits`) without decoding full bitmaps into RAM simultaneously.
   - Computes SHA-256 content hashes and checks both within-plan and existing-series duplicates.
   - Detects ambiguous split-part chapter labels (e.g., `chapter_15_part_1.zip`, `chapter_15_part_2.zip`) and flags `grouping_ambiguous: true` for user review.
   - Persists a versioned `ImportPlan` (`revision = 1`) in `import_manifests`.

2. **Interactive Plan Editing (`update_import_order`)**:
   - Supports series assignment, page ordering policy change, chapter rename/include/exclude/reorder/merge/split, existing-chapter binding, manual page reordering, and per-duplicate resolution (`keep_both`, `skip_duplicate`, `reuse_existing_page`, `replace_after_confirmation`).
   - Enforces optimistic concurrency (`expected_revision`) to reject stale UI edits.

3. **Pre-Commit Verification (`validate_import_plan`)**:
   - Re-hashes every recorded source fingerprint to catch files modified or deleted after preview.
   - Verifies available free disk space against estimated storage requirements and minimum reserve (`512 MiB` default).

4. **Idempotent Publication (`commit_import_plan`)**:
   - Re-checks `import_manifests`: if already `committed`, immediately returns the persisted `BatchId`.
   - Copies verified images atomically into `batch/assets/<batch_id>/<batch_chapter_id>/` using safe internal filenames.
   - Creates or links canonical SQLite `chapters` and `pages` rows (with `review_status = 'unreviewed'`) when bound to a `series_id`.
   - Inserts the persistent `batch_jobs`, `batch_chapters`, and `batch_page_tasks` records inside one atomic SQLite transaction; on any error, cleans up the uncommitted staging directory.
