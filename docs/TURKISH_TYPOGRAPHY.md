# Turkish Typography & Locale Rules (`turkish.rs`)

## 1. Mandatory Turkish Character Set

Every bundled starter font and glyph-coverage check (`ruhmanga fonts check --language turkish`) validates the full Turkish Latin alphabet and punctuation set:
- **Core Turkish characters**: `ç Ç ğ Ğ ı I i İ ö Ö ş Ş ü Ü`
- **Extended manga punctuation & system symbols**: `“ ” ‘ ’ … — – - + % / : ; ! ? . , ( ) [ ] 0-9`

## 2. Strict Turkish Case Conversion

Standard Rust `str::to_uppercase()` / `str::to_lowercase()` uses locale-independent Unicode default case mapping, which corrupts Turkish dotted/dotless `I`:
- Standard `to_uppercase("i")` produces ASCII `I` (WRONG in Turkish — must be `İ`).
- Standard `to_lowercase("I")` produces ASCII `i` (WRONG in Turkish — must be `ı`).

`ruhmanga-typesetting` enforces strict Turkish locale casing in `src/turkish.rs`:

| Input | `turkish_uppercase` | `turkish_lowercase` |
|---|---|---|
| `i` (U+0069) | `İ` (U+0130) | `i` (U+0069) |
| `ı` (U+0131) | `I` (U+0049) | `ı` (U+0131) |
| `İ` (U+0130) | `İ` (U+0130) | `i` (U+0069) |
| `I` (U+0049) | `I` (U+0049) | `ı` (U+0131) |
| `ç / ğ / ö / ş / ü` | `Ç / Ğ / Ö / Ş / Ü` | `ç / ğ / ö / ş / ü` |

### Verified Examples
- `"bir gün herkesten daha güçlü olacağım!"` -> `"BİR GÜN HERKESTEN DAHA GÜÇLÜ OLACAĞIM!"`
- `"IŞIĞIN GÜCÜNÜ HİSSEDİYORUM."` -> `"ışığın gücünü hissediyorum."`
- `"ÇEVİKLİK +15\nGÜÇ +20"` -> preserves digits, `+`, and explicit `\n` breaks untouched.

## 3. NFD Combining-Mark Normalization

Upstream OCR or translation outputs may contain decomposed sequences such as `I` + `U+0307` (`COMBINING DOT ABOVE`) or `c` + `U+0327` (`COMBINING CEDILLA`). `normalize_turkish_nfc` collapses all Turkish combining pairs (`I/i/c/C/g/G/o/O/s/S/u/U` + combining accents) into canonical NFC codepoints before shaping and `cmap` checks so diacritics never detach or shift horizontally during rasterization.

## 4. Text Completeness & Zero-Truncation Guarantee

- Word splitting uses `unicode_segmentation::UnicodeSegmentation::graphemes` so multi-byte Turkish letters and combining marks are never split mid-grapheme.
- After wrapping, `non_whitespace_content_matches(display_text, wrapped_joined)` verifies every single non-whitespace character of the Turkish translation survived layout. If a line cannot fit, the engine never truncates characters—it flags `overflow_detected = true` and triggers bounded retries or transactional cleaning rollback.
