//! Watermark rendering and compositing:
//! - Straight-alpha PNG watermark layers scaled via premultiplied-alpha resampling
//!   (no dark/white halos) and rotated through `tiny-skia` premultiplied pixmaps.
//! - Text watermarks rendered through the real Task 009 Rust text engine
//!   (`ruhmanga-typesetting`: `FontManager`, `cosmic-text`, `SwashCache`, `tiny-skia`).
//! - Correct straight-alpha source-over compositing onto RGB/RGBA/Grayscale pages.

use ruhmanga_image::{ImageBuffer, ImageSize, Interpolation, PixelFormat, PixelRect, resize_exact};
use ruhmanga_typesetting::{
    FontManager, FontRole, FontSizePolicy, FontSlant, FontWeight, LayoutMode, LayoutShape,
    SafeTextArea, ShadowStyle, StrokeJoin, StrokeStyle, StylePreset, TextAlignment,
    TextCaseTransform, TextStyle, TsRect, VerticalAlignment, fit_text_layout, render_text_layer,
};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::config::{TextWatermarkConfig, WatermarkSource};
use crate::error::{PublicationError, PublicationResult};
use crate::placement::rotation_bounding_dims;

/// Ensures a reusable `FontManager` is initialized (no OS system fonts copied or modified).
pub fn ensure_font_manager(slot: &mut Option<FontManager>) -> PublicationResult<&mut FontManager> {
    if slot.is_none() {
        let manager = FontManager::initialize(None, false)
            .map_err(|e| PublicationError::Typesetting(format!("font manager init: {e}")))?;
        *slot = Some(manager);
    }
    slot.as_mut()
        .ok_or_else(|| PublicationError::Typesetting("font manager unavailable".to_owned()))
}

fn straight_to_premultiplied(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; bytes.len()];
    for (src, dst) in bytes
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0)
    {
        let a = u32::from(src[3]);
        dst[0] = ((u32::from(src[0]) * a + 127) / 255) as u8;
        dst[1] = ((u32::from(src[1]) * a + 127) / 255) as u8;
        dst[2] = ((u32::from(src[2]) * a + 127) / 255) as u8;
        dst[3] = src[3];
    }
    out
}

fn premultiplied_to_straight(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; data.len()];
    for (src, dst) in data
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0)
    {
        let a = u32::from(src[3]);
        if let Some(r) = (u32::from(src[0]) * 255 + a / 2).checked_div(a) {
            let g = (u32::from(src[1]) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0);
            let b = (u32::from(src[2]) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0);
            dst[0] = r.min(255) as u8;
            dst[1] = g.min(255) as u8;
            dst[2] = b.min(255) as u8;
            dst[3] = src[3];
        } else {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        }
    }
    out
}

/// Renders a PNG watermark layer: premultiplied-alpha Lanczos3 resize → optional rotation.
pub fn render_png_watermark_layer(
    asset_rgba: &ImageBuffer,
    target_width_px: u32,
    rotation_degrees: f32,
) -> PublicationResult<ImageBuffer> {
    if asset_rgba.width() == 0 || asset_rgba.height() == 0 {
        return Err(PublicationError::InvalidAsset {
            detail: "watermark asset has zero dimensions".to_owned(),
        });
    }
    let rgba = asset_rgba.to_rgba8()?;
    let target_w = target_width_px.max(1);
    let target_h = ((f64::from(rgba.height()) * f64::from(target_w) / f64::from(rgba.width()))
        .round()
        .max(1.0)) as u32;

    let premul_bytes = straight_to_premultiplied(rgba.as_bytes());
    let premul = ImageBuffer::from_raw(rgba.size(), PixelFormat::Rgba8, premul_bytes)?;
    let resized_premul = if premul.width() == target_w && premul.height() == target_h {
        premul
    } else {
        resize_exact(
            &premul,
            ImageSize::new(target_w, target_h)?,
            Interpolation::Lanczos3,
        )?
        .image
    };
    let straight_bytes = premultiplied_to_straight(resized_premul.as_bytes());
    let straight =
        ImageBuffer::from_raw(resized_premul.size(), PixelFormat::Rgba8, straight_bytes)?;
    if rotation_degrees.abs() <= 0.25 {
        Ok(straight)
    } else {
        rotate_straight_rgba(&straight, rotation_degrees)
    }
}

/// Rotates straight-alpha RGBA via a premultiplied `tiny-skia` pixmap and tight-crops output.
pub fn rotate_straight_rgba(
    layer: &ImageBuffer,
    rotation_degrees: f32,
) -> PublicationResult<ImageBuffer> {
    let w = layer.width();
    let h = layer.height();
    if w == 0 || h == 0 {
        return Err(PublicationError::invalid_input(
            "cannot rotate zero-size watermark layer",
        ));
    }
    let (rot_w, rot_h) = rotation_bounding_dims(w, h, rotation_degrees);
    // Choose even padding so the padded canvas center equals the source center.
    let mut pad_w = rot_w.max(w) + 2;
    if !(pad_w - w).is_multiple_of(2) {
        pad_w += 1;
    }
    let mut pad_h = rot_h.max(h) + 2;
    if !(pad_h - h).is_multiple_of(2) {
        pad_h += 1;
    }
    let ox = (pad_w - w) / 2;
    let oy = (pad_h - h) / 2;

    let mut src = Pixmap::new(w, h)
        .ok_or_else(|| PublicationError::internal("failed to allocate watermark source pixmap"))?;
    let premul = straight_to_premultiplied(layer.as_bytes());
    src.data_mut().copy_from_slice(&premul);

    let mut canvas = Pixmap::new(pad_w, pad_h)
        .ok_or_else(|| PublicationError::internal("failed to allocate rotated watermark pixmap"))?;
    let cx = pad_w as f32 * 0.5;
    let cy = pad_h as f32 * 0.5;
    let xform = Transform::from_rotate_at(rotation_degrees, cx, cy);
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: tiny_skia::BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    canvas.draw_pixmap(ox as i32, oy as i32, src.as_ref(), &paint, xform, None);

    let data = canvas.data();
    let cw = pad_w as usize;
    let ch = pad_h as usize;
    let mut min_x = cw;
    let mut min_y = ch;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;
    for y in 0..ch {
        for x in 0..cw {
            if data[(y * cw + x) * 4 + 3] > 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }
    if !any {
        return Err(PublicationError::EncodingFailed {
            detail: "rotated watermark layer contains no visible pixels".to_owned(),
        });
    }
    let out_w = (max_x - min_x) as u32;
    let out_h = (max_y - min_y) as u32;
    let mut straight_out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    for ly in 0..out_h as usize {
        let sy = min_y + ly;
        let src_row = &data[(sy * cw + min_x) * 4..(sy * cw + max_x) * 4];
        let dst_offset = ly * (out_w as usize) * 4;
        let unpremul = premultiplied_to_straight(src_row);
        straight_out[dst_offset..dst_offset + unpremul.len()].copy_from_slice(&unpremul);
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(out_w, out_h)?,
        PixelFormat::Rgba8,
        straight_out,
    )?)
}

fn map_weight(weight: u16) -> FontWeight {
    match weight {
        0..=349 => FontWeight::Light,
        350..=449 => FontWeight::Regular,
        450..=549 => FontWeight::Medium,
        550..=649 => FontWeight::SemiBold,
        650..=799 => FontWeight::Bold,
        _ => FontWeight::Black,
    }
}

fn build_text_style(cfg: &TextWatermarkConfig, effective_rotation: f32) -> TextStyle {
    let mut style = TextStyle::for_preset(StylePreset::System);
    style.preset = StylePreset::Custom;
    style.font_family = cfg.font_family.clone();
    style.font_weight = map_weight(cfg.font_weight);
    style.font_slant = FontSlant::Normal;
    style.case_transform = TextCaseTransform::Preserve;
    style.fill_color = Some(cfg.fill_color);
    style.opacity = 1.0;
    style.letter_spacing_px = cfg.letter_spacing_px;
    style.line_spacing_multiplier = 1.08;
    style.horizontal_alignment = TextAlignment::Center;
    style.vertical_alignment = VerticalAlignment::Center;
    style.rotation_degrees = effective_rotation;
    style.underline = false;
    style.stroke = StrokeStyle {
        enabled: cfg.stroke_enabled,
        color: cfg.stroke_color,
        width_px: cfg.stroke_width_px.max(0.0),
        opacity: 1.0,
        join: StrokeJoin::Round,
    };
    style.shadow = ShadowStyle {
        enabled: cfg.shadow_enabled,
        color: cfg.shadow_color,
        opacity: cfg.shadow_opacity.clamp(0.0, 1.0),
        offset_x_px: cfg.shadow_offset_x_px,
        offset_y_px: cfg.shadow_offset_y_px,
        blur_radius_px: cfg.shadow_blur_px.max(0.0),
    };
    style
}

/// Renders a text watermark layer as tight-cropped straight RGBA8 through the real text engine.
///
/// The text is preserved verbatim (`ruhmanga.net` keeps its dot; no decorative exclamation or
/// casing transform is applied). Turkish characters are resolved against the Turkish-complete
/// font registry with `cmap` coverage validation.
pub fn render_text_watermark_layer(
    cfg: &TextWatermarkConfig,
    placement_rotation_degrees: f32,
    target_width_px: u32,
    fonts: &mut FontManager,
) -> PublicationResult<ImageBuffer> {
    let text = cfg.text.as_str();
    if text.trim().is_empty() {
        return Err(PublicationError::invalid_config(
            "text watermark cannot be empty",
        ));
    }
    let effective_rotation = placement_rotation_degrees + cfg.rotation_degrees;
    let style = build_text_style(cfg, effective_rotation);
    let font_sel = fonts
        .resolve_font_for_region(
            style.font_family.as_deref(),
            FontRole::System,
            style.font_weight,
            FontSlant::Normal,
            text,
        )
        .map_err(|e| PublicationError::Typesetting(format!("font resolution failed: {e}")))?;
    let weight = style.font_weight;

    // Determine font size: explicit or auto-derived from requested target layer width.
    let mut font_size = match cfg.font_size_px {
        Some(sz) => sz.clamp(6.0, 512.0),
        None => {
            let target = target_width_px.max(16) as f32;
            let chars = text.chars().count().max(1) as f32;
            let mut size = (target / (chars * 0.52)).clamp(10.0, 220.0);
            for _ in 0..3 {
                let (measured, _, _) =
                    ruhmanga_typesetting::measure_shaped_line(fonts, text, &font_sel, &style, size);
                if measured <= 1.0 {
                    break;
                }
                let ratio = target / measured;
                if (ratio - 1.0).abs() < 0.04 {
                    break;
                }
                size = (size * ratio).clamp(8.0, 260.0);
            }
            size
        }
    };
    font_size = font_size.clamp(6.0, 512.0);

    let policy = FontSizePolicy {
        min_font_size_px: font_size,
        max_font_size_px: font_size,
        preferred_font_size_px: font_size,
        size_step_px: 1.0,
        target_occupancy: 0.9,
        min_line_spacing: 1.0,
        max_line_spacing: 1.3,
        safe_padding_ratio: 0.0,
        min_safe_padding_px: 4,
    };
    let (measured_w, _, _) =
        ruhmanga_typesetting::measure_shaped_line(fonts, text, &font_sel, &style, font_size);
    let virtual_w = ((measured_w * 2.2).ceil() as u32).clamp(512, 8192);
    let extra_pad = ((style.stroke.width_px.max(0.0) * 2.0)
        + (style
            .shadow
            .offset_x_px
            .abs()
            .max(style.shadow.offset_y_px.abs())
            + style.shadow.blur_radius_px * 2.0)
        + 32.0)
        .ceil() as u32;
    let virtual_h = ((font_size * 3.0).ceil() as u32)
        .saturating_add(extra_pad * 2)
        .clamp(128, 4096);
    let bounds = TsRect {
        x0: 0,
        y0: 0,
        x1: virtual_w,
        y1: virtual_h,
    };
    let safe_area = SafeTextArea {
        bounds,
        shape: LayoutShape::Rectangle { rect: bounds },
        padding_px: 0,
        is_heuristic: true,
        source_kind: "text_watermark".to_owned(),
    };
    let layout = fit_text_layout(
        fonts,
        text,
        &font_sel,
        &style,
        &safe_area,
        LayoutMode::PreserveExplicitBreaks,
        &policy,
        Some(font_size),
    )
    .map_err(|e| PublicationError::Typesetting(format!("watermark layout failed: {e}")))?;

    if layout.missing_glyph_count > 0 {
        return Err(PublicationError::Typesetting(format!(
            "text watermark `{text}` has {} missing glyph(s) after Turkish font resolution",
            layout.missing_glyph_count
        )));
    }
    let fill_rgb = style.fill_color.unwrap_or([255, 255, 255]);
    let rendered = render_text_layer(
        fonts, &layout, &font_sel, &style, fill_rgb, virtual_w, virtual_h,
    )
    .map_err(|e| PublicationError::Typesetting(format!("watermark raster failed: {e}")))?;
    let _ = weight;
    Ok(rendered.rgba)
}

/// Renders the watermark layer for a resolved source and target width.
pub fn render_watermark_layer(
    source: &WatermarkSource,
    png_asset_rgba: Option<&ImageBuffer>,
    placement_rotation_degrees: f32,
    target_width_px: u32,
    fonts: &mut Option<FontManager>,
) -> PublicationResult<ImageBuffer> {
    match source {
        WatermarkSource::Png { .. } => {
            let asset = png_asset_rgba.ok_or_else(|| PublicationError::MissingAsset {
                asset_id: "<png watermark asset not loaded>".to_owned(),
            })?;
            render_png_watermark_layer(asset, target_width_px, placement_rotation_degrees)
        }
        WatermarkSource::Text(cfg) => {
            let manager = ensure_font_manager(fonts)?;
            render_text_watermark_layer(cfg, placement_rotation_degrees, target_width_px, manager)
        }
    }
}

/// Multiplies the alpha channel of a straight RGBA layer by `opacity` (clamped 0..=1).
pub fn apply_layer_opacity(layer: &mut ImageBuffer, opacity: f32) {
    let op = opacity.clamp(0.0, 1.0);
    if op >= 0.999 {
        return;
    }
    for px in layer.as_bytes_mut().as_chunks_mut::<4>().0 {
        px[3] = ((f32::from(px[3]) * op).round()).clamp(0.0, 255.0) as u8;
    }
}

/// Composites a straight-RGBA layer onto a page at `(x, y)` using correct source-over math.
///
/// - Opaque pages (RGB8 / Grayscale8) remain opaque and keep their pixel format.
/// - RGBA pages use straight-alpha source-over: `out_a = sa + da*(1-sa)`,
///   `out_rgb = (src*sa + dst*da*(1-sa)) / out_a` (no premultiplied/straight mixing).
/// - Pixels outside the layer rectangle are never touched.
pub fn composite_layer_onto_page(
    page: &mut ImageBuffer,
    layer: &ImageBuffer,
    x: i64,
    y: i64,
    opacity: f32,
) -> PublicationResult<()> {
    if layer.format() != PixelFormat::Rgba8 {
        return Err(PublicationError::invalid_input(
            "watermark layer must be straight RGBA8",
        ));
    }
    let global_opacity = opacity.clamp(0.0, 1.0);
    if global_opacity <= 0.0 {
        return Ok(());
    }
    let page_w = page.width() as i64;
    let page_h = page.height() as i64;
    let layer_w = layer.width() as i64;
    let layer_h = layer.height() as i64;
    let start_x = x.max(0);
    let start_y = y.max(0);
    let end_x = (x + layer_w).min(page_w);
    let end_y = (y + layer_h).min(page_h);
    if end_x <= start_x || end_y <= start_y {
        return Ok(());
    }
    let page_format = page.format();
    let page_w_u = page.width();
    let page_bpp = usize::from(page_format.channels());
    let layer_bytes = layer.as_bytes();

    for py in start_y..end_y {
        for px in start_x..end_x {
            let lx = (px - x) as usize;
            let ly = (py - y) as usize;
            let lb = (ly * layer.width() as usize + lx) * 4;
            let Some(lp) = layer_bytes.get(lb..lb + 4) else {
                continue;
            };
            let sa = (f32::from(lp[3]) / 255.0) * global_opacity;
            if sa <= 0.0 {
                continue;
            }
            let sr = f32::from(lp[0]);
            let sg = f32::from(lp[1]);
            let sb = f32::from(lp[2]);
            let db = ((py as usize) * (page_w_u as usize) + (px as usize)) * page_bpp;
            let bytes = page.as_bytes_mut();
            let Some(dp) = bytes.get_mut(db..db + page_bpp) else {
                continue;
            };
            match page_format {
                PixelFormat::Rgb8 => {
                    let inv = 1.0 - sa;
                    dp[0] = (sr * sa + f32::from(dp[0]) * inv).round().clamp(0.0, 255.0) as u8;
                    dp[1] = (sg * sa + f32::from(dp[1]) * inv).round().clamp(0.0, 255.0) as u8;
                    dp[2] = (sb * sa + f32::from(dp[2]) * inv).round().clamp(0.0, 255.0) as u8;
                }
                PixelFormat::Grayscale8 => {
                    let luma = 0.299 * sr + 0.587 * sg + 0.114 * sb;
                    let inv = 1.0 - sa;
                    dp[0] = (luma * sa + f32::from(dp[0]) * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                PixelFormat::Rgba8 => {
                    let da = f32::from(dp[3]) / 255.0;
                    let out_a = sa + da * (1.0 - sa);
                    if out_a <= f32::EPSILON {
                        dp.copy_from_slice(&[0, 0, 0, 0]);
                    } else {
                        let inv = da * (1.0 - sa);
                        dp[0] = ((sr * sa + f32::from(dp[0]) * inv) / out_a)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        dp[1] = ((sg * sa + f32::from(dp[1]) * inv) / out_a)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        dp[2] = ((sb * sa + f32::from(dp[2]) * inv) / out_a)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        dp[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Checks whether a rectangle intersects another (strict positive-area intersection).
#[must_use]
pub fn rects_intersect(a: PixelRect, b: PixelRect) -> bool {
    a.intersect(b).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::ImageSize;

    fn rgba(
        width: u32,
        height: u32,
        pixel: [u8; 4],
    ) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
        let data = pixel
            .iter()
            .copied()
            .cycle()
            .take((width * height * 4) as usize)
            .collect::<Vec<u8>>();
        Ok(ImageBuffer::from_raw(
            ImageSize::new(width, height)?,
            PixelFormat::Rgba8,
            data,
        )?)
    }

    #[test]
    fn straight_alpha_compositing_over_rgb_matches_expected_math()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut page = ImageBuffer::filled(ImageSize::new(2, 2)?, PixelFormat::Rgb8, &[0, 0, 0])?;
        let layer = rgba(1, 1, [255, 0, 0, 128])?;
        composite_layer_onto_page(&mut page, &layer, 1, 1, 0.5)?;
        let px = page.pixel(1, 1).ok_or("missing pixel")?;
        let expected = (255.0f32 * (128.0 / 255.0) * 0.5).round() as u8;
        assert_eq!(px, &[expected, 0, 0]);
        assert_eq!(page.pixel(0, 0).ok_or("missing pixel")?, &[0, 0, 0]);
        Ok(())
    }

    #[test]
    fn rgba_source_over_uses_straight_alpha_formula() -> Result<(), Box<dyn std::error::Error>> {
        let mut page = rgba(1, 1, [0, 0, 255, 128])?;
        let layer = rgba(1, 1, [255, 0, 0, 128])?;
        composite_layer_onto_page(&mut page, &layer, 0, 0, 1.0)?;
        let px = page.pixel(0, 0).ok_or("missing pixel")?;
        assert_eq!(px[3], 192);
        assert!((i16::from(px[0]) - 170).abs() <= 1);
        assert!((i16::from(px[2]) - 85).abs() <= 1);
        Ok(())
    }

    #[test]
    fn premultiplied_resize_avoids_dark_halo_and_preserves_alpha()
    -> Result<(), Box<dyn std::error::Error>> {
        // Fully transparent black border + opaque white center resized down must not create dark fringe.
        let mut src =
            ImageBuffer::filled(ImageSize::new(8, 8)?, PixelFormat::Rgba8, &[0, 0, 0, 0])?;
        for y in 2..6 {
            for x in 2..6 {
                let off = ((y as usize) * 8 + x as usize) * 4;
                src.as_bytes_mut()[off..off + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let layer = render_png_watermark_layer(&src, 4, 0.0)?;
        let mut max_dark_nontransparent = 0u8;
        for px in layer.as_bytes().as_chunks::<4>().0 {
            if px[3] > 200 && px[0] < 180 {
                max_dark_nontransparent = px[0];
            }
        }
        assert_eq!(max_dark_nontransparent, 0);
        Ok(())
    }

    #[test]
    fn text_watermark_renders_default_domain_with_turkish_characters()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut fonts: Option<FontManager> = None;
        let manager = ensure_font_manager(&mut fonts)?;
        let cfg = TextWatermarkConfig::default();
        let layer = render_text_watermark_layer(&cfg, 0.0, 320, manager)?;
        assert_eq!(layer.format(), PixelFormat::Rgba8);
        assert!(layer.width() >= 80 && layer.width() <= 400);
        let visible = layer
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 32)
            .count();
        assert!(
            visible > 200,
            "expected visible glyph pixels, got {visible}"
        );

        let turkish = TextWatermarkConfig {
            text: "RuhManga Türkçe İıŞşĞğÜüÖöÇç ruhmanga.net".to_owned(),
            font_size_px: Some(28.0),
            ..TextWatermarkConfig::default()
        };
        let layer_tr = render_text_watermark_layer(&turkish, 0.0, 500, manager)?;
        assert!(layer_tr.width() > 100);
        Ok(())
    }

    #[test]
    fn rotation_changes_bounding_box_without_clipping() -> Result<(), Box<dyn std::error::Error>> {
        let asset = rgba(40, 10, [255, 128, 0, 220])?;
        let rotated = render_png_watermark_layer(&asset, 40, 90.0)?;
        assert!(rotated.height() > rotated.width());
        let visible = rotated
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count();
        assert!(visible > 100);
        Ok(())
    }
}
