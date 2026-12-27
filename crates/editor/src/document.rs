//! Authoritative, versioned, non-destructive `EditorDocument` schema (`schema_version = 1`).
//!
//! Strictly separates AI-generated outputs from manual user overrides, tracks provenance,
//! layer locking/visibility/ordering, review flags, AI candidates with base-revision staleness,
//! and incremental stage invocation counters.

use std::path::PathBuf;

use ruhmanga_cleaner::CleaningStrategy;
use ruhmanga_detection::{DetectionBBox, DetectionClass};
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_translation::TranslationProfile;
use ruhmanga_typesetting::{LayoutShape, TextStyle, TsRect};
use serde::{Deserialize, Serialize};

use crate::coordinates::{ImageRect, Point2D, validate_simple_polygon};
use crate::error::{EditorError, EditorResult};

pub const EDITOR_DOCUMENT_SCHEMA_VERSION: u32 = 1;

/// Provenance distinguishing AI-created items from manual user creations/overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditProvenance {
    AiGenerated,
    ManualUser,
    AiReprocessedAccepted,
}

/// Bubble geometry editable independently of the text removal mask!
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BubbleGeometry {
    Rectangle { rect: ImageRect },
    Ellipse { cx: f64, cy: f64, rx: f64, ry: f64 },
    Polygon { vertices: Vec<Point2D> },
}

impl BubbleGeometry {
    pub fn validate(&self, img_w: u32, img_h: u32) -> EditorResult<()> {
        match self {
            Self::Rectangle { rect } => {
                if rect.x1 > img_w || rect.y1 > img_h || rect.width() == 0 || rect.height() == 0 {
                    return Err(EditorError::InvalidGeometry {
                        detail: format!("rectangle {rect:?} out of bounds {img_w}x{img_h}"),
                    });
                }
                Ok(())
            }
            Self::Ellipse { cx, cy, rx, ry } => {
                if !cx.is_finite()
                    || !cy.is_finite()
                    || !rx.is_finite()
                    || !ry.is_finite()
                    || *rx < 4.0
                    || *ry < 4.0
                {
                    return Err(EditorError::InvalidGeometry {
                        detail: "ellipse radii must be finite and >= 4 px".to_owned(),
                    });
                }
                Ok(())
            }
            Self::Polygon { vertices } => validate_simple_polygon(vertices, img_w, img_h),
        }
    }

    #[must_use]
    pub fn to_layout_shape(&self, img_w: u32, img_h: u32) -> (TsRect, LayoutShape) {
        match self {
            Self::Rectangle { rect } => {
                let r = TsRect {
                    x0: rect.x0,
                    y0: rect.y0,
                    x1: rect.x1,
                    y1: rect.y1,
                };
                (r, LayoutShape::Rectangle { rect: r })
            }
            Self::Ellipse { cx, cy, rx, ry } => {
                let x0 = (cx - rx).floor().clamp(0.0, f64::from(img_w)) as u32;
                let y0 = (cy - ry).floor().clamp(0.0, f64::from(img_h)) as u32;
                let x1 = (cx + rx).ceil().clamp(f64::from(x0 + 1), f64::from(img_w)) as u32;
                let y1 = (cy + ry).ceil().clamp(f64::from(y0 + 1), f64::from(img_h)) as u32;
                (
                    TsRect { x0, y0, x1, y1 },
                    LayoutShape::Ellipse {
                        cx: *cx as f32,
                        cy: *cy as f32,
                        rx: *rx as f32,
                        ry: *ry as f32,
                    },
                )
            }
            Self::Polygon { vertices } => {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                let mut pts = Vec::with_capacity(vertices.len());
                for v in vertices {
                    min_x = min_x.min(v.x);
                    min_y = min_y.min(v.y);
                    max_x = max_x.max(v.x);
                    max_y = max_y.max(v.y);
                    pts.push((v.x as f32, v.y as f32));
                }
                let x0 = min_x.floor().clamp(0.0, f64::from(img_w)) as u32;
                let y0 = min_y.floor().clamp(0.0, f64::from(img_h)) as u32;
                let x1 = max_x.ceil().clamp(f64::from(x0 + 1), f64::from(img_w)) as u32;
                let y1 = max_y.ceil().clamp(f64::from(y0 + 1), f64::from(img_h)) as u32;
                (
                    TsRect { x0, y0, x1, y1 },
                    LayoutShape::Polygon { vertices: pts },
                )
            }
        }
    }
}

/// Separate AI OCR output vs manual user OCR correction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableOcrState {
    pub raw_ai_text: String,
    pub normalized_ai_text: String,
    pub user_corrected_text: Option<String>,
    pub language: OcrLanguage,
    pub model_id: Option<String>,
    pub confidence: Option<f32>,
    pub stale: bool,
    pub review_reasons: Vec<String>,
}

impl EditableOcrState {
    #[must_use]
    pub fn effective_text(&self) -> &str {
        self.user_corrected_text
            .as_deref()
            .unwrap_or(&self.normalized_ai_text)
    }

    #[must_use]
    pub fn is_manual(&self) -> bool {
        self.user_corrected_text.is_some()
    }
}

/// Separate AI translation output vs manual Turkish translation override & lock state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableTranslationState {
    pub ai_translation: Option<String>,
    pub user_edited_translation: Option<String>,
    pub model_id: Option<String>,
    pub profile: TranslationProfile,
    pub locked: bool,
    pub approved: bool,
    pub stale: bool,
    pub review_reasons: Vec<String>,
}

impl EditableTranslationState {
    #[must_use]
    pub fn effective_text(&self) -> Option<&str> {
        self.user_edited_translation
            .as_deref()
            .or(self.ai_translation.as_deref())
    }

    #[must_use]
    pub fn is_manual(&self) -> bool {
        self.user_edited_translation.is_some()
    }
}

/// Original-resolution region-local mask layers separating AI candidate, user additions,
/// user erasures, protected pixels, and effective removal mask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditableMaskState {
    /// Region-local origin & size in original image coordinates.
    pub rect: ImageRect,
    /// Relative asset path (`assets/<sha>.png`) for AI candidate binary mask (`0`/`255`).
    pub ai_candidate_asset: Option<String>,
    /// Relative asset path for user-added removal pixels.
    pub user_added_asset: Option<String>,
    /// Relative asset path for user-erased removal pixels.
    pub user_removed_asset: Option<String>,
    /// Relative asset path for explicitly protected artwork pixels.
    pub protected_asset: Option<String>,
    /// Relative asset path for computed effective mask `((ai | added) \ removed) \ protected`.
    pub effective_asset: Option<String>,
    pub effective_pixel_count: u64,
    pub protected_pixel_count: u64,
    pub manual_modified: bool,
    pub cleaning_stale: bool,
    pub review_required: bool,
}

/// Editable text/bubble region preserving immutable AI IDs or unique manual IDs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableRegion {
    pub region_id: String,
    pub provenance: EditProvenance,
    pub class: DetectionClass,
    pub bbox: DetectionBBox,
    pub parent_bubble_id: Option<String>,
    pub reading_order: Option<usize>,
    pub excluded: bool,
    pub bubble_geometry: Option<BubbleGeometry>,
    pub ocr: EditableOcrState,
    pub translation: EditableTranslationState,
    pub mask: Option<EditableMaskState>,
    pub review_required: bool,
    pub review_reasons: Vec<String>,
    /// Human acknowledgement — NEVER overrides technical validation errors!
    pub human_reviewed: bool,
}

/// Non-destructive region-local cleaning patch linked to a region (reversible to original!).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableCleaningPatch {
    pub patch_id: String,
    pub region_id: String,
    pub rect: ImageRect,
    pub cleaned_asset: String,
    pub mask_asset: String,
    pub strategy: CleaningStrategy,
    pub model_id: Option<String>,
    pub enabled: bool,
    pub stale: bool,
    pub restored_original: bool,
    pub transaction_group_id: Option<String>,
}

/// Non-destructive manual artwork patch (e.g., Clone Stamp stroke) stored independently.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableArtworkPatch {
    pub patch_id: String,
    pub name: String,
    pub rect: ImageRect,
    /// Straight RGBA8 patch PNG (`assets/<sha>.png`).
    pub rgba_asset: String,
    /// Binary support mask PNG (`0`/`255`) recording exact modified pixels.
    pub mask_asset: String,
    pub opacity: f32,
    pub visible: bool,
    pub locked: bool,
    pub source_policy: String,
    pub allow_protected_override: bool,
}

/// Non-destructive Turkish text layer rendered authoritatively by Rust `ruhmanga-typesetting`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableTextLayer {
    pub layer_id: String,
    pub name: String,
    /// `Some(region_id)` for translation-linked layers; `None` for manual freeform annotations.
    pub region_id: Option<String>,
    pub is_manual: bool,
    pub text: String,
    pub style: TextStyle,
    pub bounds: TsRect,
    pub explicit_font_size_px: Option<f32>,
    pub fill_rgb: [u8; 3],
    pub opacity: f32,
    pub visible: bool,
    pub locked: bool,
    pub rendered_asset: Option<String>,
    pub rendered_rect: Option<TsRect>,
    pub resolved_font_family: Option<String>,
    pub fallback_used: bool,
    pub overflow_detected: bool,
    pub missing_glyphs: usize,
    pub dirty: bool,
}

/// Canonical layer stack entry preserving safe ordering invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorLayerKind {
    OriginalImage,
    CleaningPatch,
    ManualArtworkPatch,
    TranslationText,
    ManualText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerStackEntry {
    pub layer_id: String,
    pub kind: EditorLayerKind,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub region_id: Option<String>,
}

/// Stale-safe AI candidate returned by asynchronous region OCR / retranslation / cleaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiCandidateKind {
    RegionOcr,
    RegionTranslation,
    RegionCleaning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiCandidateRecord {
    pub candidate_id: String,
    pub request_id: String,
    pub kind: AiCandidateKind,
    pub region_id: String,
    pub base_revision: u64,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub instruction_label: String,
    pub proposed_text: Option<String>,
    pub proposed_cleaned_asset: Option<String>,
    pub proposed_mask_asset: Option<String>,
    pub proposed_rect: Option<ImageRect>,
    pub proposed_strategy: Option<CleaningStrategy>,
    pub model_id: Option<String>,
    pub created_unix_ms: u64,
}

/// Tracks actual stage/engine invocation counts to prove incremental processing never re-runs upstream!
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorStageMetrics {
    pub detection_invocations: u64,
    pub segmentation_invocations: u64,
    pub ocr_invocations: u64,
    pub translation_invocations: u64,
    pub cleaner_invocations: u64,
    pub typesetting_renders: u64,
    pub composite_builds: u64,
}

/// Top-level revisioned non-destructive editor document persisted under `jobs/<job-id>/editor/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditorDocument {
    pub schema_version: u32,
    pub document_id: String,
    pub job_id: String,
    pub revision: u64,
    pub saved_revision: u64,
    pub dirty: bool,
    pub source_image_path: PathBuf,
    pub source_file_sha256: String,
    pub source_image_fingerprint: String,
    pub image_width: u32,
    pub image_height: u32,
    pub regions: Vec<EditableRegion>,
    pub cleaning_patches: Vec<EditableCleaningPatch>,
    pub artwork_patches: Vec<EditableArtworkPatch>,
    pub text_layers: Vec<EditableTextLayer>,
    pub layer_stack: Vec<LayerStackEntry>,
    pub ai_candidates: Vec<AiCandidateRecord>,
    pub stage_metrics: EditorStageMetrics,
    pub manual_id_counter: u64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

impl EditorDocument {
    #[must_use]
    pub fn next_manual_id(&mut self, prefix: &str) -> String {
        self.manual_id_counter = self.manual_id_counter.saturating_add(1);
        format!("{prefix}-{:04}", self.manual_id_counter)
    }

    #[must_use]
    pub fn find_region(&self, region_id: &str) -> Option<&EditableRegion> {
        self.regions.iter().find(|r| r.region_id == region_id)
    }

    pub fn find_region_mut(&mut self, region_id: &str) -> Option<&mut EditableRegion> {
        self.regions.iter_mut().find(|r| r.region_id == region_id)
    }

    #[must_use]
    pub fn find_text_layer(&self, layer_id: &str) -> Option<&EditableTextLayer> {
        self.text_layers.iter().find(|l| l.layer_id == layer_id)
    }

    pub fn find_text_layer_mut(&mut self, layer_id: &str) -> Option<&mut EditableTextLayer> {
        self.text_layers.iter_mut().find(|l| l.layer_id == layer_id)
    }

    /// Rebuilds the canonical layer stack keeping `OriginalImage` pinned & locked at bottom
    /// and ensuring text layers always stay above cleaning patches (never buried under cleaning!).
    pub fn sync_layer_stack(&mut self) {
        let mut stack = Vec::new();
        stack.push(LayerStackEntry {
            layer_id: "layer-original-image".to_owned(),
            kind: EditorLayerKind::OriginalImage,
            name: "Orijinal Görsel (Salt Okunur)".to_owned(),
            visible: true,
            locked: true,
            region_id: None,
        });
        for p in &self.cleaning_patches {
            stack.push(LayerStackEntry {
                layer_id: p.patch_id.clone(),
                kind: EditorLayerKind::CleaningPatch,
                name: format!("Temizleme ({})", p.region_id),
                visible: p.enabled && !p.restored_original,
                locked: false,
                region_id: Some(p.region_id.clone()),
            });
        }
        for a in &self.artwork_patches {
            stack.push(LayerStackEntry {
                layer_id: a.patch_id.clone(),
                kind: EditorLayerKind::ManualArtworkPatch,
                name: a.name.clone(),
                visible: a.visible,
                locked: a.locked,
                region_id: None,
            });
        }
        for t in &self.text_layers {
            stack.push(LayerStackEntry {
                layer_id: t.layer_id.clone(),
                kind: if t.is_manual {
                    EditorLayerKind::ManualText
                } else {
                    EditorLayerKind::TranslationText
                },
                name: t.name.clone(),
                visible: t.visible,
                locked: t.locked,
                region_id: t.region_id.clone(),
            });
        }
        self.layer_stack = stack;
    }

    /// Collects all content-addressed asset relative paths currently referenced by this document.
    #[must_use]
    pub fn referenced_assets(&self) -> Vec<String> {
        let mut out = Vec::new();
        for r in &self.regions {
            if let Some(ref m) = r.mask {
                for a in [
                    &m.ai_candidate_asset,
                    &m.user_added_asset,
                    &m.user_removed_asset,
                    &m.protected_asset,
                    &m.effective_asset,
                ]
                .into_iter()
                .flatten()
                {
                    out.push(a.clone());
                }
            }
        }
        for p in &self.cleaning_patches {
            out.push(p.cleaned_asset.clone());
            out.push(p.mask_asset.clone());
        }
        for a in &self.artwork_patches {
            out.push(a.rgba_asset.clone());
            out.push(a.mask_asset.clone());
        }
        for t in &self.text_layers {
            if let Some(ref a) = t.rendered_asset {
                out.push(a.clone());
            }
        }
        for c in &self.ai_candidates {
            if let Some(ref a) = c.proposed_cleaned_asset {
                out.push(a.clone());
            }
            if let Some(ref a) = c.proposed_mask_asset {
                out.push(a.clone());
            }
        }
        out
    }
}
