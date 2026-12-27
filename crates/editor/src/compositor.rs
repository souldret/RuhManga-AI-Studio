//! Authoritative Rust Editor Final Compositor, Transactional Cleaning Rollback,
//! Pixel-Integrity Verifier, Viewport Tile Renderer (for long webtoons), and Lossless Exporter.
//!
//! Guarantees:
//! - Final manga image is NEVER produced from Konva `stage.toDataURL()`.
//! - Selection boxes, guides, Transformer handles, and mask overlays NEVER enter final output.
//! - Composition order:
//!   `Immutable Original` -> `Authorized Cleaning Patches (with Task 009 Rollback)` ->
//!   `Visible Manual Artwork Patches` -> `Visible Validated Rust Text Layers`.
//! - Every pixel outside `(cleaning_masks ∪ artwork_masks ∪ text_ink)` MUST equal the original
//!   image bit-for-bit (`outside_allowed_changed_pixels == 0`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ruhmanga_detection::compute_image_fingerprint;
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, OutputFormat, PixelFormat, PngCompression, SaveOptions,
    decode_image_file, save_image_file,
};
use ruhmanga_pipeline::sha256_file;
use ruhmanga_typesetting::{
    FontManager, FontRole, FontSizePolicy, LayoutMode, LayoutShape, RenderedTextLayer,
    SafeTextArea, TsRect, composite_text_layer_onto_canvas, fit_text_layout, render_text_layer,
};
use serde::{Deserialize, Serialize};

use crate::coordinates::ImageRect;
use crate::document::{EditableTextLayer, EditorDocument};
use crate::error::{EditorError, EditorResult};
use crate::storage::EditorWorkspace;

/// Validation & pixel integrity report produced before final export or on demand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorValidationReport {
    pub passed: bool,
    pub revision: u64,
    pub source_file_unchanged: bool,
    pub source_fingerprint_verified: bool,
    pub dimensions_match: bool,
    pub rolled_back_cleaning_patches: Vec<String>,
    pub overflow_text_layers: Vec<String>,
    pub stale_cleaning_regions: Vec<String>,
    pub review_required_regions: Vec<String>,
    pub outside_allowed_changed_pixels: u64,
    pub protected_pixels_changed: u64,
    pub issues: Vec<String>,
    pub warnings: Vec<String>,
}

/// Output summary of `export_editor_document`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorExportReport {
    pub document_id: String,
    pub exported_revision: u64,
    pub destination_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub output_sha256: String,
    pub byte_size: u64,
    pub validation: EditorValidationReport,
}

/// Renders ONE `EditableTextLayer` using real `ruhmanga-typesetting` (Cosmic Text + Swash + tiny-skia),
/// storing the compact region-local transparent RGBA8 PNG in `workspace` and updating layer metrics.
pub fn render_editable_text_layer(
    fonts: &mut FontManager,
    workspace: &EditorWorkspace,
    doc_w: u32,
    doc_h: u32,
    bubble_shape: Option<(TsRect, LayoutShape)>,
    layer: &mut EditableTextLayer,
) -> EditorResult<RenderedTextLayer> {
    if layer.text.trim().is_empty() {
        return Err(EditorError::ValidationFailed {
            detail: format!("text layer `{}` cannot be empty", layer.layer_id),
        });
    }
    let display_text = ruhmanga_typesetting::apply_turkish_case_transform(
        &ruhmanga_typesetting::normalize_turkish_nfc(&layer.text),
        layer.style.case_transform,
    );
    let requested_family = layer.style.font_family.as_deref();
    let font_sel = fonts
        .resolve_font_for_region(
            requested_family,
            FontRole::Dialogue,
            layer.style.font_weight,
            layer.style.font_slant,
            &display_text,
        )
        .map_err(|e| EditorError::ValidationFailed {
            detail: format!("font resolution failed for `{}`: {e}", layer.layer_id),
        })?;

    let (bounds, shape) =
        bubble_shape.unwrap_or((layer.bounds, LayoutShape::Rectangle { rect: layer.bounds }));
    let safe_area = SafeTextArea {
        bounds,
        shape,
        padding_px: 4,
        is_heuristic: false,
        source_kind: "editor_text_layer".to_owned(),
    };
    let policy = FontSizePolicy {
        min_font_size_px: 11.0,
        max_font_size_px: 96.0,
        ..FontSizePolicy::default()
    };

    let layout = fit_text_layout(
        fonts,
        &display_text,
        &font_sel,
        &layer.style,
        &safe_area,
        LayoutMode::ShapeAware,
        &policy,
        layer.explicit_font_size_px,
    )
    .map_err(|e| EditorError::ValidationFailed {
        detail: format!("text layout failed for `{}`: {e}", layer.layer_id),
    })?;

    let mut rendered = render_text_layer(
        fonts,
        &layout,
        &font_sel,
        &layer.style,
        layer.fill_rgb,
        doc_w,
        doc_h,
    )
    .map_err(|e| EditorError::ValidationFailed {
        detail: format!("text rasterization failed for `{}`: {e}", layer.layer_id),
    })?;

    // Apply layer-level opacity cleanly to straight RGBA alpha channel.
    let op = layer.opacity.clamp(0.05, 1.0);
    if (op - 1.0).abs() > 1e-3 {
        let mut raw = rendered.rgba.as_bytes().to_vec();
        for px in raw.as_chunks_mut::<4>().0 {
            px[3] = ((f32::from(px[3]) * op).round().clamp(0.0, 255.0)) as u8;
        }
        rendered.rgba = ImageBuffer::from_raw(
            ImageSize::new(rendered.rgba.width(), rendered.rgba.height()).map_err(|e| {
                EditorError::ValidationFailed {
                    detail: e.to_string(),
                }
            })?,
            PixelFormat::Rgba8,
            raw,
        )
        .map_err(|e| EditorError::ValidationFailed {
            detail: e.to_string(),
        })?;
    }

    let rel = workspace.store_png_asset(&rendered.rgba)?;
    layer.rendered_asset = Some(rel);
    layer.rendered_rect = Some(rendered.page_rect);
    layer.resolved_font_family = Some(font_sel.family);
    layer.fallback_used = font_sel.fallback_used;
    layer.overflow_detected = layout.overflow_detected;
    layer.missing_glyphs = layout.missing_glyph_count;
    layer.dirty = false;

    Ok(rendered)
}

/// Authoritatively composes the full-resolution edited manga image directly from the immutable
/// original source + cleaning patches (with Task 009 rollback) + manual artwork patches + text layers,
/// AND computes exact pixel integrity outside the union of allowed modification masks!
pub fn compose_and_validate_document(
    doc: &mut EditorDocument,
    workspace: &EditorWorkspace,
    fonts: &mut FontManager,
) -> EditorResult<(ImageBuffer, EditorValidationReport)> {
    let mut issues = Vec::new();
    let mut warnings = Vec::new();

    if !doc.source_image_path.is_file() {
        return Err(EditorError::SourceMismatch {
            detail: format!(
                "source image `{}` not found",
                doc.source_image_path.display()
            ),
        });
    }
    let (actual_sha, _) =
        sha256_file(&doc.source_image_path).map_err(|e| EditorError::SourceMismatch {
            detail: e.to_string(),
        })?;
    let source_file_unchanged = actual_sha == doc.source_file_sha256;
    if !source_file_unchanged {
        issues.push(format!(
            "original source file SHA-256 mismatch (expected {}, got {actual_sha})",
            doc.source_file_sha256
        ));
    }

    let original = decode_image_file(&doc.source_image_path, &ImageLimits::default())
        .map_err(|e| EditorError::SourceMismatch {
            detail: format!("failed to decode source image: {e}"),
        })?
        .buffer;
    let actual_fp = compute_image_fingerprint(&original);
    let source_fingerprint_verified = actual_fp == doc.source_image_fingerprint;
    if !source_fingerprint_verified {
        issues.push("decoded source pixel fingerprint mismatch".to_owned());
    }

    let w = original.width();
    let h = original.height();
    let dimensions_match = w == doc.image_width && h == doc.image_height;
    if !dimensions_match {
        issues.push(format!(
            "source dimensions {}x{} do not match document {}x{}",
            w, h, doc.image_width, doc.image_height
        ));
    }

    // Ensure every visible dirty text layer has an up-to-date authoritative Rust raster PNG!
    let bubble_shapes: std::collections::HashMap<String, (TsRect, LayoutShape)> = doc
        .regions
        .iter()
        .filter_map(|r| {
            r.bubble_geometry
                .as_ref()
                .map(|g| (r.region_id.clone(), g.to_layout_shape(w, h)))
        })
        .collect();

    for layer in &mut doc.text_layers {
        if layer.visible && (layer.dirty || layer.rendered_asset.is_none()) {
            let shape = layer
                .region_id
                .as_ref()
                .and_then(|rid| bubble_shapes.get(rid).cloned());
            match render_editable_text_layer(fonts, workspace, w, h, shape, layer) {
                Ok(_) => {
                    doc.stage_metrics.typesetting_renders =
                        doc.stage_metrics.typesetting_renders.saturating_add(1);
                }
                Err(err) => {
                    layer.overflow_detected = true;
                    warnings.push(format!(
                        "text layer `{}` failed to render: {err}",
                        layer.layer_id
                    ));
                }
            }
        }
    }

    // Build page-level protected mask union (for integrity audit) & detect stale/review regions.
    let total_px = (w as usize) * (h as usize);
    let mut allowed_mask = vec![0u8; total_px];
    let mut protected_mask = vec![0u8; total_px];
    let mut override_allowed_mask = vec![0u8; total_px];
    let mut stale_cleaning_regions = Vec::new();
    let mut review_required_regions = Vec::new();

    for r in &doc.regions {
        if r.review_required && !r.human_reviewed {
            review_required_regions.push(r.region_id.clone());
        }
        if let Some(ref m) = r.mask {
            if m.cleaning_stale {
                stale_cleaning_regions.push(r.region_id.clone());
            }
            if let Some(ref prot_rel) = m.protected_asset
                && let Ok(prot_buf) = workspace.load_verified_png_asset(prot_rel)
            {
                stamp_binary_into_page(&mut protected_mask, w, h, m.rect, &prot_buf);
            }
        }
    }

    // Transactional Cleaning Rollback invariant (Task 009 + Task 013 Phase Z/AJ):
    // If a cleaning patch's linked translation text layer is hidden, missing, empty, or overflowed,
    // roll back the cleaning patch (and its shared transaction group!) so ZERO empty auto-cleaned
    // bubbles ever enter the final image!
    let mut overflow_text_layers = Vec::new();
    let mut invalid_text_regions: BTreeSet<String> = BTreeSet::new();
    for layer in &doc.text_layers {
        if layer.overflow_detected {
            overflow_text_layers.push(layer.layer_id.clone());
        }
        if let Some(ref rid) = layer.region_id
            && (!layer.visible
                || layer.overflow_detected
                || layer.text.trim().is_empty()
                || layer.rendered_asset.is_none())
        {
            invalid_text_regions.insert(rid.clone());
        }
    }
    let mut rolled_back_groups: BTreeSet<String> = BTreeSet::new();
    for p in &doc.cleaning_patches {
        if invalid_text_regions.contains(&p.region_id)
            && let Some(ref gid) = p.transaction_group_id
        {
            rolled_back_groups.insert(gid.clone());
        }
    }

    // Start compositing strictly from a fresh clone of the immutable original image!
    let mut canvas = original.clone();
    let mut rolled_back_cleaning_patches = Vec::new();

    // 1. Apply enabled, non-rolled-back cleaning patches strictly inside their binary masks.
    for p in &doc.cleaning_patches {
        if !p.enabled || p.restored_original {
            continue;
        }
        let group_rolled = p
            .transaction_group_id
            .as_ref()
            .is_some_and(|g| rolled_back_groups.contains(g));
        if invalid_text_regions.contains(&p.region_id) || group_rolled {
            rolled_back_cleaning_patches.push(p.patch_id.clone());
            warnings.push(format!(
                "cleaning patch `{}` rolled back to original to prevent empty/overflowed bubble",
                p.patch_id
            ));
            continue;
        }
        let cleaned_buf = workspace.load_verified_png_asset(&p.cleaned_asset)?;
        let mask_buf = workspace.load_verified_png_asset(&p.mask_asset)?;
        composite_masked_rgb_patch(
            &mut canvas,
            &mut allowed_mask,
            &protected_mask,
            p.rect,
            &cleaned_buf,
            &mask_buf,
        )?;
    }

    // 2. Apply visible manual artwork patches (e.g., Clone Stamp) using straight alpha compositing.
    for a in &doc.artwork_patches {
        if !a.visible {
            continue;
        }
        let rgba_buf = workspace.load_verified_png_asset(&a.rgba_asset)?;
        let mask_buf = workspace.load_verified_png_asset(&a.mask_asset)?;
        composite_rgba_artwork_patch(
            &mut canvas,
            &mut allowed_mask,
            if a.allow_protected_override {
                Some(&mut override_allowed_mask)
            } else {
                None
            },
            a.rect,
            &rgba_buf,
            &mask_buf,
            a.opacity,
        )?;
    }

    // 3. Composite visible validated Rust text layers (excluding rolled-back/overflowed translation layers).
    for layer in &doc.text_layers {
        if !layer.visible || layer.overflow_detected {
            continue;
        }
        if let (Some(rel), Some(rect)) = (&layer.rendered_asset, layer.rendered_rect) {
            let rgba_buf = workspace.load_verified_png_asset(rel)?;
            let rtl = RenderedTextLayer {
                page_rect: rect,
                rgba: rgba_buf,
                non_transparent_pixels: 0,
            };
            composite_text_layer_onto_canvas(&mut canvas, &rtl, Some(&mut allowed_mask)).map_err(
                |e| EditorError::ValidationFailed {
                    detail: format!("failed to composite text layer `{}`: {e}", layer.layer_id),
                },
            )?;
        }
    }

    // 4. Exact pixel-by-pixel integrity audit against immutable original!
    let (outside_allowed_changed_pixels, protected_pixels_changed) = verify_pixel_integrity(
        &original,
        &canvas,
        &allowed_mask,
        &protected_mask,
        &override_allowed_mask,
    );
    if outside_allowed_changed_pixels > 0 {
        issues.push(format!(
            "pixel integrity violation: {outside_allowed_changed_pixels} pixel(s) changed outside allowed modification area"
        ));
    }
    if protected_pixels_changed > 0 {
        issues.push(format!(
            "protected pixel violation: {protected_pixels_changed} protected pixel(s) changed without override"
        ));
    }

    doc.stage_metrics.composite_builds = doc.stage_metrics.composite_builds.saturating_add(1);

    let report = EditorValidationReport {
        passed: issues.is_empty(),
        revision: doc.revision,
        source_file_unchanged,
        source_fingerprint_verified,
        dimensions_match,
        rolled_back_cleaning_patches,
        overflow_text_layers,
        stale_cleaning_regions,
        review_required_regions,
        outside_allowed_changed_pixels,
        protected_pixels_changed,
        issues,
        warnings,
    };

    Ok((canvas, report))
}

/// Renders a viewport-bounded crop tile (`rect` in original image pixels) for ultra-tall webtoons
/// (`1080×30,000`–`50,000`) so the Konva canvas never uploads a monolithic 50,000px texture!
pub fn crop_canvas_tile(canvas: &ImageBuffer, rect: ImageRect) -> EditorResult<ImageBuffer> {
    let x1 = rect.x1.min(canvas.width());
    let y1 = rect.y1.min(canvas.height());
    if x1 <= rect.x0 || y1 <= rect.y0 {
        return Err(EditorError::InvalidGeometry {
            detail: format!(
                "tile rect {rect:?} outside canvas {}x{}",
                canvas.width(),
                canvas.height()
            ),
        });
    }
    let tw = (x1 - rect.x0) as usize;
    let th = (y1 - rect.y0) as usize;
    let ch = usize::from(canvas.format().channels());
    let src = canvas.as_bytes();
    let src_stride = (canvas.width() as usize) * ch;
    let mut out = Vec::with_capacity(tw * th * ch);
    for y in rect.y0..y1 {
        let row_start = (y as usize) * src_stride + (rect.x0 as usize) * ch;
        out.extend_from_slice(&src[row_start..(row_start + tw * ch)]);
    }
    let size = ImageSize::new(tw as u32, th as u32).map_err(|e| EditorError::InvalidGeometry {
        detail: e.to_string(),
    })?;
    ImageBuffer::from_raw(size, canvas.format(), out).map_err(|e| EditorError::InvalidGeometry {
        detail: e.to_string(),
    })
}

/// Validates and exports the authoritative Rust-composited final edited manga image!
/// Refuses to overwrite the original source image path!
pub fn export_verified_document(
    doc: &mut EditorDocument,
    workspace: &EditorWorkspace,
    fonts: &mut FontManager,
    destination: &Path,
    format: OutputFormat,
    allow_review_warnings: bool,
) -> EditorResult<EditorExportReport> {
    if destination.as_os_str().is_empty() {
        return Err(EditorError::SecurityRejected {
            detail: "export destination path cannot be empty".to_owned(),
        });
    }
    if destination == doc.source_image_path {
        return Err(EditorError::SecurityRejected {
            detail: "refusing to overwrite original source image file".to_owned(),
        });
    }
    if let (Ok(s), Ok(d)) = (
        fs::canonicalize(&doc.source_image_path),
        fs::canonicalize(destination),
    ) && s == d
    {
        return Err(EditorError::SecurityRejected {
            detail: "refusing to overwrite original source image file".to_owned(),
        });
    }

    let (canvas, validation) = compose_and_validate_document(doc, workspace, fonts)?;
    if !validation.passed {
        return Err(EditorError::ValidationFailed {
            detail: validation.issues.join("; "),
        });
    }
    if !allow_review_warnings
        && (!validation.review_required_regions.is_empty()
            || !validation.stale_cleaning_regions.is_empty())
    {
        return Err(EditorError::ValidationFailed {
            detail: format!(
                "document has {} review-required and {} stale-cleaning region(s); confirm export explicitly",
                validation.review_required_regions.len(),
                validation.stale_cleaning_regions.len()
            ),
        });
    }

    if let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| EditorError::io(parent, e))?;
    }

    let limits = ImageLimits::default();
    let saved = save_image_file(
        &canvas,
        destination,
        Some(&doc.source_image_path),
        &SaveOptions {
            format,
            overwrite: true,
            jpeg_alpha_background: [255, 255, 255],
            verify_after_save: true,
        },
        &limits,
    )
    .map_err(|e| EditorError::ValidationFailed {
        detail: format!("failed to save exported image: {e}"),
    })?;

    let (output_sha256, _) =
        sha256_file(destination).map_err(|e| EditorError::ValidationFailed {
            detail: e.to_string(),
        })?;

    Ok(EditorExportReport {
        document_id: doc.document_id.clone(),
        exported_revision: doc.revision,
        destination_path: destination.to_path_buf(),
        width: canvas.width(),
        height: canvas.height(),
        output_sha256,
        byte_size: saved.bytes_written,
        validation,
    })
}

fn stamp_binary_into_page(
    page_mask: &mut [u8],
    page_w: u32,
    page_h: u32,
    rect: ImageRect,
    local_mask: &ImageBuffer,
) {
    let mw = local_mask.width() as usize;
    let mh = local_mask.height() as usize;
    let mch = usize::from(local_mask.format().channels());
    let mbytes = local_mask.as_bytes();
    for ly in 0..mh {
        let py = rect.y0 + ly as u32;
        if py >= page_h {
            continue;
        }
        for lx in 0..mw {
            let px = rect.x0 + lx as u32;
            if px >= page_w {
                continue;
            }
            if mbytes[(ly * mw + lx) * mch] > 127 {
                page_mask[(py as usize) * (page_w as usize) + (px as usize)] = 255;
            }
        }
    }
}

fn composite_masked_rgb_patch(
    canvas: &mut ImageBuffer,
    allowed_mask: &mut [u8],
    protected_mask: &[u8],
    rect: ImageRect,
    cleaned: &ImageBuffer,
    mask: &ImageBuffer,
) -> EditorResult<()> {
    let page_w = canvas.width() as usize;
    let page_h = canvas.height() as usize;
    let c_ch = usize::from(canvas.format().channels());
    let p_ch = usize::from(cleaned.format().channels());
    let m_ch = usize::from(mask.format().channels());
    let pw = cleaned.width().min(mask.width()) as usize;
    let ph = cleaned.height().min(mask.height()) as usize;

    let pbytes = cleaned.as_bytes();
    let mbytes = mask.as_bytes();
    let cbytes = canvas.as_bytes_mut();

    for ly in 0..ph {
        let py = (rect.y0 as usize) + ly;
        if py >= page_h {
            continue;
        }
        for lx in 0..pw {
            let px = (rect.x0 as usize) + lx;
            if px >= page_w {
                continue;
            }
            let page_idx = py * page_w + px;
            if mbytes[(ly * (mask.width() as usize) + lx) * m_ch] <= 127 {
                continue;
            }
            if protected_mask[page_idx] > 0 {
                continue;
            }
            let s_off = (ly * (cleaned.width() as usize) + lx) * p_ch;
            let d_off = page_idx * c_ch;
            let (r, g, b) = if p_ch == 1 {
                (pbytes[s_off], pbytes[s_off], pbytes[s_off])
            } else {
                (pbytes[s_off], pbytes[s_off + 1], pbytes[s_off + 2])
            };
            if c_ch == 1 {
                cbytes[d_off] = r;
            } else {
                cbytes[d_off] = r;
                cbytes[d_off + 1] = g;
                cbytes[d_off + 2] = b;
            }
            allowed_mask[page_idx] = 255;
        }
    }
    Ok(())
}

fn composite_rgba_artwork_patch(
    canvas: &mut ImageBuffer,
    allowed_mask: &mut [u8],
    mut override_allowed: Option<&mut [u8]>,
    rect: ImageRect,
    rgba: &ImageBuffer,
    mask: &ImageBuffer,
    layer_opacity: f32,
) -> EditorResult<()> {
    let page_w = canvas.width() as usize;
    let page_h = canvas.height() as usize;
    let c_ch = usize::from(canvas.format().channels());
    let m_ch = usize::from(mask.format().channels());
    let pw = rgba.width().min(mask.width()) as usize;
    let ph = rgba.height().min(mask.height()) as usize;
    let pbytes = rgba.as_bytes();
    let mbytes = mask.as_bytes();
    let cbytes = canvas.as_bytes_mut();
    let op = layer_opacity.clamp(0.0, 1.0);

    for ly in 0..ph {
        let py = (rect.y0 as usize) + ly;
        if py >= page_h {
            continue;
        }
        for lx in 0..pw {
            let px = (rect.x0 as usize) + lx;
            if px >= page_w {
                continue;
            }
            if mbytes[(ly * (mask.width() as usize) + lx) * m_ch] <= 127 {
                continue;
            }
            let s_off = (ly * (rgba.width() as usize) + lx) * 4;
            let alpha = (f32::from(pbytes[s_off + 3]) / 255.0) * op;
            if alpha <= 0.002 {
                continue;
            }
            let page_idx = py * page_w + px;
            let d_off = page_idx * c_ch;
            let inv = 1.0 - alpha;
            if c_ch == 1 {
                let v = f32::from(pbytes[s_off]) * alpha + f32::from(cbytes[d_off]) * inv;
                cbytes[d_off] = v.round().clamp(0.0, 255.0) as u8;
            } else {
                for ch in 0..3 {
                    let v =
                        f32::from(pbytes[s_off + ch]) * alpha + f32::from(cbytes[d_off + ch]) * inv;
                    cbytes[d_off + ch] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
            allowed_mask[page_idx] = 255;
            if let Some(ref mut ov) = override_allowed {
                ov[page_idx] = 255;
            }
        }
    }
    Ok(())
}

fn verify_pixel_integrity(
    original: &ImageBuffer,
    final_img: &ImageBuffer,
    allowed_mask: &[u8],
    protected_mask: &[u8],
    override_allowed: &[u8],
) -> (u64, u64) {
    let ch = usize::from(original.format().channels());
    let ob = original.as_bytes();
    let fb = final_img.as_bytes();
    let total = (original.width() as usize) * (original.height() as usize);
    let mut outside = 0u64;
    let mut protected_changed = 0u64;
    for i in 0..total {
        let off = i * ch;
        let diff = (0..ch).any(|c| ob[off + c] != fb[off + c]);
        if !diff {
            continue;
        }
        if allowed_mask[i] == 0 {
            outside += 1;
        }
        if protected_mask[i] > 0 && override_allowed[i] == 0 {
            protected_changed += 1;
        }
    }
    (outside, protected_changed)
}

/// Default lossless PNG export format helper.
#[must_use]
pub const fn default_lossless_png_format() -> OutputFormat {
    OutputFormat::Png {
        compression: PngCompression::Default,
    }
}
