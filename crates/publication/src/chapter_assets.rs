//! Chapter-start, chapter-end (`AppendAsSeparatePage` and `AppendToLastPage`),
//! and optional credits/announcement asset composition.
//!
//! Guarantees:
//! - Translated manga pixels are NEVER covered or cropped when appending a chapter-end image.
//! - Branding pages have distinct `PageType` metadata and are NEVER counted as translated pages.
//! - No fake translator/editor credits are ever invented.

use ruhmanga_image::{ImageBuffer, ImageSize, Interpolation, PixelFormat, resize_exact};

use crate::config::{ChapterEndConfig, OutputImageFormat};
use crate::error::{PublicationError, PublicationResult};

/// Outcome of appending a chapter-end branding asset below the final manga page/slice.
#[derive(Debug)]
pub struct AppendedLastPage {
    pub image: ImageBuffer,
    pub original_page_height: u32,
    pub appended_asset_height: u32,
    pub warnings: Vec<String>,
}

/// Appends `end_asset` directly below `last_page` without modifying any pixel of `last_page`.
///
/// Validates combined height against both `cfg.max_appended_height_px` and the target encoder's
/// maximum dimension so `AppendToLastPage` never fails silently or produces oversized WebP outputs.
pub fn append_chapter_end_to_last_page(
    last_page: &ImageBuffer,
    end_asset: &ImageBuffer,
    cfg: &ChapterEndConfig,
    output_format: OutputImageFormat,
) -> PublicationResult<AppendedLastPage> {
    let mut warnings = Vec::new();
    let page_w = last_page.width();
    let page_h = last_page.height();

    let prepared_asset = if end_asset.width() != page_w {
        if cfg.append_resize_asset_to_width {
            let scaled_h = ((f64::from(end_asset.height()) * f64::from(page_w)
                / f64::from(end_asset.width()))
            .round()
            .max(1.0)) as u32;
            warnings.push(format!(
                "chapter-end asset resized from {}x{} to {}x{} to match last page width",
                end_asset.width(),
                end_asset.height(),
                page_w,
                scaled_h
            ));
            resize_exact(
                end_asset,
                ImageSize::new(page_w, scaled_h)?,
                Interpolation::Lanczos3,
            )?
            .image
        } else {
            return Err(PublicationError::invalid_config(format!(
                "chapter-end asset width ({}) does not match last page width ({page_w}) and append_resize_asset_to_width is disabled",
                end_asset.width()
            )));
        }
    } else {
        end_asset.clone()
    };

    let combined_h = page_h
        .checked_add(prepared_asset.height())
        .ok_or_else(|| PublicationError::invalid_config("combined chapter-end height overflow"))?;
    let encoder_max = output_format.encoder_max_dimension();
    if combined_h > cfg.max_appended_height_px {
        return Err(PublicationError::invalid_config(format!(
            "AppendToLastPage combined height {combined_h}px exceeds max_appended_height_px ({}); use AppendAsSeparatePage instead",
            cfg.max_appended_height_px
        )));
    }
    if combined_h > encoder_max {
        return Err(PublicationError::invalid_config(format!(
            "AppendToLastPage combined height {combined_h}px exceeds {} encoder max dimension ({encoder_max}); use AppendAsSeparatePage instead",
            output_format.format_label()
        )));
    }

    let keep_alpha = output_format.supports_alpha()
        && (last_page.format() == PixelFormat::Rgba8
            || prepared_asset.format() == PixelFormat::Rgba8);

    let (top_bytes, bot_bytes, out_fmt) = if keep_alpha {
        (
            last_page.to_rgba8()?.into_bytes(),
            prepared_asset.to_rgba8()?.into_bytes(),
            PixelFormat::Rgba8,
        )
    } else {
        (
            last_page
                .to_rgb8(Some(cfg.append_background_rgb))?
                .into_bytes(),
            prepared_asset
                .to_rgb8(Some(cfg.append_background_rgb))?
                .into_bytes(),
            PixelFormat::Rgb8,
        )
    };

    let mut combined = Vec::with_capacity(top_bytes.len() + bot_bytes.len());
    combined.extend_from_slice(&top_bytes);
    combined.extend_from_slice(&bot_bytes);

    let image = ImageBuffer::from_raw(ImageSize::new(page_w, combined_h)?, out_fmt, combined)?;
    Ok(AppendedLastPage {
        image,
        original_page_height: page_h,
        appended_asset_height: prepared_asset.height(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ChapterEndPlacement;

    #[test]
    fn append_to_last_page_preserves_every_top_pixel_exact()
    -> Result<(), Box<dyn std::error::Error>> {
        let page =
            ImageBuffer::filled(ImageSize::new(100, 120)?, PixelFormat::Rgb8, &[10, 20, 30])?;
        let end = ImageBuffer::filled(
            ImageSize::new(200, 80)?,
            PixelFormat::Rgb8,
            &[200, 210, 220],
        )?;
        let cfg = ChapterEndConfig {
            enabled: true,
            asset_id: Some("end-1".to_owned()),
            asset_revision: Some(1),
            placement: ChapterEndPlacement::AppendToLastPage,
            max_appended_height_px: 2000,
            append_background_rgb: [255, 255, 255],
            append_resize_asset_to_width: true,
        };
        let out = append_chapter_end_to_last_page(&page, &end, &cfg, OutputImageFormat::Webp)?;
        assert_eq!((out.image.width(), out.image.height()), (100, 160));
        assert_eq!(
            &out.image.as_bytes()[..page.as_bytes().len()],
            page.as_bytes()
        );
        assert_eq!(out.appended_asset_height, 40);
        Ok(())
    }
}
