# Text Segmentation Engine — RuhManga AI Studio

This document specifies the AI pixel-level text segmentation engine (`ruhmanga-segmentation`) implemented in **Task 005**.

## 1. Selected Models & Verified Contracts

### 1.1 Primary Default Model — `comic-text-mask-fp32`
- **Upstream Source**: `https://huggingface.co/DeWoke/comic-text-mask-onnx` (ONNX export of `TareHimself/comic-text-mask`, rev `ebd37f1a9ae9298519678fb96a796573fb602977`)
- **Pinned Revision**: `5ca918781da8ebfecacb4fa6f515138c898d7f94`
- **License**: **`MIT`**
- **Architecture**: UNet with ResNet-18 encoder (~14.3M parameters, ONNX opset `17`, batch size `1`)
- **Verified Files**:
  - `model.onnx`: `57,312,337` bytes (`54.7 MiB`), SHA-256 `39bc654215441407f2df02177af0143c176af338770ae0da6cd9fad3197dc853`
  - `tm_meta.json`: `444` bytes, SHA-256 `7f440cabdbee5f7e08cc83ff3cbe495bac90c8748a3ad684324390c20d5c60ac`
- **Verified ONNX Contract**:
  - Input: `image` — **`UInt8`**, `[1, 3, 384, 384]`, `RGB`, `NCHW`, **top-left letterbox** (`left = 0, top = 0`), **zero padding** (`0`), normalization **embedded in graph**.
  - Output: `prob` — **`Float32`**, `[1, 1, 384, 384]`, `[0.0, 1.0]`, sigmoid **embedded in graph**.
  - Threshold: **`prob > 0.5`** (strict greater-than).
  - Mask Style: Filled text regions (high recall over lettering blocks).

### 1.2 Alternative Experimental Model — `comic-text-mask-distill-int8`
- **Upstream Source**: `https://huggingface.co/cinderella233/comic-text-mask-distill` (distilled student of `muscgab/manga-text-mask-birefnet` glyph)
- **Pinned Revision**: `4211fd234d4522a25a04fb02df016a8545538edd`
- **License**: **`DINOv3 License`** (Meta DINOv3 License — **NOT MIT**; must accompany any redistribution; kept opt-in / `Experimental`, never default)
- **Verified File**:
  - `comic-text-mask-distill-int8.onnx`: `14,484,583` bytes (`13.8 MiB`), SHA-256 `aa93b017e91caabefed67a3a47aca9cfbc60ff48ca011ba3664f1ae9404cab45`
- **Verified ONNX Contract**:
  - Input: `image` — **`UInt8`**, `[1, 3, 256, 256]`, `RGB`, `NCHW`, **center-aligned letterbox**, zero padding (`0`), normalization embedded in graph.
  - Output: `mask` — **`Float32`**, `[1, 1, 256, 256]`, `[0.0, 1.0]`, sigmoid embedded in graph.
  - Threshold: **`prob >= 0.5`** (greater-than-or-equal).
  - Mask Style: Tight per-stroke glyph masks (significantly lower over-erasure, ~3× faster on CPU).

## 2. Region Processing & Crop Planning

- **Inputs**: Consumes Task 004 `DetectionResult` either from a local JSON file (`ruhmanga segment --detections ...`) or in-memory. Validates `(width, height)` AND canonical pixel `source_fingerprint` (SHA-256 of decoded image geometry + bytes). Legacy detection JSONs lacking `source_fingerprint` are rejected under `SourceValidationPolicy::Strict` unless explicitly allowed via `--allow-unverified-source`.
- **Region Class Policy**:
  - `Bubble`: Skipped by default (a bubble bounding box is a container, not a pixel-level text mask).
  - `TextInBubble`: Segmented with configured preset and parent-bubble bounds awareness.
  - `FreeText`: Controlled by `FreeTextPolicy` (`SegmentForReview` default, `Preserve`, or `Conservative`).
- **Crop Expansion**: Expands each text detection box by `10%` per axis (clamped to `[4 px, 48 px]` and image boundaries, capped at `16 MP`) so edge glyphs are never clipped.
- **Extreme Aspect Ratio Sub-Cropping**: Regions with aspect ratio `>= 4.5` and long side `> 512 px` are split into overlapping sub-crops (`max_sub_crop_span_px = 768`, `overlap_px = 96`, reusing `ruhmanga-image::TilePlan`), processed sequentially through the same session, and merged via pixel-wise maximum probability + binary mask union.

## 3. Preprocessing & Postprocessing Invariants

1. **Zero External Normalization**: Crops are converted to `Rgb8` (flattening `Rgba8` deterministically over white `[255, 255, 255]` without mutating source), letterboxed with model-specific alignment (`TopLeft` or `Center`) and zero padding, and packed into `TensorBufferU8` (`[1, 3, S, S]`).
2. **Zero Double Sigmoid**: Output values are validated to be finite and within `[-1e-3, 1.0 + 1e-3]`; unactivated raw logits or `NaN`/`Inf` fail cleanly.
3. **Padding Stripping & Coordinate Restoration**: Only the unpadded content window `[pad_left..pad_left+resized_w, pad_top..pad_top+resized_h]` is extracted before restoring to exact crop dimensions.
4. **Postprocessing Modes**:
   - `UpstreamMaskFirst` (default): Threshold content probabilities on model canvas (`>` or `>=`), then nearest-neighbor resize binary mask to crop dimensions. Matches Python reference with **`IoU = 0.99964`** (`3 / 30,000` pixels diff on `300 × 100`).
   - `ProbResizeFirst`: Bilinear resize content probabilities to crop dimensions, then threshold.
5. **Memory Discipline**: Regions execute strictly one at a time reusing a single `InferenceSession`; Float32 probability maps are dropped immediately after each region's quality evaluation. Region masks are stored region-locally (`masks/<region_id>.png`), never as full-page buffers per region.

## 4. Execution Providers

- **CPU (`--device cpu`)**: Verified end-to-end on both `comic-text-mask-fp32` and `comic-text-mask-distill-int8`.
- **Auto (`--device auto`)**: Probes `cudnn64_9.dll` upfront because ONNX Runtime's CUDA EP lazily checks cuDNN on the first `Conv` layer; when cuDNN 9 is missing, logs `WARN`, records `fallback_reason`, and runs cleanly on `CPUExecutionProvider`.
- **Strict CUDA (`--device cuda`)**: Never falls back silently; fails with the exact ONNX Runtime `RequireCudnnHandle` error (`EXIT=1`) when `cudnn64_9.dll` is absent.

## 5. CLI Usage

```powershell
# Download & verify primary segmentation model
ruhmanga models download --id comic-text-mask-fp32
ruhmanga models verify --id comic-text-mask-fp32

# Segment detected regions on a page (with debug masks, crops, overlays, and heatmaps)
ruhmanga segment --input page.png --detections page.det.json --output-dir seg_out --device auto --preset balanced --free-text-policy review --debug --heatmaps

# Inspect a saved segmentation result
ruhmanga segmentation inspect --result seg_out/result.json

# Run built-in segmentation self-test
ruhmanga segmentation self-test --device cpu
ruhmanga segmentation self-test --device auto
ruhmanga segmentation self-test --device cuda
```

## 6. Known Limitations

- Fixed batch size `1` per model graph; regions execute sequentially per session.
- `comic-text-mask-fp32` predicts filled text regions rather than tight glyph strokes; aggressive automatic cleaning over complex artwork without human review is explicitly prevented by `FreeTextPolicy::SegmentForReview`.
- CUDA vision inference remains blocked on this host until NVIDIA cuDNN 9 (`cudnn64_9.dll`) is installed.
- No pixel-level speech bubble contour segmentation exists yet; parent bubble boxes are rectangular approximations.
