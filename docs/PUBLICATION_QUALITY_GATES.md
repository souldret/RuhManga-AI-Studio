# Publication Quality Gates

`ruhmanga-quality` integrates directly with Task 016's `ruhmanga_publication::QualityGate` trait via `CentralizedPublicationQualityGate` as well as standalone CLI/UI verification (`ruhmanga quality verify-gate`).

## Gate Verdicts & CLI Exit Codes

| Status | Local Export Allowed | Auto Live Website Upload | CLI Exit Code | Meaning |
| --- | --- | --- | --- | --- |
| `ready` | Yes | **No** (always explicit) | `0` | All mandatory checks passed; no open blocking or major review items |
| `review_required` | Yes (with acknowledgement) | **No** | `2` | Technically valid; heuristic warnings or AI `ModelAssessment` items pending review |
| `incomplete` | No | **No** | `3` | Missing translated pages, incomplete upstream stages, or no quality report |
| `blocked` | No | **No** | `4` | One or more deterministic `Critical` technical violations or stale report |

## Mandatory Blocking Conditions (Non-Bypassable)
- Source image SHA-256 mismatch or missing original file
- Invalid region/page ID mapping or duplicate translation region
- Missing translated pages, wrong page order, or stale translated master revision
- Unauthorized pixel modification outside cleaning mask (`outside_mask_changed > 0`) or protected pixel violation
- Automatically erased source text without rendered Turkish text layer
- Text overflow/clipping or missing Turkish glyphs
- Invalid slice coverage, corrupted ZIP archive, or manifest checksum mismatch

## Separation of Local Export vs Live Website Publishing
`PublicationQualityGateDecision.auto_live_upload_authorized` is unconditionally `false`. Passing the quality gate authorizes clean local package preparation/export only and NEVER initiates automatic uploads to `ruhmanga.net`.
