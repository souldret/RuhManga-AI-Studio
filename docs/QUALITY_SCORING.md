# Quality Scoring & Check Coverage

## Optional Explainable Quality Index (`scoring.rs`)

`ruhmanga-quality` computes an optional, transparent `QualityIndexSummary` across 6 documented subcategories:

| Subcategory | Weight | Mapped Rules |
| --- | --- | --- |
| `OCR` | `0.15` | `detection.*`, `ocr.*` |
| `Translation` | `0.25` | `translation.*` |
| `Terminology` | `0.15` | `terminology.*` |
| `Cleaning` | `0.15` | `segmentation.*`, `cleaner.*` |
| `Typesetting` | `0.15` | `typesetting.*`, `visual.*` |
| `Publication` | `0.15` | `publication.*`, `integrity.*` |

### Formula
```text
penalty = (35 * critical + 12 * major + 4 * minor) / sqrt(max(1, region_count))
coverage_cap = 95.0 if category has unavailable checks else 100.0
category_index = clamp(coverage_cap - penalty, 0.0, coverage_cap)   // ONLY if checks_executed > 0
overall_index = weighted average over categories with checks_executed > 0
```

## Hard Epistemic Disclaimers
1. **Not Ground-Truth Accuracy**: A Quality Index of `95.0/100` does **NOT** mean "95% translation accuracy". It summarizes observed technical/heuristic findings only.
2. **No Phantom `100` Scores**: Any category with `checks_executed == 0` returns `index_0_to_100 = None` (NEVER defaulted to `100`).
3. **Critical Always Blocks**: Even if the numeric index is high, any active deterministic `Critical` violation keeps `blocked_by_critical = true` and locks the Publication Quality Gate.
4. **Honest Coverage Counts**: Every report exposes exact counts of `Passed`, `IssueFound`, `NotApplicable`, `Skipped`, `Unavailable`, and `Failed` checks.
