//! Aspect-ratio-preserving resize planning and execution (Lanczos3 default).

use ruhmanga_image::{ImageBuffer, ImageSize, ResizeMode, resize_with_mode};

use crate::config::{ResizeConfig, ResizeModeConfig};
use crate::error::{PublicationError, PublicationResult};
use crate::types::{CoordinateTransform, ResizeDecision};

/// Computes the concrete resize decision for a page of `(width, height)`.
pub fn plan_resize(
    width: u32,
    height: u32,
    config: &ResizeConfig,
) -> PublicationResult<ResizeDecision> {
    config.validate()?;
    if width == 0 || height == 0 {
        return Err(PublicationError::invalid_input(
            "cannot resize a zero-dimension image",
        ));
    }
    let ow = f64::from(width);
    let oh = f64::from(height);
    let mut target: Option<(u32, u32)> = None;
    let mut upscale_requested = false;

    match &config.mode {
        ResizeModeConfig::PreserveOriginal => {}
        ResizeModeConfig::FitWidth { width: target_w } => {
            if *target_w >= width && !config.allow_upscale {
                // Never upscale low-resolution pages by default.
            } else {
                upscale_requested = *target_w > width;
                let scale = f64::from(*target_w) / ow;
                target = Some((*target_w, round_dim(oh * scale)));
            }
        }
        ResizeModeConfig::MaximumWidth { max_width } => {
            if width > *max_width {
                let scale = f64::from(*max_width) / ow;
                target = Some((*max_width, round_dim(oh * scale)));
            }
        }
        ResizeModeConfig::MaximumDimensions {
            max_width,
            max_height,
        } => {
            let scale = (f64::from(*max_width) / ow).min(f64::from(*max_height) / oh);
            if scale < 1.0 {
                target = Some((
                    round_dim(ow * scale).min(*max_width).max(1),
                    round_dim(oh * scale).min(*max_height).max(1),
                ));
            }
        }
        ResizeModeConfig::Custom {
            width: cw,
            height: ch,
        } => match (cw, ch) {
            (Some(w), Some(h)) => {
                let scale = (f64::from(*w) / ow).min(f64::from(*h) / oh);
                let would_upscale = scale > 1.0;
                if !would_upscale || config.allow_upscale {
                    upscale_requested = would_upscale;
                    target = Some((
                        round_dim(ow * scale).min(*w).max(1),
                        round_dim(oh * scale).min(*h).max(1),
                    ));
                }
            }
            (Some(w), None) => {
                if *w < width || config.allow_upscale {
                    upscale_requested = *w > width;
                    let scale = f64::from(*w) / ow;
                    target = Some((*w, round_dim(oh * scale)));
                }
            }
            (None, Some(h)) => {
                if *h < height || config.allow_upscale {
                    upscale_requested = *h > height;
                    let scale = f64::from(*h) / oh;
                    target = Some((round_dim(ow * scale), *h));
                }
            }
            (None, None) => {
                return Err(PublicationError::invalid_config(
                    "Custom resize requires width and/or height",
                ));
            }
        },
    }

    let (resized_w, resized_h, applied) = match target {
        Some((tw, th)) if tw != width || th != height => (tw, th, true),
        _ => (width, height, false),
    };
    if resized_w == 0 || resized_h == 0 {
        return Err(PublicationError::invalid_input(
            "resize produced a zero dimension",
        ));
    }
    let scale_x = f64::from(resized_w) / ow;
    let scale_y = f64::from(resized_h) / oh;
    let _ = upscale_requested;
    Ok(ResizeDecision {
        applied,
        mode_label: crate::types::resize_mode_label(&config.mode),
        original_width: width,
        original_height: height,
        resized_width: resized_w,
        resized_height: resized_h,
        scale_x,
        scale_y,
        interpolation: config.interpolation,
    })
}

fn round_dim(value: f64) -> u32 {
    if !value.is_finite() {
        return 1;
    }
    value.round().max(1.0).min(f64::from(u32::MAX)) as u32
}

/// Applies a planned resize to an image buffer using `ruhmanga-image`'s resize engine.
pub fn apply_resize(
    buffer: &ImageBuffer,
    decision: &ResizeDecision,
) -> PublicationResult<ImageBuffer> {
    if !decision.applied {
        return Ok(buffer.clone());
    }
    let target = ImageSize::new(decision.resized_width, decision.resized_height)?;
    let result = resize_with_mode(
        buffer,
        target,
        ResizeMode::Exact,
        decision.interpolation,
        [255, 255, 255, 255],
    )?;
    Ok(result.image)
}

/// Computes the forward transform from translated-master coordinates to processed coordinates.
#[must_use]
pub fn master_to_processed_transform(decision: &ResizeDecision) -> CoordinateTransform {
    decision.transform()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::Interpolation;

    #[test]
    fn fit_width_1440x2560_to_1080_gives_1080x1920() -> PublicationResult<()> {
        let cfg = ResizeConfig {
            mode: ResizeModeConfig::FitWidth { width: 1080 },
            allow_upscale: false,
            interpolation: Interpolation::Lanczos3,
        };
        let d = plan_resize(1440, 2560, &cfg)?;
        assert!(d.applied);
        assert_eq!((d.resized_width, d.resized_height), (1080, 1920));
        assert!((d.scale_x - 0.75).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn maximum_width_never_upscales_by_default() -> PublicationResult<()> {
        let cfg = ResizeConfig {
            mode: ResizeModeConfig::MaximumWidth { max_width: 1600 },
            allow_upscale: false,
            interpolation: Interpolation::Lanczos3,
        };
        let d = plan_resize(1080, 3000, &cfg)?;
        assert!(!d.applied);
        assert_eq!((d.resized_width, d.resized_height), (1080, 3000));
        Ok(())
    }

    #[test]
    fn maximum_dimensions_preserves_aspect() -> PublicationResult<()> {
        let cfg = ResizeConfig {
            mode: ResizeModeConfig::MaximumDimensions {
                max_width: 1000,
                max_height: 1000,
            },
            allow_upscale: false,
            interpolation: Interpolation::Lanczos3,
        };
        let d = plan_resize(2000, 1000, &cfg)?;
        assert_eq!((d.resized_width, d.resized_height), (1000, 500));
        Ok(())
    }

    #[test]
    fn preserve_original_and_upscale_policy() -> PublicationResult<()> {
        let preserve = ResizeConfig::default();
        let d = plan_resize(800, 1200, &preserve)?;
        assert!(!d.applied);
        let up = ResizeConfig {
            mode: ResizeModeConfig::FitWidth { width: 1600 },
            allow_upscale: true,
            interpolation: Interpolation::Lanczos3,
        };
        let d2 = plan_resize(800, 1200, &up)?;
        assert!(d2.applied);
        assert_eq!((d2.resized_width, d2.resized_height), (1600, 2400));
        Ok(())
    }
}
