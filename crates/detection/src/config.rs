//! Configuration types for RT-DETR detection, tiling policy, deduplication,
//! association, reading order, and debug overlay rendering.

use ruhmanga_inference::ComputeDevice;
use serde::{Deserialize, Serialize};

use crate::error::{DetectionError, DetectionResultError};

/// Strategy for deciding between full-image and tiled detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionTileMode {
    /// Inspect dimensions, aspect ratio, and downscale factor to choose full-image or tiling.
    #[default]
    Auto,
    /// Always run a single full-image inference pass.
    FullImage,
    /// Always slice vertically (webtoon / manhwa strips).
    VerticalTiles,
    /// Slice in both X and Y axes (large spreads).
    GridTiles,
}

/// Page reading order policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingOrderMode {
    /// Vertical webtoon flow: top-to-bottom primary, left-to-right within same row band.
    #[default]
    Webtoon,
    /// Japanese manga flow: right-to-left within row bands, top-to-bottom across page.
    MangaRtl,
    /// Western comic / manhwa LTR flow: left-to-right within row bands, top-to-bottom.
    ComicLtr,
    /// Strict top-to-bottom ordering by top edge then left edge.
    TopToBottom,
    /// Strict left-to-right ordering by left edge then top edge.
    LeftToRight,
    /// Strict right-to-left ordering by right edge descending then top edge.
    RightToLeft,
}

/// Class-specific confidence thresholds and optional low-confidence review band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClassThresholds {
    pub bubble: f32,
    pub text_in_bubble: f32,
    pub free_text: f32,
    /// Optional lower bound `[review_floor, class_threshold)` kept as `review_required = true`
    /// candidates when `Some`. Set `None` to discard detections below threshold.
    pub review_floor: Option<f32>,
}

impl Default for ClassThresholds {
    fn default() -> Self {
        Self {
            bubble: 0.30,
            text_in_bubble: 0.30,
            free_text: 0.30,
            review_floor: Some(0.20),
        }
    }
}

impl ClassThresholds {
    /// Creates uniform thresholds across all three classes.
    #[must_use]
    pub const fn uniform(threshold: f32) -> Self {
        Self {
            bubble: threshold,
            text_in_bubble: threshold,
            free_text: threshold,
            review_floor: None,
        }
    }

    /// Validates that all thresholds are finite and within `(0.0, 1.0]`.
    pub fn validate(&self) -> DetectionResultError<()> {
        for (name, val) in [
            ("bubble", self.bubble),
            ("text_in_bubble", self.text_in_bubble),
            ("free_text", self.free_text),
        ] {
            if !val.is_finite() || val <= 0.0 || val > 1.0 {
                return Err(DetectionError::InvalidConfig {
                    detail: format!(
                        "class threshold `{name}` must be finite in (0.0, 1.0], got {val}"
                    ),
                });
            }
        }
        if let Some(floor) = self.review_floor
            && (!floor.is_finite() || floor <= 0.0 || floor >= 1.0)
        {
            return Err(DetectionError::InvalidConfig {
                detail: format!("review_floor must be finite in (0.0, 1.0), got {floor}"),
            });
        }
        Ok(())
    }
}

/// Parameters controlling cross-tile duplicate suppression and partial-edge merging.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DeduplicationConfig {
    /// Same-class IoU threshold above which cross-tile detections are considered duplicates.
    pub same_class_iou_threshold: f32,
    /// Same-class intersection-over-smaller-area threshold for nested duplicate fragments.
    pub same_class_ios_threshold: f32,
    /// Pixel margin from an internal tile edge used to flag potentially clipped detections.
    pub tile_edge_margin_px: f64,
    /// Whether to merge aligned partial fragments touching opposite sides of a shared seam.
    pub merge_seam_partials: bool,
}

impl Default for DeduplicationConfig {
    fn default() -> Self {
        Self {
            same_class_iou_threshold: 0.50,
            same_class_ios_threshold: 0.75,
            tile_edge_margin_px: 6.0,
            merge_seam_partials: true,
        }
    }
}

/// Configuration for optional debug overlay visualization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayConfig {
    pub draw_boxes: bool,
    pub draw_order_badges: bool,
    pub draw_tile_boundaries: bool,
    pub draw_parent_links: bool,
    pub line_thickness: u32,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            draw_boxes: true,
            draw_order_badges: true,
            draw_tile_boundaries: false,
            draw_parent_links: false,
            line_thickness: 3,
        }
    }
}

/// Complete detection pipeline configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionConfig {
    pub device: ComputeDevice,
    pub cuda_device_id: i32,
    pub thresholds: ClassThresholds,
    pub min_region_width_px: f64,
    pub min_region_height_px: f64,
    pub tile_mode: DetectionTileMode,
    pub tile_width: u32,
    pub tile_height: u32,
    pub overlap_x: u32,
    pub overlap_y: u32,
    pub deduplication: DeduplicationConfig,
    pub reading_order: ReadingOrderMode,
    /// Vertical tolerance factor (fraction of average box height) for grouping boxes into rows.
    pub row_grouping_factor: f64,
}

impl Default for DetectionConfig {
    fn default() -> Self {
        Self {
            device: ComputeDevice::Auto,
            cuda_device_id: 0,
            thresholds: ClassThresholds::default(),
            min_region_width_px: 4.0,
            min_region_height_px: 4.0,
            tile_mode: DetectionTileMode::Auto,
            tile_width: 1080,
            tile_height: 2048,
            overlap_x: 192,
            overlap_y: 256,
            deduplication: DeduplicationConfig::default(),
            reading_order: ReadingOrderMode::Webtoon,
            row_grouping_factor: 0.55,
        }
    }
}

impl DetectionConfig {
    /// Validates all detection configuration invariants.
    pub fn validate(&self) -> DetectionResultError<()> {
        self.thresholds.validate()?;
        if self.tile_width == 0 || self.tile_height == 0 {
            return Err(DetectionError::InvalidConfig {
                detail: "tile_width and tile_height must be > 0".to_owned(),
            });
        }
        if self.min_region_width_px < 1.0 || self.min_region_height_px < 1.0 {
            return Err(DetectionError::InvalidConfig {
                detail: "min_region_width_px and min_region_height_px must be >= 1.0".to_owned(),
            });
        }
        if !self.deduplication.same_class_iou_threshold.is_finite()
            || self.deduplication.same_class_iou_threshold <= 0.0
            || self.deduplication.same_class_iou_threshold > 1.0
        {
            return Err(DetectionError::InvalidConfig {
                detail: "same_class_iou_threshold must be in (0.0, 1.0]".to_owned(),
            });
        }
        Ok(())
    }
}
