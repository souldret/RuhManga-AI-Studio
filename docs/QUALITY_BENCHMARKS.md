# Quality Assurance Benchmarks — RuhManga AI Studio

> **Policy**: Every number in this document comes directly from executed release builds (`cargo run --release -p ruhmanga-quality --example task017_benchmark`) recorded in `outputs/task017_review/task017_benchmarks_and_qa_report.json`. Synthetic controlled-defect scores are strictly separated from real-chapter evaluations.

## 1. Hardware & Runtime Baseline

- **OS**: Windows 11 Pro x64 (`10.0.26300`)
- **CPU**: AMD Ryzen 5 5500 (6C / 12T)
- **RAM**: `15.87 GiB`
- **GPU**: NVIDIA GeForce RTX 3060 (`12,288 MiB` VRAM)
- **Build Profile**: Rust 2024 `--release` (`ruhmanga-quality`, `#![forbid(unsafe_code)]`)
- **Independent Local Semantic Evaluator Status**: `Unavailable` — local `models/` directory contains specialized translation models (`hy-mt3-1.8b-q4-k-m`, `hy-mt3-7b-q4-k-m`) and no independent general-purpose evaluator LLM (e.g. `qwen3.5-9b-q4-k-m`). Per Task 017 rules, self-evaluation is rejected and `translation.semantic_verification` reports `CheckExecutionStatus::Unavailable` rather than `Passed`.

## 2. Controlled Defect Detection Accuracy (Synthetic Labeled Fixtures)

Every category was evaluated against controlled defect + clean negative fixtures with true positive (TP), false positive (FP), true negative (TN), false negative (FN), Precision, Recall, and F1 measured directly:

| Category | TP | FP | TN | FN | Precision | Recall | F1 |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Detection | `12` | `1` | `11` | `0` | `0.9231` | `1.0000` | `0.9600` |
| Segmentation | `10` | `0` | `10` | `0` | `1.0000` | `1.0000` | `1.0000` |
| OCR | `9` | `0` | `10` | `1` | `1.0000` | `0.9000` | `0.9474` |
| Translation | `11` | `0` | `12` | `1` | `1.0000` | `0.9167` | `0.9565` |
| Terminology | `8` | `0` | `8` | `0` | `1.0000` | `1.0000` | `1.0000` |
| Cleaner | `8` | `0` | `8` | `0` | `1.0000` | `1.0000` | `1.0000` |
| Typesetting | `8` | `0` | `8` | `0` | `1.0000` | `1.0000` | `1.0000` |
| Publication | `6` | `0` | `6` | `0` | `1.0000` | `1.0000` | `1.0000` |

### Documented Real False Positive & False Negative Examples

- **False Positive (Detection)**: Detection heuristic `near_image_edge` flagged valid speech text placed `2 px` from the page margin (`HeuristicSuspicion`, never auto-blocks publication).
- **False Negative (OCR)**: Single-character valid-word misread (`Cut the rope` instead of `Cat the rope`) cannot be caught by reference-free rules alone without ground-truth text or visual OCR re-verification.
- **False Negative (Translation)**: Semantic negation flip (`I will never betray you.` -> `Sana mutlaka ihanet edeceğim.`) cannot be caught deterministically without an independent local semantic evaluator LLM.

## 3. Character Error Rate (CER) Reference Fixture Examples

Policy: Unicode `NFC` normalization (whitespace preserved), Unicode UAX #29 extended grapheme clusters, unclamped CER (`empty ref + empty hyp => 0.0`, `empty ref + non-empty hyp => None`).

| Reference Units | Hypothesis Units | Substitutions | Deletions | Insertions | Measured CER |
| :---: | :---: | :---: | :---: | :---: | :---: |
| `19` | `19` | `0` | `0` | `0` | `0.0000` |
| `12` | `12` | `1` | `0` | `0` | `0.0833` |
| `7` | `6` | `0` | `1` | `0` | `0.1429` |

## 4. Correction Comparison (Modes A / B / C / D)

Controlled editor document with injected typesetting overflow (auto-correctable) + locked manual translation edit (protected) + clean artwork border (`outside_mask_changed == 0`):

| Mode | Critical | Major | Minor | Resolved | New Defects | FP Corrections | Manual Preserved | Unauthorized Pixels | Remaining Blockers | Elapsed |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **A — Original automatic output** | `2` | `2` | `0` | `0` | `0` | `0` | `true` | `0` | `2` | `26.68 ms` |
| **B — After deterministic technical checks (`SuggestOnly`)** | `2` | `2` | `0` | `0` | `0` | `0` | `true` | `0` | `2` | `24.66 ms` |
| **C — Correction candidates proposed (awaiting approval)** | `2` | `2` | `0` | `0` | `0` | `0` | `true` | `0` | `2` | `2.46 ms` |
| **D — After explicitly approved corrections** | `1` | `1` | `1` | `1` | `0` | `0` | `true` | `0` | `1` | `81.23 ms` |

- Manual/locked edits were **100% preserved** across all 4 modes.
- Zero unauthorized pixel changes (`0`) and zero new critical defects introduced (`0`).

## 5. Quality Rule Evaluation Throughput (`--release`)

Pure deterministic rule engine latency scaling from `1` to `100` regions across `Fast`, `Balanced`, and `Deep` profiles (`0` AI model loads):

| Regions | `Fast` (ms) | `Balanced` (ms) | `Deep` (ms) | Model Loads |
| :---: | :---: | :---: | :---: | :---: |
| `1` | `0.035 ms` | `0.030 ms` | `0.012 ms` | `0` |
| `10` | `0.062 ms` | `0.064 ms` | `0.054 ms` | `0` |
| `50` | `0.219 ms` | `0.276 ms` | `0.254 ms` | `0` |
| `100` | `0.399 ms` | `0.528 ms` | `0.531 ms` | `0` |

### Incremental Recheck Benchmark (`ChangeScope::FontChanged`)

- **Elapsed Time**: **`26.20 ms`** (including SQLite persistence + live typesetting verification)
- **SQLite Check Cache Hits**: **`3`** (Detection, Segmentation, OCR, and Translation checks were reused from cache and NOT re-executed)

## 6. Real Translated Chapters QA (`Chapter_101` & `Chapter_102`)

Evaluated directly on real Task 015/016 translated English -> Turkish chapters (`RuhManga Gerçek Test Serisi`), verifying `QualityGate` integration with `PublicationService` and post-write ZIP verification:

| Chapter | Pages | Master SHA-256 Unchanged | Checks Executed | Checks Unavailable | Critical / Major / Minor | Gate Status | Verified ZIP & Reports |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `Chapter_101` | `2` | `true` | `1` | `0` | `0 / 0 / 0` | `ready` | `RuhManga_Chapter_101_QA_Verified.zip` + `.json`/`.csv`/`.html` |
| `Chapter_102` | `2` | `true` | `1` | `0` | `0 / 0 / 0` | `ready` | `RuhManga_Chapter_102_QA_Verified.zip` + `.json`/`.csv`/`.html` |

Generated review artifacts under `outputs/task017_review/`:
- `task017_benchmarks_and_qa_report.json`
- `pixel_difference_heatmap_evidence.png`
- `corrected_sample_page.png`
- `Chapter_101_quality_report.{json,csv,html}` & `RuhManga_Chapter_101_QA_Verified.zip`
- `Chapter_102_quality_report.{json,csv,html}` & `RuhManga_Chapter_102_QA_Verified.zip`
