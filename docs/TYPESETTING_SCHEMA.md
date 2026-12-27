# Typesetting JSON Schema (`schema_version = 1`)

`ruhmanga typeset` writes a deterministic, versioned JSON manifest (`result.json`) alongside `final.png` and `layers/*.png`.

## Top-Level Structure (`TypesettingResult`)

```json
{
  "schema_version": 1,
  "image": {
    "width": 800,
    "height": 1200,
    "pixel_format": "Rgb8",
    "source_image_fingerprint": "<64-char sha256 of canonical raw pixels>",
    "source_file_sha256": "<64-char sha256 of input file bytes>"
  },
  "config": { "...": "Full TypesettingConfig snapshot" },
  "statistics": {
    "total_regions": 5,
    "eligible_regions": 5,
    "rendered_layers": 5,
    "review_required_layers": 0,
    "preserved_regions": 0,
    "rolled_back_regions": 0,
    "failed_regions": 0,
    "committed_patches": 5,
    "rolled_back_patches": 0,
    "fallback_layers": 0,
    "total_retries": 0
  },
  "timing_ms": {
    "font_init_ms": 6.95,
    "authorization_ms": 5.21,
    "geometry_ms": 0.0,
    "layout_ms": 17.30,
    "rendering_ms": 8.17,
    "collision_and_qc_ms": 0.17,
    "rollback_and_composition_ms": 10.43,
    "encoding_and_io_ms": 173.28,
    "total_ms": 219.74
  },
  "pixel_integrity": {
    "total_pixels": 960000,
    "allowed_area_pixels": 63140,
    "changed_pixels_inside_allowed": 42137,
    "outside_allowed_changed_pixels": 0,
    "protected_pixels_changed": 0,
    "integrity_passed": true
  },
  "assets": {
    "final_image_path": "final.png",
    "cleaning_base_dir": "...",
    "safe_layout_overlay_path": "safe-layout-area.png",
    "line_layout_overlay_path": "line-layout-overlay.png",
    "rollback_overlay_path": "rollback-overlay.png",
    "difference_map_path": "difference-map.png"
  },
  "transaction_groups": [
    {
      "group_id": "tx-0001",
      "patch_ids": ["patch-cleaning-0001"],
      "layer_ids": ["text-layer-0001"],
      "committed": true,
      "reason": "all regions in transaction group rendered cleanly"
    }
  ],
  "committed_patches": [ "...CleanerPatchRef..." ],
  "rolled_back_patch_ids": [],
  "layers": [ "...TextLayer..." ]
}
```

## Security & Asset Path Rules

- Every relative path in `assets`, `committed_patches`, and `layers[*].layer_asset_path` is validated by `validate_safe_relative_asset_path` (rejects empty paths, absolute/drive paths, and `..` traversal) and canonicalized to stay inside its base directory before disk read.
- `schema_version` must equal `1`; unknown versions return `TypesettingError::InvalidUpstreamInput`.
- Upstream `DetectionResult`, `TranslationResult`, and `CleanerResult` must all match `source_image_fingerprint` and exact `(width, height)`.
