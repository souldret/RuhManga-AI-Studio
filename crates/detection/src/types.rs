//! Type-safe detection output structures and versioned JSON schema (`schema_version = 1`).

use ruhmanga_image::{FloatRect, ImageSize};
use serde::{Deserialize, Serialize};

use crate::config::{DetectionConfig, DetectionTileMode, ReadingOrderMode};
use crate::error::{DetectionError, DetectionResultError};

/// Current detection JSON output schema version.
pub const DETECTION_SCHEMA_VERSION: u32 = 1;

/// Canonical manga/comic region classes emitted by the RT-DETR detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionClass {
    Bubble,
    TextInBubble,
    FreeText,
}

impl DetectionClass {
    /// Maps verified RT-DETR class IDs (`0=bubble`, `1=text_bubble`, `2=text_free`).
    /// Unknown IDs return `None` so they are never silently mapped to a wrong class.
    #[must_use]
    pub const fn from_rtdetr_id(class_id: i64) -> Option<Self> {
        match class_id {
            0 => Some(Self::Bubble),
            1 => Some(Self::TextInBubble),
            2 => Some(Self::FreeText),
            _ => None,
        }
    }

    /// Canonical raw class ID in the RT-DETR model.
    #[must_use]
    pub const fn rtdetr_id(self) -> i64 {
        match self {
            Self::Bubble => 0,
            Self::TextInBubble => 1,
            Self::FreeText => 2,
        }
    }
}

/// Axis-aligned bounding box in canonical original-image `xyxy` pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DetectionBBox {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl DetectionBBox {
    /// Creates a validated finite positive-area bounding box.
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> DetectionResultError<Self> {
        if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
            return Err(DetectionError::InvalidModelOutput {
                detail: format!("non-finite bounding box ({x1}, {y1}, {x2}, {y2})"),
            });
        }
        if x2 <= x1 || y2 <= y1 {
            return Err(DetectionError::InvalidModelOutput {
                detail: format!("zero or negative area bounding box [{x1}, {x2}) x [{y1}, {y2})"),
            });
        }
        Ok(Self { x1, y1, x2, y2 })
    }

    /// Width (`x2 - x1`).
    #[must_use]
    pub fn width(self) -> f64 {
        self.x2 - self.x1
    }

    /// Height (`y2 - y1`).
    #[must_use]
    pub fn height(self) -> f64 {
        self.y2 - self.y1
    }

    /// Area in square pixels.
    #[must_use]
    pub fn area(self) -> f64 {
        self.width() * self.height()
    }

    /// Center point `(cx, cy)`.
    #[must_use]
    pub fn center(self) -> (f64, f64) {
        ((self.x1 + self.x2) * 0.5, (self.y1 + self.y2) * 0.5)
    }

    /// Returns `true` if `(px, py)` lies inside `[x1, x2] x [y1, y2]`.
    #[must_use]
    pub fn contains_point(self, px: f64, py: f64) -> bool {
        px >= self.x1 && px <= self.x2 && py >= self.y1 && py <= self.y2
    }

    /// Intersection area with `other` (`0.0` if disjoint).
    #[must_use]
    pub fn intersection_area(self, other: Self) -> f64 {
        let ix1 = self.x1.max(other.x1);
        let iy1 = self.y1.max(other.y1);
        let ix2 = self.x2.min(other.x2);
        let iy2 = self.y2.min(other.y2);
        if ix2 > ix1 && iy2 > iy1 {
            (ix2 - ix1) * (iy2 - iy1)
        } else {
            0.0
        }
    }

    /// Intersection over Union (`IoU`) in `[0.0, 1.0]`.
    #[must_use]
    pub fn iou(self, other: Self) -> f64 {
        let inter = self.intersection_area(other);
        if inter <= 0.0 {
            return 0.0;
        }
        let union = self.area() + other.area() - inter;
        if union <= 0.0 { 0.0 } else { inter / union }
    }

    /// Intersection over the smaller box's area (`IoS`) in `[0.0, 1.0]`.
    #[must_use]
    pub fn ios(self, other: Self) -> f64 {
        let inter = self.intersection_area(other);
        let smaller = self.area().min(other.area());
        if smaller <= 0.0 { 0.0 } else { inter / smaller }
    }

    /// Fraction of `self`'s area contained inside `container`.
    #[must_use]
    pub fn containment_in(self, container: Self) -> f64 {
        let area = self.area();
        if area <= 0.0 {
            0.0
        } else {
            self.intersection_area(container) / area
        }
    }

    /// Computes the enclosing union of two bounding boxes.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
            x2: self.x2.max(other.x2),
            y2: self.y2.max(other.y2),
        }
    }

    /// Converts to `ruhmanga_image::FloatRect`.
    pub fn to_float_rect(self) -> DetectionResultError<FloatRect> {
        Ok(FloatRect::from_edges(self.x1, self.y1, self.x2, self.y2)?)
    }

    /// Clips this box to `[0, size.width) x [0, size.height)`, returning `None` if collapsed.
    #[must_use]
    pub fn clip_to_size(self, size: ImageSize) -> Option<Self> {
        let w = f64::from(size.width());
        let h = f64::from(size.height());
        let x1 = self.x1.clamp(0.0, w);
        let y1 = self.y1.clamp(0.0, h);
        let x2 = self.x2.clamp(0.0, w);
        let y2 = self.y2.clamp(0.0, h);
        if x2 > x1 && y2 > y1 {
            Some(Self { x1, y1, x2, y2 })
        } else {
            None
        }
    }
}

/// Single detected bubble or text region in original image coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionRegion {
    pub id: String,
    pub class: DetectionClass,
    pub raw_class_id: i64,
    pub confidence: f32,
    pub bbox: DetectionBBox,
    pub source_tile_id: Option<String>,
    pub model_id: String,
    pub model_revision: String,
    pub parent_bubble_id: Option<String>,
    pub association_confidence: Option<f32>,
    pub reading_order_index: Option<usize>,
    pub review_required: bool,
    pub review_reasons: Vec<String>,
}

/// Lightweight image dimensions and optional canonical pixel fingerprint embedded in
/// detection JSON (never records personal absolute filesystem paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRefSummary {
    pub width: u32,
    pub height: u32,
    /// Optional SHA-256 fingerprint of canonical decoded image pixels + geometry so
    /// downstream stages (segmentation, OCR) can verify exact image identity even when
    /// two distinct images share identical dimensions. Absent in legacy v1 results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_fingerprint: Option<String>,
}

/// Provenance summary of the detector model used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRefSummary {
    pub id: String,
    pub revision: String,
    pub sha256: String,
    pub architecture: String,
}

/// Compute execution metadata for the detection run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionSummary {
    pub requested_device: String,
    pub effective_provider: String,
    pub fallback_reason: Option<String>,
    pub tile_mode_requested: DetectionTileMode,
    pub tile_mode_effective: DetectionTileMode,
    pub tile_count: usize,
    pub reading_order_mode: ReadingOrderMode,
}

/// Accounting metrics across raw outputs, filtering, deduplication, and association.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionStatistics {
    pub raw_detections: usize,
    pub accepted_detections: usize,
    pub rejected_detections: usize,
    pub unknown_class_rejected: usize,
    pub duplicate_detections_removed: usize,
    pub merged_partial_detections: usize,
    pub review_candidates: usize,
    pub bubble_count: usize,
    pub text_in_bubble_count: usize,
    pub free_text_count: usize,
    pub associated_text_count: usize,
    pub orphan_text_count: usize,
    pub ambiguous_associations: usize,
    pub query_saturation_warning: bool,
}

/// Stage-by-stage timing breakdown in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DetectionTimingMs {
    pub tile_planning_ms: f64,
    pub preprocessing_ms: f64,
    pub inference_ms: f64,
    pub postprocessing_ms: f64,
    pub deduplication_ms: f64,
    pub association_ms: f64,
    pub reading_order_ms: f64,
    pub total_ms: f64,
}

/// Recorded tile geometry for auditability and optional overlay boundary drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileRegionRecord {
    pub index: usize,
    pub x1: u32,
    pub y1: u32,
    pub x2: u32,
    pub y2: u32,
}

/// Complete versioned JSON detection output (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectionResult {
    pub schema_version: u32,
    pub image: ImageRefSummary,
    pub model: ModelRefSummary,
    pub config: DetectionConfig,
    pub execution: ExecutionSummary,
    pub tiles: Vec<TileRegionRecord>,
    pub statistics: DetectionStatistics,
    pub timing_ms: DetectionTimingMs,
    pub regions: Vec<DetectionRegion>,
}

impl DetectionResult {
    /// Serializes to pretty JSON, failing cleanly if any non-finite float exists.
    pub fn to_json_pretty(&self) -> DetectionResultError<String> {
        serde_json::to_string_pretty(self).map_err(|err| DetectionError::Serialization {
            detail: format!("failed to serialize DetectionResult: {err}"),
        })
    }

    /// Deserializes a `DetectionResult` from JSON and verifies `schema_version`.
    pub fn from_json_str(raw: &str) -> DetectionResultError<Self> {
        let parsed: Self =
            serde_json::from_str(raw).map_err(|err| DetectionError::Serialization {
                detail: format!("failed to deserialize DetectionResult: {err}"),
            })?;
        if parsed.schema_version != DETECTION_SCHEMA_VERSION {
            return Err(DetectionError::Serialization {
                detail: format!(
                    "unsupported detection schema_version {}; expected {}",
                    parsed.schema_version, DETECTION_SCHEMA_VERSION
                ),
            });
        }
        Ok(parsed)
    }
}
