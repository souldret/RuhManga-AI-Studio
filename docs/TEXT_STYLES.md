# Text Styles, Contrast Analysis & Auto-Heuristics (`config.rs` & `balloon.rs`)

## 1. Built-In Style Presets (`StylePreset`)

`TextStyle::for_preset` provides 8 distinct, composable presets tailored for Turkish manga, manhwa, and webtoon lettering:

| Preset | Default Bundled Font | Weight / Slant | Case Transform | Default Stroke / Shadow / Rotation |
|---|---|---|---|---|
| `Dialogue` | `Balsamiq Sans` | Regular / Normal | `Preserve` | None |
| `Shout` | `Balsamiq Sans` | Bold / Normal | `TurkishUppercase` | White 2.0 px round stroke |
| `Thought` | `Balsamiq Sans` | Regular / Italic | `Preserve` | Soft opacity `0.94`, relaxed line spacing `1.22` |
| `Whisper` | `Balsamiq Sans` | Light / Italic | `Preserve` | Soft gray ink `[62,62,68]`, opacity `0.88`, wide tracking `0.5 px` |
| `Narration` | `Patrick Hand` | Regular / Normal | `Preserve` | Left-aligned (auto-centered inside curved oval bubbles) |
| `System` | `Roboto Condensed` | SemiBold / Normal | `TurkishUppercase` | 1.5 px dark stroke + subtle drop shadow |
| `Effect` | `Bangers` | Bold / Normal | `TurkishUppercase` | Red fill `[245,55,45]`, 3.5 px white stroke, drop shadow, `-6.0°` rotation |
| `Custom` | User-specified | Custom | Custom | Full override via config / CLI flags |

## 2. Heuristic Style Classification (`choose_region_style`)

When `auto_style_heuristics = true` (default; disable via `--no-auto-style`):
- Stat/system keywords (`HP`, `MP`, `XP`, `SEVİYE`, `LV`, `GÜÇ +`, `ÇEVİKLİK`, `[...]`, `SİSTEM`) -> `StylePreset::System`.
- Free-text regions (`class == "text_free"`) -> `StylePreset::Effect` (or `Narration` for longer prose).
- Emphatic exclamation / uppercase dialogue (`!`, `?!`, all-caps short burst) -> `StylePreset::Shout`.
- Parenthetical/ellipsis inner monologue -> `StylePreset::Thought`.
- All other bubbles -> `config.default_style`.

Every heuristic selection records its exact rationale in `TextLayer.style_heuristic_note`.

## 3. Background Color & WCAG 2.1 Contrast Analysis

`analyze_region_colors` samples pixels inside the cleaned region bounds:
- Computes mean luminance and picks crisp dark ink (`[18, 18, 22]`) on light backgrounds (`luma >= 128`) or crisp off-white ink (`[248, 248, 250]`) on dark backgrounds/system windows (`luma < 128`).
- Computes real WCAG 2.1 relative luminance contrast ratio (`wcag_contrast_ratio`).
- If contrast falls below `min_contrast_ratio` (default `3.5`) or background variance is high (complex artwork/gradient behind free text) and `auto_contrast_stroke = true`, automatically enables an opposing-luminance `2.0 px` contrast outline; otherwise flags `TypesettingReviewReason::LowContrast`.
