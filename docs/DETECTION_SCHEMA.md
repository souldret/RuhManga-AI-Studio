# Detection Output Schema (`schema_version = 1`) — RuhManga AI Studio

This document defines the versioned JSON output contract emitted by `ruhmanga-detection` (`DetectionResult`) and `ruhmanga detect`. Downstream stages (Task 005+ segmentation, OCR, inpainting, translation, and UI editor) consume this schema as an immutable stage artifact.

## 1. Coordinate & Type Guarantees

- **Coordinate Space**: All `bbox` coordinates (`x1, y1, x2, y2`) are in **original post-EXIF canonical image pixels** (`f64`), origin `(0, 0)` at top-left, `x1 < x2`, `y1 < y2`, clipped to `[0, image.width] × [0, image.height]`.
- **Confidence Semantics**: `confidence` is strictly the **detection model's objectness/class score** in `[0.0, 1.0]`. It is never an OCR confidence or translation quality score.
- **No Unimplemented Placeholder Fields**: OCR text, mask paths, and translation strings remain separated in their own stage schemas ([SEGMENTATION_SCHEMA.md](SEGMENTATION_SCHEMA.md) and [OCR_SCHEMA.md](OCR_SCHEMA.md)) so downstream edits never mutate detection outputs.
- **Deterministic Ordering**: Regions are sorted canonically and assigned deterministic sequential IDs (`region-0001`, `region-0002`, ...).

## 2. Top-Level Structure

```json
{
  "schema_version": 1,
  "image": {
    "width": 800,
    "height": 1200,
    "source_fingerprint": "<64-hex canonical decoded image SHA-256 (optional for legacy v1 backward compatibility)>"
  },
  "model": {
    "id": "comic-text-bubble-rtdetr-v2-fp32",
    "revision": "4269a0e53d40419f4746e8b3e30ae7faef3a26c6",
    "sha256": "065744e91c0594ad8663aa8b870ce3fb27222942eded5a3cc388ce23421bd195",
    "architecture": "RT-DETR-v2 (r50vd)"
  },
  "config": {
    "device": "cpu",
    "cuda_device_id": 0,
    "thresholds": {
      "bubble": 0.3,
      "text_in_bubble": 0.3,
      "free_text": 0.3,
      "review_floor": 0.2
    },
    "min_region_width_px": 4.0,
    "min_region_height_px": 4.0,
    "tile_mode": "auto",
    "tile_width": 1080,
    "tile_height": 2048,
    "overlap_x": 192,
    "overlap_y": 256,
    "deduplication": {
      "same_class_iou_threshold": 0.5,
      "same_class_ios_threshold": 0.75,
      "tile_edge_margin_px": 6.0,
      "merge_seam_partials": true
    },
    "reading_order": "manga_rtl",
    "row_grouping_factor": 0.55
  },
  "execution": {
    "requested_device": "cpu",
    "effective_provider": "CPUExecutionProvider",
    "fallback_reason": null,
    "tile_mode_requested": "auto",
    "tile_mode_effective": "full_image",
    "tile_count": 1,
    "reading_order_mode": "manga_rtl"
  },
  "tiles": [
    { "index": 0, "x1": 0, "y1": 0, "x2": 800, "y2": 1200 }
  ],
  "statistics": {
    "raw_detections": 300,
    "accepted_detections": 9,
    "rejected_detections": 291,
    "unknown_class_rejected": 0,
    "duplicate_detections_removed": 0,
    "merged_partial_detections": 0,
    "review_candidates": 2,
    "bubble_count": 4,
    "text_in_bubble_count": 4,
    "free_text_count": 1,
    "associated_text_count": 4,
    "orphan_text_count": 0,
    "ambiguous_associations": 0,
    "max_queries_hit_tiles": 0
  },
  "timing_ms": {
    "model_verify_ms": 0.7,
    "session_load_ms": 1480.0,
    "preprocess_ms": 12.1,
    "inference_ms": 633.3,
    "postprocess_ms": 0.4,
    "total_ms": 648.5
  },
  "regions": [
    {
      "id": "region-0001",
      "class": "bubble",
      "raw_class_id": 0,
      "confidence": 0.973,
      "bbox": { "x1": 465.43, "y1": 64.51, "x2": 749.35, "y2": 314.46 },
      "source_tile_id": "tile_0000_r000_c000",
      "model_id": "comic-text-bubble-rtdetr-v2-fp32",
      "model_revision": "4269a0e53d40419f4746e8b3e30ae7faef3a26c6",
      "parent_bubble_id": null,
      "association_confidence": null,
      "reading_order_index": null,
      "review_required": false,
      "review_reasons": []
    },
    {
      "id": "region-0002",
      "class": "text_in_bubble",
      "raw_class_id": 1,
      "confidence": 0.9464,
      "bbox": { "x1": 499.58, "y1": 122.06, "x2": 701.43, "y2": 218.57 },
      "source_tile_id": "tile_0000_r000_c000",
      "model_id": "comic-text-bubble-rtdetr-v2-fp32",
      "model_revision": "4269a0e53d40419f4746e8b3e30ae7faef3a26c6",
      "parent_bubble_id": "region-0001",
      "association_confidence": 1.0,
      "reading_order_index": 0,
      "review_required": false,
      "review_reasons": []
    }
  ]
}
```

## 3. Field Reference (`regions[]`)

| Field | Type | Description |
|-------|------|-------------|
| `id` | `string` | Stable per-result identifier (`region-0001`, ...). |
| `class` | `"bubble" \| "text_in_bubble" \| "free_text"` | Canonical semantic detection class. |
| `raw_class_id` | `int64` | Raw class index emitted by the ONNX model (`0`, `1`, `2`). |
| `confidence` | `f32` | Model detection score in `[0.0, 1.0]`. |
| `bbox` | `{ x1, y1, x2, y2 }` | Clipped original-image `xyxy` bounding box in `f64` pixels. |
| `source_tile_id` | `string \| null` | Originating tile ID (e.g., `tile_0000_r000_c000`). |
| `model_id` / `model_revision` | `string` | Provenance tying the region to the exact verified model artifact. |
| `parent_bubble_id` | `string \| null` | Associated `Bubble` region ID for `text_in_bubble` regions (`null` for bubbles and `free_text`). |
| `association_confidence` | `f32 \| null` | Overlap/containment confidence (`[0.0, 1.0]`) for the chosen `parent_bubble_id`. |
| `reading_order_index` | `usize \| null` | 0-based reading sequence across text regions (`null` for pure bubble containers). |
| `review_required` | `bool` | `true` for low-confidence review candidates, orphan `text_in_bubble`, or ambiguous parent links. |
| `review_reasons` | `string[]` | Machine-readable tags explaining why `review_required` is set. |
