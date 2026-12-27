//! Complete `TypesettingEngine` orchestrator:
//! - Single reused `FontManager` (`cosmic_text::FontSystem` + `SwashCache`).
//! - Dry-run `plan_page` + full transactional `typeset_page` with bounded retries (up to 3) &
//!   automatic cleaning rollback on any failed/overflowing/colliding region.
//! - Incremental single-layer editing (`update_layer`) without touching AI stages or other layers.
//! - Deterministic recomposition from original + saved `result.json` (`compose_from_result`).
//! - Standalone text rendering (`render_standalone_text`) and comprehensive `run_self_test`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, OutputFormat, PixelFormat,
    PngCompression, SaveOptions, decode_image_file, save_image_file,
};

use crate::balloon::{
    analyze_region_colors, bbox_to_clamped_ts_rect, choose_region_style, estimate_safe_text_area,
    partition_shared_bubble_area,
};
use crate::config::{FontRole, LayoutMode, StylePreset, TextStyle, TypesettingConfig};
use crate::error::{TypesettingError, TypesettingResultError};
use crate::fonts::FontManager;
use crate::layout::fit_text_layout;
use crate::rendering::{RenderedTextLayer, render_text_layer, verify_typesetting_pixel_integrity};
use crate::rollback::{
    compose_final_from_original, detect_layer_collisions, plan_cleaning_transactions,
};
use crate::turkish::{
    apply_turkish_case_transform, count_non_whitespace_graphemes, non_whitespace_content_matches,
    turkish_lowercase, turkish_uppercase,
};
use crate::types::{
    CleanerPatchRef, CleanerTsInput, CleanerTsRegion, DetectionTsInput, DetectionTsRegion,
    LayoutRetryRecord, SafeTextArea, TYPESETTING_SCHEMA_VERSION, TextLayer, TextLayerStatus,
    TranslationTsInput, TranslationTsUnit, TsRect, TypesettingAuthorization,
    TypesettingImageSummary, TypesettingOutputAssets, TypesettingPlan, TypesettingQualityReport,
    TypesettingResult, TypesettingReviewReason, TypesettingStatistics, TypesettingTimingMs,
    compute_image_fingerprint, validate_safe_relative_asset_path,
};
use crate::visualization::{
    render_difference_map, render_line_layout_overlay, render_rollback_and_review_overlay,
    render_safe_area_and_shape_overlay,
};

/// Output of `TypesettingEngine::typeset_page` carrying final image, allowed mask, and `TypesettingResult`.
#[derive(Debug, Clone)]
pub struct PageTypesettingOutput {
    pub final_image: ImageBuffer,
    pub allowed_mask: MaskBuffer,
    pub result: TypesettingResult,
}

/// Optional incremental update request for a single `TextLayer`.
#[derive(Debug, Clone, Default)]
pub struct LayerUpdatePatch {
    pub font_family: Option<String>,
    pub font_size_px: Option<f32>,
    pub style_preset: Option<StylePreset>,
    pub visible: Option<bool>,
    pub display_text_override: Option<String>,
}

/// Summary of `ruhmanga typesetting self-test`.
#[derive(Debug, Clone)]
pub struct TypesettingSelfTestReport {
    pub bundled_turkish_fonts: usize,
    pub turkish_casing_ok: bool,
    pub dialogue_layer_pixels: u64,
    pub dialogue_font_used: String,
    pub dialogue_font_size_px: f32,
    pub effect_rotated_pixels: u64,
    pub rollback_restored_original_ok: bool,
    pub sibling_committed_ok: bool,
    pub outside_allowed_changed_pixels: u64,
    pub json_round_trip_ok: bool,
    pub total_ms: f64,
}

/// Pure-Rust typesetting engine (ZERO ONNX Runtime / CUDA / llama.cpp dependency!).
pub struct TypesettingEngine {
    config: TypesettingConfig,
    fonts: FontManager,
    font_init_ms: f64,
}

impl std::fmt::Debug for TypesettingEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypesettingEngine")
            .field("layout_mode", &self.config.layout_mode)
            .field("fonts", &self.fonts)
            .finish()
    }
}

impl TypesettingEngine {
    /// Initializes a reusable `TypesettingEngine` with a single `FontManager`.
    pub fn new(config: TypesettingConfig) -> TypesettingResultError<Self> {
        config.validate()?;
        let t = Instant::now();
        let fonts = FontManager::initialize(
            config.custom_fonts_dir.as_deref(),
            config.include_system_fonts,
        )?;
        let font_init_ms = t.elapsed().as_secs_f64() * 1000.0;
        Ok(Self {
            config,
            fonts,
            font_init_ms,
        })
    }

    #[must_use]
    pub fn font_manager(&self) -> &FontManager {
        &self.fonts
    }

    pub fn font_manager_mut(&mut self) -> &mut FontManager {
        &mut self.fonts
    }

    /// Dry-run layout planning: validates identities, authorization, bubble geometry, and runs
    /// real `cosmic-text` font fitting WITHOUT generating or saving any final image!
    pub fn plan_page(
        &mut self,
        original: &ImageBuffer,
        detections: &DetectionTsInput,
        translation: &TranslationTsInput,
        cleaning: &CleanerTsInput,
        cleaning_base_dir: Option<&Path>,
    ) -> TypesettingResultError<TypesettingPlan> {
        let fp = compute_image_fingerprint(original);
        validate_identities(original.size(), &fp, detections, translation, cleaning)?;
        let cleaned_for_analysis =
            load_cleaned_image_for_analysis(original, cleaning, cleaning_base_dir);
        let work = build_authorized_work_items(
            original,
            &cleaned_for_analysis,
            &fp,
            detections,
            translation,
            cleaning,
            &self.config,
        );

        let mut layers = Vec::with_capacity(work.len());
        let mut eligible_count = 0usize;
        let mut preserved_count = 0usize;

        for item in work {
            if !item.authorization.is_eligible() {
                preserved_count += 1;
                layers.push(build_preserved_layer(&item, &fp));
                continue;
            }
            eligible_count += 1;
            let (layer, _rendered, _, _) = self.layout_and_optionally_render_item(
                &item,
                &fp,
                original.width(),
                original.height(),
                false,
                None,
            );
            layers.push(layer);
        }

        Ok(TypesettingPlan {
            schema_version: TYPESETTING_SCHEMA_VERSION,
            source_image_width: original.width(),
            source_image_height: original.height(),
            source_image_fingerprint: fp,
            eligible_count,
            preserved_count,
            layers,
        })
    }

    /// Executes full non-destructive, transactional Turkish typesetting on a page.
    #[allow(clippy::too_many_arguments)]
    pub fn typeset_page(
        &mut self,
        original: &ImageBuffer,
        source_file_sha256: Option<String>,
        detections: &DetectionTsInput,
        translation: &TranslationTsInput,
        cleaning: &CleanerTsInput,
        cleaning_base_dir: Option<&Path>,
        in_memory_patches: Option<&HashMap<String, (ImageBuffer, MaskBuffer)>>,
        output_dir: Option<&Path>,
    ) -> TypesettingResultError<PageTypesettingOutput> {
        let total_started = Instant::now();
        let mut timing = TypesettingTimingMs {
            font_init_ms: self.font_init_ms,
            ..TypesettingTimingMs::default()
        };

        let fp = compute_image_fingerprint(original);
        let t_auth = Instant::now();
        validate_identities(original.size(), &fp, detections, translation, cleaning)?;
        let cleaned_for_analysis =
            load_cleaned_image_for_analysis(original, cleaning, cleaning_base_dir);
        let work = build_authorized_work_items(
            original,
            &cleaned_for_analysis,
            &fp,
            detections,
            translation,
            cleaning,
            &self.config,
        );
        timing.authorization_ms = t_auth.elapsed().as_secs_f64() * 1000.0;

        let patches_by_id: HashMap<String, CleanerPatchRef> = cleaning
            .regions
            .iter()
            .filter_map(|r| r.patch.as_ref().map(|p| (p.patch_id.clone(), p.clone())))
            .collect();

        let mut layers = Vec::with_capacity(work.len());
        let mut rendered_map: HashMap<String, RenderedTextLayer> = HashMap::new();
        let mut stats = TypesettingStatistics {
            total_regions: work.len(),
            ..TypesettingStatistics::default()
        };

        for item in &work {
            if !item.authorization.is_eligible() {
                stats.preserved_regions += 1;
                layers.push(build_preserved_layer(item, &fp));
                continue;
            }
            stats.eligible_regions += 1;
            let (layer, rendered_opt, lay_ms, rnd_ms) = self.layout_and_optionally_render_item(
                item,
                &fp,
                original.width(),
                original.height(),
                true,
                None,
            );
            timing.layout_ms += lay_ms;
            timing.rendering_ms += rnd_ms;
            stats.total_retries += layer.retry_history.len();
            if layer.font.as_ref().is_some_and(|f| f.fallback_used) {
                stats.fallback_layers += 1;
            }
            if let Some(rnd) = rendered_opt {
                rendered_map.insert(layer.layer_id.clone(), rnd);
            }
            layers.push(layer);
        }

        // Load optional cleaner protected_mask for collision & integrity validation.
        let protected_mask =
            load_optional_protected_mask(cleaning, cleaning_base_dir, original.size());

        // Collision detection across all rendered layers + protected regions.
        let t_qc = Instant::now();
        detect_layer_collisions(&mut layers, &rendered_map, protected_mask.as_ref());
        timing.collision_and_qc_ms = t_qc.elapsed().as_secs_f64() * 1000.0;

        // Transactional cleaning commit / rollback (ZERO empty automatically-cleaned speech bubbles!).
        let t_rb = Instant::now();
        let (tx_groups, committed_patches, rolled_back_patch_ids) =
            plan_cleaning_transactions(&mut layers, &patches_by_id);

        let (final_image, allowed_mask) = compose_final_from_original(
            original,
            cleaning_base_dir,
            &committed_patches,
            in_memory_patches,
            &layers,
            &rendered_map,
        )?;
        timing.rollback_and_composition_ms = t_rb.elapsed().as_secs_f64() * 1000.0;

        let pixel_integrity = verify_typesetting_pixel_integrity(
            original,
            &final_image,
            &allowed_mask,
            protected_mask.as_ref(),
        )?;
        if !pixel_integrity.integrity_passed {
            return Err(TypesettingError::PixelIntegrityViolation {
                detail: format!(
                    "outside_allowed_changed={}, protected_changed={}",
                    pixel_integrity.outside_allowed_changed_pixels,
                    pixel_integrity.protected_pixels_changed
                ),
            });
        }

        // Tally final post-rollback counts cleanly.
        for l in &layers {
            match l.status {
                TextLayerStatus::Rendered => stats.rendered_layers += 1,
                TextLayerStatus::RenderedReviewRequired => {
                    stats.rendered_layers += 1;
                    stats.review_required_layers += 1;
                }
                TextLayerStatus::RolledBack => stats.rolled_back_regions += 1,
                TextLayerStatus::Failed => stats.failed_regions += 1,
                TextLayerStatus::Preserved => {}
            }
        }
        stats.committed_patches = committed_patches.len();
        stats.rolled_back_patches = rolled_back_patch_ids.len();

        // Persist compact region-local transparent RGBA layer PNGs, final PNG, debug overlays, and `result.json`.
        let mut assets = TypesettingOutputAssets {
            cleaning_base_dir: cleaning_base_dir.map(|p| p.display().to_string()),
            ..TypesettingOutputAssets::default()
        };

        if let Some(out_dir) = output_dir {
            let t_io = Instant::now();
            std::fs::create_dir_all(out_dir).map_err(|err| TypesettingError::io(out_dir, err))?;
            let save_opts = SaveOptions::new(OutputFormat::Png {
                compression: PngCompression::Default,
            })
            .with_overwrite(self.config.overwrite_outputs);
            let limits = ImageLimits::default();

            if self.config.save_layer_assets {
                let layers_dir = out_dir.join("layers");
                std::fs::create_dir_all(&layers_dir)
                    .map_err(|err| TypesettingError::io(&layers_dir, err))?;
                for layer in &mut layers {
                    if let Some(rnd) = rendered_map.get(&layer.layer_id)
                        && matches!(
                            layer.status,
                            TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
                        )
                    {
                        let rel = format!("layers/{}.png", layer.layer_id);
                        save_image_file(&rnd.rgba, &out_dir.join(&rel), None, &save_opts, &limits)?;
                        layer.layer_asset_path = Some(rel);
                    }
                }
            }

            save_image_file(
                &final_image,
                &out_dir.join("final.png"),
                None,
                &save_opts,
                &limits,
            )?;
            assets.final_image_path = Some("final.png".to_owned());

            if self.config.debug_outputs {
                let safe_ov = render_safe_area_and_shape_overlay(&cleaned_for_analysis, &layers)?;
                save_image_file(
                    &safe_ov,
                    &out_dir.join("safe-layout-area.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.safe_layout_overlay_path = Some("safe-layout-area.png".to_owned());
                assets.bubble_shape_overlay_path = Some("safe-layout-area.png".to_owned());

                let line_ov = render_line_layout_overlay(&final_image, &layers)?;
                save_image_file(
                    &line_ov,
                    &out_dir.join("line-layout-overlay.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.line_layout_overlay_path = Some("line-layout-overlay.png".to_owned());

                let rb_ov = render_rollback_and_review_overlay(&final_image, &layers)?;
                save_image_file(
                    &rb_ov,
                    &out_dir.join("rollback-overlay.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.rollback_overlay_path = Some("rollback-overlay.png".to_owned());
                assets.collision_overlay_path = Some("rollback-overlay.png".to_owned());

                let diff_map = render_difference_map(original, &final_image)?;
                save_image_file(
                    &diff_map,
                    &out_dir.join("difference-map.png"),
                    None,
                    &save_opts,
                    &limits,
                )?;
                assets.difference_map_path = Some("difference-map.png".to_owned());
            }

            timing.encoding_and_io_ms = t_io.elapsed().as_secs_f64() * 1000.0;
        }

        timing.total_ms = total_started.elapsed().as_secs_f64() * 1000.0;

        let result = TypesettingResult {
            schema_version: TYPESETTING_SCHEMA_VERSION,
            image: TypesettingImageSummary {
                width: original.width(),
                height: original.height(),
                pixel_format: format!("{:?}", original.format()),
                source_image_fingerprint: fp,
                source_file_sha256,
            },
            config: self.config.clone(),
            statistics: stats,
            timing_ms: timing,
            pixel_integrity,
            assets,
            transaction_groups: tx_groups,
            committed_patches,
            rolled_back_patch_ids,
            layers,
        };

        if let Some(out_dir) = output_dir {
            let jpath = out_dir.join("result.json");
            std::fs::write(&jpath, result.to_pretty_json()?)
                .map_err(|err| TypesettingError::io(&jpath, err))?;
        }

        Ok(PageTypesettingOutput {
            final_image,
            allowed_mask,
            result,
        })
    }

    /// Renders a single standalone Turkish text string into a transparent RGBA8 canvas of `(width, height)`.
    pub fn render_standalone_text(
        &mut self,
        text: &str,
        width: u32,
        height: u32,
        style: &TextStyle,
        layout_mode: LayoutMode,
        explicit_font_size: Option<f32>,
    ) -> TypesettingResultError<(ImageBuffer, TextLayer)> {
        let started = Instant::now();
        let display = apply_turkish_case_transform(text, style.case_transform);
        let font_sel = self.fonts.resolve_font_for_region(
            style.font_family.as_deref(),
            style.font_role,
            style.font_weight,
            style.font_slant,
            &display,
        )?;
        let safe = SafeTextArea {
            bounds: TsRect {
                x0: 8.min(width / 8),
                y0: 8.min(height / 8),
                x1: width.saturating_sub(8.min(width / 8)).max(1),
                y1: height.saturating_sub(8.min(height / 8)).max(1),
            },
            shape: crate::types::LayoutShape::Rectangle {
                rect: TsRect {
                    x0: 8.min(width / 8),
                    y0: 8.min(height / 8),
                    x1: width.saturating_sub(8.min(width / 8)).max(1),
                    y1: height.saturating_sub(8.min(height / 8)).max(1),
                },
            },
            padding_px: 8.min(width / 8),
            is_heuristic: false,
            source_kind: "standalone_canvas".to_owned(),
        };
        let layout = fit_text_layout(
            &mut self.fonts,
            &display,
            &font_sel,
            style,
            &safe,
            layout_mode,
            &self.config.font_size_policy,
            explicit_font_size,
        )?;
        let fill = style.fill_color.unwrap_or([18, 18, 22]);
        let rendered = render_text_layer(
            &mut self.fonts,
            &layout,
            &font_sel,
            style,
            fill,
            width,
            height,
        )?;

        let mut canvas = ImageBuffer::from_raw(
            ImageSize::new(width, height)?,
            PixelFormat::Rgba8,
            vec![0u8; (width as usize) * (height as usize) * 4],
        )?;
        crate::rendering::composite_text_layer_onto_canvas(&mut canvas, &rendered, None)?;

        let layer = TextLayer {
            layer_id: "standalone-0001".to_owned(),
            layer_order: 0,
            visible: true,
            source_detection_id: "standalone".to_owned(),
            source_ocr_id: None,
            source_translation_id: None,
            source_cleaning_id: None,
            source_cleaning_patch_id: None,
            parent_bubble_id: None,
            source_image_fingerprint: "standalone".to_owned(),
            translation_text: text.to_owned(),
            display_text: display.clone(),
            authorization: TypesettingAuthorization::Eligible,
            authorization_reason: "standalone text rendering".to_owned(),
            style: style.clone(),
            style_heuristic_note: None,
            font: Some(font_sel.clone()),
            effective_fill_color: fill,
            safe_area: Some(safe),
            layout: Some(layout.clone()),
            render_rect: Some(rendered.page_rect),
            layer_asset_path: None,
            status: if layout.overflow_detected {
                TextLayerStatus::RenderedReviewRequired
            } else {
                TextLayerStatus::Rendered
            },
            requires_review: layout.overflow_detected || layout.missing_glyph_count > 0,
            quality: TypesettingQualityReport {
                translation_graphemes: count_non_whitespace_graphemes(text),
                display_graphemes: count_non_whitespace_graphemes(&display),
                text_complete: true,
                missing_glyph_count: layout.missing_glyph_count,
                fallback_used: font_sel.fallback_used,
                font_size_px: layout.font_size_px,
                line_count: layout.lines.len(),
                occupancy_ratio: layout.occupancy_ratio,
                contrast_ratio: 21.0,
                overflow_detected: layout.overflow_detected,
                shape_violation_detected: layout.shape_violation_detected,
                collision_detected: false,
                rolled_back: false,
                requires_review: layout.overflow_detected || layout.missing_glyph_count > 0,
                review_reasons: if layout.overflow_detected {
                    vec![TypesettingReviewReason::TextOverflow]
                } else {
                    Vec::new()
                },
            },
            retry_history: Vec::new(),
            processing_ms: started.elapsed().as_secs_f64() * 1000.0,
            error: None,
        };
        Ok((canvas, layer))
    }

    /// Incrementally updates ONE single layer inside an existing `TypesettingResult` (re-rendering ONLY
    /// that layer's layout + PNG and recomposing without re-running detection/OCR/translation/cleaner
    /// or re-rendering unmodified sibling layers!).
    pub fn update_single_layer(
        &mut self,
        prev_result: &TypesettingResult,
        prev_dir: &Path,
        layer_id: &str,
        patch: &LayerUpdatePatch,
        original_image: Option<&ImageBuffer>,
        output_dir: &Path,
    ) -> TypesettingResultError<TypesettingResult> {
        let started = Instant::now();
        let mut updated = prev_result.clone();
        let Some(target) = updated.layers.iter_mut().find(|l| l.layer_id == layer_id) else {
            return Err(TypesettingError::LayerNotFound {
                layer_id: layer_id.to_owned(),
            });
        };

        if let Some(vis) = patch.visible {
            target.visible = vis;
        }
        if let Some(preset) = patch.style_preset {
            let keep_font = target.style.font_family.clone();
            target.style = TextStyle::for_preset(preset);
            if patch.font_family.is_none() {
                target.style.font_family = keep_font;
            }
        }
        if let Some(ref fam) = patch.font_family {
            target.style.font_family = Some(fam.clone());
        }
        if let Some(ref txt) = patch.display_text_override {
            target.display_text = apply_turkish_case_transform(txt, target.style.case_transform);
        } else {
            target.display_text =
                apply_turkish_case_transform(&target.translation_text, target.style.case_transform);
        }

        let safe_area = target
            .safe_area
            .clone()
            .ok_or_else(|| TypesettingError::LayoutFailed {
                detail: format!("layer `{layer_id}` has no safe_area metadata to re-layout"),
            })?;

        let font_sel = self.fonts.resolve_font_for_region(
            target.style.font_family.as_deref(),
            target.style.font_role,
            target.style.font_weight,
            target.style.font_slant,
            &target.display_text,
        )?;
        let layout = fit_text_layout(
            &mut self.fonts,
            &target.display_text,
            &font_sel,
            &target.style,
            &safe_area,
            updated.config.layout_mode,
            &updated.config.font_size_policy,
            patch.font_size_px,
        )?;
        let rendered = render_text_layer(
            &mut self.fonts,
            &layout,
            &font_sel,
            &target.style,
            target.effective_fill_color,
            updated.image.width,
            updated.image.height,
        )?;

        std::fs::create_dir_all(output_dir.join("layers"))
            .map_err(|err| TypesettingError::io(output_dir, err))?;
        let save_opts = SaveOptions::new(OutputFormat::Png {
            compression: PngCompression::Default,
        })
        .with_overwrite(true);
        let limits = ImageLimits::default();

        // Copy unmodified sibling layer PNGs cleanly so output_dir is self-contained without re-rendering them!
        for l in &updated.layers {
            if l.layer_id != layer_id
                && let Some(ref rel) = l.layer_asset_path
            {
                validate_safe_relative_asset_path(rel)?;
                let src = prev_dir.join(rel);
                let dst = output_dir.join(rel);
                if src.is_file() && src != dst {
                    if let Some(p) = dst.parent() {
                        std::fs::create_dir_all(p).map_err(|err| TypesettingError::io(p, err))?;
                    }
                    std::fs::copy(&src, &dst).map_err(|err| TypesettingError::io(&dst, err))?;
                }
            }
        }

        let rel_path = format!("layers/{}.png", layer_id);
        save_image_file(
            &rendered.rgba,
            &output_dir.join(&rel_path),
            None,
            &save_opts,
            &limits,
        )?;

        if let Some(t) = updated.layers.iter_mut().find(|l| l.layer_id == layer_id) {
            t.font = Some(font_sel);
            t.layout = Some(layout.clone());
            t.render_rect = Some(rendered.page_rect);
            t.layer_asset_path = Some(rel_path);
            t.quality.font_size_px = layout.font_size_px;
            t.quality.line_count = layout.lines.len();
            t.quality.overflow_detected = layout.overflow_detected;
            t.processing_ms = started.elapsed().as_secs_f64() * 1000.0;
        }

        if let Some(orig) = original_image {
            let (composed, allowed) = Self::compose_from_saved_result(orig, &updated, output_dir)?;
            let pi = verify_typesetting_pixel_integrity(orig, &composed, &allowed, None)?;
            updated.pixel_integrity = pi;
            save_image_file(
                &composed,
                &output_dir.join("final.png"),
                None,
                &save_opts,
                &limits,
            )?;
            updated.assets.final_image_path = Some("final.png".to_owned());
        }

        updated.timing_ms.total_ms = started.elapsed().as_secs_f64() * 1000.0;
        std::fs::write(output_dir.join("result.json"), updated.to_pretty_json()?)
            .map_err(|err| TypesettingError::io(output_dir, err))?;

        Ok(updated)
    }

    /// Deterministically recomposes `final.png` from an immutable `original` image + saved `TypesettingResult`
    /// + its committed cleaning patches + its saved transparent RGBA layer PNGs.
    pub fn compose_from_saved_result(
        original: &ImageBuffer,
        result: &TypesettingResult,
        result_base_dir: &Path,
    ) -> TypesettingResultError<(ImageBuffer, MaskBuffer)> {
        let orig_fp = compute_image_fingerprint(original);
        if orig_fp != result.image.source_image_fingerprint {
            return Err(TypesettingError::SourceMismatch {
                artifact: "typesetting_result",
                detail: format!(
                    "result fingerprint `{}` != original `{orig_fp}`",
                    result.image.source_image_fingerprint
                ),
            });
        }

        let cleaning_dir = result
            .assets
            .cleaning_base_dir
            .as_deref()
            .map(PathBuf::from);
        let canon_base = std::fs::canonicalize(result_base_dir)
            .map_err(|err| TypesettingError::io(result_base_dir, err))?;
        let mut rendered_map = HashMap::new();

        for layer in &result.layers {
            if !layer.visible
                || !matches!(
                    layer.status,
                    TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
                )
            {
                continue;
            }
            if let (Some(rel), Some(rect)) = (&layer.layer_asset_path, layer.render_rect) {
                validate_safe_relative_asset_path(rel)?;
                let full = result_base_dir.join(rel);
                let canon_full =
                    std::fs::canonicalize(&full).map_err(|err| TypesettingError::io(&full, err))?;
                if !canon_full.starts_with(&canon_base) {
                    return Err(TypesettingError::UnsafeAssetPath {
                        path: rel.clone(),
                        detail: "layer PNG asset escapes typesetting directory".to_owned(),
                    });
                }
                let loaded = decode_image_file(&canon_full, &ImageLimits::default())?;
                let rgba = loaded.buffer.to_rgba8()?;
                let non_tr = rgba
                    .as_bytes()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|px| px[3] > 0)
                    .count() as u64;
                rendered_map.insert(
                    layer.layer_id.clone(),
                    RenderedTextLayer {
                        page_rect: rect,
                        rgba,
                        non_transparent_pixels: non_tr,
                    },
                );
            }
        }

        compose_final_from_original(
            original,
            cleaning_dir.as_deref(),
            &result.committed_patches,
            None,
            &result.layers,
            &rendered_map,
        )
    }

    /// Executes real self-test verifying bundled Turkish OFL fonts, Turkish casing, `cosmic-text`
    /// shaping + `tiny-skia` stroke/shadow/rotation rendering, **transactional cleaning rollback**,
    /// and bit-exact outside-allowed pixel integrity!
    pub fn run_self_test(&mut self) -> TypesettingResultError<TypesettingSelfTestReport> {
        let started = Instant::now();

        // 1. Verify Turkish casing rules.
        let turkish_casing_ok = turkish_uppercase("güçlü savaşçı işini bitir! ışığın gücü")
            == "GÜÇLÜ SAVAŞÇI İŞİNİ BİTİR! IŞIĞIN GÜCÜ"
            && turkish_lowercase("İSTANBUL IŞIK") == "istanbul ışık";
        if !turkish_casing_ok {
            return Err(TypesettingError::LayoutFailed {
                detail: "Turkish casing self-test failed".to_owned(),
            });
        }

        // 2. Verify bundled OFL Turkish-complete fonts exist.
        let bundled_tr = self
            .fonts
            .list_fonts()
            .into_iter()
            .filter(|f| f.coverage.turkish_core_complete)
            .count();
        if bundled_tr == 0 {
            return Err(TypesettingError::Font {
                detail: "no Turkish-complete font discovered during self-test".to_owned(),
            });
        }

        // 3. Render rotated + stroked + shadowed Turkish effect text.
        let eff_style = TextStyle::for_preset(StylePreset::Effect);
        let (_, eff_layer) = self.render_standalone_text(
            "GÖKSEL İBLİS'İN GÜCÜ!",
            380,
            160,
            &eff_style,
            LayoutMode::Balanced,
            None,
        )?;
        let eff_pixels = eff_layer.render_rect.map_or(0, TsRect::area);

        // 4. End-to-end transactional rollback verification on a 400x260 synthetic 2-bubble page:
        //    - Region 1 (`det-ok`): normal bubble -> cleans & typesets cleanly ("ŞİMDİ NE YAPACAĞIZ?").
        //    - Region 2 (`det-overflow`): tiny 24x18 bubble with a huge paragraph -> overflows min font size ->
        //      MUST ROLL BACK its cleaning patch so original dark pixels [30, 30, 30] return verbatim!
        let (orig, det, tr, cln, mem_patches) = build_rollback_self_test_scene()?;
        let out =
            self.typeset_page(&orig, None, &det, &tr, &cln, None, Some(&mem_patches), None)?;

        let l_ok = &out.result.layers[0];
        let l_rb = &out.result.layers[1];
        let sibling_committed_ok = matches!(
            l_ok.status,
            TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
        ) && out.result.committed_patches.len() == 1;

        // Verify rolled-back region's center pixel (320, 120) matches ORIGINAL dark [30, 30, 30], NOT white cleaned [250,250,250]!
        let rb_px_idx = (120 * 400 + 320) * 3;
        let orig_px = &orig.as_bytes()[rb_px_idx..rb_px_idx + 3];
        let final_px = &out.final_image.as_bytes()[rb_px_idx..rb_px_idx + 3];
        let rollback_restored_original_ok = l_rb.status == TextLayerStatus::RolledBack
            && out.result.rolled_back_patch_ids.len() == 1
            && orig_px == final_px;

        let json = out.result.to_pretty_json()?;
        let parsed = TypesettingResult::from_json_str(&json)?;
        let json_round_trip_ok = parsed.schema_version == TYPESETTING_SCHEMA_VERSION
            && parsed.pixel_integrity.outside_allowed_changed_pixels == 0;

        if !sibling_committed_ok || !rollback_restored_original_ok || !json_round_trip_ok {
            return Err(TypesettingError::RenderingFailed {
                detail: format!(
                    "typesetting self-test invariant failed: sibling_ok={sibling_committed_ok} rollback_ok={rollback_restored_original_ok} json_ok={json_round_trip_ok}"
                ),
            });
        }

        Ok(TypesettingSelfTestReport {
            bundled_turkish_fonts: bundled_tr,
            turkish_casing_ok,
            dialogue_layer_pixels: l_ok.render_rect.map_or(0, TsRect::area),
            dialogue_font_used: l_ok
                .font
                .as_ref()
                .map_or_else(|| "unknown".to_owned(), |f| f.family.clone()),
            dialogue_font_size_px: l_ok.layout.as_ref().map_or(0.0, |l| l.font_size_px),
            effect_rotated_pixels: eff_pixels,
            rollback_restored_original_ok,
            sibling_committed_ok,
            outside_allowed_changed_pixels: out
                .result
                .pixel_integrity
                .outside_allowed_changed_pixels,
            json_round_trip_ok,
            total_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    fn layout_and_optionally_render_item(
        &mut self,
        item: &AuthorizedTsWorkItem,
        fp: &str,
        page_w: u32,
        page_h: u32,
        do_render: bool,
        explicit_size: Option<f32>,
    ) -> (TextLayer, Option<RenderedTextLayer>, f64, f64) {
        let started = Instant::now();
        let translation = item.translation_text.clone();
        let mut active_style = item.style.clone();
        let display_text = apply_turkish_case_transform(&translation, active_style.case_transform);
        let fill_rgb = item.effective_fill_color;
        let safe_area = match &item.safe_area {
            Some(sa) => sa.clone(),
            None => {
                return (
                    build_failed_layer(
                        item,
                        fp,
                        display_text,
                        TypesettingReviewReason::UnsafeLayoutArea,
                        "missing safe layout area".to_owned(),
                        started.elapsed().as_secs_f64() * 1000.0,
                    ),
                    None,
                    0.0,
                    0.0,
                );
            }
        };

        // Guard bounded max region text length.
        if display_text.chars().count() > self.config.max_region_chars {
            return (
                build_failed_layer(
                    item,
                    fp,
                    display_text,
                    TypesettingReviewReason::TextOverflow,
                    format!(
                        "text exceeds max_region_chars ({})",
                        self.config.max_region_chars
                    ),
                    started.elapsed().as_secs_f64() * 1000.0,
                ),
                None,
                0.0,
                0.0,
            );
        }

        let mut active_mode =
            if active_style.preset == StylePreset::System && display_text.contains('\n') {
                LayoutMode::PreserveExplicitBreaks
            } else {
                self.config.layout_mode
            };

        let mut retry_history = Vec::new();
        let mut best_bundle: Option<(
            crate::types::FontSelection,
            TextStyle,
            crate::types::TextLayout,
        )> = None;

        for attempt in 0..=self.config.max_layout_retries {
            let font_res = self.fonts.resolve_font_for_region(
                active_style.font_family.as_deref(),
                active_style.font_role,
                active_style.font_weight,
                active_style.font_slant,
                &display_text,
            );
            let font_sel = match font_res {
                Ok(f) => f,
                Err(err) => {
                    return (
                        build_failed_layer(
                            item,
                            fp,
                            display_text,
                            TypesettingReviewReason::MissingFont,
                            err.to_string(),
                            started.elapsed().as_secs_f64() * 1000.0,
                        ),
                        None,
                        started.elapsed().as_secs_f64() * 1000.0,
                        0.0,
                    );
                }
            };

            match fit_text_layout(
                &mut self.fonts,
                &display_text,
                &font_sel,
                &active_style,
                &safe_area,
                active_mode,
                &self.config.font_size_policy,
                explicit_size,
            ) {
                Ok(lay) => {
                    let clean_fit = !lay.overflow_detected
                        && !lay.shape_violation_detected
                        && lay.missing_glyph_count == 0;

                    if attempt > 0 {
                        let mut r = Vec::new();
                        if lay.overflow_detected {
                            r.push(TypesettingReviewReason::TextOverflow);
                        }
                        if lay.shape_violation_detected {
                            r.push(TypesettingReviewReason::BubbleBoundaryViolation);
                        }
                        retry_history.push(LayoutRetryRecord {
                            attempt,
                            adjustment: format!("mode={active_mode:?} font={}", font_sel.family),
                            font_size_px: lay.font_size_px,
                            succeeded: clean_fit,
                            reasons: r,
                        });
                    }

                    let is_better = best_bundle.as_ref().is_none_or(|(_, _, prev)| {
                        (prev.overflow_detected && !lay.overflow_detected)
                            || (prev.overflow_detected == lay.overflow_detected
                                && lay.font_size_px > prev.font_size_px)
                    });
                    if is_better {
                        best_bundle = Some((font_sel, active_style.clone(), lay));
                    }
                    if clean_fit || attempt >= self.config.max_layout_retries {
                        break;
                    }

                    // Controlled retry adjustments (never duplicates identical config!).
                    match attempt {
                        0 => {
                            active_mode = LayoutMode::Balanced;
                            active_style.line_spacing_multiplier =
                                self.config.font_size_policy.min_line_spacing;
                        }
                        1 if self.config.allow_condensed_fallback => {
                            active_style.font_family = Some("Roboto Condensed".to_owned());
                            active_style.font_role = FontRole::Fallback;
                            active_style.letter_spacing_px = 0.0;
                        }
                        _ => {
                            active_style.stroke.enabled = false;
                            active_style.shadow.enabled = false;
                            active_mode = LayoutMode::Greedy;
                        }
                    }
                }
                Err(err) => {
                    retry_history.push(LayoutRetryRecord {
                        attempt,
                        adjustment: format!("layout error: {err}"),
                        font_size_px: 0.0,
                        succeeded: false,
                        reasons: vec![TypesettingReviewReason::RenderingFailed],
                    });
                    break;
                }
            }
        }

        let Some((font_sel, final_style, final_layout)) = best_bundle else {
            return (
                build_failed_layer(
                    item,
                    fp,
                    display_text,
                    TypesettingReviewReason::RenderingFailed,
                    "all layout attempts failed".to_owned(),
                    started.elapsed().as_secs_f64() * 1000.0,
                ),
                None,
                started.elapsed().as_secs_f64() * 1000.0,
                0.0,
            );
        };
        let layout_ms = started.elapsed().as_secs_f64() * 1000.0;

        let mut reasons = Vec::new();
        if final_layout.overflow_detected {
            reasons.push(TypesettingReviewReason::TextOverflow);
            if final_layout.font_size_px <= self.config.font_size_policy.min_font_size_px + 0.1 {
                reasons.push(TypesettingReviewReason::FontTooSmall);
            }
        }
        if final_layout.shape_violation_detected {
            reasons.push(TypesettingReviewReason::BubbleBoundaryViolation);
        }
        if final_layout.missing_glyph_count > 0 {
            reasons.push(TypesettingReviewReason::UnsupportedGlyph);
        }
        if item.contrast_ratio < self.config.min_contrast_ratio && !final_style.stroke.enabled {
            reasons.push(TypesettingReviewReason::LowContrast);
        }

        let rendered_text_joined = final_layout
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let text_complete = non_whitespace_content_matches(&display_text, &rendered_text_joined);
        if !text_complete {
            reasons.push(TypesettingReviewReason::IncompleteTextRendering);
        }

        // Only rasterize if requested and layout is non-overflowing & complete.
        let mut rendered_opt = None;
        let mut render_err: Option<String> = None;
        let t_rnd = Instant::now();
        if do_render
            && !final_layout.overflow_detected
            && text_complete
            && final_layout.missing_glyph_count == 0
        {
            match render_text_layer(
                &mut self.fonts,
                &final_layout,
                &font_sel,
                &final_style,
                fill_rgb,
                page_w,
                page_h,
            ) {
                Ok(rnd) => rendered_opt = Some(rnd),
                Err(err) => {
                    render_err = Some(err.to_string());
                    reasons.push(TypesettingReviewReason::RenderingFailed);
                }
            }
        }
        let rendering_ms = if do_render {
            t_rnd.elapsed().as_secs_f64() * 1000.0
        } else {
            0.0
        };

        reasons.sort();
        reasons.dedup();
        let has_blocking = final_layout.overflow_detected
            || !text_complete
            || final_layout.missing_glyph_count > 0
            || render_err.is_some();
        let status = if has_blocking {
            TextLayerStatus::Failed
        } else if !reasons.is_empty() {
            TextLayerStatus::RenderedReviewRequired
        } else {
            TextLayerStatus::Rendered
        };

        let quality = TypesettingQualityReport {
            translation_graphemes: count_non_whitespace_graphemes(&translation),
            display_graphemes: count_non_whitespace_graphemes(&display_text),
            text_complete,
            missing_glyph_count: final_layout.missing_glyph_count,
            fallback_used: font_sel.fallback_used,
            font_size_px: final_layout.font_size_px,
            line_count: final_layout.lines.len(),
            occupancy_ratio: final_layout.occupancy_ratio,
            contrast_ratio: item.contrast_ratio,
            overflow_detected: final_layout.overflow_detected,
            shape_violation_detected: final_layout.shape_violation_detected,
            collision_detected: false,
            rolled_back: false,
            requires_review: !reasons.is_empty(),
            review_reasons: reasons,
        };

        let layer = TextLayer {
            layer_id: item.layer_id.clone(),
            layer_order: item.layer_order,
            visible: !has_blocking,
            source_detection_id: item.det.id.clone(),
            source_ocr_id: item.ocr_id.clone(),
            source_translation_id: item.translation_id.clone(),
            source_cleaning_id: item.cleaning_id.clone(),
            source_cleaning_patch_id: item.cleaning_patch_id.clone(),
            parent_bubble_id: item.det.parent_bubble_id.clone(),
            source_image_fingerprint: fp.to_owned(),
            translation_text: translation,
            display_text,
            authorization: item.authorization,
            authorization_reason: item.authorization_reason.clone(),
            style: final_style,
            style_heuristic_note: item.style_heuristic_note.clone(),
            font: Some(font_sel),
            effective_fill_color: fill_rgb,
            safe_area: Some(safe_area),
            layout: Some(final_layout),
            render_rect: rendered_opt.as_ref().map(|r| r.page_rect),
            layer_asset_path: None,
            status,
            requires_review: quality.requires_review,
            quality,
            retry_history,
            processing_ms: started.elapsed().as_secs_f64() * 1000.0,
            error: render_err,
        };

        (layer, rendered_opt, layout_ms, rendering_ms)
    }
}

struct AuthorizedTsWorkItem {
    layer_id: String,
    layer_order: usize,
    det: DetectionTsRegion,
    ocr_id: Option<String>,
    translation_id: Option<String>,
    cleaning_id: Option<String>,
    cleaning_patch_id: Option<String>,
    translation_text: String,
    authorization: TypesettingAuthorization,
    authorization_reason: String,
    style: TextStyle,
    style_heuristic_note: Option<String>,
    effective_fill_color: [u8; 3],
    contrast_ratio: f32,
    safe_area: Option<SafeTextArea>,
}

fn validate_identities(
    size: ImageSize,
    fp: &str,
    det: &DetectionTsInput,
    tr: &TranslationTsInput,
    cln: &CleanerTsInput,
) -> TypesettingResultError<()> {
    if det.image.width != size.width() || det.image.height != size.height() {
        return Err(TypesettingError::SourceMismatch {
            artifact: "detections",
            detail: format!(
                "detections {}x{} != target {}x{}",
                det.image.width,
                det.image.height,
                size.width(),
                size.height()
            ),
        });
    }
    if let Some(ref dfp) = det.image.source_fingerprint
        && dfp != fp
    {
        return Err(TypesettingError::SourceMismatch {
            artifact: "detections",
            detail: format!("detection fingerprint `{dfp}` != `{fp}`"),
        });
    }
    if let Some((tw, th)) = tr.effective_dimensions()
        && (tw != size.width() || th != size.height())
    {
        return Err(TypesettingError::SourceMismatch {
            artifact: "translation",
            detail: format!(
                "translation {tw}x{th} != target {}x{}",
                size.width(),
                size.height()
            ),
        });
    }
    if let Some(tfp) = tr.effective_fingerprint()
        && tfp != fp
    {
        return Err(TypesettingError::SourceMismatch {
            artifact: "translation",
            detail: format!("translation fingerprint `{tfp}` != `{fp}`"),
        });
    }
    if cln.image.width != size.width() || cln.image.height != size.height() {
        return Err(TypesettingError::SourceMismatch {
            artifact: "cleaning",
            detail: format!(
                "cleaning {}x{} != target {}x{}",
                cln.image.width,
                cln.image.height,
                size.width(),
                size.height()
            ),
        });
    }
    if cln.image.source_image_fingerprint != fp {
        return Err(TypesettingError::SourceMismatch {
            artifact: "cleaning",
            detail: format!(
                "cleaning fingerprint `{}` != `{fp}`",
                cln.image.source_image_fingerprint
            ),
        });
    }
    Ok(())
}

fn build_authorized_work_items(
    original: &ImageBuffer,
    cleaned: &ImageBuffer,
    _fp: &str,
    detections: &DetectionTsInput,
    translation: &TranslationTsInput,
    cleaning: &CleanerTsInput,
    config: &TypesettingConfig,
) -> Vec<AuthorizedTsWorkItem> {
    let mut bubbles: HashMap<&str, TsRect> = HashMap::new();
    for r in &detections.regions {
        if r.class == "bubble"
            && let Some(rect) = bbox_to_clamped_ts_rect(r.bbox, original.width(), original.height())
        {
            bubbles.insert(r.id.as_str(), rect);
        }
    }

    let tr_by_det: HashMap<&str, &TranslationTsUnit> = translation
        .regions
        .iter()
        .map(|u| (u.source_detection_id.as_str(), u))
        .collect();
    let cln_by_det: HashMap<&str, &CleanerTsRegion> = cleaning
        .regions
        .iter()
        .map(|r| (r.source_detection_id.as_str(), r))
        .collect();
    let preserve_set: HashSet<&str> = config
        .preserve_region_ids
        .iter()
        .map(String::as_str)
        .collect();

    // Order text regions deterministically by reading_order_index.
    let mut text_dets: Vec<&DetectionTsRegion> = detections
        .regions
        .iter()
        .filter(|r| r.class != "bubble")
        .collect();
    text_dets.sort_by(|a, b| {
        a.reading_order_index
            .unwrap_or(usize::MAX)
            .cmp(&b.reading_order_index.unwrap_or(usize::MAX))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Count how many text regions share each parent_bubble_id so we partition shared bubbles cleanly!
    let mut bubble_members: HashMap<&str, Vec<&str>> = HashMap::new();
    for d in &text_dets {
        if let Some(ref bid) = d.parent_bubble_id {
            bubble_members
                .entry(bid.as_str())
                .or_default()
                .push(d.id.as_str());
        }
    }

    let mut items = Vec::with_capacity(text_dets.len());
    for (idx, det) in text_dets.iter().enumerate() {
        let layer_id = format!("text-layer-{:04}", idx + 1);
        let tr = tr_by_det.get(det.id.as_str()).copied();
        let cln = cln_by_det.get(det.id.as_str()).copied();

        let (auth, reason, tr_text) = evaluate_ts_authorization(det, tr, cln, &preserve_set);
        let (mut style, heur_note) = choose_region_style(&tr_text, &det.class, config);

        let text_rect = bbox_to_clamped_ts_rect(det.bbox, original.width(), original.height());
        let bubble_rect = det
            .parent_bubble_id
            .as_deref()
            .and_then(|bid| bubbles.get(bid).copied());

        let safe_area = text_rect.map(|tr_r| {
            let is_sys = matches!(style.preset, StylePreset::System | StylePreset::Narration);
            let base = estimate_safe_text_area(
                cleaned,
                tr_r,
                bubble_rect,
                &config.font_size_policy,
                is_sys,
            );
            if let Some(ref bid) = det.parent_bubble_id
                && let Some(members) = bubble_members.get(bid.as_str())
                && members.len() > 1
                && let Some(pos) = members.iter().position(|&id| id == det.id.as_str())
            {
                partition_shared_bubble_area(&base, pos, members.len())
            } else {
                base
            }
        });

        if let Some(ref sa) = safe_area
            && matches!(sa.shape, crate::types::LayoutShape::Ellipse { .. })
            && matches!(style.preset, StylePreset::System | StylePreset::Narration)
        {
            style.horizontal_alignment = crate::config::TextAlignment::Center;
        }

        let (effective_fill, contrast) = if let Some(ref sa) = safe_area {
            let ca = analyze_region_colors(
                cleaned,
                sa.bounds,
                style.fill_color,
                config.min_contrast_ratio,
            );
            if config.auto_contrast_stroke && ca.recommend_contrast_stroke && !style.stroke.enabled
            {
                style.stroke.enabled = true;
                style.stroke.color = ca.recommended_stroke_rgb;
                style.stroke.width_px = 2.0;
            }
            (ca.recommended_fill_rgb, ca.contrast_ratio)
        } else {
            (style.fill_color.unwrap_or([18, 18, 22]), 21.0)
        };

        items.push(AuthorizedTsWorkItem {
            layer_id,
            layer_order: idx,
            det: (*det).clone(),
            ocr_id: tr.map(|u| u.source_ocr_id.clone()),
            translation_id: tr.map(|u| u.translation_id.clone()),
            cleaning_id: cln.map(|c| c.cleaning_id.clone()),
            cleaning_patch_id: cln.and_then(|c| c.patch.as_ref().map(|p| p.patch_id.clone())),
            translation_text: tr_text,
            authorization: auth,
            authorization_reason: reason,
            style,
            style_heuristic_note: heur_note,
            effective_fill_color: effective_fill,
            contrast_ratio: contrast,
            safe_area,
        });
    }
    items
}

fn evaluate_ts_authorization(
    det: &DetectionTsRegion,
    tr: Option<&TranslationTsUnit>,
    cln: Option<&CleanerTsRegion>,
    preserve_set: &HashSet<&str>,
) -> (TypesettingAuthorization, String, String) {
    if preserve_set.contains(det.id.as_str()) {
        return (
            TypesettingAuthorization::Preserved,
            "explicitly preserved by preserve_region_ids".to_owned(),
            String::new(),
        );
    }
    let Some(t) = tr else {
        return (
            TypesettingAuthorization::MissingTranslation,
            format!("no translation found for `{}`", det.id),
            String::new(),
        );
    };
    let Some(ref text) = t.translated_text else {
        return (
            TypesettingAuthorization::MissingTranslation,
            format!("translation `{}` has null text", t.translation_id),
            String::new(),
        );
    };
    if text.trim().is_empty() || t.status == "failed" || t.status == "skipped" {
        return (
            TypesettingAuthorization::MissingTranslation,
            format!(
                "translation `{}` empty or failed (`{}`)",
                t.translation_id, t.status
            ),
            String::new(),
        );
    }
    if t.requires_review || t.status == "review_required" {
        return (
            TypesettingAuthorization::ReviewRequired,
            format!("translation `{}` flagged requires_review", t.translation_id),
            text.clone(),
        );
    }
    let Some(c) = cln else {
        return (
            TypesettingAuthorization::CleaningNotAuthorized,
            format!(
                "no cleaning record for `{}` (refusing to draw over uncleaned source)",
                det.id
            ),
            text.clone(),
        );
    };
    if c.status == "failed" {
        return (
            TypesettingAuthorization::CleaningFailed,
            format!("cleaning `{}` failed", c.cleaning_id),
            text.clone(),
        );
    }
    if c.status != "cleaned" && c.status != "cleaned_review_required" {
        return (
            TypesettingAuthorization::CleaningNotAuthorized,
            format!(
                "cleaning `{}` status=`{}` (not cleaned)",
                c.cleaning_id, c.status
            ),
            text.clone(),
        );
    }
    if c.patch.is_none() {
        return (
            TypesettingAuthorization::CleaningFailed,
            format!(
                "cleaning `{}` missing reversible patch metadata",
                c.cleaning_id
            ),
            text.clone(),
        );
    }
    if let Some(ref q) = c.quality
        && !q.ready_for_typesetting
    {
        return (
            TypesettingAuthorization::ReviewRequired,
            format!(
                "cleaning `{}` quality.ready_for_typesetting=false",
                c.cleaning_id
            ),
            text.clone(),
        );
    }
    (
        TypesettingAuthorization::Eligible,
        format!(
            "eligible: det={}, tr={}, clean={}",
            det.id, t.translation_id, c.cleaning_id
        ),
        text.clone(),
    )
}

fn load_cleaned_image_for_analysis(
    original: &ImageBuffer,
    cleaning: &CleanerTsInput,
    base_dir: Option<&Path>,
) -> ImageBuffer {
    if let (Some(dir), Some(assets)) = (base_dir, &cleaning.assets)
        && let Some(ref rel) = assets.cleaned_image_path
        && validate_safe_relative_asset_path(rel).is_ok()
        && let Ok(loaded) = decode_image_file(&dir.join(rel), &ImageLimits::default())
        && loaded.buffer.size() == original.size()
    {
        return loaded.buffer;
    }
    original.clone()
}

fn load_optional_protected_mask(
    cleaning: &CleanerTsInput,
    base_dir: Option<&Path>,
    size: ImageSize,
) -> Option<MaskBuffer> {
    let dir = base_dir?;
    let rel = cleaning.assets.as_ref()?.protected_mask_path.as_deref()?;
    validate_safe_relative_asset_path(rel).ok()?;
    let loaded = decode_image_file(&dir.join(rel), &ImageLimits::default()).ok()?;
    let mask = MaskBuffer::from_image_threshold(&loaded.buffer, 128).ok()?;
    if mask.size() == size {
        Some(mask)
    } else {
        None
    }
}

fn build_preserved_layer(item: &AuthorizedTsWorkItem, fp: &str) -> TextLayer {
    TextLayer {
        layer_id: item.layer_id.clone(),
        layer_order: item.layer_order,
        visible: false,
        source_detection_id: item.det.id.clone(),
        source_ocr_id: item.ocr_id.clone(),
        source_translation_id: item.translation_id.clone(),
        source_cleaning_id: item.cleaning_id.clone(),
        source_cleaning_patch_id: item.cleaning_patch_id.clone(),
        parent_bubble_id: item.det.parent_bubble_id.clone(),
        source_image_fingerprint: fp.to_owned(),
        translation_text: item.translation_text.clone(),
        display_text: item.translation_text.clone(),
        authorization: item.authorization,
        authorization_reason: item.authorization_reason.clone(),
        style: item.style.clone(),
        style_heuristic_note: item.style_heuristic_note.clone(),
        font: None,
        effective_fill_color: item.effective_fill_color,
        safe_area: item.safe_area.clone(),
        layout: None,
        render_rect: None,
        layer_asset_path: None,
        status: TextLayerStatus::Preserved,
        requires_review: item.authorization == TypesettingAuthorization::ReviewRequired,
        quality: TypesettingQualityReport {
            requires_review: item.authorization == TypesettingAuthorization::ReviewRequired,
            ..TypesettingQualityReport::default()
        },
        retry_history: Vec::new(),
        processing_ms: 0.0,
        error: None,
    }
}

fn build_failed_layer(
    item: &AuthorizedTsWorkItem,
    fp: &str,
    display_text: String,
    reason: TypesettingReviewReason,
    err: String,
    ms: f64,
) -> TextLayer {
    TextLayer {
        layer_id: item.layer_id.clone(),
        layer_order: item.layer_order,
        visible: false,
        source_detection_id: item.det.id.clone(),
        source_ocr_id: item.ocr_id.clone(),
        source_translation_id: item.translation_id.clone(),
        source_cleaning_id: item.cleaning_id.clone(),
        source_cleaning_patch_id: item.cleaning_patch_id.clone(),
        parent_bubble_id: item.det.parent_bubble_id.clone(),
        source_image_fingerprint: fp.to_owned(),
        translation_text: item.translation_text.clone(),
        display_text,
        authorization: item.authorization,
        authorization_reason: item.authorization_reason.clone(),
        style: item.style.clone(),
        style_heuristic_note: item.style_heuristic_note.clone(),
        font: None,
        effective_fill_color: item.effective_fill_color,
        safe_area: item.safe_area.clone(),
        layout: None,
        render_rect: None,
        layer_asset_path: None,
        status: TextLayerStatus::Failed,
        requires_review: true,
        quality: TypesettingQualityReport {
            requires_review: true,
            review_reasons: vec![reason],
            ..TypesettingQualityReport::default()
        },
        retry_history: Vec::new(),
        processing_ms: ms,
        error: Some(err),
    }
}

#[allow(clippy::type_complexity)]
fn build_rollback_self_test_scene() -> TypesettingResultError<(
    ImageBuffer,
    DetectionTsInput,
    TranslationTsInput,
    CleanerTsInput,
    HashMap<String, (ImageBuffer, MaskBuffer)>,
)> {
    let w = 400u32;
    let h = 260u32;
    let mut rgb = vec![250u8; (w as usize) * (h as usize) * 3];
    // Original dark source strokes inside region 1 [40..220, 60..180] and region 2 [308..332, 111..129]
    for y in 95..145usize {
        for x in 70..190usize {
            let i = (y * (w as usize) + x) * 3;
            rgb[i] = 30;
            rgb[i + 1] = 30;
            rgb[i + 2] = 30;
        }
    }
    for y in 111..129usize {
        for x in 308..332usize {
            let i = (y * (w as usize) + x) * 3;
            rgb[i] = 30;
            rgb[i + 1] = 30;
            rgb[i + 2] = 30;
        }
    }
    let orig = ImageBuffer::from_raw(ImageSize::new(w, h)?, PixelFormat::Rgb8, rgb)?;
    let fp = compute_image_fingerprint(&orig);

    let det = DetectionTsInput {
        schema_version: 1,
        image: crate::types::DetectionTsImage {
            width: w,
            height: h,
            source_fingerprint: Some(fp.clone()),
        },
        regions: vec![
            DetectionTsRegion {
                id: "bub-1".to_owned(),
                class: "bubble".to_owned(),
                bbox: crate::types::TsBBox {
                    x1: 30.0,
                    y1: 40.0,
                    x2: 240.0,
                    y2: 200.0,
                },
                parent_bubble_id: None,
                reading_order_index: None,
                review_required: false,
            },
            DetectionTsRegion {
                id: "det-ok".to_owned(),
                class: "text_in_bubble".to_owned(),
                bbox: crate::types::TsBBox {
                    x1: 60.0,
                    y1: 80.0,
                    x2: 200.0,
                    y2: 160.0,
                },
                parent_bubble_id: Some("bub-1".to_owned()),
                reading_order_index: Some(0),
                review_required: false,
            },
            DetectionTsRegion {
                id: "det-overflow".to_owned(),
                class: "text_in_bubble".to_owned(),
                bbox: crate::types::TsBBox {
                    x1: 308.0,
                    y1: 111.0,
                    x2: 332.0,
                    y2: 129.0,
                },
                parent_bubble_id: None,
                reading_order_index: Some(1),
                review_required: false,
            },
        ],
    };

    let tr = TranslationTsInput {
        schema_version: 1,
        source: Some(crate::types::TranslationTsSource {
            image_width: w,
            image_height: h,
            image_fingerprint_sha256: fp.clone(),
        }),
        source_image_fingerprint: None,
        source_image_width: None,
        source_image_height: None,
        regions: vec![
            TranslationTsUnit {
                translation_id: "tr-1".to_owned(),
                source_ocr_id: "ocr-1".to_owned(),
                source_detection_id: "det-ok".to_owned(),
                parent_bubble_id: Some("bub-1".to_owned()),
                reading_order: Some(0),
                status: "success".to_owned(),
                requires_review: false,
                translated_text: Some("Şimdi ne yapacağız?".to_owned()),
            },
            TranslationTsUnit {
                translation_id: "tr-2".to_owned(),
                source_ocr_id: "ocr-2".to_owned(),
                source_detection_id: "det-overflow".to_owned(),
                parent_bubble_id: None,
                reading_order: Some(1),
                status: "success".to_owned(),
                requires_review: false,
                translated_text: Some(
                    "Bu olağanüstü uzun Türkçe diyalog asla 24x18 piksel küçücük bir kutuya sığamaz ve zorla geri alınmalıdır!"
                        .to_owned(),
                ),
            },
        ],
    };

    let p1 = CleanerPatchRef {
        patch_id: "patch-1".to_owned(),
        source_image_fingerprint: fp.clone(),
        source_region_ids: vec!["det-ok".to_owned()],
        origin_x: 70,
        origin_y: 95,
        width: 120,
        height: 50,
        cleaned_pixel_asset: "patches/p1.png".to_owned(),
        mask_asset: "masks/p1.png".to_owned(),
    };
    let p2 = CleanerPatchRef {
        patch_id: "patch-2".to_owned(),
        source_image_fingerprint: fp.clone(),
        source_region_ids: vec!["det-overflow".to_owned()],
        origin_x: 308,
        origin_y: 111,
        width: 24,
        height: 18,
        cleaned_pixel_asset: "patches/p2.png".to_owned(),
        mask_asset: "masks/p2.png".to_owned(),
    };

    let cln = CleanerTsInput {
        schema_version: 1,
        image: crate::types::CleanerTsImage {
            width: w,
            height: h,
            source_image_fingerprint: fp,
        },
        assets: None,
        regions: vec![
            CleanerTsRegion {
                cleaning_id: "clean-1".to_owned(),
                source_detection_id: "det-ok".to_owned(),
                source_ocr_id: Some("ocr-1".to_owned()),
                source_translation_id: Some("tr-1".to_owned()),
                parent_bubble_id: Some("bub-1".to_owned()),
                authorization: "authorized".to_owned(),
                status: "cleaned".to_owned(),
                requires_review: false,
                mask_bbox: None,
                patch: Some(p1),
                quality: Some(crate::types::CleanerTsQuality {
                    ready_for_typesetting: true,
                    requires_review: false,
                }),
            },
            CleanerTsRegion {
                cleaning_id: "clean-2".to_owned(),
                source_detection_id: "det-overflow".to_owned(),
                source_ocr_id: Some("ocr-2".to_owned()),
                source_translation_id: Some("tr-2".to_owned()),
                parent_bubble_id: None,
                authorization: "authorized".to_owned(),
                status: "cleaned".to_owned(),
                requires_review: false,
                mask_bbox: None,
                patch: Some(p2),
                quality: Some(crate::types::CleanerTsQuality {
                    ready_for_typesetting: true,
                    requires_review: false,
                }),
            },
        ],
    };

    let mut mem = HashMap::new();
    mem.insert(
        "patch-1".to_owned(),
        (
            ImageBuffer::from_raw(
                ImageSize::new(120, 50)?,
                PixelFormat::Rgb8,
                vec![250u8; 120 * 50 * 3],
            )?,
            MaskBuffer::from_raw(
                ImageSize::new(120, 50)?,
                MaskKind::Binary,
                vec![255u8; 120 * 50],
            )?,
        ),
    );
    mem.insert(
        "patch-2".to_owned(),
        (
            ImageBuffer::from_raw(
                ImageSize::new(24, 18)?,
                PixelFormat::Rgb8,
                vec![250u8; 24 * 18 * 3],
            )?,
            MaskBuffer::from_raw(
                ImageSize::new(24, 18)?,
                MaskKind::Binary,
                vec![255u8; 24 * 18],
            )?,
        ),
    );

    Ok((orig, det, tr, cln, mem))
}
