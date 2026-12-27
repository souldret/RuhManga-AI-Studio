# Series, Chapter & Page Management — RuhManga AI Studio

## Standalone vs Series-Backed Workflows

RuhManga AI Studio preserves **100% standalone compatibility**:
- Single-image CLI runs (`ruhmanga run --input page.png --output out.png`) and Studio jobs with `Bağımsız (Seri Yok)` execute identically to Tasks 010–013 without requiring a series record.
- Attaching `--series <series_id>` (and optionally `--chapter <chapter_id>`) activates persistent series memory retrieval, spoiler protection, immutable context snapshots, and cross-chapter consistency tracking.

## Series Isolation Guarantee

Every series is identified by a unique `series_id` (`ser-<uuid>`):
- Characters, aliases, relationships, series-scoped glossary entries, translation memory, chapter summaries, story facts, candidates, conflicts, and context snapshots are strictly partitioned by `series_id`.
- Series A can never silently read or modify Series B's memory.
- Cross-series entity linking (e.g., creating a relationship between a character in Series A and a character in Series B) is explicitly rejected with `MemoryError::SeriesIsolationViolation`.
- Only `GlossaryScope::Global` entries are intentionally shared across series, and series-scoped or locked entries always take higher precedence.

## Explicit Chronological Chapter Ordering

Manga and manhwa frequently use non-integer or special chapter labels (`Prologue`, `0`, `10`, `10.5`, `10.10`, `Extra 1`, `Side Story`). Converting labels into floats causes collisions (`10.1 == 10.10`) or parse failures.

RuhManga separates display labels from ordering:
- `chapter_label: String` — human-readable label (unique within a series).
- `chronological_order: i64` — explicit integer ordering used by spoiler-aware context retrieval (`chapter_order <= current_chapter_order`).
- If omitted on creation, `chronological_order` auto-increments monotonically (`MAX + 1`).

## Job & Editor Document Linkage

Pages link non-destructively to existing pipeline jobs (`project_job_links`) and Task 013 editor documents (`editor_document_links`):
- `assign_job_to_page` is idempotent and preserves `source_fingerprint` (SHA-256 of the untouched source image).
- Archiving a series (`status = archived`) hides it from active listings while preserving all historical data; restoring brings it back immediately.
- Selective Series Memory Export/Import (`export_series_memory` / `import_series_memory`) produces versioned JSON bundles containing only chosen memory categories — never images, models, or secrets.
- **Multi-Chapter Batch Integration (Task 015)**: Series chapters and pages bind directly to `ruhmanga-batch` queues (`batch_jobs.series_id`, `batch_chapters.chapter_id`, `batch_page_tasks.page_id`), preserving chapter identity across renames/reorders and enabling one-click "Toplu Bölüm İçe Aktar" from the Series Library UI. See [BATCH_PROCESSING.md](BATCH_PROCESSING.md).
