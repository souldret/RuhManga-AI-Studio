//! Long webtoon slicing (`FixedHeight`, `SmartBoundary`, `EncoderAware`),
//! safe boundary detection avoiding speech bubbles/text/watermarks, exact
//! coverage verification, and optional disabled-by-default vertical merging.

use ruhmanga_image::{ImageBuffer, ImageSize, PixelFormat, PixelRect};

use crate::config::{OutputImageFormat, PageMergeConfig, SliceConfig, SliceMode};
use crate::error::{PublicationError, PublicationResult};
use crate::types::{CoordinateTransform, ProtectedRegion, ProtectedRegionKind, SlicePlan};

/// Plans contiguous, non-overlapping vertical slices covering `[0, page_h)` with zero lost or duplicated pixels.
#[allow(clippy::too_many_arguments)]
pub fn plan_slices(
    page_w: u32,
    page_h: u32,
    config: &SliceConfig,
    output_format: OutputImageFormat,
    protected_regions: &[ProtectedRegion],
    watermark_rect: Option<PixelRect>,
    image_for_boundaries: Option<&ImageBuffer>,
    master_to_processed: CoordinateTransform,
) -> PublicationResult<Vec<SlicePlan>> {
    config.validate(output_format)?;
    if page_w == 0 || page_h == 0 {
        return Err(PublicationError::invalid_input(
            "cannot plan slices for a zero-dimension image",
        ));
    }

    let encoder_max = output_format.encoder_max_dimension();
    if page_w > encoder_max {
        return Err(PublicationError::invalid_config(format!(
            "image width {page_w} exceeds {} encoder maximum dimension {encoder_max}; configure resize before export",
            output_format.format_label()
        )));
    }

    if !config.enabled {
        if page_h > encoder_max {
            return Err(PublicationError::invalid_config(format!(
                "slicing is disabled, but image height {page_h} exceeds {} encoder maximum dimension {encoder_max}",
                output_format.format_label()
            )));
        }
        return Ok(vec![make_slice_plan(
            0,
            page_w,
            0,
            page_h,
            master_to_processed,
            protected_regions,
            watermark_rect,
        )?]);
    }

    let max_h = config.effective_max_height(output_format).min(encoder_max);
    if page_h <= max_h {
        return Ok(vec![make_slice_plan(
            0,
            page_w,
            0,
            page_h,
            master_to_processed,
            protected_regions,
            watermark_rect,
        )?]);
    }

    let min_h = config.min_slice_height_px.min(max_h / 2).max(1);
    let mut cuts: Vec<u32> = Vec::new();
    let mut cursor = 0u32;

    while page_h.saturating_sub(cursor) > max_h {
        let remaining = page_h - cursor;
        // Avoid leaving a tiny sliver at the very end if we can balance cleanly.
        let ideal_y = if remaining <= max_h.saturating_add(min_h) {
            cursor + (remaining / 2)
        } else {
            cursor + max_h
        };
        let min_y = cursor.saturating_add(min_h);
        let max_y = (cursor.saturating_add(max_h)).min(page_h.saturating_sub(min_h));

        let chosen_y = match config.mode {
            SliceMode::FixedHeight => ideal_y.clamp(min_y, max_y),
            SliceMode::SmartBoundary | SliceMode::EncoderAware => find_safe_cut_y(
                ideal_y.clamp(min_y, max_y),
                min_y,
                max_y,
                config.boundary_search_radius_px,
                protected_regions,
                watermark_rect,
                image_for_boundaries,
            ),
        };
        if chosen_y <= cursor || chosen_y >= page_h {
            return Err(PublicationError::internal(format!(
                "invalid slice cut y={chosen_y} for cursor={cursor}, page_h={page_h}"
            )));
        }
        cuts.push(chosen_y);
        cursor = chosen_y;
    }

    let mut slices = Vec::with_capacity(cuts.len() + 1);
    let mut start_y = 0u32;
    for (idx, cut_y) in cuts.into_iter().enumerate() {
        slices.push(make_slice_plan(
            idx as u32,
            page_w,
            start_y,
            cut_y,
            master_to_processed,
            protected_regions,
            watermark_rect,
        )?);
        start_y = cut_y;
    }
    slices.push(make_slice_plan(
        slices.len() as u32,
        page_w,
        start_y,
        page_h,
        master_to_processed,
        protected_regions,
        watermark_rect,
    )?);

    verify_slice_coverage(page_w, page_h, &slices)?;
    Ok(slices)
}

fn find_safe_cut_y(
    ideal_y: u32,
    min_y: u32,
    max_y: u32,
    radius: u32,
    protected: &[ProtectedRegion],
    watermark_rect: Option<PixelRect>,
    image: Option<&ImageBuffer>,
) -> u32 {
    let search_lo = ideal_y.saturating_sub(radius).max(min_y);
    let search_hi = ideal_y.saturating_add(radius).min(max_y);
    if search_lo >= search_hi {
        return ideal_y.clamp(min_y, max_y);
    }

    let step = ((search_hi - search_lo) / 160).max(1);
    let mut best_y = ideal_y.clamp(search_lo, search_hi);
    let mut best_cost = f64::INFINITY;

    let mut y = search_lo;
    while y <= search_hi {
        let mut cost = 0.0f64;
        for r in protected {
            if y > r.rect.y0() && y < r.rect.y1() {
                cost += match r.kind {
                    ProtectedRegionKind::TextLayer | ProtectedRegionKind::DetectionText => 10_000.0,
                    ProtectedRegionKind::Bubble | ProtectedRegionKind::DetectionBubble => 4_000.0,
                    ProtectedRegionKind::ManualProtection => 8_000.0,
                    ProtectedRegionKind::Watermark => 2_500.0,
                    _ => 500.0,
                };
            }
        }
        if let Some(wm) = watermark_rect
            && y > wm.y0()
            && y < wm.y1()
        {
            cost += 3_000.0;
        }
        if let Some(img) = image {
            cost += row_cut_energy(img, y) * 50.0;
        }
        let dist_penalty = (f64::from(y) - f64::from(ideal_y)).abs() / f64::from(radius.max(1));
        cost += dist_penalty * 2.0;

        if cost < best_cost {
            best_cost = cost;
            best_y = y;
        }
        y = y.saturating_add(step);
    }
    best_y
}

/// Measures horizontal variance + vertical seam gradient at row `y` (0 = flat white/black gutter).
fn row_cut_energy(image: &ImageBuffer, y: u32) -> f64 {
    let w = image.width();
    let h = image.height();
    if w < 2 || y >= h {
        return 0.0;
    }
    let stride = (w / 128).max(1);
    let mut prev_luma = sample_luma(image, 0, y);
    let mut horiz_diff = 0.0f64;
    let mut vert_diff = 0.0f64;
    let mut count = 0u64;
    let mut x = stride;
    while x < w {
        let l = sample_luma(image, x, y);
        horiz_diff += (l - prev_luma).abs();
        if y > 0 {
            vert_diff += (l - sample_luma(image, x, y - 1)).abs();
        }
        prev_luma = l;
        count += 1;
        x = x.saturating_add(stride);
    }
    if count == 0 {
        0.0
    } else {
        ((horiz_diff + vert_diff) / (count as f64 * 510.0)).clamp(0.0, 1.0)
    }
}

#[inline]
fn sample_luma(image: &ImageBuffer, x: u32, y: u32) -> f64 {
    let Some(px) = image.pixel(x, y) else {
        return 0.0;
    };
    match image.format() {
        PixelFormat::Grayscale8 => f64::from(px[0]),
        PixelFormat::Rgb8 | PixelFormat::Rgba8 => {
            0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2])
        }
    }
}

fn make_slice_plan(
    slice_index: u32,
    page_w: u32,
    y0: u32,
    y1: u32,
    master_to_processed: CoordinateTransform,
    protected: &[ProtectedRegion],
    watermark_rect: Option<PixelRect>,
) -> PublicationResult<SlicePlan> {
    let rect = PixelRect::from_edges(0, y0, page_w, y1)?;
    let mut warnings = Vec::new();
    let mut cuts_text = false;
    let mut cuts_watermark = false;

    for edge in [y0, y1] {
        if edge == 0 {
            continue;
        }
        for r in protected {
            if edge > r.rect.y0()
                && edge < r.rect.y1()
                && matches!(
                    r.kind,
                    ProtectedRegionKind::TextLayer
                        | ProtectedRegionKind::DetectionText
                        | ProtectedRegionKind::Bubble
                        | ProtectedRegionKind::DetectionBubble
                )
            {
                cuts_text = true;
            }
        }
        if let Some(wm) = watermark_rect
            && edge > wm.y0()
            && edge < wm.y1()
        {
            cuts_watermark = true;
        }
    }
    if cuts_text {
        warnings.push(format!(
            "slice #{slice_index} boundary intersects a protected text/bubble region (unavoidable within encoder/slice height constraint)"
        ));
    }
    if cuts_watermark {
        warnings.push(format!(
            "slice #{slice_index} boundary intersects a watermark rectangle"
        ));
    }

    let proc_to_slice = CoordinateTransform::new(1.0, 1.0, 0.0, -f64::from(y0));
    let master_to_slice = CoordinateTransform::new(
        master_to_processed.scale_x,
        master_to_processed.scale_y,
        master_to_processed.offset_x,
        master_to_processed.offset_y - f64::from(y0),
    );
    Ok(SlicePlan {
        slice_index,
        source_rect: rect,
        output_width: rect.width(),
        output_height: rect.height(),
        transform_from_processed: proc_to_slice,
        transform_from_master: master_to_slice,
        cuts_text,
        cuts_watermark,
        warnings,
    })
}

/// Strictly verifies that slices partition `[0, page_w) x [0, page_h)` with zero gaps and zero overlaps.
pub fn verify_slice_coverage(
    page_w: u32,
    page_h: u32,
    slices: &[SlicePlan],
) -> PublicationResult<()> {
    if slices.is_empty() {
        return Err(PublicationError::ValidationFailed {
            detail: "slice plan cannot be empty".to_owned(),
        });
    }
    let mut expected_y = 0u32;
    for (idx, s) in slices.iter().enumerate() {
        if s.source_rect.x0() != 0 || s.source_rect.x1() != page_w {
            return Err(PublicationError::ValidationFailed {
                detail: format!(
                    "slice #{idx} horizontal span [{}..{}) does not match page width {page_w}",
                    s.source_rect.x0(),
                    s.source_rect.x1()
                ),
            });
        }
        if s.source_rect.y0() != expected_y {
            return Err(PublicationError::ValidationFailed {
                detail: format!(
                    "slice #{idx} starts at y={} instead of contiguous y={expected_y}",
                    s.source_rect.y0()
                ),
            });
        }
        if s.source_rect.height() == 0 {
            return Err(PublicationError::ValidationFailed {
                detail: format!("slice #{idx} has zero height"),
            });
        }
        expected_y = s.source_rect.y1();
    }
    if expected_y != page_h {
        return Err(PublicationError::ValidationFailed {
            detail: format!("slices end at y={expected_y} instead of page height {page_h}"),
        });
    }
    Ok(())
}

/// Extracts exact pixel rows for a planned slice without re-encoding or resampling.
pub fn extract_slice_buffer(
    image: &ImageBuffer,
    slice: &SlicePlan,
) -> PublicationResult<ImageBuffer> {
    let r = slice.source_rect;
    if r.x0() != 0 || r.x1() != image.width() || r.y1() > image.height() {
        return Err(PublicationError::invalid_input(format!(
            "slice rect {:?} out of bounds for {}x{} image",
            r,
            image.width(),
            image.height()
        )));
    }
    let row_bytes = (image.width() as usize) * (image.format().bytes_per_pixel() as usize);
    let start = (r.y0() as usize) * row_bytes;
    let end = (r.y1() as usize) * row_bytes;
    let data = image
        .as_bytes()
        .get(start..end)
        .ok_or_else(|| PublicationError::internal("slice byte range out of bounds"))?
        .to_vec();
    Ok(ImageBuffer::from_raw(
        ImageSize::new(r.width(), r.height())?,
        image.format(),
        data,
    )?)
}

/// Reassembles slices vertically (used for lossless round-trip verification).
pub fn reassemble_slices(slices: &[ImageBuffer]) -> PublicationResult<ImageBuffer> {
    let first = slices
        .first()
        .ok_or_else(|| PublicationError::invalid_input("cannot reassemble zero slices"))?;
    let w = first.width();
    let fmt = first.format();
    let mut total_h = 0u32;
    let mut total_bytes = 0usize;
    for s in slices {
        if s.width() != w || s.format() != fmt {
            return Err(PublicationError::invalid_input(
                "all slices must share identical width and pixel format to reassemble",
            ));
        }
        total_h = total_h
            .checked_add(s.height())
            .ok_or_else(|| PublicationError::invalid_input("reassembled height overflow"))?;
        total_bytes += s.as_bytes().len();
    }
    let mut out = Vec::with_capacity(total_bytes);
    for s in slices {
        out.extend_from_slice(s.as_bytes());
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, total_h)?,
        fmt,
        out,
    )?)
}

/// Optional controlled vertical merging of consecutive same-width pages (disabled by default).
pub fn merge_vertical_images(
    images: &[ImageBuffer],
    config: &PageMergeConfig,
) -> PublicationResult<ImageBuffer> {
    config.validate()?;
    let first = images
        .first()
        .ok_or_else(|| PublicationError::invalid_input("cannot merge empty image list"))?;
    let w = first.width();
    let mut total_h = 0u32;
    let mut any_alpha = false;
    for img in images {
        if img.width() != w {
            return Err(PublicationError::invalid_input(format!(
                "vertical merge requires matching widths ({} vs {})",
                w,
                img.width()
            )));
        }
        if img.format() == PixelFormat::Rgba8 {
            any_alpha = true;
        }
        total_h = total_h
            .checked_add(img.height())
            .ok_or_else(|| PublicationError::invalid_input("merged height overflow"))?;
    }
    let pixels = u64::from(w) * u64::from(total_h);
    if total_h > config.max_merged_height_px || pixels > config.max_merged_pixels {
        return Err(PublicationError::invalid_config(format!(
            "vertical merge {w}x{total_h} ({pixels} px) exceeds limits ({}px height / {} px)",
            config.max_merged_height_px, config.max_merged_pixels
        )));
    }
    let target_fmt = if any_alpha {
        PixelFormat::Rgba8
    } else {
        PixelFormat::Rgb8
    };
    let mut out = Vec::with_capacity((pixels as usize) * (target_fmt.bytes_per_pixel() as usize));
    for img in images {
        match target_fmt {
            PixelFormat::Rgba8 => {
                let converted = img.to_rgba8()?;
                out.extend_from_slice(converted.as_bytes());
            }
            PixelFormat::Rgb8 => {
                let converted = img.to_rgb8(Some([255, 255, 255]))?;
                out.extend_from_slice(converted.as_bytes());
            }
            PixelFormat::Grayscale8 => unreachable!(),
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(w, total_h)?,
        target_fmt,
        out,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::generate_deterministic_pattern;

    #[test]
    fn encoder_aware_slices_50000px_webtoon_within_webp_limit()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg = SliceConfig::default();
        let slices = plan_slices(
            1080,
            50_000,
            &cfg,
            OutputImageFormat::Webp,
            &[],
            None,
            None,
            CoordinateTransform::identity(),
        )?;
        assert!(slices.len() >= 4);
        for s in &slices {
            assert!(s.output_height <= crate::config::WEBP_ENCODER_MAX_DIMENSION);
        }
        verify_slice_coverage(1080, 50_000, &slices)?;
        Ok(())
    }

    #[test]
    fn smart_boundary_avoids_cutting_protected_text_bubble()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg = SliceConfig {
            enabled: true,
            mode: SliceMode::SmartBoundary,
            max_height_px: 500,
            min_slice_height_px: 100,
            boundary_search_radius_px: 120,
        };
        // Text bubble spans y=460..540 directly across the default 500px cut!
        let protected = vec![ProtectedRegion {
            kind: ProtectedRegionKind::TextLayer,
            rect: PixelRect::from_xywh(100, 460, 200, 80)?,
            label: Some("bubble".to_owned()),
        }];
        let slices = plan_slices(
            400,
            900,
            &cfg,
            OutputImageFormat::Webp,
            &protected,
            None,
            None,
            CoordinateTransform::identity(),
        )?;
        assert_eq!(slices.len(), 2);
        let cut = slices[0].source_rect.y1();
        assert!(
            cut <= 460 || cut >= 540,
            "cut y={cut} intersected bubble 460..540"
        );
        assert!(
            slices
                .iter()
                .all(|s| !s.cuts_text && s.output_height <= 500)
        );
        Ok(())
    }

    #[test]
    fn slice_extract_and_reassemble_is_losslessly_exact() -> Result<(), Box<dyn std::error::Error>>
    {
        let img = generate_deterministic_pattern(ImageSize::new(64, 520)?, PixelFormat::Rgb8)?;
        let cfg = SliceConfig {
            enabled: true,
            mode: SliceMode::FixedHeight,
            max_height_px: 200,
            min_slice_height_px: 50,
            boundary_search_radius_px: 0,
        };
        let plans = plan_slices(
            64,
            520,
            &cfg,
            OutputImageFormat::Png,
            &[],
            None,
            Some(&img),
            CoordinateTransform::identity(),
        )?;
        let bufs: Vec<ImageBuffer> = plans
            .iter()
            .map(|p| extract_slice_buffer(&img, p))
            .collect::<PublicationResult<_>>()?;
        let reassembled = reassemble_slices(&bufs)?;
        assert_eq!(reassembled.as_bytes(), img.as_bytes());
        Ok(())
    }
}
