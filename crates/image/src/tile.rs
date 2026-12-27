//! Memory-efficient smart tiling planner, sequential tile extractor, and secure manifest I/O.
//!
//! `TilePlan` stores lightweight metadata only — it never materializes all tile image
//! buffers in memory simultaneously. Each tile carries a disjoint `ownership_rect`
//! derived from overlap midpoints so deterministic stitching covers 100% of pixels
//! with zero uncontrolled overwrites.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::buffer::{ImageBuffer, ImageView, PixelFormat};
use crate::encode::{OutputFormat, PngCompression, SaveOptions, save_image_file};
use crate::error::{ImageError, ImageResult};
use crate::geometry::{CropBoundsPolicy, ImageSize, PixelRect};
use crate::limits::{ImageLimits, MemoryEstimate};
use crate::transform::SpatialTransform;

/// Current JSON tile manifest schema version.
pub const TILE_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Supported tiling layout strategies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TilingMode {
    /// Emit the entire image as a single tile without splitting.
    Single,
    /// Split vertically along the Y axis (ideal for long webtoons / manhwa strips).
    #[default]
    Vertical,
    /// Split along both X and Y axes for very wide or high-resolution pages.
    Grid2D,
}

/// Configuration for building a `TilePlan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileConfig {
    pub mode: TilingMode,
    pub max_tile_width: u32,
    pub max_tile_height: u32,
    pub overlap_x: u32,
    pub overlap_y: u32,
}

impl Default for TileConfig {
    fn default() -> Self {
        Self {
            mode: TilingMode::Vertical,
            max_tile_width: 1080,
            max_tile_height: 2048,
            overlap_x: 0,
            overlap_y: 256,
        }
    }
}

/// Overlap extent (in pixels) on each edge of a tile relative to adjacent tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TileOverlap {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

/// Lightweight metadata describing one tile in a `TilePlan`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileSpec {
    pub id: String,
    pub index: usize,
    pub row: usize,
    pub col: usize,
    /// Region extracted from the source image in source coordinates.
    pub source_rect: PixelRect,
    /// Local dimensions of this tile (`source_rect.size()`).
    pub tile_size: ImageSize,
    /// Valid content rectangle inside tile-local coordinates (`[0, w) × [0, h)`).
    pub content_rect: PixelRect,
    /// Disjoint region in source coordinates that this tile owns during deterministic stitching.
    pub ownership_rect: PixelRect,
    /// Equivalent ownership region expressed in tile-local coordinates.
    pub ownership_local_rect: PixelRect,
    /// Pixel overlap with neighboring tiles on each side.
    pub overlap: TileOverlap,
    /// Forward coordinate transform: source image -> tile-local coordinates.
    pub source_to_tile: SpatialTransform,
    /// Inverse coordinate transform: tile-local -> source image coordinates.
    pub tile_to_source: SpatialTransform,
}

/// Lightweight tile execution plan (no image pixel buffers stored).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TilePlan {
    pub source_size: ImageSize,
    pub config: TileConfig,
    pub rows: usize,
    pub cols: usize,
    pub tiles: Vec<TileSpec>,
    pub memory_estimate: MemoryEstimate,
}

impl TilePlan {
    /// Plans deterministic tiles covering `source_size` under `config` and `limits`.
    pub fn build(
        source_size: ImageSize,
        bytes_per_pixel: u32,
        config: TileConfig,
        limits: &ImageLimits,
    ) -> ImageResult<Self> {
        validate_tile_config(config)?;

        let (x_ranges, y_ranges) = match config.mode {
            TilingMode::Single => (
                vec![(0, source_size.width())],
                vec![(0, source_size.height())],
            ),
            TilingMode::Vertical => (
                vec![(0, source_size.width())],
                plan_1d_intervals(
                    source_size.height(),
                    config.max_tile_height,
                    config.overlap_y,
                )?,
            ),
            TilingMode::Grid2D => (
                plan_1d_intervals(source_size.width(), config.max_tile_width, config.overlap_x)?,
                plan_1d_intervals(
                    source_size.height(),
                    config.max_tile_height,
                    config.overlap_y,
                )?,
            ),
        };

        let x_owners = compute_1d_ownership(&x_ranges, source_size.width())?;
        let y_owners = compute_1d_ownership(&y_ranges, source_size.height())?;

        let rows = y_ranges.len();
        let cols = x_ranges.len();
        let tile_count = rows
            .checked_mul(cols)
            .ok_or(ImageError::ArithmeticOverflow {
                context: "tile_count rows * cols",
            })?;
        limits.validate_tile_count(tile_count)?;

        let mut tiles = Vec::with_capacity(tile_count);
        let mut max_tw = 1_u32;
        let mut max_th = 1_u32;

        for (row, &(y0, y1)) in y_ranges.iter().enumerate() {
            let (own_y0, own_y1) = y_owners[row];
            let ov_top = if row > 0 {
                y_ranges[row - 1].1.saturating_sub(y0)
            } else {
                0
            };
            let ov_bottom = if row + 1 < rows {
                y1.saturating_sub(y_ranges[row + 1].0)
            } else {
                0
            };

            for (col, &(x0, x1)) in x_ranges.iter().enumerate() {
                let (own_x0, own_x1) = x_owners[col];
                let ov_left = if col > 0 {
                    x_ranges[col - 1].1.saturating_sub(x0)
                } else {
                    0
                };
                let ov_right = if col + 1 < cols {
                    x1.saturating_sub(x_ranges[col + 1].0)
                } else {
                    0
                };

                let index = tiles.len();
                let source_rect = PixelRect::from_edges(x0, y0, x1, y1)?;
                let tile_size = source_rect.size();
                max_tw = max_tw.max(tile_size.width());
                max_th = max_th.max(tile_size.height());

                let content_rect = tile_size.full_rect();
                let ownership_rect = PixelRect::from_edges(own_x0, own_y0, own_x1, own_y1)?;
                let ownership_local_rect =
                    PixelRect::from_edges(own_x0 - x0, own_y0 - y0, own_x1 - x0, own_y1 - y0)?;

                let source_to_tile = SpatialTransform::into_crop_local(x0, y0)?;
                let tile_to_source = source_to_tile.inverse()?;

                tiles.push(TileSpec {
                    id: format!("tile_{index:04}_r{row:03}_c{col:03}"),
                    index,
                    row,
                    col,
                    source_rect,
                    tile_size,
                    content_rect,
                    ownership_rect,
                    ownership_local_rect,
                    overlap: TileOverlap {
                        left: ov_left,
                        right: ov_right,
                        top: ov_top,
                        bottom: ov_bottom,
                    },
                    source_to_tile,
                    tile_to_source,
                });
            }
        }

        let max_tile_size = ImageSize::new(max_tw, max_th)?;
        let memory_estimate =
            MemoryEstimate::for_tiling(source_size, max_tile_size, bytes_per_pixel, true)?;
        limits.validate_temporary_bytes(memory_estimate.estimated_temporary_bytes)?;

        Ok(Self {
            source_size,
            config,
            rows,
            cols,
            tiles,
            memory_estimate,
        })
    }

    /// Borrows a zero-copy view of tile `index` directly from `source`.
    pub fn view_tile<'a>(
        &self,
        source: &'a ImageBuffer,
        index: usize,
    ) -> ImageResult<ImageView<'a>> {
        self.verify_source_size(source)?;
        let spec = self
            .tiles
            .get(index)
            .ok_or_else(|| ImageError::OutOfBounds {
                detail: format!("tile index {index} out of range (len={})", self.tiles.len()),
            })?;
        source.view_rect(spec.source_rect, CropBoundsPolicy::Strict)
    }

    /// Extracts a single contiguous `ImageBuffer` for tile `index`.
    pub fn extract_tile(&self, source: &ImageBuffer, index: usize) -> ImageResult<ImageBuffer> {
        let view = self.view_tile(source, index)?;
        view.to_owned_buffer()
    }

    /// Returns a lazy iterator yielding one borrowed `ImageView` at a time.
    pub fn iter_views<'a>(
        &'a self,
        source: &'a ImageBuffer,
    ) -> ImageResult<impl Iterator<Item = (&'a TileSpec, ImageView<'a>)> + 'a> {
        self.verify_source_size(source)?;
        Ok(self.tiles.iter().filter_map(move |spec| {
            source
                .view_rect(spec.source_rect, CropBoundsPolicy::Strict)
                .ok()
                .map(|view| (spec, view))
        }))
    }

    fn verify_source_size(&self, source: &ImageBuffer) -> ImageResult<()> {
        if source.size() != self.source_size {
            return Err(ImageError::DimensionMismatch {
                detail: format!(
                    "source image {}x{} does not match tile plan {}x{}",
                    source.width(),
                    source.height(),
                    self.source_size.width(),
                    self.source_size.height()
                ),
            });
        }
        Ok(())
    }
}

/// On-disk tile manifest entry pairing a `TileSpec` with its relative filename.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileManifestEntry {
    pub file: String,
    pub spec: TileSpec,
}

/// Versioned JSON manifest persisted alongside extracted tile files for safe stitching.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileManifest {
    pub schema_version: u32,
    pub source_size: ImageSize,
    pub pixel_format: PixelFormat,
    pub config: TileConfig,
    pub rows: usize,
    pub cols: usize,
    pub tiles: Vec<TileManifestEntry>,
}

/// Extracts tiles one-by-one into `output_dir` (never keeping all tiles in RAM at once)
/// and writes a versioned `manifest.json`.
pub fn extract_tiles_to_dir(
    source: &ImageBuffer,
    plan: &TilePlan,
    output_dir: &Path,
    overwrite: bool,
    limits: &ImageLimits,
) -> ImageResult<(PathBuf, TileManifest)> {
    plan.verify_source_size(source)?;

    if !output_dir.exists() {
        std::fs::create_dir_all(output_dir).map_err(|err| ImageError::io(output_dir, err))?;
    }

    let manifest_path = output_dir.join("manifest.json");
    if manifest_path.exists() && !overwrite {
        return Err(ImageError::ExistingOutput {
            path: manifest_path,
        });
    }

    let save_opts = SaveOptions::new(OutputFormat::Png {
        compression: PngCompression::Fast,
    })
    .with_overwrite(overwrite);

    let mut entries = Vec::with_capacity(plan.tiles.len());
    for spec in &plan.tiles {
        let filename = format!("{}.png", spec.id);
        let tile_path = output_dir.join(&filename);
        // Extract single tile, write immediately, and drop buffer before next tile.
        let tile_buf = plan.extract_tile(source, spec.index)?;
        save_image_file(&tile_buf, &tile_path, None, &save_opts, limits)?;
        entries.push(TileManifestEntry {
            file: filename,
            spec: spec.clone(),
        });
    }

    let manifest = TileManifest {
        schema_version: TILE_MANIFEST_SCHEMA_VERSION,
        source_size: plan.source_size,
        pixel_format: source.format(),
        config: plan.config,
        rows: plan.rows,
        cols: plan.cols,
        tiles: entries,
    };

    let json =
        serde_json::to_string_pretty(&manifest).map_err(|err| ImageError::InvalidManifest {
            detail: format!("failed to serialize tile manifest: {err}"),
        })?;
    std::fs::write(&manifest_path, json).map_err(|err| ImageError::io(&manifest_path, err))?;

    Ok((manifest_path, manifest))
}

/// Loads and strictly validates a `TileManifest` as untrusted input.
///
/// Rejects unsupported schema versions, duplicate tile IDs/indices, invalid tile
/// rectangles, path traversal (`..`), absolute paths, and files escaping `manifest_path`'s directory.
pub fn load_and_validate_manifest(
    manifest_path: &Path,
    limits: &ImageLimits,
) -> ImageResult<(TileManifest, Vec<PathBuf>)> {
    if !manifest_path.is_file() {
        return Err(ImageError::FileNotFound {
            path: manifest_path.to_path_buf(),
        });
    }

    let raw =
        std::fs::read_to_string(manifest_path).map_err(|err| ImageError::io(manifest_path, err))?;
    let manifest: TileManifest =
        serde_json::from_str(&raw).map_err(|err| ImageError::InvalidManifest {
            detail: format!("malformed manifest JSON: {err}"),
        })?;

    if manifest.schema_version != TILE_MANIFEST_SCHEMA_VERSION {
        return Err(ImageError::InvalidManifest {
            detail: format!(
                "unsupported manifest schema_version {}; expected {}",
                manifest.schema_version, TILE_MANIFEST_SCHEMA_VERSION
            ),
        });
    }

    limits.validate_dimensions(
        manifest.source_size,
        manifest.pixel_format.bytes_per_pixel(),
    )?;
    limits.validate_tile_count(manifest.tiles.len())?;

    if manifest.tiles.is_empty() {
        return Err(ImageError::InvalidManifest {
            detail: "manifest contains zero tiles".to_owned(),
        });
    }

    let root_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canonical_root =
        std::fs::canonicalize(root_dir).map_err(|err| ImageError::io(root_dir, err))?;

    let mut seen_ids = HashSet::with_capacity(manifest.tiles.len());
    let mut seen_indices = HashSet::with_capacity(manifest.tiles.len());
    let mut resolved_paths = Vec::with_capacity(manifest.tiles.len());

    for entry in &manifest.tiles {
        if !seen_ids.insert(entry.spec.id.clone()) {
            return Err(ImageError::InvalidManifest {
                detail: format!("duplicate tile id `{}` in manifest", entry.spec.id),
            });
        }
        if !seen_indices.insert(entry.spec.index) {
            return Err(ImageError::InvalidManifest {
                detail: format!("duplicate tile index {} in manifest", entry.spec.index),
            });
        }
        if !entry.spec.source_rect.is_within(manifest.source_size) {
            return Err(ImageError::InvalidManifest {
                detail: format!(
                    "tile `{}` source_rect exceeds manifest source_size",
                    entry.spec.id
                ),
            });
        }
        if !entry.spec.ownership_rect.is_within(manifest.source_size) {
            return Err(ImageError::InvalidManifest {
                detail: format!(
                    "tile `{}` ownership_rect exceeds manifest source_size",
                    entry.spec.id
                ),
            });
        }

        let safe_path = resolve_safe_tile_path(&canonical_root, &entry.file)?;
        resolved_paths.push(safe_path);
    }

    Ok((manifest, resolved_paths))
}

/// Validates a relative tile filename from an untrusted manifest against traversal escapes.
pub fn resolve_safe_tile_path(canonical_root: &Path, relative_file: &str) -> ImageResult<PathBuf> {
    if relative_file.trim().is_empty() || relative_file.contains('\0') {
        return Err(ImageError::PathTraversal {
            path: PathBuf::from(relative_file),
        });
    }

    let rel = Path::new(relative_file);
    if rel.is_absolute() {
        return Err(ImageError::PathTraversal {
            path: rel.to_path_buf(),
        });
    }

    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ImageError::PathTraversal {
                    path: rel.to_path_buf(),
                });
            }
        }
    }

    let candidate = canonical_root.join(rel);
    if !candidate.exists() {
        return Err(ImageError::FileNotFound { path: candidate });
    }
    let canonical_candidate =
        std::fs::canonicalize(&candidate).map_err(|err| ImageError::io(&candidate, err))?;
    if !canonical_candidate.starts_with(canonical_root) {
        return Err(ImageError::PathTraversal {
            path: rel.to_path_buf(),
        });
    }
    Ok(canonical_candidate)
}

fn validate_tile_config(config: TileConfig) -> ImageResult<()> {
    if config.max_tile_width == 0 || config.max_tile_height == 0 {
        return Err(ImageError::InvalidConfig {
            detail: format!(
                "tile dimensions must be > 0, got {}x{}",
                config.max_tile_width, config.max_tile_height
            ),
        });
    }
    if matches!(config.mode, TilingMode::Grid2D) && config.overlap_x >= config.max_tile_width {
        return Err(ImageError::InvalidConfig {
            detail: format!(
                "overlap_x ({}) must be strictly less than max_tile_width ({}) to prevent zero stride",
                config.overlap_x, config.max_tile_width
            ),
        });
    }
    if matches!(config.mode, TilingMode::Vertical | TilingMode::Grid2D)
        && config.overlap_y >= config.max_tile_height
    {
        return Err(ImageError::InvalidConfig {
            detail: format!(
                "overlap_y ({}) must be strictly less than max_tile_height ({}) to prevent zero stride",
                config.overlap_y, config.max_tile_height
            ),
        });
    }
    Ok(())
}

/// Splits a 1D span `[0, total)` into overlapping half-open intervals `[start, end)`.
///
/// Guarantees:
/// - Full coverage of `[0, total)` with no gaps and no out-of-bounds intervals.
/// - Strictly advancing start positions (zero-stride infinite loops impossible).
/// - No duplicate or empty intervals.
fn plan_1d_intervals(total: u32, max_tile: u32, overlap: u32) -> ImageResult<Vec<(u32, u32)>> {
    if total == 0 || max_tile == 0 {
        return Err(ImageError::InvalidConfig {
            detail: "total length and max_tile must be > 0".to_owned(),
        });
    }
    if total <= max_tile {
        return Ok(vec![(0, total)]);
    }
    if overlap >= max_tile {
        return Err(ImageError::InvalidConfig {
            detail: format!("overlap ({overlap}) must be < max_tile ({max_tile})"),
        });
    }

    let stride = max_tile - overlap;
    let mut intervals = Vec::new();
    let mut start = 0_u32;

    loop {
        let end = start.saturating_add(max_tile).min(total);
        intervals.push((start, end));
        if end >= total {
            break;
        }
        let next_start = start
            .checked_add(stride)
            .ok_or(ImageError::ArithmeticOverflow {
                context: "plan_1d_intervals next_start",
            })?;
        // Snap the final tile back only when remaining tail is smaller than overlap,
        // avoiding redundant tiny tail tiles while maintaining full overlap context.
        if next_start >= total {
            break;
        }
        start = next_start;
    }

    Ok(intervals)
}

/// Computes strictly disjoint 1D ownership intervals `[own_start, own_end)` partitioning `[0, total)`.
fn compute_1d_ownership(intervals: &[(u32, u32)], total: u32) -> ImageResult<Vec<(u32, u32)>> {
    if intervals.is_empty() {
        return Err(ImageError::InvalidConfig {
            detail: "cannot compute ownership for empty interval list".to_owned(),
        });
    }
    if intervals.len() == 1 {
        return Ok(vec![(0, total)]);
    }

    let mut cut_points = Vec::with_capacity(intervals.len() - 1);
    for pair in intervals.windows(2) {
        let (_, prev_end) = pair[0];
        let (next_start, _) = pair[1];
        if next_start > prev_end {
            return Err(ImageError::InvalidConfig {
                detail: format!("gap detected between tile intervals {prev_end} and {next_start}"),
            });
        }
        // Midpoint inside the overlap zone [next_start, prev_end].
        let mid = next_start + (prev_end - next_start) / 2;
        cut_points.push(mid);
    }

    let mut ownership = Vec::with_capacity(intervals.len());
    for i in 0..intervals.len() {
        let own_start = if i == 0 { 0 } else { cut_points[i - 1] };
        let own_end = if i + 1 == intervals.len() {
            total
        } else {
            cut_points[i]
        };
        if own_end <= own_start {
            return Err(ImageError::InvalidConfig {
                detail: format!(
                    "degenerate ownership interval [{own_start}, {own_end}) at tile {i}"
                ),
            });
        }
        ownership.push((own_start, own_end));
    }

    Ok(ownership)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_1080x12000_vertical_tiles_with_exact_disjoint_coverage() -> ImageResult<()> {
        let limits = ImageLimits::default();
        let cfg = TileConfig {
            mode: TilingMode::Vertical,
            max_tile_width: 1080,
            max_tile_height: 2048,
            overlap_x: 0,
            overlap_y: 256,
        };
        let size = ImageSize::new(1080, 12_000)?;
        let plan = TilePlan::build(size, 3, cfg, &limits)?;

        assert_eq!(plan.cols, 1);
        assert!(plan.rows > 1);
        assert_eq!(
            plan.tiles[0].source_rect,
            PixelRect::from_edges(0, 0, 1080, 2048)?
        );
        assert_eq!(
            plan.tiles[1].source_rect,
            PixelRect::from_edges(0, 1792, 1080, 3840)?
        );

        // Sum of ownership areas must equal exact source image pixel count.
        let owned_area: u64 = plan.tiles.iter().map(|t| t.ownership_rect.area()).sum();
        assert_eq!(owned_area, size.pixel_count()?);
        Ok(())
    }

    #[test]
    fn rejects_invalid_overlap_and_path_traversal() -> ImageResult<()> {
        let limits = ImageLimits::default();
        let bad = TileConfig {
            mode: TilingMode::Vertical,
            max_tile_width: 1080,
            max_tile_height: 256,
            overlap_x: 0,
            overlap_y: 256,
        };
        assert!(TilePlan::build(ImageSize::new(1080, 2000)?, 3, bad, &limits).is_err());

        let root = std::env::temp_dir();
        assert!(matches!(
            resolve_safe_tile_path(&root, "../escape.png"),
            Err(ImageError::PathTraversal { .. })
        ));
        assert!(matches!(
            resolve_safe_tile_path(&root, r"C:\Windows\win.ini"),
            Err(ImageError::PathTraversal { .. })
        ));
        Ok(())
    }
}
