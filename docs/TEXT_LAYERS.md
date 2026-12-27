# Non-Destructive Text Layers & Incremental Editing (`layers/` & `update_single_layer`)

## 1. Layer Architecture

Every detected text region produces a persistent `TextLayer` record in `result.json` carrying full upstream lineage and editable typography state:
- **Lineage IDs**: `layer_id` (`text-layer-0001`), `source_detection_id`, `source_ocr_id`, `source_translation_id`, `source_cleaning_id`, `source_cleaning_patch_id`, `parent_bubble_id`, `source_image_fingerprint`.
- **Immutable vs Display Text**: `translation_text` preserves the original Turkish translation unmodified; `display_text` holds the cased/transformed rendered text.
- **Typography & Geometry**: `style` (`TextStyle`), `font` (`FontSelection` with SHA-256), `effective_fill_color`, `safe_area` (`SafeTextArea`), `layout` (`TextLayout` with every line's coordinates and baseline), `render_rect` (`TsRect`), `layer_order`, `visible`.
- **Compact Transparent Asset**: `layer_asset_path` (`layers/text-layer-0001.png`) stores a region-local straight-RGBA8 PNG (a few kilobytes each rather than full-page PNGs).

## 2. Deterministic Recomposition (`ruhmanga typesetting compose`)

Because the original image is never mutated and both committed cleaning patches (Task 008) and text layer PNGs (Task 009) are stored separately:

```text
Final Image = Immutable Original
            + Committed Cleaning Patches (from Task 008)
            + Visible Committed Text Layers (ordered by layer_order)
```

Running `ruhmanga typesetting compose --input original.png --typesetting result.json --output recomposed.png` reproduces `final.png` **bit-for-bit** (`SHA-256(final.png) == SHA-256(recomposed.png)` verified in E2E).

## 3. Incremental Single-Layer Editing (`ruhmanga typesetting update-layer`)

When a user or future desktop GUI edits a single layer's text, font family, font size, style preset, or visibility:
1. Only the target `layer_id` is re-shaped, re-fitted, and re-rasterized via `TypesettingEngine::update_single_layer`.
2. Unmodified sibling layer PNGs are copied directly without re-running `cosmic-text` or `tiny-skia`.
3. Upstream detection, segmentation, OCR, translation, and inpainting stages are **never re-run** and no AI models are loaded.
4. `final.png` is recomposed cleanly from the immutable original + committed patches + updated layers and re-verified (`outside_allowed_changed_pixels == 0`).

Measured release speedup on a 50-layer `1600×2400` page: **477.56 ms** incremental update vs **1,011.47 ms** full render (**2.12× faster**, including full PNG disk encoding & integrity check); on the real 5-bubble E2E page: **72.15 ms** engine time (`101.97 ms` CLI wall time).
