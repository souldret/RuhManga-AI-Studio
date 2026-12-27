# Smart Tiling & Deterministic Stitching — RuhManga AI Studio

Long vertical webtoons (`1080 × 10,000` to `1080 × 50,000+ px`) and wide high-resolution manga spreads cannot be fed directly into fixed-size neural networks without destructive downscaling. `ruhmanga-image` implements a lightweight, memory-bounded tiling planner and deterministic ownership-based stitcher.

## 1. Tiling Modes (`TilingMode`)

| Mode | Behavior | Primary Use |
|------|----------|-------------|
| `Single` | Emits one tile covering the entire source image. | Small standard manga pages fitting directly within model limits. |
| `Vertical` | Splits along the Y axis using `max_tile_height` and `overlap_y`. | Long manhwa / webtoon vertical strips (`1080 × 12,000` .. `50,000`). |
| `Grid2D` | Splits along both X and Y axes using `max_tile_width/height` and `overlap_x/y`. | Oversized two-page spreads or ultra-high-resolution artwork. |

## 2. Overlap, Stride & Safety Invariants

- Effective stride per axis: `stride = max_tile - overlap`.
- **Invariant**: `overlap < max_tile` is strictly enforced during planning, preventing zero-stride or infinite-loop tile plans.
- Tiles never exceed source dimensions; partial edge tiles are clipped cleanly to `[start, source_len)`.
- Total tile count is validated against `ImageLimits::max_tile_count` (default `512`).
- Ordering is strictly row-major (`tile_0000_r000_c000`, `tile_0001_r001_c000`, ...).

## 3. Deterministic Ownership-Based Stitching

When neighboring tiles overlap by `O` pixels (e.g., tile `i` ends at `e_i` and tile `i+1` starts at `s_{i+1}` with `s_{i+1} < e_i`):

1. The overlap zone `[s_{i+1}, e_i)` is split at its exact midpoint:
   ```text
   mid_i = s_{i+1} + (e_i - s_{i+1}) / 2
   ```
2. Tile `0` owns `[0, mid_0)`.
3. Middle tile `i` owns `[mid_{i-1}, mid_i)`.
4. Last tile `k-1` owns `[mid_{k-2}, total)`.

### Guarantees
- Every pixel `(x, y)` in `[0, W) × [0, H)` belongs to **exactly one** tile's `ownership_rect`.
- Overlap margins give future AI models full surrounding context while discarding noisy border predictions during stitching.
- Stitching output is **100% deterministic and order-independent** (placing tiles in forward, reverse, or shuffled order produces bit-identical results).
- No feathering/blending blur is introduced over sharp manga linework and text.
- Unmodified tile extraction + stitching guarantees **0 pixel differences** across `Rgb8`, `Rgba8`, and `Grayscale8`.
- `TileStitcher::place_masked_tile` supports mask-restricted compositing so future cleaner/inpainting models only overwrite pixels inside text masks.

## 4. Memory Behavior

- `TilePlan` holds **metadata only** (never image pixel buffers).
- `extract_tiles_to_dir` and `stitch_from_manifest` process **one tile at a time**, immediately dropping each tile buffer before advancing.
- `MemoryEstimate` reports calculated `source_buffer_bytes`, `estimated_single_tile_bytes`, `estimated_temporary_bytes`, `output_buffer_bytes`, and `estimated_total_working_bytes` (distinct from OS process RSS).
- Sequential extraction avoids simultaneous multi-tile RAM spikes and avoids CPU thread oversubscription with ONNX Runtime's future internal thread pools.

## 5. Tile Manifest Schema (`manifest.json`, v1)

```json
{
  "schema_version": 1,
  "source_size": { "width": 1080, "height": 12000 },
  "pixel_format": "rgb8",
  "config": {
    "mode": "vertical",
    "max_tile_width": 1080,
    "max_tile_height": 2048,
    "overlap_x": 0,
    "overlap_y": 256
  },
  "rows": 7,
  "cols": 1,
  "tiles": [
    {
      "file": "tile_0000_r000_c000.png",
      "spec": { "...": "id, index, row, col, source_rect, tile_size, ownership_rect, ownership_local_rect, overlap, transforms" }
    }
  ]
}
```

### Untrusted Manifest Security Validation
`load_and_validate_manifest` treats `manifest.json` as untrusted input:
- Rejects unsupported `schema_version` values.
- Rejects duplicate tile IDs/indices, missing tiles, out-of-bounds rectangles, and wrong tile dimensions.
- Rejects absolute paths, Windows drive/root prefixes, NUL bytes, and parent directory traversal (`..`), and verifies via `std::fs::canonicalize` that every tile path stays strictly within the manifest's directory.

## 6. Known Limitations

- Full source decoding in `image-rs` still requires the decoded source image in RAM (`154.5 MiB` for `1080 × 50,000` RGB8); true streaming partial decode is not supported.
- Cross-tile bounding-box deduplication and seam-crossing partial merging are implemented in `ruhmanga-detection` (`crates/detection/src/deduplication.rs`, Task 004), reusing `TilePlan` and sequential one-tile-at-a-time extraction from `ruhmanga-image`.

## 7. Measured Release Benchmarks (Task 003)

Collected on Windows 11 Pro x64, AMD Ryzen 5 5500 (6C/12T), 16 GiB RAM, Rust `1.99.0` (`--release`, vertical tiles `max_tile_height = 2048`, `overlap_y = 256`):

| Resolution | Tiles | Calc RGB8 | Tile Plan | Extract All (Seq) | Stitch Full | Measured Proc Mem |
|------------|-------|-----------|-----------|-------------------|-------------|-------------------|
| `1080 × 1920` | 1 | `5.9 MiB` | `0.0011 ms` | `1.56 ms` | `1.10 ms` | `20.8 MiB` |
| `2048 × 4096` | 3 | `24.0 MiB` | `0.0052 ms` | `7.17 ms` | `4.31 ms` | `45.4 MiB` |
| `1080 × 10000` | 6 | `30.9 MiB` | `0.0067 ms` | `9.88 ms` | `6.40 ms` | `47.3 MiB` |
| `1080 × 30000` | 17 | `92.7 MiB` | `0.0195 ms` | `35.88 ms` | `23.25 ms` | `109.1 MiB` |
| `1080 × 50000` | 28 | `154.5 MiB` | `0.0387 ms` | `54.01 ms` | `35.81 ms` | `170.9 MiB` |
