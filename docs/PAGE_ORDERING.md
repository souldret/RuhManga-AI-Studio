# Natural Page Sorting & Chapter Chronology (`crates/batch/src/ordering.rs`)

## Natural Page Ordering

`natural_cmp(a, b)` sorts manga and webtoon filenames deterministically:
- Normalizes both strings to Unicode NFC so composed/decomposed Turkish and CJK characters compare consistently.
- Extracts arbitrary-length ASCII digit runs and compares them by trimmed significant length and lexicographic value — **zero integer overflow** even on 80+ digit strings.
- Preserves distinct identities for leading-zero variants (`1.png`, `01.png`, `001.png`) using a deterministic tie-break (`1.png` < `01.png` < `001.png` < `2.png`).
- Supports `PageOrderPolicy`: `Natural`, `FileName`, `ArchiveOrder` (central directory order), and `Manual` (user-confirmed order persisted in SQLite and never overwritten on resume).

## Non-Float Chapter Chronology

Chapter display labels are stored separately from integer `chronological_order` values (compatible with Task 014's `chapters.chronological_order`):
- Chapter numbers are parsed into `ChapterNumberKey { major: String, minor: Option<String> }` and **never** cast to `f32`/`f64`.
- As a result, `10.5` strictly precedes `10.10`, which strictly precedes `11`.
- Special labels are ordered predictably: `Prologue` < numbered chapters < `Side Story` / `Extra` / `Special Chapter`.
- Ambiguous multi-part names (`chapter_15_part_1.zip`, `chapter_15_part_2.zip`) are detected via `detect_ambiguous_part_name` and surfaced in the Import Preview so the user can merge, split, rename, or bind them explicitly.
