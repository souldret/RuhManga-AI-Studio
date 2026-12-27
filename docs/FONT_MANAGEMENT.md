# Font Management (`assets/fonts/` & `FontManager`)

## 1. Discovery Order & Sources

`FontManager::initialize(custom_fonts_dir, include_system_fonts)` loads fonts in deterministic priority order into a single reused `cosmic_text::FontSystem`:

1. **Bundled Starter Fonts** (`assets/fonts/` with `manifest.json` SHA-256 verification) — `FontSource::Bundled`.
2. **Local User-Imported Fonts** (`%LOCALAPPDATA%\RuhMangaAIStudio\fonts\` or `$XDG_DATA_HOME/ruhmanga-ai-studio/fonts/`) — `FontSource::UserImported`.
3. **Explicit Custom Directory** (`--fonts-dir <DIR>`) — `FontSource::CustomDirectory`.
4. **Windows System Fonts** (`--include-system-fonts`, optional) — `FontSource::System`. System fonts are **read-only**; RuhManga never modifies `C:\Windows\Fonts` or redistributes OS font binaries.

## 2. Bundled SIL OFL-1.1 Turkish-Complete Starter Font Pack

All bundled fonts were sourced from official `google/fonts` (`commit d50d12f162efc7bde4ce60f64b03949c56c9f317`), licensed under **SIL Open Font License 1.1** (verbatim `OFL-*.txt` files stored alongside the TTFs in `assets/fonts/`), and verified against every Turkish core character (`çÇğĞıIiİöÖşŞüÜ`) and punctuation/symbol set via `skrifa::FontRef::charmap()`:

| Family | File | Role | Size (B) | SHA-256 (prefix) | Turkish Core |
|---|---|---|---:|---|---|
| **Balsamiq Sans** | `BalsamiqSans-Regular.ttf` | Dialogue | 407,528 | `fcc9c00a9ad6e786` | 100% Complete |
| **Balsamiq Sans** | `BalsamiqSans-Bold.ttf` | Shout | 369,860 | `a3302bd8424e6a37` | 100% Complete |
| **Balsamiq Sans** | `BalsamiqSans-Italic.ttf` | Thought / Whisper | 379,924 | `0a287472035409f5` | 100% Complete |
| **Balsamiq Sans** | `BalsamiqSans-BoldItalic.ttf` | Shout Italic | 351,304 | `4999588a66defbf3` | 100% Complete |
| **Patrick Hand** | `PatrickHand-Regular.ttf` | Narration | 214,772 | `0f173b3e6cb6d1af` | 100% Complete |
| **Bangers** | `Bangers-Regular.ttf` | Effect / SFX | 93,148 | `4160a7311de93426` | 100% Complete |
| **Roboto Condensed** | `RobotoCondensed[wght].ttf` | System & Condensed Fallback | 371,616 | `dace262afcee68a5` | 100% Complete |

### Rejected Candidate Finding
During Phase B/F `cmap` auditing, **Comic Neue** (`ComicNeue-Regular/Bold/Italic.ttf`) was found to be **missing `ğ`, `Ğ`, and `İ`** and was explicitly rejected from the bundled Turkish starter pack.

## 3. Whole-Region Turkish Fallback Policy

Per-character mixed-font fallback inside a Turkish speech bubble causes visually jarring glyph weight/height jumps on `ğ`, `ş`, `İ`, or `ı`. `FontManager::resolve_font_for_region` therefore:
1. Checks every non-whitespace character of `display_text` against the requested font's real `cmap` table.
2. If any character is missing (or the requested family does not exist), switches the **entire region** to the highest-priority Turkish-complete fallback (`role default -> Balsamiq Sans -> Roboto Condensed -> Patrick Hand -> Arial -> Segoe UI`) and records `fallback_used = true` and `fallback_reason` in `FontSelection`.
3. Never silently emits `.notdef` tofu boxes as a clean result (`missing_glyph_count > 0` blocks commit and triggers rollback/review).

## 4. Corrupted Font Safety & Import

- Corrupted or truncated files in custom/user directories are validated via isolated `fontdb::Database` loading before registration and skipped with a warning without crashing.
- `ruhmanga fonts import --input <PATH>` validates extension (`.ttf`/`.otf`/`.ttc`), binary font structure, SHA-256 hash, and Turkish `cmap` coverage before copying into local user font storage.
