//! Deterministic ownership-based tile stitching with strict coverage, dimension,
//! missing-tile, and duplicate-tile validation.

use std::path::Path;

use crate::buffer::{ImageBuffer, PixelFormat};
use crate::decode::decode_image_file;
use crate::error::{ImageError, ImageResult};
use crate::geometry::ImageSize;
use crate::limits::ImageLimits;
use crate::mask::{MaskBuffer, composite_with_mask};
use crate::tile::{TilePlan, TileSpec, load_and_validate_manifest};

/// Accumulates processed tiles into a single full-resolution output canvas using
/// disjoint per-tile `ownership_rect` regions.
///
/// Output pixels are independent of tile arrival order (100% deterministic).
#[derive(Debug)]
pub struct TileStitcher {
    source_size: ImageSize,
    format: PixelFormat,
    specs: Vec<TileSpec>,
    placed: Vec<bool>,
    canvas: ImageBuffer,
}

impl TileStitcher {
    /// Initializes a stitcher from an in-memory `TilePlan`.
    pub fn from_plan(plan: &TilePlan, format: PixelFormat) -> ImageResult<Self> {
        Self::from_specs(plan.source_size, format, plan.tiles.clone())
    }

    /// Initializes a stitcher from explicit validated tile specs.
    pub fn from_specs(
        source_size: ImageSize,
        format: PixelFormat,
        specs: Vec<TileSpec>,
    ) -> ImageResult<Self> {
        if specs.is_empty() {
            return Err(ImageError::InvalidManifest {
                detail: "cannot initialize TileStitcher with zero tile specs".to_owned(),
            });
        }
        let canvas = ImageBuffer::zeros(source_size, format)?;
        let placed = vec![false; specs.len()];
        Ok(Self {
            source_size,
            format,
            specs,
            placed,
            canvas,
        })
    }

    /// Places a single tile into the canvas, blitting only its disjoint ownership region.
    ///
    /// Rejects out-of-range indices, duplicate placements, mismatched pixel formats,
    /// and unexpected tile dimensions.
    pub fn place_tile(&mut self, tile_index: usize, tile: &ImageBuffer) -> ImageResult<()> {
        let pos = self
            .specs
            .iter()
            .position(|s| s.index == tile_index)
            .ok_or_else(|| ImageError::InvalidManifest {
                detail: format!("unknown tile index {tile_index}"),
            })?;

        if self.placed[pos] {
            return Err(ImageError::InvalidManifest {
                detail: format!(
                    "duplicate tile placement for tile index {tile_index} (`{}`)",
                    self.specs[pos].id
                ),
            });
        }

        let spec = &self.specs[pos];
        if tile.size() != spec.tile_size {
            return Err(ImageError::DimensionMismatch {
                detail: format!(
                    "tile `{}` expected {}x{}, got {}x{}",
                    spec.id,
                    spec.tile_size.width(),
                    spec.tile_size.height(),
                    tile.width(),
                    tile.height()
                ),
            });
        }
        if tile.format() != self.format {
            return Err(ImageError::InvalidConfig {
                detail: format!(
                    "tile `{}` format {:?} does not match stitcher format {:?}",
                    spec.id,
                    tile.format(),
                    self.format
                ),
            });
        }

        self.canvas.blit_from(
            tile,
            spec.ownership_local_rect,
            spec.ownership_rect.x0(),
            spec.ownership_rect.y0(),
        )?;
        self.placed[pos] = true;
        Ok(())
    }

    /// Places a processed tile restricted by a tile-local mask so pixels outside the mask
    /// preserve `original_tile` bit-for-bit before deterministic ownership stitching.
    pub fn place_masked_tile(
        &mut self,
        tile_index: usize,
        original_tile: &ImageBuffer,
        processed_tile: &ImageBuffer,
        tile_mask: &MaskBuffer,
    ) -> ImageResult<()> {
        let composited = composite_with_mask(original_tile, processed_tile, tile_mask)?;
        self.place_tile(tile_index, &composited)
    }

    /// Verifies that every planned tile was placed and that ownership coverage matches
    /// 100% of `source_size` pixels, returning the stitched `ImageBuffer`.
    pub fn finish(self) -> ImageResult<ImageBuffer> {
        let missing: Vec<&str> = self
            .specs
            .iter()
            .zip(self.placed.iter())
            .filter_map(|(spec, &is_placed)| (!is_placed).then_some(spec.id.as_str()))
            .collect();

        if !missing.is_empty() {
            return Err(ImageError::InvalidManifest {
                detail: format!(
                    "cannot finish stitching; {} tile(s) missing: {}",
                    missing.len(),
                    missing.join(", ")
                ),
            });
        }

        let owned_pixels: u64 = self.specs.iter().map(|s| s.ownership_rect.area()).sum();
        let expected_pixels = self.source_size.pixel_count()?;
        if owned_pixels != expected_pixels {
            return Err(ImageError::InvalidManifest {
                detail: format!(
                    "tile ownership coverage mismatch: owned {owned_pixels} pixels != source {expected_pixels} pixels"
                ),
            });
        }

        Ok(self.canvas)
    }
}

/// Streams tiles from an on-disk `manifest.json` one by one and deterministically
/// reconstructs the full-resolution `ImageBuffer` without holding all tiles in RAM.
pub fn stitch_from_manifest(
    manifest_path: &Path,
    limits: &ImageLimits,
) -> ImageResult<ImageBuffer> {
    let (manifest, tile_paths) = load_and_validate_manifest(manifest_path, limits)?;
    let specs: Vec<TileSpec> = manifest.tiles.iter().map(|e| e.spec.clone()).collect();
    let mut stitcher =
        TileStitcher::from_specs(manifest.source_size, manifest.pixel_format, specs)?;

    for (entry, tile_path) in manifest.tiles.iter().zip(tile_paths.iter()) {
        let decoded = decode_image_file(tile_path, limits)?;
        // Align tile pixel format strictly with manifest target format if needed.
        let aligned = match (decoded.buffer.format(), manifest.pixel_format) {
            (a, b) if a == b => decoded.buffer,
            (_, PixelFormat::Rgb8) => decoded.buffer.to_rgb8(None)?,
            (_, PixelFormat::Rgba8) => decoded.buffer.to_rgba8()?,
            (_, PixelFormat::Grayscale8) => decoded.buffer.to_grayscale8(None)?,
        };
        stitcher.place_tile(entry.spec.index, &aligned)?;
        // `aligned` and `decoded` drop immediately before loading the next tile.
    }

    stitcher.finish()
}
