//! Collision detection and **Transactional Cleaning Rollback** (Phase V & Phase X).
//!
//! Mandatory Invariant:
//! Every committed automatic cleaning patch MUST have all associated text regions successfully
//! rendered and collision-free. If ANY region inside a shared or overlapping cleaning transaction
//! group fails typesetting (overflow, missing font/glyph, collision, or rendering error), the
//! ENTIRE transaction group's cleaning patches are EXCLUDED during recomposition from the immutable
//! original image — guaranteeing ZERO empty automatically-cleaned speech bubbles!

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ruhmanga_image::{
    ImageBuffer, ImageLimits, MaskBuffer, MaskKind, PixelFormat, decode_image_file,
};

use crate::error::{TypesettingError, TypesettingResultError};
use crate::rendering::{RenderedTextLayer, composite_text_layer_into_slice};
use crate::types::{
    CleanerPatchRef, CleaningTransactionGroup, TextLayer, TextLayerStatus, TsRect,
    TypesettingReviewReason, compute_image_fingerprint, validate_safe_relative_asset_path,
};

/// Checks for text-to-text collisions (both bounding box AND actual non-transparent alpha pixels)
/// and text-to-protected-mask collisions across all rendered candidate layers.
pub fn detect_layer_collisions(
    layers: &mut [TextLayer],
    rendered_map: &HashMap<String, RenderedTextLayer>,
    protected_mask: Option<&MaskBuffer>,
) {
    let ids: Vec<String> = layers
        .iter()
        .filter(|l| {
            matches!(
                l.status,
                TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
            ) && rendered_map.contains_key(&l.layer_id)
        })
        .map(|l| l.layer_id.clone())
        .collect();

    let mut collided: HashSet<String> = HashSet::new();

    // 1. Pairwise text-to-text alpha collision check.
    for i in 0..ids.len() {
        let Some(la) = rendered_map.get(&ids[i]) else {
            continue;
        };
        for j in (i + 1)..ids.len() {
            let Some(lb) = rendered_map.get(&ids[j]) else {
                continue;
            };
            if rects_overlap(la.page_rect, lb.page_rect) && rendered_layers_alpha_collide(la, lb) {
                collided.insert(ids[i].clone());
                collided.insert(ids[j].clone());
            }
        }
    }

    // 2. Text-to-protected-region collision check.
    if let Some(pm) = protected_mask {
        let pw = pm.width() as usize;
        let pbytes = pm.as_bytes();
        for id in &ids {
            if let Some(layer) = rendered_map.get(id) {
                let lw = layer.rgba.width() as usize;
                let lh = layer.rgba.height() as usize;
                let lbytes = layer.rgba.as_bytes();
                let mut hit = 0usize;
                'outer: for ly in 0..lh {
                    let gy = (layer.page_rect.y0 as usize) + ly;
                    if gy >= pm.height() as usize {
                        continue;
                    }
                    for lx in 0..lw {
                        let gx = (layer.page_rect.x0 as usize) + lx;
                        if gx >= pw {
                            continue;
                        }
                        if lbytes[(ly * lw + lx) * 4 + 3] > 32 && pbytes[gy * pw + gx] == 255 {
                            hit += 1;
                            if hit >= 12 {
                                collided.insert(id.clone());
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
    }

    for layer in layers.iter_mut() {
        if collided.contains(&layer.layer_id) {
            layer.quality.collision_detected = true;
            layer.quality.requires_review = true;
            layer.requires_review = true;
            if !layer
                .quality
                .review_reasons
                .contains(&TypesettingReviewReason::TextCollision)
            {
                layer
                    .quality
                    .review_reasons
                    .push(TypesettingReviewReason::TextCollision);
            }
        }
    }
}

/// Evaluates atomic cleaning transaction groups (linking regions that share a `patch_id` OR whose
/// cleaning patches overlap spatially) and determines which patches & layers commit vs roll back.
pub fn plan_cleaning_transactions(
    layers: &mut [TextLayer],
    patches_by_id: &HashMap<String, CleanerPatchRef>,
) -> (
    Vec<CleaningTransactionGroup>,
    Vec<CleanerPatchRef>,
    Vec<String>,
) {
    // Collect all layers referencing a cleaning patch.
    let patched_indices: Vec<usize> = layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l.source_cleaning_patch_id.is_some())
        .map(|(i, _)| i)
        .collect();

    if patched_indices.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    // Union-Find over patched_indices: connect two regions if they share a patch_id OR their patch rects overlap!
    let m = patched_indices.len();
    let mut parent: Vec<usize> = (0..m).collect();
    for a in 0..m {
        let pa = layers[patched_indices[a]]
            .source_cleaning_patch_id
            .as_deref()
            .and_then(|id| patches_by_id.get(id));
        for b in (a + 1)..m {
            let pb = layers[patched_indices[b]]
                .source_cleaning_patch_id
                .as_deref()
                .and_then(|id| patches_by_id.get(id));
            let linked = match (pa, pb) {
                (Some(x), Some(y)) => {
                    x.patch_id == y.patch_id || rects_overlap(patch_rect(x), patch_rect(y))
                }
                _ => false,
            };
            if linked {
                uf_union(&mut parent, a, b);
            }
        }
    }

    let mut groups_map: HashMap<usize, Vec<usize>> = HashMap::new();
    for (idx, &patched_idx) in patched_indices.iter().enumerate() {
        let root = uf_find(&mut parent, idx);
        groups_map.entry(root).or_default().push(patched_idx);
    }

    let mut sorted_roots: Vec<usize> = groups_map.keys().copied().collect();
    sorted_roots.sort_unstable();

    let mut groups = Vec::new();
    let mut committed_patches = Vec::new();
    let mut rolled_back_patch_ids = Vec::new();
    let mut seen_committed_patch = HashSet::new();

    for (g_idx, root) in sorted_roots.into_iter().enumerate() {
        let member_indices = &groups_map[&root];
        let mut group_patch_ids = Vec::new();
        let mut group_layer_ids = Vec::new();
        let mut all_ok = true;
        let mut fail_reasons = Vec::new();

        for &li in member_indices {
            let l = &layers[li];
            group_layer_ids.push(l.layer_id.clone());
            if let Some(ref pid) = l.source_cleaning_patch_id
                && !group_patch_ids.contains(pid)
            {
                group_patch_ids.push(pid.clone());
            }
            // A region commits ONLY if its text rendered completely without blocking failures!
            let ok = matches!(
                l.status,
                TextLayerStatus::Rendered | TextLayerStatus::RenderedReviewRequired
            ) && l.quality.text_complete
                && !l.quality.overflow_detected
                && !l.quality.collision_detected
                && l.quality.missing_glyph_count == 0;
            if !ok {
                all_ok = false;
                fail_reasons.push(format!("{}:{:?}", l.layer_id, l.status));
            }
        }

        if all_ok {
            for pid in &group_patch_ids {
                if seen_committed_patch.insert(pid.clone())
                    && let Some(p) = patches_by_id.get(pid)
                {
                    committed_patches.push(p.clone());
                }
            }
            groups.push(CleaningTransactionGroup {
                group_id: format!("tx-{:04}", g_idx + 1),
                patch_ids: group_patch_ids,
                layer_ids: group_layer_ids,
                committed: true,
                reason: "all regions in transaction group rendered cleanly".to_owned(),
            });
        } else {
            // ATOMIC ROLLBACK: exclude every cleaning patch in this group so original artwork + text returns!
            for pid in &group_patch_ids {
                if !rolled_back_patch_ids.contains(pid) {
                    rolled_back_patch_ids.push(pid.clone());
                }
            }
            for &li in member_indices {
                let l = &mut layers[li];
                l.status = TextLayerStatus::RolledBack;
                l.visible = false;
                l.requires_review = true;
                l.quality.rolled_back = true;
                l.quality.requires_review = true;
                if !l
                    .quality
                    .review_reasons
                    .contains(&TypesettingReviewReason::RollbackRequired)
                {
                    l.quality
                        .review_reasons
                        .push(TypesettingReviewReason::RollbackRequired);
                }
            }
            groups.push(CleaningTransactionGroup {
                group_id: format!("tx-{:04}", g_idx + 1),
                patch_ids: group_patch_ids,
                layer_ids: group_layer_ids,
                committed: false,
                reason: format!(
                    "rolled back cleaning patch(es) to preserve original text due to: {}",
                    fail_reasons.join(", ")
                ),
            });
        }
    }

    (groups, committed_patches, rolled_back_patch_ids)
}

/// Recomposes the final page deterministically starting from the **immutable original image**:
/// 1. Applies ONLY `committed_patches` (rolled-back regions stay 100% original!).
/// 2. Composites ONLY visible committed `RenderedTextLayer`s on top in `layer_order`.
/// 3. Returns `(final_image, allowed_modification_mask)` for mandatory pixel-integrity verification.
pub fn compose_final_from_original(
    original: &ImageBuffer,
    cleaning_base_dir: Option<&Path>,
    committed_patches: &[CleanerPatchRef],
    in_memory_patches: Option<&HashMap<String, (ImageBuffer, MaskBuffer)>>,
    layers: &[TextLayer],
    rendered_layers: &HashMap<String, RenderedTextLayer>,
) -> TypesettingResultError<(ImageBuffer, MaskBuffer)> {
    let orig_fp = compute_image_fingerprint(original);
    let cw = original.width() as usize;
    let ch = original.height() as usize;
    let fmt = original.format();
    // Allocate the mutable page pixel buffer ONCE (avoids O(N) full-page copies on tall webtoons!).
    let mut canvas_bytes = original.as_bytes().to_vec();
    let mut allowed = vec![0u8; cw * ch];

    // Step 1: Apply ONLY committed cleaning patches (strictly inside each patch's binary mask).
    for patch in committed_patches {
        if patch.source_image_fingerprint != orig_fp {
            return Err(TypesettingError::SourceMismatch {
                artifact: "cleaning_patch",
                detail: format!(
                    "patch `{}` fingerprint `{}` != original `{orig_fp}`",
                    patch.patch_id, patch.source_image_fingerprint
                ),
            });
        }

        let (patch_img, patch_mask) = if let Some(mem) = in_memory_patches
            && let Some((img, mask)) = mem.get(&patch.patch_id)
        {
            (img.clone(), mask.clone())
        } else {
            let base_dir =
                cleaning_base_dir.ok_or_else(|| TypesettingError::InvalidUpstreamInput {
                    artifact: "cleaning_patch",
                    detail: format!(
                        "patch `{}` requires cleaning_base_dir to load disk assets",
                        patch.patch_id
                    ),
                })?;
            load_verified_patch_pair(base_dir, patch, fmt)?
        };

        apply_patch_strictly_into_slice(
            &mut canvas_bytes,
            cw,
            ch,
            fmt,
            &mut allowed,
            patch.origin_x,
            patch.origin_y,
            &patch_img,
            &patch_mask,
        );
    }

    // Step 2: Composite visible, non-rolled-back text layers in deterministic `layer_order`.
    let mut ordered: Vec<&TextLayer> = layers.iter().collect();
    ordered.sort_by_key(|l| l.layer_order);
    for layer in ordered {
        if !layer.visible
            || matches!(
                layer.status,
                TextLayerStatus::RolledBack | TextLayerStatus::Preserved | TextLayerStatus::Failed
            )
        {
            continue;
        }
        if let Some(rendered) = rendered_layers.get(&layer.layer_id) {
            composite_text_layer_into_slice(
                &mut canvas_bytes,
                cw,
                ch,
                fmt,
                rendered,
                Some(&mut allowed),
            );
        }
    }

    let canvas = ImageBuffer::from_raw(original.size(), fmt, canvas_bytes)?;
    let allowed_mask = MaskBuffer::from_raw(original.size(), MaskKind::Binary, allowed)?;
    Ok((canvas, allowed_mask))
}

fn load_verified_patch_pair(
    base_dir: &Path,
    patch: &CleanerPatchRef,
    canvas_fmt: PixelFormat,
) -> TypesettingResultError<(ImageBuffer, MaskBuffer)> {
    validate_safe_relative_asset_path(&patch.cleaned_pixel_asset)?;
    validate_safe_relative_asset_path(&patch.mask_asset)?;
    let canon_base =
        std::fs::canonicalize(base_dir).map_err(|err| TypesettingError::io(base_dir, err))?;
    let px_path = base_dir.join(&patch.cleaned_pixel_asset);
    let mk_path = base_dir.join(&patch.mask_asset);
    let canon_px =
        std::fs::canonicalize(&px_path).map_err(|err| TypesettingError::io(&px_path, err))?;
    let canon_mk =
        std::fs::canonicalize(&mk_path).map_err(|err| TypesettingError::io(&mk_path, err))?;
    if !canon_px.starts_with(&canon_base) || !canon_mk.starts_with(&canon_base) {
        return Err(TypesettingError::UnsafeAssetPath {
            path: patch.cleaned_pixel_asset.clone(),
            detail: "cleaning patch escapes cleaning directory".to_owned(),
        });
    }

    let px_loaded = decode_image_file(&canon_px, &ImageLimits::default())?;
    let mk_loaded = decode_image_file(&canon_mk, &ImageLimits::default())?;
    let mask = MaskBuffer::from_image_threshold(&mk_loaded.buffer, 128)?;
    let aligned = match canvas_fmt {
        PixelFormat::Rgb8 => px_loaded.buffer.to_rgb8(None)?,
        PixelFormat::Rgba8 => px_loaded.buffer.to_rgba8()?,
        PixelFormat::Grayscale8 => px_loaded.buffer.to_grayscale8(None)?,
    };
    Ok((aligned, mask))
}

#[allow(clippy::too_many_arguments)]
fn apply_patch_strictly_into_slice(
    dst: &mut [u8],
    cw: usize,
    ch: usize,
    fmt: PixelFormat,
    allowed: &mut [u8],
    origin_x: u32,
    origin_y: u32,
    patch_img: &ImageBuffer,
    patch_mask: &MaskBuffer,
) {
    let pw = patch_img.width() as usize;
    let ph = patch_img.height() as usize;
    let bpp = usize::from(fmt.channels());
    let src = patch_img.as_bytes();
    let mask = patch_mask.as_bytes();

    for ly in 0..ph {
        let gy = (origin_y as usize) + ly;
        if gy >= ch {
            continue;
        }
        for lx in 0..pw {
            let gx = (origin_x as usize) + lx;
            if gx >= cw {
                continue;
            }
            let s_idx = ly * pw + lx;
            if mask[s_idx] != 255 {
                continue;
            }
            let d_idx = gy * cw + gx;
            allowed[d_idx] = 255;
            let db = d_idx * bpp;
            let sb = s_idx * bpp;
            match fmt {
                PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
                    dst[db] = src[sb];
                    dst[db + 1] = src[sb + 1];
                    dst[db + 2] = src[sb + 2];
                }
                PixelFormat::Grayscale8 => {
                    dst[db] = src[sb];
                }
            }
        }
    }
}

fn patch_rect(p: &CleanerPatchRef) -> TsRect {
    TsRect {
        x0: p.origin_x,
        y0: p.origin_y,
        x1: p.origin_x.saturating_add(p.width),
        y1: p.origin_y.saturating_add(p.height),
    }
}

fn rects_overlap(a: TsRect, b: TsRect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}

fn rendered_layers_alpha_collide(a: &RenderedTextLayer, b: &RenderedTextLayer) -> bool {
    let ix0 = a.page_rect.x0.max(b.page_rect.x0);
    let iy0 = a.page_rect.y0.max(b.page_rect.y0);
    let ix1 = a.page_rect.x1.min(b.page_rect.x1);
    let iy1 = a.page_rect.y1.min(b.page_rect.y1);
    if ix1 <= ix0 || iy1 <= iy0 {
        return false;
    }
    let aw = a.rgba.width() as usize;
    let bw = b.rgba.width() as usize;
    let ab = a.rgba.as_bytes();
    let bb = b.rgba.as_bytes();
    let mut overlap_px = 0usize;
    for gy in iy0..iy1 {
        let ay = (gy - a.page_rect.y0) as usize;
        let by = (gy - b.page_rect.y0) as usize;
        for gx in ix0..ix1 {
            let ax = (gx - a.page_rect.x0) as usize;
            let bx = (gx - b.page_rect.x0) as usize;
            if ab[(ay * aw + ax) * 4 + 3] > 32 && bb[(by * bw + bx) * 4 + 3] > 32 {
                overlap_px += 1;
                if overlap_px >= 6 {
                    return true;
                }
            }
        }
    }
    false
}

fn uf_find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn uf_union(parent: &mut [usize], a: usize, b: usize) {
    let ra = uf_find(parent, a);
    let rb = uf_find(parent, b);
    if ra != rb {
        parent[rb] = ra;
    }
}
