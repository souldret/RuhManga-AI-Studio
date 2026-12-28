# Quality Rules Catalog & Incremental Dependency Graph

Every quality check in `ruhmanga-quality` is registered in `RULE_CATALOG` (`crates/quality/src/rules.rs`) and synchronized into the SQLite `quality_rule_versions` table on startup.

## Mandatory Rules (Cannot Be Disabled)

| Rule ID | Category | Deterministic | Purpose |
| --- | --- | --- | --- |
| `integrity.source_identity` | Integrity | Yes | Verifies original source SHA-256 and file presence |
| `integrity.region_mapping` | Integrity | Yes | Ensures unique, matching region/page IDs across all stages |
| `integrity.final_composition` | Integrity | Yes | Blocks automatically erased source text without rendered Turkish text |
| `detection.invalid_bbox` | Detection | Yes | Rejects NaN, zero/negative area, and out-of-bounds boxes |
| `segmentation.mask_alignment` | Segmentation | Yes | Verifies mask origin, dimensions, bounds, and `{0, 255}` polarity |
| `segmentation.protected_overlap` | Segmentation | Yes | Ensures effective mask never intersects protected artwork |
| `ocr.missing_result` | OCR | Yes | Flags active text regions lacking OCR records |
| `ocr.invalid_unicode` | OCR | Yes | Flags `U+FFFD`, control garbage, or `[UNK]`/`<unk>` tokens |
| `translation.missing` | Translation | Yes | Flags active OCR regions lacking a translation unit |
| `translation.empty_target` | Translation | Yes | Flags empty Turkish target text on translatable regions |
| `translation.number_preservation` | Translation | Yes | Verifies signs, decimals, stats, and Turkish `%` equivalence |
| `translation.placeholder_preservation` | Translation | Yes | Verifies `{var}`, `%s`, `%d` placeholders remain intact |
| `terminology.locked_glossary` | Terminology | Yes | Enforces locked series/global terms with Turkish suffix awareness |
| `cleaner.pixel_integrity` | Cleaner | Yes | Enforces `outside_mask_changed == 0` and `protected_changed == 0` |
| `typesetting.missing_layer` | Typesetting | Yes | Ensures every cleaned+translated region has a visible text layer |
| `typesetting.overflow_and_clipping` | Typesetting | Yes | Uses real Rust Cosmic Text layout bounds to catch overflow/clipping |
| `typesetting.font_coverage` | Typesetting | Yes | Verifies real `cmap` Turkish glyph coverage |
| `publication.chapter_completeness` | Publication | Yes | Validates master page count, order, duplicates, and master SHA-256 freshness |
| `publication.archive_and_manifest` | Publication | Yes | Validates ZIP/folder integrity, manifest checksums, filenames, and image formats |
| `publication.slice_coverage` | Publication | Yes | Verifies webtoon slices cover 100% of processed height continuously |

## Heuristic & Optional Rules

- `detection.duplicate_region`, `detection.bubble_association`, `detection.reading_order`, `detection.anomaly_geometry`, `detection.missed_text_candidate`
- `segmentation.empty_mask`, `segmentation.coverage_and_fragmentation`
- `ocr.empty_text`, `ocr.quality_heuristics`, `ocr.secondary_verification`
- `translation.untranslated_source`, `translation.turkish_language`, `translation.hallucination_heuristics`, `translation.semantic_verification`
- `terminology.character_consistency`
- `cleaner.residual_source_text`, `cleaner.artwork_seam_risk`
- `typesetting.font_size_and_spacing`, `typesetting.layer_collision`, `typesetting.text_contrast`
- `publication.watermark_collision`, `publication.compression_quality`

## Incremental Rechecking (`ChangeScope`)

- `FontChanged` invalidates ONLY typesetting/visual rules (`typesetting.overflow_and_clipping`, `typesetting.font_coverage`, `typesetting.font_size_and_spacing`, `typesetting.layer_collision`, `typesetting.text_contrast`, `integrity.final_composition`) — OCR and Translation remain cached.
- `WatermarkChanged` invalidates ONLY `publication.watermark_collision`.
- `CompressionChanged` invalidates ONLY `publication.compression_quality` and `publication.archive_and_manifest`.
- `UnrelatedSettingChanged` invalidates ZERO rules.
- `UnknownChange` conservatively invalidates all rules and reports the reason.
