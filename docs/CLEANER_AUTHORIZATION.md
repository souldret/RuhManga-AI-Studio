# Cleaning Authorization & Artwork Protection — RuhManga AI Studio

Cleaning authorization (`crates/cleaner/src/authorization.rs`) is the primary artwork-safety gate of `ruhmanga-cleaner`. **No detected or segmented text region is erased automatically unless every upstream verification gate passes.**

---

## 1. Cross-Stage Identity Validation

Before evaluating any region, `build_page_authorization` verifies exact image dimensions and canonical decoded pixel `SHA-256` fingerprint (`compute_image_fingerprint`) across:
1. Target source image (`ImageBuffer`)
2. Task 004 `DetectionResult` (`source_fingerprint`; legacy results without fingerprint rejected unless `--allow-unverified-source` is explicitly passed)
3. Task 005 `SegmentationResult` (`image_fingerprint_sha256`)
4. Task 006 `OcrCleanerInput` (`image_fingerprint_sha256`)
5. Task 007 `TranslationCleanerInput` (`source.image_fingerprint_sha256`)

Any dimension or fingerprint mismatch aborts with `CleanerError::SourceMismatch` so masks from one page can never be applied to a different page of identical dimensions.

---

## 2. Per-Region Authorization Gate (11 Conditions)

Every non-bubble detection region (`TextInBubble` or `FreeText`) is joined deterministically across `source_detection_id` → `segmentation.region_id` → `ocr.ocr_region_id` → `translation.translation_id` and must satisfy all of:

1. Not listed in `config.preserve_region_ids`.
2. Allowed by `FreeTextCleaningPolicy` (by default `FreeText` is **`Preserved`**).
3. Upstream detection `review_required == false`.
4. Valid segmentation record exists with `status == Segmented`, `automatic_cleaning_eligible == true`, path-safe relative mask asset (no `..`, no absolute paths, symlink-contained), and matching SHA-256 (`Sha256::digest(mask.as_bytes())`).
5. Non-empty binary mask (`foreground pixels > 0`).
6. Valid OCR record with matching `source_detection_id` & `source_segmentation_id`, `status == "recognized"`, and non-empty `normalized_text`.
7. Valid translation unit with matching `source_detection_id`, `source_ocr_id`, and `source_segmentation_id`.
8. Translation `status` is neither `"failed"` nor `"skipped"`, and `translated_text` is non-empty. (Identical source & translated strings such as proper names or stat tags like `HP 500` are accepted when `status == "success"`.)
9. Translation `requires_review == false` (unless explicitly overridden by caller config).
10. No severe protected-mask overlap (`subtracted_pixels / authorized_pixels <= 0.25`).

### Authorization Statuses

`Authorized`, `Preserved`, `ReviewRequired`, `MissingSegmentation`, `MissingOcr`, `MissingTranslation`, `InvalidRegionMapping`, `SourceMismatch`, `InvalidMask`, `TranslationFailed`, `ProtectedRegion`.

---

## 3. Protected Mask Precedence

Page-level `automatic_cleaning_mask` from Task 005 is **never** used blindly. Instead:
- Every unauthorized, review-required, failed, or preserved region's mask is unioned into `protected_mask_page`.
- Every authorized region's local mask has `protected_mask_page` subtracted:
  `effective_mask = authorized_mask \ protected_mask`.
- If subtracting protected pixels removes more than `25%` of an authorized text mask (or leaves `0` pixels), the region is downgraded to `CleaningAuthorization::ProtectedRegion` and preserved for manual review rather than producing partial broken erasure.

---

## 4. FreeText & Explicit Manual Cleaning

- **FreeText Policies**: `Preserve` (default), `ReviewOnly`, `AuthorizedOnly`, `ManualSelection`.
- **Manual Mode (`ruhmanga cleaner manual`)**: Explicitly bypasses automatic translation authorization when a user supplies a custom mask, sets `CleanerResult.manual_mode = true`, tags `CleaningReviewReason::ManualModeUnverified`, and still enforces `outside_mask_changed_pixels == 0` and source-file overwrite protection.
