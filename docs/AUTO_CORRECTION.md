# Controlled Auto-Correction & Loop Safety

## Policies (`CorrectionPolicy`)
- `Disabled`: No automatic corrections.
- `SuggestOnly` (**default**): Generates candidates for user inspection; mutates nothing automatically.
- `SafeTechnicalCorrections`: Allows only non-destructive technical repairs (`recalculate_text_layout`, `rerender_verified_font`, `rebuild_stale_preview`, `reencode_publication_image`, `rebuild_export_package`, `retry_failed_stage`, `recalculate_safe_watermark`, `rollback_invalid_cleaning_patch`, `normalize_turkish_nfc`) on non-manual, non-locked targets.
- `ExplicitlyApprovedCorrections`: Applies user-reviewed candidates through Task 013 `EditorService`.

## Human Approval Mandatory (Never Auto-Applied)
- Rewriting Turkish translation (`rewrite_turkish_translation`)
- Replacing manually edited OCR text (`replace_manual_ocr`)
- Changing character names or locked terminology (`change_character_name`, `change_locked_terminology`)
- Expanding cleaning masks or removing additional artwork pixels (`expand_cleaning_mask`, `remove_artwork_pixels`)
- Adding unconfirmed detection regions or modifying user-created/locked text layers
- Deleting a region to hide an error is explicitly rejected during candidate validation.

## Safety & Loop Controls
1. **Manual & Locked Edit Protection**: Checks `translation.locked`, `translation.is_manual()`, `ocr.is_manual()`, `mask.manual_modified`, and `layer.locked` / `layer.is_manual` before any edit.
2. **Stale Candidate Rejection**: Every candidate carries `base_revision`. If the `EditorDocument` revision advanced before application, the candidate is marked `Stale` and rejected (`QualityError::StaleCandidate`).
3. **Retry Budget**: Maximum automatic attempts per issue defaults to `2` (`DEFAULT_MAX_AUTO_CORRECTION_ATTEMPTS = 2`); duplicate candidates with identical `input_fingerprint` are deduplicated.
4. **Post-Apply Recheck & Automatic Rollback**: Every applied edit executes via `EditorService::apply_command` (preserving full Task 013 Undo/Redo history). Immediately afterward, affected rules are rechecked; if ANY new `Critical` violation appears, `EditorService::undo()` rolls back the transaction and records `rolled_back = true` in `quality_correction_attempts`.
