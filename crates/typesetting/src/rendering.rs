//! High-quality region-local glyph rasterization (`cosmic-text` + `SwashCache`),
//! anti-aliased raster distance-field stroke, bounded separable-blur drop shadow,
//! smooth `tiny-skia` premultiplied RGBA rotation, and exact Porter-Duff `source-over` compositing.
//!
//! Alpha Convention:
//! - Layer PNG assets & `ImageBuffer(Rgba8)` use **straight (unpremultiplied) RGBA**.
//! - Internal `tiny_skia::Pixmap` rotation uses **premultiplied RGBA** with exact conversion
//!   in both directions to prevent dark halos or fringe artefacts around strokes and glyphs.

use cosmic_text::{Buffer, Metrics, Shaping, SwashContent, Wrap};
use ruhmanga_image::{ImageBuffer, ImageSize, MaskBuffer, PixelFormat};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::config::TextStyle;
use crate::error::{TypesettingError, TypesettingResultError};
use crate::fonts::FontManager;
use crate::layout::build_cosmic_attrs;
use crate::types::{FontSelection, TextLayout, TsRect, TypesettingPixelIntegrity};

/// Region-local rendered transparent RGBA8 text layer aligned to `page_rect`.
#[derive(Debug, Clone)]
pub struct RenderedTextLayer {
    pub page_rect: TsRect,
    /// Straight RGBA8 buffer (`page_rect.width() x page_rect.height()`).
    pub rgba: ImageBuffer,
    pub non_transparent_pixels: u64,
}

/// Renders `layout` using real `cosmic-text` glyph rasterization onto a compact region-local
/// transparent RGBA8 buffer (never allocates a full-page layer per region!).
pub fn render_text_layer(
    fonts: &mut FontManager,
    layout: &TextLayout,
    font_sel: &FontSelection,
    style: &TextStyle,
    fill_rgb: [u8; 3],
    page_w: u32,
    page_h: u32,
) -> TypesettingResultError<RenderedTextLayer> {
    if layout.lines.is_empty() {
        return Err(TypesettingError::RenderingFailed {
            detail: "cannot render empty layout".to_owned(),
        });
    }

    // Compute generous local margin for stroke, shadow, ascender/descender overhang, and rotation.
    let stroke_pad = if style.stroke.enabled {
        style.stroke.width_px.ceil().max(0.0) as u32 + 2
    } else {
        0
    };
    let shadow_pad = if style.shadow.enabled {
        (style
            .shadow
            .offset_x_px
            .abs()
            .max(style.shadow.offset_y_px.abs())
            + style.shadow.blur_radius_px * 2.0)
            .ceil()
            .max(0.0) as u32
            + 2
    } else {
        0
    };
    let glyph_pad = (layout.font_size_px * 0.35).ceil().max(6.0) as u32;
    let margin = stroke_pad + shadow_pad + glyph_pad;

    let raw_w = layout.ink_bounds.width().saturating_add(margin * 2).max(8);
    let raw_h = layout.ink_bounds.height().saturating_add(margin * 2).max(8);

    // Extra padding if rotated so rotated corners never clip!
    let (canvas_w, canvas_h, extra_rot_x, extra_rot_y) = if style.rotation_degrees.abs() > 0.25 {
        let rad = style.rotation_degrees.to_radians();
        let c = rad.cos().abs();
        let s = rad.sin().abs();
        let rw = ((raw_w as f32) * c + (raw_h as f32) * s).ceil() as u32 + 4;
        let rh = ((raw_w as f32) * s + (raw_h as f32) * c).ceil() as u32 + 4;
        (
            rw,
            rh,
            rw.saturating_sub(raw_w) / 2,
            rh.saturating_sub(raw_h) / 2,
        )
    } else {
        (raw_w, raw_h, 0, 0)
    };

    let origin_x_i = (layout.ink_bounds.x0 as i64) - i64::from(margin) - i64::from(extra_rot_x);
    let origin_y_i = (layout.ink_bounds.y0 as i64) - i64::from(margin) - i64::from(extra_rot_y);

    // Step 1: Rasterize crisp anti-aliased glyph coverage mask [0..=255] via cosmic-text + SwashCache.
    let cw = canvas_w as usize;
    let ch = canvas_h as usize;
    let mut fill_cov = vec![0u8; cw * ch];
    let attrs = build_cosmic_attrs(font_sel, style);

    let (fs, cache) = fonts.font_system_and_cache_mut();
    for line in &layout.lines {
        let metrics = Metrics::new(layout.font_size_px, line.line_height_px);
        let mut buf = Buffer::new(fs, metrics);
        buf.set_size(Some(100_000.0), None);
        buf.set_wrap(Wrap::None);
        buf.set_text(&line.text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(fs, false);

        let local_line_x = line.x_px - (origin_x_i as f32);
        let local_line_y = line.baseline_y_px - (origin_y_i as f32) - (layout.font_size_px * 0.82);

        for run in buf.layout_runs() {
            for glyph in run.glyphs {
                let physical = glyph.physical((local_line_x, local_line_y + run.line_y), 1.0);
                if let Some(image) = cache.get_image(fs, physical.cache_key) {
                    let gx0 = physical.x + image.placement.left;
                    let gy0 = physical.y - image.placement.top;
                    let gw = image.placement.width as usize;
                    let gh = image.placement.height as usize;

                    for py in 0..gh {
                        let dy = gy0 + (py as i32);
                        if dy < 0 || dy >= canvas_h as i32 {
                            continue;
                        }
                        for px in 0..gw {
                            let dx = gx0 + (px as i32);
                            if dx < 0 || dx >= canvas_w as i32 {
                                continue;
                            }
                            let alpha = match image.content {
                                SwashContent::Mask => image.data[py * gw + px],
                                SwashContent::Color => image.data[(py * gw + px) * 4 + 3],
                                SwashContent::SubpixelMask => {
                                    let b = (py * gw + px) * 3;
                                    ((u16::from(image.data[b])
                                        + u16::from(image.data[b + 1])
                                        + u16::from(image.data[b + 2]))
                                        / 3) as u8
                                }
                            };
                            if alpha > 0 {
                                let dst_i = (dy as usize) * cw + (dx as usize);
                                fill_cov[dst_i] = fill_cov[dst_i].max(alpha);
                            }
                        }
                    }
                }
            }
        }

        // Optional underline stroke aligned beneath baseline.
        if style.underline {
            let uy = (line.baseline_y_px - (origin_y_i as f32) + (layout.font_size_px * 0.12))
                .round() as i32;
            let ux0 = (line.x_px - (origin_x_i as f32)).floor().max(0.0) as usize;
            let ux1 = ((line.x_px + line.advance_width_px) - (origin_x_i as f32))
                .ceil()
                .min(canvas_w as f32) as usize;
            let thick = (layout.font_size_px * 0.07).round().max(1.0) as i32;
            for t in 0..thick {
                let y = uy + t;
                if y >= 0 && y < canvas_h as i32 {
                    for x in ux0..ux1.min(cw) {
                        fill_cov[(y as usize) * cw + x] = 255;
                    }
                }
            }
        }
    }

    // Step 2: Optional smooth Euclidean distance-field stroke coverage (composited UNDER fill).
    let stroke_cov = if style.stroke.enabled && style.stroke.width_px > 0.1 {
        Some(dilate_coverage_euclidean(
            &fill_cov,
            cw,
            ch,
            style.stroke.width_px,
        ))
    } else {
        None
    };

    // Step 3: Optional drop shadow silhouette (offset + bounded separable box-Gaussian blur, UNDER stroke).
    let shadow_cov = if style.shadow.enabled && style.shadow.opacity > 0.01 {
        let base_sil = stroke_cov.as_deref().unwrap_or(&fill_cov);
        let shifted = shift_coverage(
            base_sil,
            cw,
            ch,
            style.shadow.offset_x_px.round() as i32,
            style.shadow.offset_y_px.round() as i32,
        );
        Some(blur_coverage_separable(
            &shifted,
            cw,
            ch,
            style.shadow.blur_radius_px.round().clamp(0.0, 12.0) as usize,
        ))
    } else {
        None
    };

    // Step 4: Composite Shadow -> Stroke -> Fill into a premultiplied RGBA `tiny_skia::Pixmap`.
    let mut pixmap =
        Pixmap::new(canvas_w, canvas_h).ok_or_else(|| TypesettingError::RenderingFailed {
            detail: format!("failed to allocate {canvas_w}x{canvas_h} tiny-skia Pixmap"),
        })?;
    let pm_data = pixmap.data_mut();
    let global_opacity = style.opacity.clamp(0.0, 1.0);

    for idx in 0..(cw * ch) {
        let mut r = 0.0f32;
        let mut g = 0.0f32;
        let mut b = 0.0f32;
        let mut a = 0.0f32;

        if let Some(ref sc) = shadow_cov
            && sc[idx] > 0
        {
            let sa = (f32::from(sc[idx]) / 255.0)
                * style.shadow.opacity.clamp(0.0, 1.0)
                * global_opacity;
            let sr = (f32::from(style.shadow.color[0]) / 255.0) * sa;
            let sg = (f32::from(style.shadow.color[1]) / 255.0) * sa;
            let sb = (f32::from(style.shadow.color[2]) / 255.0) * sa;
            (r, g, b, a) = porter_duff_over_premul((sr, sg, sb, sa), (r, g, b, a));
        }
        if let Some(ref stc) = stroke_cov
            && stc[idx] > 0
        {
            let sa = (f32::from(stc[idx]) / 255.0)
                * style.stroke.opacity.clamp(0.0, 1.0)
                * global_opacity;
            let sr = (f32::from(style.stroke.color[0]) / 255.0) * sa;
            let sg = (f32::from(style.stroke.color[1]) / 255.0) * sa;
            let sb = (f32::from(style.stroke.color[2]) / 255.0) * sa;
            (r, g, b, a) = porter_duff_over_premul((sr, sg, sb, sa), (r, g, b, a));
        }
        if fill_cov[idx] > 0 {
            let fa = (f32::from(fill_cov[idx]) / 255.0) * global_opacity;
            let fr = (f32::from(fill_rgb[0]) / 255.0) * fa;
            let fg = (f32::from(fill_rgb[1]) / 255.0) * fa;
            let fb = (f32::from(fill_rgb[2]) / 255.0) * fa;
            (r, g, b, a) = porter_duff_over_premul((fr, fg, fb, fa), (r, g, b, a));
        }

        let base = idx * 4;
        pm_data[base] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
        pm_data[base + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
        pm_data[base + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
        pm_data[base + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    // Step 5: Optional smooth bilinear rotation using `tiny-skia` premultiplied Pixmap!
    let final_pixmap = if style.rotation_degrees.abs() > 0.25 {
        let mut rotated =
            Pixmap::new(canvas_w, canvas_h).ok_or_else(|| TypesettingError::RenderingFailed {
                detail: "failed to allocate rotated tiny-skia Pixmap".to_owned(),
            })?;
        let cx = (canvas_w as f32) * 0.5;
        let cy = (canvas_h as f32) * 0.5;
        let xform = Transform::from_rotate_at(style.rotation_degrees, cx, cy);
        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: tiny_skia::BlendMode::SourceOver,
            quality: FilterQuality::Bilinear,
        };
        rotated.draw_pixmap(0, 0, pixmap.as_ref(), &paint, xform, None);
        rotated
    } else {
        pixmap
    };

    // Step 6: Tight-crop to actual non-transparent pixels clamped within [0..page_w, 0..page_h]
    // and unpremultiply cleanly back to straight RGBA8!
    let pbytes = final_pixmap.data();
    let mut min_x = cw;
    let mut min_y = ch;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;

    for y in 0..ch {
        let gy = origin_y_i + (y as i64);
        if gy < 0 || gy >= i64::from(page_h) {
            continue;
        }
        for x in 0..cw {
            let gx = origin_x_i + (x as i64);
            if gx < 0 || gx >= i64::from(page_w) {
                continue;
            }
            if pbytes[(y * cw + x) * 4 + 3] > 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }

    if !any {
        return Err(TypesettingError::RenderingFailed {
            detail: "text rendering produced zero visible pixels inside page bounds".to_owned(),
        });
    }

    let out_w = (max_x - min_x) as u32;
    let out_h = (max_y - min_y) as u32;
    let mut straight_rgba = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let mut non_transparent = 0u64;

    for ly in 0..(out_h as usize) {
        let sy = min_y + ly;
        for lx in 0..(out_w as usize) {
            let sx = min_x + lx;
            let sb = (sy * cw + sx) * 4;
            let db = (ly * (out_w as usize) + lx) * 4;
            let pa = pbytes[sb + 3];
            if pa > 0 {
                non_transparent += 1;
                let af = f32::from(pa) / 255.0;
                straight_rgba[db] = ((f32::from(pbytes[sb]) / af).round().clamp(0.0, 255.0)) as u8;
                straight_rgba[db + 1] =
                    ((f32::from(pbytes[sb + 1]) / af).round().clamp(0.0, 255.0)) as u8;
                straight_rgba[db + 2] =
                    ((f32::from(pbytes[sb + 2]) / af).round().clamp(0.0, 255.0)) as u8;
                straight_rgba[db + 3] = pa;
            }
        }
    }

    let gx0 = (origin_x_i + (min_x as i64)).max(0) as u32;
    let gy0 = (origin_y_i + (min_y as i64)).max(0) as u32;
    let page_rect = TsRect {
        x0: gx0,
        y0: gy0,
        x1: gx0 + out_w,
        y1: gy0 + out_h,
    };
    let rgba = ImageBuffer::from_raw(
        ImageSize::new(out_w, out_h)?,
        PixelFormat::Rgba8,
        straight_rgba,
    )?;

    Ok(RenderedTextLayer {
        page_rect,
        rgba,
        non_transparent_pixels: non_transparent,
    })
}

/// In-place Porter-Duff `source-over` compositing into a caller-owned pixel slice
/// (avoids repeated full-canvas clones when compositing dozens of layers onto tall webtoons).
pub fn composite_text_layer_into_slice(
    dst: &mut [u8],
    cw: usize,
    ch: usize,
    fmt: PixelFormat,
    layer: &RenderedTextLayer,
    allowed_mask: Option<&mut [u8]>,
) {
    let lw = layer.rgba.width() as usize;
    let lh = layer.rgba.height() as usize;
    let bpp = usize::from(fmt.channels());
    let src = layer.rgba.as_bytes();
    let mut allowed_opt = allowed_mask;

    for ly in 0..lh {
        let gy = (layer.page_rect.y0 as usize) + ly;
        if gy >= ch {
            continue;
        }
        for lx in 0..lw {
            let gx = (layer.page_rect.x0 as usize) + lx;
            if gx >= cw {
                continue;
            }
            let sb = (ly * lw + lx) * 4;
            let sa_u8 = src[sb + 3];
            if sa_u8 == 0 {
                continue;
            }
            let g_idx = gy * cw + gx;
            if let Some(ref mut am) = allowed_opt {
                am[g_idx] = 255;
            }
            let sa = f32::from(sa_u8) / 255.0;
            let inv_sa = 1.0 - sa;
            let db = g_idx * bpp;

            match fmt {
                PixelFormat::Rgb8 => {
                    for c in 0..3 {
                        let out = f32::from(src[sb + c]) * sa + f32::from(dst[db + c]) * inv_sa;
                        dst[db + c] = out.round().clamp(0.0, 255.0) as u8;
                    }
                }
                PixelFormat::Rgba8 => {
                    let da = f32::from(dst[db + 3]) / 255.0;
                    let out_a = sa + da * inv_sa;
                    if out_a > 1e-6 {
                        for c in 0..3 {
                            let premul = (f32::from(src[sb + c]) * sa
                                + f32::from(dst[db + c]) * da * inv_sa)
                                / out_a;
                            dst[db + c] = premul.round().clamp(0.0, 255.0) as u8;
                        }
                        dst[db + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
                PixelFormat::Grayscale8 => {
                    let luma = 0.299 * f32::from(src[sb])
                        + 0.587 * f32::from(src[sb + 1])
                        + 0.114 * f32::from(src[sb + 2]);
                    let out = luma * sa + f32::from(dst[db]) * inv_sa;
                    dst[db] = out.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Composites a straight-RGBA8 `RenderedTextLayer` onto `canvas` (`Rgb8`, `Rgba8`, or `Grayscale8`)
/// using exact Porter-Duff `source-over` blending, and marks non-transparent pixels in `allowed_mask`.
pub fn composite_text_layer_onto_canvas(
    canvas: &mut ImageBuffer,
    layer: &RenderedTextLayer,
    allowed_mask: Option<&mut [u8]>,
) -> TypesettingResultError<()> {
    let cw = canvas.width() as usize;
    let ch = canvas.height() as usize;
    let fmt = canvas.format();
    let mut dst = canvas.as_bytes().to_vec();
    composite_text_layer_into_slice(&mut dst, cw, ch, fmt, layer, allowed_mask);
    *canvas = ImageBuffer::from_raw(canvas.size(), fmt, dst)?;
    Ok(())
}

/// Verifies page-wide pixel integrity: every pixel outside `allowed_mask` (committed cleaning masks
/// UNION actual rendered text layer alpha support) MUST equal `original` bit-for-bit!
pub fn verify_typesetting_pixel_integrity(
    original: &ImageBuffer,
    rendered: &ImageBuffer,
    allowed_mask: &MaskBuffer,
    protected_mask: Option<&MaskBuffer>,
) -> TypesettingResultError<TypesettingPixelIntegrity> {
    if original.size() != rendered.size() || original.format() != rendered.format() {
        return Err(TypesettingError::PixelIntegrityViolation {
            detail: "original and rendered dimensions or formats do not match".to_owned(),
        });
    }
    allowed_mask.validate_alignment(original.size())?;
    if let Some(pm) = protected_mask {
        pm.validate_alignment(original.size())?;
    }

    let orig = original.as_bytes();
    let rnd = rendered.as_bytes();
    let allow = allowed_mask.as_bytes();
    let prot = protected_mask.map(MaskBuffer::as_bytes);
    let bpp = usize::from(original.format().channels());
    let total = (original.width() as u64) * (original.height() as u64);

    let mut allowed_px = 0u64;
    let mut changed_in = 0u64;
    let mut changed_out = 0u64;
    let mut prot_changed = 0u64;

    for idx in 0..(total as usize) {
        let base = idx * bpp;
        let diff = (0..bpp).any(|c| orig[base + c] != rnd[base + c]);
        if allow[idx] == 255 {
            allowed_px += 1;
            if diff {
                changed_in += 1;
            }
        } else if diff {
            changed_out += 1;
        }
        if prot.is_some_and(|p| p[idx] == 255) && diff {
            prot_changed += 1;
        }
    }

    Ok(TypesettingPixelIntegrity {
        total_pixels: total,
        allowed_area_pixels: allowed_px,
        changed_pixels_inside_allowed: changed_in,
        outside_allowed_changed_pixels: changed_out,
        protected_pixels_changed: prot_changed,
        integrity_passed: changed_out == 0 && prot_changed == 0,
    })
}

fn porter_duff_over_premul(
    src: (f32, f32, f32, f32),
    dst: (f32, f32, f32, f32),
) -> (f32, f32, f32, f32) {
    let inv = 1.0 - src.3;
    (
        src.0 + dst.0 * inv,
        src.1 + dst.1 * inv,
        src.2 + dst.2 * inv,
        src.3 + dst.3 * inv,
    )
}

/// Smooth circular Euclidean distance-field dilation for anti-aliased raster text strokes.
fn dilate_coverage_euclidean(cov: &[u8], w: usize, h: usize, radius: f32) -> Vec<u8> {
    let r_ceil = radius.ceil().max(1.0) as i32;
    let mut offsets: Vec<(i32, i32, f32)> = Vec::new();
    for dy in -r_ceil..=r_ceil {
        for dx in -r_ceil..=r_ceil {
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            if dist <= radius + 0.5 {
                let falloff = ((radius + 0.5) - dist).clamp(0.0, 1.0);
                offsets.push((dx, dy, falloff));
            }
        }
    }
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let v = cov[row + x];
            if v == 0 {
                continue;
            }
            let vf = f32::from(v);
            for &(dx, dy, falloff) in &offsets {
                let nx = (x as i32) + dx;
                let ny = (y as i32) + dy;
                if nx >= 0 && nx < w as i32 && ny >= 0 && ny < h as i32 {
                    let cand = (vf * falloff).round().clamp(0.0, 255.0) as u8;
                    let idx = (ny as usize) * w + (nx as usize);
                    if cand > out[idx] {
                        out[idx] = cand;
                    }
                }
            }
        }
    }
    out
}

fn shift_coverage(cov: &[u8], w: usize, h: usize, ox: i32, oy: i32) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let ny = (y as i32) + oy;
        if ny < 0 || ny >= h as i32 {
            continue;
        }
        for x in 0..w {
            let nx = (x as i32) + ox;
            if nx >= 0 && nx < w as i32 {
                out[(ny as usize) * w + (nx as usize)] = cov[y * w + x];
            }
        }
    }
    out
}

/// 2-pass separable box blur (approximates smooth Gaussian shadow strictly inside bounded crop).
fn blur_coverage_separable(cov: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    if radius == 0 || w == 0 || h == 0 {
        return cov.to_vec();
    }
    let mut cur = cov.to_vec();
    let mut tmp = vec![0u8; w * h];
    let r = radius as i32;
    let denom = (2 * radius + 1) as u32;

    for _pass in 0..2 {
        // Horizontal
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let mut sum = 0u32;
                for dx in -r..=r {
                    let sx = ((x as i32) + dx).clamp(0, (w - 1) as i32) as usize;
                    sum += u32::from(cur[row + sx]);
                }
                tmp[row + x] = (sum / denom) as u8;
            }
        }
        // Vertical
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0u32;
                for dy in -r..=r {
                    let sy = ((y as i32) + dy).clamp(0, (h - 1) as i32) as usize;
                    sum += u32::from(tmp[sy * w + x]);
                }
                cur[y * w + x] = (sum / denom) as u8;
            }
        }
    }
    cur
}
