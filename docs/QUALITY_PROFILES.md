# Quality Control Profiles

Three built-in profiles balance speed and inspection depth while locking all mandatory integrity checks across every profile:

## 1. `Hızlı Kontrol` (`fast`)
- Mandatory source identity verification (`integrity.source_identity`)
- Region/page mapping (`integrity.region_mapping`)
- Missing/empty translation & number/placeholder preservation
- Locked series/global glossary checks (`terminology.locked_glossary`)
- Exact cleaner pixel integrity & protected pixel checks (`cleaner.pixel_integrity`)
- Rust Cosmic Text overflow, clipping & Turkish glyph coverage (`typesetting.*`)
- Chapter completeness, slice coverage, and archive/manifest checksums (`publication.*`)
- **Zero AI inference overhead** (`semantic_verification` = `Skipped`, `secondary_ocr` = `Skipped`).

## 2. `Dengeli Kontrol` (`balanced`, default)
Includes everything in `Hızlı Kontrol`, plus:
- Detection anomaly, duplicate, bubble association & reading order heuristics
- Segmentation coverage, edge contact, dilation & fragmentation heuristics
- OCR script, repetition, length, truncation & confidence heuristics
- Residual source text suspicion & cleaner seam/discontinuity heuristics
- Local ink-surround WCAG text contrast heuristic
- Bounded AI-assisted semantic verification (up to 8 regions/page when an independent general-purpose local LLM is installed; honestly `Unavailable` otherwise)
- Correction candidate generation & publication quality checks

## 3. `Derin Kontrol` (`deep`)
Includes everything in `Dengeli Kontrol`, plus:
- Connected-component missed-text candidate detection (strictly `HeuristicSuspicion`, human review only, NEVER auto-cleaned)
- Controlled secondary OCR planning on suspicious/failed non-manual regions only (up to 8 regions/page; never overwrites manual OCR)
- Expanded semantic verification budget (up to 24 regions/page; never loads all models into VRAM simultaneously)
- Detailed publication comparison & character/context consistency checks
