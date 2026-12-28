# Chapter-Start, Chapter-End & Credit Assets

## 1. Provenance Separation

Branding pages (`ChapterStart`, `ChapterEnd`, `TranslatorCredits`, `EditorCredits`, `Announcement`, `CreditPage`) carry distinct `PageType` values in `PublicationManifest` and are counted separately in `branding_image_count`. They never inflate `source_page_count`.

No translator, editor, or typesetter names are ever fabricated automatically; credits pages come strictly from user-supplied assets.

## 2. Chapter-End Placement Modes

| Mode | Behavior | Safety Rules |
|---|---|---|
| `Disabled` | Omitted | — |
| `AppendAsSeparatePage` (default) | Added as final sequential page after the last translated/sliced output | Zero modification to any manga page |
| `AppendToLastPage` | Concatenated vertically below the final translated page/slice | Never covers or crops top pixels; aspect-preserving width match optional; enforces both `max_appended_height_px` and real encoder max dimension (e.g. 16,383 px for WebP) |
