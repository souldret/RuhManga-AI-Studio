# Watermark System (PNG & Turkish Text)

## 1. PNG Watermark Rendering

- **Premultiplied-Alpha Resampling**: Before Lanczos3 scaling, straight RGBA pixels are converted to premultiplied alpha, resized, and converted back to straight alpha. This prevents dark/white halos around semi-transparent edges.
- **Rotation**: Rotated layers are rasterized onto a `tiny-skia` premultiplied pixmap (`FilterQuality::Bilinear`) and tight-cropped to visible pixels without clipping.
- **Source-Over Compositing**: `composite_layer_onto_page` blends straight RGBA onto `Rgb8`, `Grayscale8`, or `Rgba8` pages using exact straight-alpha source-over equations while leaving every pixel outside the watermark bounding box untouched.

## 2. Text Watermark Rendering

- **No Duplicate Text Engine**: Text watermarks render exclusively through Task 009's `ruhmanga-typesetting` (`FontManager`, `cosmic-text`, `SwashCache`, `tiny-skia`) with bundled OFL Turkish-complete fonts.
- **Default Domain**: `DEFAULT_WATERMARK_TEXT = "ruhmanga.net"` (never `ruhmanga.com`).
- **Turkish Glyph Verification**: Characters `ç, ğ, ı, İ, ö, ş, ü, Ç, Ğ, Ö, Ş, Ü` are verified via `cmap` coverage; missing glyphs fail explicitly rather than rendering tofu boxes.
- **Typography Options**: Configurable font family, weight, explicit or auto-fit size, fill color, round stroke outline, drop shadow, letter spacing, opacity, and rotation.

## 3. Non-Duplication Guarantee

Watermarks are applied exclusively onto an in-memory copy of the clean Translated Master (never saved back onto the master). Re-exporting with a different watermark never produces a double watermark.
