//! Lightweight text line & vertical column extraction for multi-line speech bubbles,
//! optionally guided by Task 005 binary segmentation masks without losing small punctuation.

use ruhmanga_image::{ImageBuffer, ImageSize, MaskBuffer, PixelFormat, PixelRect};

use crate::config::TextOrientation;
use crate::error::OcrResultError;

/// Version tag embedded in pipeline OCR cache keys so line-extraction upgrades
/// automatically invalidate stale cached OCR results without touching manual edits.
pub const OCR_LINE_EXTRACTION_VERSION: &str = "v4-polarity-orient-fix";

/// Detects region-local dark-background / white-text polarity (e.g., black shout or thought
/// bubbles with white lettering) and returns a locally inverted RGB8/Grayscale8 crop so
/// horizontal recognizers trained on dark-on-light text read cleanly.
///
/// Strictly region-local: never mutates the full page or low-contrast artwork.
pub fn normalize_crop_polarity_for_ocr(crop: &ImageBuffer) -> OcrResultError<(ImageBuffer, bool)> {
    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let total = w * h;
    if total < 16 {
        return Ok((crop.clone(), false));
    }
    let gray = crop.to_grayscale8(Some([255, 255, 255]))?;
    let gbytes = gray.as_bytes();
    let mut hist = [0usize; 256];
    for &b in gbytes {
        hist[usize::from(b)] += 1;
    }
    let half = total / 2;
    let mut acc = 0usize;
    let mut bg_luma = 255u8;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc > half {
            bg_luma = val as u8;
            break;
        }
    }
    if bg_luma >= 95 {
        return Ok((crop.clone(), false));
    }
    let bright_thresh = bg_luma.saturating_add(55);
    let bright_count = gbytes.iter().filter(|&&v| v >= bright_thresh).count();
    let bright_ratio = (bright_count as f64) / (total as f64);
    if !(0.015..=0.65).contains(&bright_ratio) {
        return Ok((crop.clone(), false));
    }

    let inverted: Vec<u8> = match crop.format() {
        PixelFormat::Grayscale8 => crop.as_bytes().iter().map(|&b| 255u8 - b).collect(),
        PixelFormat::Rgb8 => crop.as_bytes().iter().map(|&b| 255u8 - b).collect(),
        PixelFormat::Rgba8 => {
            let mut out = Vec::with_capacity(crop.as_bytes().len());
            for px in crop.as_bytes().as_chunks::<4>().0 {
                out.push(255u8 - px[0]);
                out.push(255u8 - px[1]);
                out.push(255u8 - px[2]);
                out.push(px[3]);
            }
            out
        }
    };
    let buf = ImageBuffer::from_raw(crop.size(), crop.format(), inverted)?;
    Ok((buf, true))
}

/// Extracted single text line inside a region crop (local coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractedLine {
    pub local_rect: PixelRect,
    pub orientation: TextOrientation,
    /// Rotation needed to present the line horizontally to a horizontal recognizer (`0` or `-90`).
    pub rotation_degrees: i32,
}

/// Estimates foreground ink luminance contrast standard deviation inside `crop`
/// to help guard autoregressive decoders against hallucinating text on blank crops.
#[must_use]
pub fn estimate_crop_ink_std(crop: &ImageBuffer) -> f64 {
    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let total = w * h;
    if total == 0 {
        return 0.0;
    }
    let bytes = crop.as_bytes();
    let mut sum = 0.0_f64;
    let mut sq = 0.0_f64;
    match crop.format() {
        PixelFormat::Grayscale8 => {
            for &b in bytes {
                let l = f64::from(b);
                sum += l;
                sq += l * l;
            }
        }
        PixelFormat::Rgb8 => {
            for px in bytes.as_chunks::<3>().0 {
                let l =
                    0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2]);
                sum += l;
                sq += l * l;
            }
        }
        PixelFormat::Rgba8 => {
            for px in bytes.as_chunks::<4>().0 {
                let l =
                    0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2]);
                sum += l;
                sq += l * l;
            }
        }
    }
    let mean = sum / (total as f64);
    (sq / (total as f64) - mean * mean).max(0.0).sqrt()
}

/// Extracts horizontal text lines (or vertical columns when `orientation == TextOrientation::Vertical`)
/// from a region crop, optionally using a Task 005 binary segmentation mask as foreground guidance.
///
/// Punctuation safety: very short fragments (`height < 6 px` or `height < median_line_h * 0.35`)
/// are merged into their nearest neighboring line rather than split into bogus standalone lines.
pub fn extract_text_lines(
    crop: &ImageBuffer,
    seg_mask: Option<&MaskBuffer>,
    requested_orientation: TextOrientation,
) -> OcrResultError<(Vec<ExtractedLine>, TextOrientation)> {
    let w = crop.width() as usize;
    let h = crop.height() as usize;
    if w == 0 || h == 0 {
        return Ok((Vec::new(), TextOrientation::Unknown));
    }

    let fg = build_foreground_map(crop, seg_mask)?;

    let effective_orientation = match requested_orientation {
        TextOrientation::Horizontal => TextOrientation::Horizontal,
        TextOrientation::Vertical => TextOrientation::Vertical,
        TextOrientation::Auto | TextOrientation::Unknown => {
            // Only infer vertical automatically for tall narrow crops (`h > w * 2.2`).
            if (h as f64) > (w as f64) * 2.2 {
                TextOrientation::Vertical
            } else {
                TextOrientation::Horizontal
            }
        }
    };

    if effective_orientation == TextOrientation::Vertical {
        let cols = extract_bands_1d(&fg, w, h, true)?;
        if cols.is_empty() {
            return Ok((
                vec![ExtractedLine {
                    local_rect: crop.size().full_rect(),
                    orientation: TextOrientation::Vertical,
                    rotation_degrees: 0,
                }],
                TextOrientation::Vertical,
            ));
        }
        // Vertical CJK columns read right-to-left!
        let mut out: Vec<ExtractedLine> = cols
            .into_iter()
            .rev()
            .map(|r| ExtractedLine {
                local_rect: r,
                orientation: TextOrientation::Vertical,
                rotation_degrees: 0,
            })
            .collect();
        if out.is_empty() {
            out.push(ExtractedLine {
                local_rect: crop.size().full_rect(),
                orientation: TextOrientation::Vertical,
                rotation_degrees: 0,
            });
        }
        return Ok((out, TextOrientation::Vertical));
    }

    let rows = extract_bands_1d(&fg, w, h, false)?;
    // Safety guard: if a dilated segmentation mask merged a tall multi-line bubble into <= 1 band,
    // verify against pure luminance ink extraction and prefer the multi-line split when cleaner.
    let rows = if seg_mask.is_some() && rows.len() <= 1 && h >= 56 {
        let pure_fg = build_ink_foreground_map(crop, 42)?;
        let pure_rows = extract_bands_1d(&pure_fg, w, h, false)?;
        if pure_rows.len() >= 2 {
            pure_rows
        } else {
            rows
        }
    } else {
        rows
    };

    if rows.is_empty() {
        return Ok((
            vec![ExtractedLine {
                local_rect: crop.size().full_rect(),
                orientation: TextOrientation::Horizontal,
                rotation_degrees: 0,
            }],
            TextOrientation::Horizontal,
        ));
    }

    let out = rows
        .into_iter()
        .map(|r| ExtractedLine {
            local_rect: r,
            orientation: TextOrientation::Horizontal,
            rotation_degrees: 0,
        })
        .collect();
    Ok((out, TextOrientation::Horizontal))
}

/// Builds a binary foreground map (`1` = likely ink, `0` = background) from original crop
/// luminance contrast, optionally gated (intersected) by a matching-size segmentation mask.
///
/// Crucially, cleaner segmentation masks are intentionally dilated so adjacent text lines often
/// merge into one vertical blob. Intersecting `ink_fg & seg_mask` preserves crisp inter-line
/// whitespace gaps while still suppressing background artwork and speech-bubble borders.
fn build_foreground_map(
    crop: &ImageBuffer,
    seg_mask: Option<&MaskBuffer>,
) -> OcrResultError<Vec<u8>> {
    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let ink_fg = build_ink_foreground_map(crop, 42)?;

    if let Some(m) = seg_mask
        && m.size() == crop.size()
    {
        let mbytes = m.as_bytes();
        let fg_count = mbytes.iter().filter(|&&b| b != 0).count();
        let total = w * h;
        // Only use segmentation mask as spatial gate when it isn't empty or nearly solid.
        if fg_count > 0 && (fg_count as f64) < (total as f64) * 0.90 {
            let mut intersected = vec![0u8; total];
            let mut inter_count = 0usize;
            for i in 0..total {
                if ink_fg[i] != 0 && mbytes[i] != 0 {
                    intersected[i] = 1;
                    inter_count += 1;
                }
            }
            if inter_count >= 8 {
                return Ok(intersected);
            }
            // Low-contrast colored text inside mask: retry intersection with a gentler luma threshold.
            let soft_ink = build_ink_foreground_map(crop, 20)?;
            inter_count = 0;
            for i in 0..total {
                if soft_ink[i] != 0 && mbytes[i] != 0 {
                    intersected[i] = 1;
                    inter_count += 1;
                }
            }
            if inter_count >= 8 {
                return Ok(intersected);
            }
            return Ok(mbytes.iter().map(|&b| u8::from(b != 0)).collect());
        }
    }

    Ok(ink_fg)
}

/// Computes luminance-contrast ink foreground (`|luma - median_bg| >= min_diff`) and suppresses
/// border-connected speech-bubble outline strokes.
fn build_ink_foreground_map(crop: &ImageBuffer, min_diff: i16) -> OcrResultError<Vec<u8>> {
    let w = crop.width() as usize;
    let h = crop.height() as usize;

    // Estimate background luminance from full-crop histogram median (robust even when dark
    // speech-bubble outlines cover >50% of the outer crop perimeter).
    let gray = crop.to_grayscale8(Some([255, 255, 255]))?;
    let gbytes = gray.as_bytes();
    let mut hist = [0usize; 256];
    for &b in gbytes {
        hist[usize::from(b)] += 1;
    }
    let half = gbytes.len() / 2;
    let mut acc = 0usize;
    let mut bg_luma = 255i16;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc > half {
            bg_luma = val as i16;
            break;
        }
    }

    // Works equally well for black text on white bubbles AND white text on dark bubbles.
    let mut fg = vec![0u8; w * h];
    for (idx, &val) in gbytes.iter().enumerate() {
        if (i16::from(val) - bg_luma).abs() >= min_diff {
            fg[idx] = 1;
        }
    }
    suppress_border_bubble_strokes(&mut fg, w, h);
    Ok(fg)
}

/// Suppresses speech-bubble outline strokes that touch the outer perimeter of a crop
/// (curved vertical walls spanning >= 65% of crop height, or razor-thin border arcs touching
/// top/bottom/left/right edges) while preserving real interior text and compact edge glyphs.
fn suppress_border_bubble_strokes(fg: &mut [u8], w: usize, h: usize) {
    if w < 12 || h < 12 {
        return;
    }
    let mut visited = vec![false; w * h];
    let mut queue = std::collections::VecDeque::new();
    let mut component = Vec::new();

    for sy in 0..h {
        for sx in 0..w {
            let on_border = sx == 0 || sx == w - 1 || sy == 0 || sy == h - 1;
            let start = sy * w + sx;
            if !on_border || fg[start] == 0 || visited[start] {
                continue;
            }
            visited[start] = true;
            queue.clear();
            component.clear();
            queue.push_back((sx, sy));

            let mut min_x = sx;
            let mut max_x = sx;
            let mut min_y = sy;
            let mut max_y = sy;

            while let Some((x, y)) = queue.pop_front() {
                component.push(y * w + x);
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);

                let neighbors = [
                    (x.wrapping_sub(1), y, x > 0),
                    (x + 1, y, x + 1 < w),
                    (x, y.wrapping_sub(1), y > 0),
                    (x, y + 1, y + 1 < h),
                ];
                for (nx, ny, ok) in neighbors {
                    if ok {
                        let nidx = ny * w + nx;
                        if fg[nidx] != 0 && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let comp_w = max_x - min_x + 1;
            let comp_h = max_y - min_y + 1;
            let touches_tb = min_y == 0 || max_y == h - 1;
            let touches_lr = min_x == 0 || max_x == w - 1;

            let is_bubble_wall = comp_h * 100 >= h * 65
                || comp_w * 100 >= w * 65
                || (touches_tb && comp_h <= 10 && comp_w >= comp_h * 3)
                || (touches_lr && comp_w <= 10 && comp_h >= comp_w * 3);

            if is_bubble_wall {
                for &idx in &component {
                    fg[idx] = 0;
                }
            }
        }
    }
}

/// Projects foreground pixels along rows (`vertical == false`) or columns (`vertical == true`),
/// splits clear background gaps, merges tiny punctuation slivers, and pads each band slightly.
fn extract_bands_1d(
    fg: &[u8],
    w: usize,
    h: usize,
    vertical: bool,
) -> OcrResultError<Vec<PixelRect>> {
    let axis_len = if vertical { w } else { h };
    let cross_len = if vertical { h } else { w };

    let mut proj = vec![0usize; axis_len];
    if vertical {
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                proj[x] += usize::from(fg[row + x]);
            }
        }
    } else {
        for (y, slot) in proj.iter_mut().enumerate().take(h) {
            let row = y * w;
            let mut sum = 0usize;
            for x in 0..w {
                sum += usize::from(fg[row + x]);
            }
            *slot = sum;
        }
    }

    let min_ink_in_slice = (cross_len / 120).max(2);
    let mut raw_bands: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;

    for (i, &cnt) in proj.iter().enumerate() {
        if cnt >= min_ink_in_slice {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            raw_bands.push((s, i));
        }
    }
    if let Some(s) = start {
        raw_bands.push((s, axis_len));
    }

    if raw_bands.is_empty() {
        return Ok(Vec::new());
    }

    // Merge tiny gaps (<= 2 px) that split diacritics / Hangul jamo / Chinese top radicals!
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(raw_bands.len());
    for (s, e) in raw_bands {
        if let Some(prev) = merged.last_mut() {
            let gap = s.saturating_sub(prev.1);
            if gap <= 2 {
                prev.1 = e;
                continue;
            }
        }
        merged.push((s, e));
    }

    // Merge small punctuation slivers (span < 7 px) into nearest neighbor if close (<= 10 px).
    if merged.len() > 1 {
        let mut spans: Vec<usize> = merged.iter().map(|(s, e)| e - s).collect();
        spans.sort_unstable();
        let median_span = spans[spans.len() / 2];
        let sliver_thresh = (median_span / 3).max(6);

        let mut cleaned: Vec<(usize, usize)> = Vec::with_capacity(merged.len());
        let mut i = 0usize;
        while i < merged.len() {
            let (s, e) = merged[i];
            let span = e - s;
            if span < sliver_thresh {
                let prev_gap = cleaned.last().map(|p| s.saturating_sub(p.1));
                let next_gap = merged.get(i + 1).map(|n| n.0.saturating_sub(e));
                match (prev_gap, next_gap) {
                    (Some(pg), Some(ng)) if pg <= ng && pg <= 10 => {
                        if let Some(last) = cleaned.last_mut() {
                            last.1 = e;
                        }
                        i += 1;
                        continue;
                    }
                    (_, Some(ng)) if ng <= 10 => {
                        merged[i + 1].0 = s;
                        i += 1;
                        continue;
                    }
                    (Some(pg), None) if pg <= 10 => {
                        if let Some(last) = cleaned.last_mut() {
                            last.1 = e;
                        }
                        i += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            cleaned.push((s, e));
            i += 1;
        }
        merged = cleaned;
    }

    // For horizontal multi-line shout bubbles with very tight leading or overlapping italic
    // ascenders/punctuation (e.g. comma descenders bridging two lines so proj[y] never hits 0),
    // split tall merged bands at deep inter-line projection valleys (>= 76% ink density drop).
    if !vertical {
        let mut valley_split = Vec::with_capacity(merged.len());
        for (s, e) in merged {
            valley_split.extend(split_tall_band_by_valleys(&proj, s, e));
        }
        merged = valley_split;
    }

    // Compute tight cross-axis bounds for each surviving band and add 4 px safety pad.
    let pad = 4usize;
    let mut rects = Vec::with_capacity(merged.len());
    for (s, e) in merged {
        let mut cross_min = cross_len;
        let mut cross_max = 0usize;
        if vertical {
            for y in 0..h {
                let row = y * w;
                for x in s..e {
                    if fg[row + x] != 0 {
                        cross_min = cross_min.min(y);
                        cross_max = cross_max.max(y + 1);
                    }
                }
            }
        } else {
            for y in s..e {
                let row = y * w;
                for x in 0..w {
                    if fg[row + x] != 0 {
                        cross_min = cross_min.min(x);
                        cross_max = cross_max.max(x + 1);
                    }
                }
            }
        }

        if cross_max <= cross_min {
            cross_min = 0;
            cross_max = cross_len;
        }

        let a0 = s.saturating_sub(pad);
        let a1 = (e + pad).min(axis_len);
        let c0 = cross_min.saturating_sub(pad);
        let c1 = (cross_max + pad).min(cross_len);

        let rect = if vertical {
            PixelRect::from_edges(a0 as u32, c0 as u32, a1 as u32, c1 as u32)?
        } else {
            PixelRect::from_edges(c0 as u32, a0 as u32, c1 as u32, a1 as u32)?
        };
        if rect.width() >= 4 && rect.height() >= 4 {
            rects.push(rect);
        }
    }

    Ok(rects)
}

/// Splits a tall horizontal text band (`height >= 54 px`) at deep inter-line projection valleys
/// where horizontal ink density drops to `<= 24%` of the weaker neighboring line peak.
///
/// Handles bold/italic shout bubbles with tight leading or descender punctuation (e.g. `,`, `?!`)
/// without splitting single giant glyphs whose vertical stems keep mid-row ink high.
fn split_tall_band_by_valleys(proj: &[usize], s: usize, e: usize) -> Vec<(usize, usize)> {
    const MIN_BAND_HEIGHT_FOR_VALLEY_SPLIT: usize = 54;
    const MIN_LINE_HEIGHT: usize = 18;

    if e.saturating_sub(s) < MIN_BAND_HEIGHT_FOR_VALLEY_SPLIT {
        return vec![(s, e)];
    }

    let mut candidates: Vec<(usize, usize)> = Vec::new();
    for y in (s + MIN_LINE_HEIGHT)..=(e - MIN_LINE_HEIGHT) {
        let l0 = y.saturating_sub(28).max(s);
        let l1 = y.saturating_sub(3).max(s);
        let r0 = (y + 4).min(e);
        let r1 = (y + 29).min(e);
        if l1 <= l0 || r1 <= r0 {
            continue;
        }
        let left_peak = proj[l0..l1].iter().copied().max().unwrap_or(0);
        let right_peak = proj[r0..r1].iter().copied().max().unwrap_or(0);
        let min_peak = left_peak.min(right_peak);
        if min_peak >= 12 && proj[y].saturating_mul(100) <= min_peak.saturating_mul(24) {
            candidates.push((proj[y], y));
        }
    }

    if candidates.is_empty() {
        return vec![(s, e)];
    }

    // Greedily pick deepest valleys first while maintaining >= MIN_LINE_HEIGHT spacing.
    candidates.sort_by_key(|&(ink, y)| (ink, y));
    let mut splits: Vec<usize> = Vec::new();
    for &(_ink, y) in &candidates {
        let far_enough = splits.iter().all(|&sy| sy.abs_diff(y) >= MIN_LINE_HEIGHT);
        if far_enough
            && y.saturating_sub(s) >= MIN_LINE_HEIGHT
            && e.saturating_sub(y) >= MIN_LINE_HEIGHT
        {
            splits.push(y);
        }
    }

    if splits.is_empty() {
        return vec![(s, e)];
    }

    splits.sort_unstable();
    let mut out = Vec::with_capacity(splits.len() + 1);
    let mut cur = s;
    for sp in splits {
        if sp > cur {
            out.push((cur, sp));
            cur = sp;
        }
    }
    if e > cur {
        out.push((cur, e));
    }
    out
}

/// Rotates an `ImageBuffer` 90 degrees counter-clockwise (used if converting vertical Latin
/// or rotated strips into horizontal orientation).
pub fn rotate_90_ccw(src: &ImageBuffer) -> OcrResultError<ImageBuffer> {
    let w = src.width() as usize;
    let h = src.height() as usize;
    let bpp = src.format().bytes_per_pixel() as usize;
    let sbytes = src.as_bytes();
    let mut dst = vec![0u8; sbytes.len()];
    for y in 0..h {
        for x in 0..w {
            let dst_x = y;
            let dst_y = w - 1 - x;
            let soff = (y * w + x) * bpp;
            let doff = (dst_y * h + dst_x) * bpp;
            dst[doff..doff + bpp].copy_from_slice(&sbytes[soff..soff + bpp]);
        }
    }
    Ok(ImageBuffer::from_raw(
        ImageSize::new(src.height(), src.width())?,
        src.format(),
        dst,
    )?)
}

/// Applies gentle linear contrast stretching around median luma for controlled OCR retry passes.
pub fn enhance_contrast_for_retry(src: &ImageBuffer) -> OcrResultError<ImageBuffer> {
    let rgb = match src.format() {
        PixelFormat::Rgb8 => src.clone(),
        PixelFormat::Rgba8 | PixelFormat::Grayscale8 => src.to_rgb8(Some([255, 255, 255]))?,
    };
    let sbytes = rgb.as_bytes();
    let mut out = Vec::with_capacity(sbytes.len());
    for &b in sbytes {
        let centered = (f32::from(b) - 128.0) * 1.35 + 128.0;
        out.push(centered.clamp(0.0, 255.0).round() as u8);
    }
    Ok(ImageBuffer::from_raw(rgb.size(), PixelFormat::Rgb8, out)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_two_horizontal_lines_and_keeps_small_punctuation_attached()
    -> Result<(), Box<dyn std::error::Error>> {
        let size = ImageSize::new(200, 120)?;
        let mut bytes = vec![255u8; 200 * 120 * 3];
        // Line 1: y in 20..44, x in 20..180
        for y in 20..44 {
            for x in 20..180 {
                let off = (y * 200 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        // Line 2: y in 66..90, x in 25..175
        for y in 66..90 {
            for x in 25..175 {
                let off = (y * 200 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
        let (lines, orient) = extract_text_lines(&img, None, TextOrientation::Auto)?;
        assert_eq!(orient, TextOrientation::Horizontal);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].local_rect.y0() < lines[1].local_rect.y0());
        Ok(())
    }

    #[test]
    fn orders_vertical_columns_right_to_left() -> Result<(), Box<dyn std::error::Error>> {
        let size = ImageSize::new(100, 260)?;
        let mut bytes = vec![255u8; 100 * 260 * 3];
        // Left column x=15..35, Right column x=65..85
        for y in 20..240 {
            for x in 15..35 {
                let off = (y * 100 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
            for x in 65..85 {
                let off = (y * 100 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
        let (cols, orient) = extract_text_lines(&img, None, TextOrientation::Vertical)?;
        assert_eq!(orient, TextOrientation::Vertical);
        assert_eq!(cols.len(), 2);
        // Right column must come first in RTL vertical order!
        assert!(cols[0].local_rect.x0() > cols[1].local_rect.x0());
        Ok(())
    }

    #[test]
    fn suppresses_border_connected_bubble_outlines_so_multiline_text_splits_cleanly()
    -> Result<(), Box<dyn std::error::Error>> {
        let size = ImageSize::new(240, 120)?;
        let mut bytes = vec![255u8; 240 * 120 * 3];
        // Draw dark vertical speech-bubble outline strokes touching left/right crop borders (x=0..4, x=236..240).
        for y in 0..120 {
            for x in [0, 1, 2, 3, 236, 237, 238, 239] {
                let off = (y * 240 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[12, 12, 12]);
            }
        }
        // Draw thin curved top bubble arc touching y=0..4 across width.
        for y in 0..4 {
            for x in 40..200 {
                let off = (y * 240 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[12, 12, 12]);
            }
        }
        // Two interior text lines cleanly separated vertically.
        for y in 26..48 {
            for x in 40..200 {
                let off = (y * 240 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[12, 12, 12]);
            }
        }
        for y in 72..94 {
            for x in 35..205 {
                let off = (y * 240 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[12, 12, 12]);
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
        let (lines, orient) = extract_text_lines(&img, None, TextOrientation::Horizontal)?;
        assert_eq!(orient, TextOrientation::Horizontal);
        assert_eq!(
            lines.len(),
            2,
            "border bubble outlines must not merge lines or spawn spurious edge bands"
        );
        Ok(())
    }

    #[test]
    fn dilated_cleaner_mask_does_not_merge_four_line_english_bubble()
    -> Result<(), Box<dyn std::error::Error>> {
        let size = ImageSize::new(131, 142)?;
        let mut bytes = vec![255u8; 131 * 142 * 3];
        // Four stacked horizontal English text lines (like "GO / BUY A / WHOLE / BUNCH!")
        let bands = [(12, 30), (42, 60), (72, 90), (102, 122)];
        for (y0, y1) in bands {
            for y in y0..y1 {
                for x in 20..110 {
                    let off = (y * 131 + x) * 3;
                    bytes[off..off + 3].copy_from_slice(&[15, 15, 15]);
                }
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;

        // Simulate a Task 005 dilated cleaner mask bridging all 4 lines into one solid vertical blob!
        let mut mask_bytes = vec![0u8; 131 * 142];
        for y in 8..128 {
            for x in 14..116 {
                mask_bytes[y * 131 + x] = 255;
            }
        }
        let dilated_mask =
            MaskBuffer::from_raw(size, ruhmanga_image::MaskKind::Binary, mask_bytes)?;

        let (lines, orient) =
            extract_text_lines(&img, Some(&dilated_mask), TextOrientation::Horizontal)?;
        assert_eq!(orient, TextOrientation::Horizontal);
        assert_eq!(
            lines.len(),
            4,
            "dilated cleaner mask must not collapse 4 horizontal lines into 1"
        );
        for w in lines.windows(2) {
            assert!(w[0].local_rect.y0() < w[1].local_rect.y0());
        }
        Ok(())
    }

    #[test]
    fn splits_tight_leading_shout_bubble_with_punctuation_bridge()
    -> Result<(), Box<dyn std::error::Error>> {
        // Simulates "ATTENTION," / "EVERYONE!" where a comma bridges the tight gap between lines.
        let size = ImageSize::new(300, 120)?;
        let mut bytes = vec![255u8; 300 * 120 * 3];
        // Line 1: y=20..48, stroke bars across x=30..270 (leaves >70% white background)
        for y in 20..48 {
            for x in (30..270).step_by(2) {
                let off = (y * 300 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        // Comma descender bridging y=48..54 at x=260..268 (8px wide ink bridge!)
        for y in 48..54 {
            for x in 260..268 {
                let off = (y * 300 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        // Line 2: y=54..84, stroke bars across x=35..265
        for y in 54..84 {
            for x in (35..265).step_by(2) {
                let off = (y * 300 + x) * 3;
                bytes[off..off + 3].copy_from_slice(&[10, 10, 10]);
            }
        }
        let img = ImageBuffer::from_raw(size, PixelFormat::Rgb8, bytes)?;
        let (lines, orient) = extract_text_lines(&img, None, TextOrientation::Horizontal)?;
        assert_eq!(orient, TextOrientation::Horizontal);
        assert_eq!(
            lines.len(),
            2,
            "valley splitting must separate tight-leading lines even when punctuation bridges the gap"
        );
        Ok(())
    }
}
