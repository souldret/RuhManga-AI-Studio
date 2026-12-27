//! Lossless binary mask persistence (`0` / `255` grayscale PNG only) and memory-bounded
//! page-level Candidate, Approved Automatic-Cleaning, and Review mask composition.

use std::path::Path;

use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, MaskBuffer, MaskKind, OutputFormat, PixelFormat,
    PixelRect, PngCompression, SaveOptions, save_image_file,
};
use ruhmanga_models::bytes_to_lower_hex;
use sha2::{Digest, Sha256};

use crate::error::{SegmentationError, SegmentationResultError};
use crate::types::{MaskAssetRef, validate_relative_asset_path};

/// Mask pixel convention recorded in metadata.
pub const MASK_CONVENTION_LABEL: &str = "0=preserve_original,255=text_mask";

/// Verifies that every byte in `mask` is strictly `0` or `255` before saving.
pub fn validate_strict_binary_mask(mask: &MaskBuffer) -> SegmentationResultError<()> {
    if mask.kind() != MaskKind::Binary {
        return Err(SegmentationError::InvalidModelOutput {
            detail: "expected MaskKind::Binary for binary mask output".to_owned(),
        });
    }
    if let Some((idx, &val)) = mask
        .as_bytes()
        .iter()
        .enumerate()
        .find(|&(_, &b)| b != 0 && b != 255)
    {
        return Err(SegmentationError::InvalidModelOutput {
            detail: format!(
                "non-binary mask pixel value `{val}` at offset {idx} (expected 0 or 255)"
            ),
        });
    }
    Ok(())
}

/// Saves a validated binary `MaskBuffer` as a lossless grayscale PNG (never JPEG) and returns
/// its `MaskAssetRef` including SHA-256 checksum of the mask pixels.
#[allow(clippy::too_many_arguments)]
pub fn save_binary_mask_png(
    mask: &MaskBuffer,
    output_root: &Path,
    relative_path: &str,
    origin_x: u32,
    origin_y: u32,
    mask_type: &str,
    overwrite: bool,
    limits: &ImageLimits,
) -> SegmentationResultError<MaskAssetRef> {
    validate_strict_binary_mask(mask)?;
    validate_relative_asset_path(relative_path)?;

    let full_path = output_root.join(relative_path);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| SegmentationError::io(parent, err))?;
    }

    let img_buf = ImageBuffer::from_raw(
        mask.size(),
        PixelFormat::Grayscale8,
        mask.as_bytes().to_vec(),
    )?;
    let save_opts = SaveOptions {
        format: OutputFormat::Png {
            compression: PngCompression::Fast,
        },
        overwrite,
        jpeg_alpha_background: [255, 255, 255],
        verify_after_save: true,
    };
    save_image_file(&img_buf, &full_path, None, &save_opts, limits)?;

    let sha256 = bytes_to_lower_hex(&Sha256::digest(mask.as_bytes()));
    Ok(MaskAssetRef {
        origin_x,
        origin_y,
        width: mask.width(),
        height: mask.height(),
        mask_type: mask_type.to_owned(),
        convention: MASK_CONVENTION_LABEL.to_owned(),
        path: relative_path.to_owned(),
        sha256: Some(sha256),
    })
}

/// Page-level binary mask accumulator strictly separating Candidate, Automatic-Cleaning,
/// and Review masks without allocating full-page buffers per region.
#[derive(Debug)]
pub struct PageMaskComposer {
    size: ImageSize,
    candidate: Vec<u8>,
    automatic_cleaning: Vec<u8>,
    review: Vec<u8>,
    protected_overlay: Option<Vec<u8>>,
}

impl PageMaskComposer {
    /// Allocates page-level grayscale mask accumulators (`1` byte/pixel each).
    pub fn new(size: ImageSize, track_protected: bool) -> SegmentationResultError<Self> {
        let len =
            usize::try_from(size.pixel_count()?).map_err(|_| SegmentationError::InvalidConfig {
                detail: "page mask pixel count overflows usize".to_owned(),
            })?;
        Ok(Self {
            size,
            candidate: vec![0u8; len],
            automatic_cleaning: vec![0u8; len],
            review: vec![0u8; len],
            protected_overlay: if track_protected {
                Some(vec![0u8; len])
            } else {
                None
            },
        })
    }

    /// Unions a region-local binary mask into the appropriate page-level masks deterministically.
    ///
    /// Invariant: review-required regions are NEVER added to `automatic_cleaning`.
    pub fn compose_region(
        &mut self,
        region_rect: PixelRect,
        region_mask: &MaskBuffer,
        automatic_cleaning_eligible: bool,
        requires_review: bool,
        protected_area: Option<&MaskBuffer>,
    ) -> SegmentationResultError<()> {
        validate_strict_binary_mask(region_mask)?;
        if region_rect.width() != region_mask.width()
            || region_rect.height() != region_mask.height()
        {
            return Err(SegmentationError::InvalidModelOutput {
                detail: format!(
                    "region mask size {}x{} does not match rect {}x{}",
                    region_mask.width(),
                    region_mask.height(),
                    region_rect.width(),
                    region_rect.height()
                ),
            });
        }
        if region_rect.x1() > self.size.width() || region_rect.y1() > self.size.height() {
            return Err(SegmentationError::InvalidModelOutput {
                detail: "region rect exceeds page mask dimensions".to_owned(),
            });
        }

        let page_w = self.size.width() as usize;
        let reg_w = region_mask.width() as usize;
        let reg_h = region_mask.height() as usize;
        let src = region_mask.as_bytes();
        let x0 = region_rect.x0() as usize;
        let y0 = region_rect.y0() as usize;

        for ry in 0..reg_h {
            let dst_row = (y0 + ry) * page_w + x0;
            let src_row = ry * reg_w;
            for rx in 0..reg_w {
                if src[src_row + rx] != 0 {
                    let dst_idx = dst_row + rx;
                    self.candidate[dst_idx] = 255;
                    if automatic_cleaning_eligible && !requires_review {
                        self.automatic_cleaning[dst_idx] = 255;
                    }
                    if requires_review {
                        self.review[dst_idx] = 255;
                    }
                }
            }
        }

        if let (Some(prot_dst), Some(prot_src)) = (&mut self.protected_overlay, protected_area)
            && prot_src.size() == region_mask.size()
        {
            let psrc = prot_src.as_bytes();
            for ry in 0..reg_h {
                let dst_row = (y0 + ry) * page_w + x0;
                let src_row = ry * reg_w;
                for rx in 0..reg_w {
                    if psrc[src_row + rx] != 0 {
                        prot_dst[dst_row + rx] = 255;
                    }
                }
            }
        }

        Ok(())
    }

    /// Consumes the composer and yields validated binary `MaskBuffer` instances.
    pub fn finish(
        self,
    ) -> SegmentationResultError<(MaskBuffer, MaskBuffer, MaskBuffer, Option<MaskBuffer>)> {
        let candidate = MaskBuffer::from_raw(self.size, MaskKind::Binary, self.candidate)?;
        let auto_clean =
            MaskBuffer::from_raw(self.size, MaskKind::Binary, self.automatic_cleaning)?;
        let review = MaskBuffer::from_raw(self.size, MaskKind::Binary, self.review)?;
        let protected = match self.protected_overlay {
            Some(buf) => Some(MaskBuffer::from_raw(self.size, MaskKind::Binary, buf)?),
            None => None,
        };
        Ok((candidate, auto_clean, review, protected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_composer_strictly_separates_automatic_cleaning_from_review_masks()
    -> Result<(), Box<dyn std::error::Error>> {
        let page = ImageSize::new(40, 40)?;
        let mut comp = PageMaskComposer::new(page, false)?;

        let r1 = PixelRect::from_xywh(2, 2, 10, 10)?;
        let m1 = MaskBuffer::from_raw(ImageSize::new(10, 10)?, MaskKind::Binary, vec![255; 100])?;
        comp.compose_region(r1, &m1, true, false, None)?;

        let r2 = PixelRect::from_xywh(20, 20, 10, 10)?;
        let m2 = MaskBuffer::from_raw(ImageSize::new(10, 10)?, MaskKind::Binary, vec![255; 100])?;
        // Review-required region must NEVER appear in automatic_cleaning!
        comp.compose_region(r2, &m2, false, true, None)?;

        let (cand, auto, rev, _) = comp.finish()?;
        assert_eq!(cand.as_bytes().iter().filter(|&&b| b == 255).count(), 200);
        assert_eq!(auto.as_bytes().iter().filter(|&&b| b == 255).count(), 100);
        assert_eq!(rev.as_bytes().iter().filter(|&&b| b == 255).count(), 100);
        // Verify r2 pixel (25, 25) is in cand and rev, NOT in auto
        let idx_r2 = 25 * 40 + 25;
        assert_eq!(cand.as_bytes()[idx_r2], 255);
        assert_eq!(rev.as_bytes()[idx_r2], 255);
        assert_eq!(auto.as_bytes()[idx_r2], 0);
        Ok(())
    }
}
