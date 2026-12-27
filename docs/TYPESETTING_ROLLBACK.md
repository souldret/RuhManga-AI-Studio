# Transactional Cleaning Rollback (`rollback.rs`)

## 1. The Safety Invariant: Zero Empty Auto-Cleaned Bubbles

In automated manga translation, erasing original text inside a speech bubble and then failing to place the translated Turkish text leaves an unacceptable **empty white void** that destroys the reader's ability to see either language.

`ruhmanga-typesetting` prevents this structurally using **atomic transactional composition from the immutable original image**.

## 2. Union-Find Transaction Grouping (`plan_cleaning_transactions`)

Cleaning patches from Task 008 are not always 1-to-1 with text regions:
- Two text regions may share the same `patch_id` (`source_region_ids.len() > 1`), OR
- Two distinct cleaning patches may have overlapping bounding rectangles (`rects_overlap(patch_a, patch_b)`).

`plan_cleaning_transactions` builds a Union-Find (Disjoint Set Union) graph across all eligible layers with cleaning patches, connecting two layers whenever they share a `patch_id` or their cleaning patch rects overlap:

- **Commit Rule**: A transaction group is **committed** if and only if **EVERY** layer in the group succeeded without blocking errors (`!overflow_detected`, `text_complete`, `missing_glyph_count == 0`, `status != Failed`).
- **Atomic Rollback Rule**: If **ANY** layer in a transaction group fails (e.g. unresolvable text overflow below `min_font_size_px`, missing glyph, or rendering error):
  1. **ALL** cleaning patches in that group are excluded from `committed_patches` and recorded in `rolled_back_patch_ids`.
  2. **ALL** layers in that group are marked `status = TextLayerStatus::RolledBack`, `visible = false`, `quality.rolled_back = true`, `requires_review = true`, and `review_reasons += RollbackRequired`.
  3. Because `compose_final_from_original` ALWAYS starts from the immutable original image and applies only `committed_patches`, the original artwork and original source text inside the rolled-back group return **bit-for-bit verbatim**!
  4. Independent sibling transaction groups on the same page continue committing normally.

## 3. Empirical Verification (Task 009)

Verified in both automated integration tests (`transactional_rollback_single_and_shared_cleaning_patch_groups`) and a real 8-stage E2E forced-overflow run (`outputs/task009_review/e2e_rollback_demo/`):
- **Single-region & shared-patch unit tests**: Verified every single pixel of the rolled-back bubble equals the original image (`orig_px == final_px`), and shared-patch rollback restores the entire page bit-for-bit (`final == original`).
- **Real E2E `800×1200` forced-overflow run**: Inflating `region-0003`'s translation text triggered 3 bounded retries and atomic rollback of the overlapping group `[patch-cleaning-0001, patch-cleaning-0002]` (`WATCH OUT! HE IS COMING!` and `DON'T MOVE! STAY RIGHT THERE!` restored verbatim), while the 3 independent bubbles (`SEVİYE 99 BAŞ DÜŞMAN`, `ONU ŞİMDİ DURDURMALIYIZ!`, `ETKİNLEŞTİR SON BECERİ!`) rendered cleanly in Turkish with `outside_allowed_changed_pixels == 0`.
