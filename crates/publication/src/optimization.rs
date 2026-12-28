//! Real image encoding and adaptive compression: libwebp lossless/lossy WebP, optimized PNG,
//! configurable JPEG, decoded-output verification, and bounded quality/size search.

use std::io::Cursor;
use std::time::Instant;

use image::ExtendedColorType;
use image::ImageEncoder as _;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{FilterType, PngEncoder};
use ruhmanga_image::{
    ImageBuffer, ImageFormat, ImageLimits, PixelFormat, PixelRect, decode_image_bytes,
};

use crate::config::{
    CompressionMode, CompressionPolicy, ImageOptimizationConfig, OutputImageFormat,
};
use crate::error::{PublicationError, PublicationResult};
use crate::quality::{QualityThresholds, evaluate_quality};
use crate::types::{EncoderIdentity, EncodingAttempt, EncodingReport, ImageQualityReport};

pub const ENCODER_WEBP_NAME: &str = "libwebp";
pub const ENCODER_WEBP_VERSION: &str = "libwebp-sys 0.9.6 (webp 0.3.1)";
pub const ENCODER_PNG_VERSION: &str = "image 0.25.10 / png 0.18.1";
pub const ENCODER_JPEG_VERSION: &str = "image 0.25.10 / zune-jpeg 0.5.19";

/// Honest encoder capability identity recorded in manifests.
#[must_use]
pub fn encoder_identity() -> EncoderIdentity {
    EncoderIdentity {
        name: "libwebp + image (PNG/JPEG)".to_owned(),
        version: format!("{ENCODER_WEBP_VERSION}; {ENCODER_PNG_VERSION}; {ENCODER_JPEG_VERSION}"),
        webp_lossless_supported: true,
        webp_lossy_supported: true,
        jpeg_supported: true,
        png_lossless_supported: true,
        jpeg_chroma_subsampling_configurable: false,
        dominant_chroma_subsampling:
            "encoder_default (not configurable via image 0.25 JpegEncoder)".to_owned(),
    }
}

/// Decoded + verified output of one encoding attempt.
#[derive(Debug)]
pub struct OptimizedImage {
    pub bytes: Vec<u8>,
    pub encoding: EncodingReport,
    pub quality: ImageQualityReport,
    pub decoded_buffer: ImageBuffer,
    pub verified_format: ImageFormat,
}

struct Candidate {
    quality_opt: Option<u8>,
    bytes: Vec<u8>,
    encode_ms: f64,
    decode_ms: f64,
    decoded: ImageBuffer,
    verified_format: ImageFormat,
    quality: ImageQualityReport,
}

fn is_lossless_mode(format: OutputImageFormat, mode: CompressionMode) -> bool {
    matches!(
        (format, mode),
        (OutputImageFormat::Png, CompressionMode::Lossless)
            | (OutputImageFormat::Webp, CompressionMode::Lossless)
    )
}

fn encode_raw(
    image: &ImageBuffer,
    config: &ImageOptimizationConfig,
    quality_opt: Option<u8>,
    force_lossless: bool,
) -> PublicationResult<Vec<u8>> {
    match config.format {
        OutputImageFormat::Png => encode_png(image, config.png_effort),
        OutputImageFormat::Webp => {
            if force_lossless || config.mode == CompressionMode::Lossless {
                encode_webp_lossless(image)
            } else {
                let q = quality_opt.unwrap_or(config.quality);
                encode_webp_lossy(image, q)
            }
        }
        OutputImageFormat::Jpeg => {
            let q = quality_opt.unwrap_or(config.quality);
            encode_jpeg(image, q, config.jpeg_background_rgb)
        }
    }
}

fn encode_png(image: &ImageBuffer, effort: crate::config::PngEffort) -> PublicationResult<Vec<u8>> {
    let mut out = Vec::new();
    let color = match image.format() {
        PixelFormat::Grayscale8 => ExtendedColorType::L8,
        PixelFormat::Rgb8 => ExtendedColorType::Rgb8,
        PixelFormat::Rgba8 => ExtendedColorType::Rgba8,
    };
    let encoder = PngEncoder::new_with_quality(
        Cursor::new(&mut out),
        effort.to_encoder(),
        FilterType::Adaptive,
    );
    encoder
        .write_image(image.as_bytes(), image.width(), image.height(), color)
        .map_err(|e| PublicationError::EncodingFailed {
            detail: format!("PNG encode failed: {e}"),
        })?;
    Ok(out)
}

fn webp_rgb_or_rgba(image: &ImageBuffer) -> PublicationResult<(Vec<u8>, bool)> {
    match image.format() {
        PixelFormat::Rgb8 => Ok((image.as_bytes().to_vec(), false)),
        PixelFormat::Rgba8 => Ok((image.as_bytes().to_vec(), true)),
        PixelFormat::Grayscale8 => {
            let rgb = image.to_rgb8(None)?;
            Ok((rgb.into_bytes(), false))
        }
    }
}

fn encode_webp_lossless(image: &ImageBuffer) -> PublicationResult<Vec<u8>> {
    let (bytes, is_rgba) = webp_rgb_or_rgba(image)?;
    let encoder = if is_rgba {
        webp::Encoder::from_rgba(&bytes, image.width(), image.height())
    } else {
        webp::Encoder::from_rgb(&bytes, image.width(), image.height())
    };
    let memory = encoder.encode_lossless();
    Ok(memory.to_vec())
}

fn encode_webp_lossy(image: &ImageBuffer, quality: u8) -> PublicationResult<Vec<u8>> {
    if quality == 0 || quality > 100 {
        return Err(PublicationError::invalid_config(format!(
            "WebP lossy quality must be in 1..=100, got {quality}"
        )));
    }
    let (bytes, is_rgba) = webp_rgb_or_rgba(image)?;
    let encoder = if is_rgba {
        webp::Encoder::from_rgba(&bytes, image.width(), image.height())
    } else {
        webp::Encoder::from_rgb(&bytes, image.width(), image.height())
    };
    let memory = encoder.encode(f32::from(quality));
    Ok(memory.to_vec())
}

fn encode_jpeg(
    image: &ImageBuffer,
    quality: u8,
    background: [u8; 3],
) -> PublicationResult<Vec<u8>> {
    if quality == 0 || quality > 100 {
        return Err(PublicationError::invalid_config(format!(
            "JPEG quality must be in 1..=100, got {quality}"
        )));
    }
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, quality);
    match image.format() {
        PixelFormat::Rgb8 => encoder
            .write_image(
                image.as_bytes(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgb8,
            )
            .map_err(|e| PublicationError::EncodingFailed {
                detail: format!("JPEG encode failed: {e}"),
            })?,
        PixelFormat::Grayscale8 => encoder
            .write_image(
                image.as_bytes(),
                image.width(),
                image.height(),
                ExtendedColorType::L8,
            )
            .map_err(|e| PublicationError::EncodingFailed {
                detail: format!("JPEG encode failed: {e}"),
            })?,
        PixelFormat::Rgba8 => {
            let flattened = image.to_rgb8(Some(background))?;
            encoder
                .write_image(
                    flattened.as_bytes(),
                    flattened.width(),
                    flattened.height(),
                    ExtendedColorType::Rgb8,
                )
                .map_err(|e| PublicationError::EncodingFailed {
                    detail: format!("JPEG encode failed: {e}"),
                })?
        }
    }
    Ok(out)
}

fn run_candidate(
    image: &ImageBuffer,
    config: &ImageOptimizationConfig,
    quality_opt: Option<u8>,
    lossless: bool,
    text_regions: &[PixelRect],
    limits: &ImageLimits,
    thresholds: &QualityThresholds,
) -> PublicationResult<Candidate> {
    let t0 = Instant::now();
    let bytes = encode_raw(image, config, quality_opt, lossless)?;
    let encode_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let decoded = decode_image_bytes(&bytes, Some(bytes.len() as u64), limits).map_err(|e| {
        PublicationError::EncodingFailed {
            detail: format!("encoded output failed decode verification: {e}"),
        }
    })?;
    let decode_ms = t1.elapsed().as_secs_f64() * 1000.0;

    if decoded.buffer.width() != image.width() || decoded.buffer.height() != image.height() {
        return Err(PublicationError::EncodingFailed {
            detail: format!(
                "decoded output {}x{} != source {}x{}",
                decoded.buffer.width(),
                decoded.buffer.height(),
                image.width(),
                image.height()
            ),
        });
    }
    let verified_format = decoded.metadata.format;
    let quality = evaluate_quality(
        image,
        &decoded.buffer,
        config.format,
        verified_format,
        lossless,
        text_regions,
        thresholds,
    );
    if !quality.format_matches {
        return Err(PublicationError::EncodingFailed {
            detail: format!(
                "encoded container `{}` does not match requested `{}`",
                quality.verified_format, quality.expected_format
            ),
        });
    }
    if lossless && quality.lossless_exact != Some(true) {
        return Err(PublicationError::EncodingFailed {
            detail: "lossless encoder changed pixel values".to_owned(),
        });
    }
    Ok(Candidate {
        quality_opt,
        bytes,
        encode_ms,
        decode_ms,
        decoded: decoded.buffer,
        verified_format,
        quality,
    })
}

/// Encodes and verifies one image through the configured optimization policy.
pub fn optimize_image(
    image: &ImageBuffer,
    config: &ImageOptimizationConfig,
    text_regions: &[PixelRect],
    limits: &ImageLimits,
) -> PublicationResult<OptimizedImage> {
    config.validate()?;
    let thresholds = QualityThresholds::default();
    let lossless = is_lossless_mode(config.format, config.mode);
    limits.validate_dimensions(image.size(), image.format().bytes_per_pixel())?;

    let mut attempts: Vec<EncodingAttempt> = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    let max_attempts = usize::from(config.max_encode_attempts).max(1);
    let size_limit: Option<u64> = match (config.policy, config.mode) {
        (_, CompressionMode::Lossless) => None,
        (CompressionPolicy::TargetFileSize, _) => config.target_file_size_bytes,
        (CompressionPolicy::MaximumFileSize, _) => config.max_file_size_bytes,
        (CompressionPolicy::QualityFirst, _) => config.max_file_size_bytes,
        (CompressionPolicy::AdaptiveByContent, _) => {
            config.max_file_size_bytes.or(config.target_file_size_bytes)
        }
        (CompressionPolicy::FixedQuality, _) => None,
    };
    let strict_limit_active = config.policy == CompressionPolicy::MaximumFileSize
        && config.strict_max_file_size
        && config.max_file_size_bytes.is_some();

    let need_search = !lossless
        && !matches!(config.policy, CompressionPolicy::FixedQuality)
        && size_limit.is_some()
        && config.mode != CompressionMode::Lossless;

    if !need_search {
        let q = if lossless { None } else { Some(config.quality) };
        let t_all = Instant::now();
        let cand = run_candidate(
            image,
            config,
            q,
            lossless,
            text_regions,
            limits,
            &thresholds,
        )?;
        let encode_ms = cand.encode_ms;
        let _decode_ms = cand.decode_ms;
        let size = cand.bytes.len() as u64;
        attempts.push(EncodingAttempt {
            quality: q,
            size_bytes: size,
            encode_ms,
            accepted: true,
            reason: if lossless {
                "lossless".to_owned()
            } else {
                "single_verified_encode".to_owned()
            },
        });
        candidates.push(cand);
        let _ = t_all;
    } else {
        // Step 1: encode at desired quality.
        let desired = config.quality;
        let min_q = config.min_quality;
        let limit = size_limit.unwrap_or(u64::MAX);
        let first = run_candidate(
            image,
            config,
            Some(desired),
            false,
            text_regions,
            limits,
            &thresholds,
        )?;
        let first_fits = (first.bytes.len() as u64) <= limit;
        attempts.push(EncodingAttempt {
            quality: Some(desired),
            size_bytes: first.bytes.len() as u64,
            encode_ms: first.encode_ms,
            accepted: first_fits,
            reason: if first_fits {
                "desired_quality_fits".to_owned()
            } else {
                "exceeds_size_limit".to_owned()
            },
        });
        candidates.push(first);

        if !candidates
            .first()
            .map(|c| (c.bytes.len() as u64) <= limit)
            .unwrap_or(false)
        {
            // Step 2: bounded binary search for the highest quality that fits the size limit.
            let mut lo = i32::from(min_q);
            let mut hi = i32::from(desired) - 1;
            while lo <= hi && attempts.len() < max_attempts {
                let mid = lo + (hi - lo) / 2;
                let q = mid.clamp(1, 100) as u8;
                let cand = run_candidate(
                    image,
                    config,
                    Some(q),
                    false,
                    text_regions,
                    limits,
                    &thresholds,
                )?;
                let fits = (cand.bytes.len() as u64) <= limit;
                attempts.push(EncodingAttempt {
                    quality: Some(q),
                    size_bytes: cand.bytes.len() as u64,
                    encode_ms: cand.encode_ms,
                    accepted: fits,
                    reason: if fits {
                        "search_candidate_fits".to_owned()
                    } else {
                        "search_candidate_exceeds".to_owned()
                    },
                });
                candidates.push(cand);
                if fits {
                    lo = mid + 1;
                } else {
                    hi = mid - 1;
                }
            }
            // Ensure the quality floor was attempted if attempts remain and nothing fit.
            let any_fit = candidates.iter().any(|c| (c.bytes.len() as u64) <= limit);
            if !any_fit && attempts.len() < max_attempts && min_q != desired {
                let already_min = candidates.iter().any(|c| c.quality_opt == Some(min_q));
                if !already_min {
                    let cand = run_candidate(
                        image,
                        config,
                        Some(min_q),
                        false,
                        text_regions,
                        limits,
                        &thresholds,
                    )?;
                    let fits = (cand.bytes.len() as u64) <= limit;
                    attempts.push(EncodingAttempt {
                        quality: Some(min_q),
                        size_bytes: cand.bytes.len() as u64,
                        encode_ms: cand.encode_ms,
                        accepted: fits,
                        reason: if fits {
                            "min_quality_fits".to_owned()
                        } else {
                            "min_quality_exceeds".to_owned()
                        },
                    });
                    candidates.push(cand);
                }
            }
        }
    }

    // Choose verified candidate: highest quality that fits the limit; otherwise smallest candidate.
    let limit_opt = size_limit;
    let mut chosen_idx = if candidates.len() == 1 {
        0usize
    } else {
        let fitting: Vec<(usize, u8)> = candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| limit_opt.is_none_or(|lim| (c.bytes.len() as u64) <= lim))
            .map(|(i, c)| (i, c.quality_opt.unwrap_or(0)))
            .collect();
        if let Some((best_i, _)) = fitting.iter().max_by_key(|(_, q)| *q) {
            *best_i
        } else {
            candidates
                .iter()
                .enumerate()
                .min_by_key(|(_, c)| c.bytes.len())
                .map(|(i, _)| i)
                .unwrap_or(0)
        }
    };

    // Quality-risk policy: for Adaptive WebP lossy, attempt a lossless fallback when the
    // selected candidate triggers review warnings.
    if !lossless
        && config.mode == CompressionMode::Adaptive
        && config.format == OutputImageFormat::Webp
        && candidates
            .get(chosen_idx)
            .map(|c| c.quality.requires_review)
            .unwrap_or(false)
    {
        let fallback_q = None;
        let cand = run_candidate(
            image,
            config,
            fallback_q,
            true,
            text_regions,
            limits,
            &thresholds,
        )
        .ok();
        if let Some(cand) = cand {
            let fallback_fits = limit_opt.is_none_or(|lim| (cand.bytes.len() as u64) <= lim);
            if fallback_fits {
                attempts.push(EncodingAttempt {
                    quality: None,
                    size_bytes: cand.bytes.len() as u64,
                    encode_ms: cand.encode_ms,
                    accepted: true,
                    reason: "lossless_webp_quality_fallback".to_owned(),
                });
                candidates.push(cand);
                chosen_idx = candidates.len() - 1;
                warnings.push(
                    "adaptive quality-risk fallback: lossless WebP output produced".to_owned(),
                );
            }
        }
    }

    let chosen = candidates.remove(chosen_idx);
    let chosen_size = chosen.bytes.len() as u64;
    if let Some(lim) = limit_opt
        && chosen_size > lim
    {
        if strict_limit_active {
            return Err(PublicationError::SizeLimitUnsatisfied {
                filename: String::new(),
                target_bytes: lim,
                achieved_bytes: chosen_size,
            });
        }
        warnings.push(format!(
            "file size target/limit not satisfied (limit {} bytes, achieved {} bytes at quality floor {})",
            lim,
            chosen_size,
            config.min_quality
        ));
    }
    if chosen.quality.requires_review {
        for w in &chosen.quality.warnings {
            if !warnings.contains(w) {
                warnings.push(w.clone());
            }
        }
    }
    let chosen_attempt_index = attempts
        .iter()
        .rposition(|a| a.size_bytes == chosen_size && a.quality == chosen.quality_opt)
        .unwrap_or(attempts.len().saturating_sub(1));
    for (idx, attempt) in attempts.iter_mut().enumerate() {
        attempt.accepted = idx == chosen_attempt_index;
    }
    let total_encode_ms = attempts.iter().map(|a| a.encode_ms).sum();
    let total_decode_ms = candidates.iter().map(|c| c.decode_ms).sum::<f64>() + chosen.decode_ms;

    let size_target_met = limit_opt.map(|lim| chosen_size <= lim);
    let encoding = EncodingReport {
        format: config.format,
        mode: config.mode,
        policy: config.policy,
        quality: chosen.quality_opt,
        lossless,
        attempts,
        chosen_attempt_index,
        encode_ms: total_encode_ms,
        decode_verify_ms: total_decode_ms,
        encoder_name: match config.format {
            OutputImageFormat::Webp => ENCODER_WEBP_NAME.to_owned(),
            OutputImageFormat::Png => "image-png".to_owned(),
            OutputImageFormat::Jpeg => "image-jpeg".to_owned(),
        },
        encoder_version: match config.format {
            OutputImageFormat::Webp => ENCODER_WEBP_VERSION.to_owned(),
            OutputImageFormat::Png => ENCODER_PNG_VERSION.to_owned(),
            OutputImageFormat::Jpeg => ENCODER_JPEG_VERSION.to_owned(),
        },
        target_file_size_bytes: config.target_file_size_bytes,
        max_file_size_bytes: config.max_file_size_bytes,
        size_target_met,
        warnings,
    };

    Ok(OptimizedImage {
        bytes: chosen.bytes,
        encoding,
        quality: chosen.quality,
        decoded_buffer: chosen.decoded,
        verified_format: chosen.verified_format,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruhmanga_image::{
        ImageLimits, ImageSize, Interpolation, OutputFormat, PixelFormat, encode_image_to_bytes,
        generate_deterministic_pattern, resize_exact,
    };

    fn sample_image(width: u32, height: u32) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
        generate_deterministic_pattern(ImageSize::new(width, height)?, PixelFormat::Rgb8)
            .map_err(Into::into)
    }

    #[test]
    fn png_lossless_roundtrip_is_pixel_exact() -> Result<(), Box<dyn std::error::Error>> {
        let img = sample_image(96, 64)?;
        let cfg = ImageOptimizationConfig {
            format: OutputImageFormat::Png,
            mode: CompressionMode::Lossless,
            policy: CompressionPolicy::FixedQuality,
            ..ImageOptimizationConfig::default()
        };
        let out = optimize_image(&img, &cfg, &[], &ImageLimits::default())?;
        assert_eq!(out.verified_format, ImageFormat::Png);
        assert_eq!(out.quality.lossless_exact, Some(true));
        assert!(out.encoding.lossless);
        Ok(())
    }

    fn photographic_texture(
        width: u32,
        height: u32,
    ) -> Result<ImageBuffer, Box<dyn std::error::Error>> {
        let mut data = Vec::with_capacity((width * height * 3) as usize);
        let mut state: u64 = 0x517C_C1B7_2722_0A95;
        for y in 0..height {
            for x in 0..width {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                let jitter = ((state >> 56) as i16) % 19 - 9;
                let r = (((x * 255) / width.max(1)) as i16 + jitter).clamp(0, 255) as u8;
                let g = (((y * 255) / height.max(1)) as i16 - jitter).clamp(0, 255) as u8;
                let b = ((((x + y) * 127) / (width + height).max(1)) as i16 + jitter / 2)
                    .clamp(0, 255) as u8;
                data.extend_from_slice(&[r, g, b]);
            }
        }
        Ok(ImageBuffer::from_raw(
            ImageSize::new(width, height)?,
            PixelFormat::Rgb8,
            data,
        )?)
    }

    #[test]
    fn webp_lossless_and_lossy_variants_verify() -> Result<(), Box<dyn std::error::Error>> {
        let img = photographic_texture(192, 192)?;
        let lossless = ImageOptimizationConfig {
            format: OutputImageFormat::Webp,
            mode: CompressionMode::Lossless,
            policy: CompressionPolicy::FixedQuality,
            ..ImageOptimizationConfig::default()
        };
        let out = optimize_image(&img, &lossless, &[], &ImageLimits::default())?;
        assert_eq!(out.verified_format, ImageFormat::Webp);
        assert_eq!(out.quality.lossless_exact, Some(true));

        let lossy = ImageOptimizationConfig {
            format: OutputImageFormat::Webp,
            mode: CompressionMode::Lossy,
            policy: CompressionPolicy::FixedQuality,
            quality: 80,
            min_quality: 70,
            ..ImageOptimizationConfig::default()
        };
        let out2 = optimize_image(&img, &lossy, &[], &ImageLimits::default())?;
        assert_eq!(out2.verified_format, ImageFormat::Webp);
        assert!(!out2.encoding.lossless);
        assert_eq!(out2.encoding.quality, Some(80));
        assert!(
            out2.bytes.len() < out.bytes.len(),
            "expected lossy WebP ({}) < lossless WebP ({})",
            out2.bytes.len(),
            out.bytes.len()
        );
        Ok(())
    }

    #[test]
    fn jpeg_is_never_lossless_and_flattens_alpha() -> Result<(), Box<dyn std::error::Error>> {
        let img = generate_deterministic_pattern(ImageSize::new(48, 48)?, PixelFormat::Rgba8)?;
        let cfg = ImageOptimizationConfig {
            format: OutputImageFormat::Jpeg,
            mode: CompressionMode::Lossy,
            policy: CompressionPolicy::FixedQuality,
            quality: 85,
            min_quality: 70,
            ..ImageOptimizationConfig::default()
        };
        let out = optimize_image(&img, &cfg, &[], &ImageLimits::default())?;
        assert_eq!(out.verified_format, ImageFormat::Jpeg);
        assert!(!out.encoding.lossless);

        let bad = ImageOptimizationConfig {
            format: OutputImageFormat::Jpeg,
            mode: CompressionMode::Lossless,
            ..cfg
        };
        assert!(optimize_image(&img, &bad, &[], &ImageLimits::default()).is_err());
        Ok(())
    }

    #[test]
    fn adaptive_search_respects_max_attempts_and_strict_size_limit()
    -> Result<(), Box<dyn std::error::Error>> {
        let img = photographic_texture(256, 256)?;
        let cfg = ImageOptimizationConfig {
            format: OutputImageFormat::Webp,
            mode: CompressionMode::Adaptive,
            policy: CompressionPolicy::MaximumFileSize,
            quality: 95,
            min_quality: 60,
            max_file_size_bytes: Some(12_000),
            strict_max_file_size: true,
            max_encode_attempts: 4,
            ..ImageOptimizationConfig::default()
        };
        let out = optimize_image(&img, &cfg, &[], &ImageLimits::default())?;
        assert!(out.bytes.len() <= 12_000);
        assert!(out.encoding.attempts.len() <= 4);
        assert_eq!(out.encoding.size_target_met, Some(true));

        let impossible = ImageOptimizationConfig {
            max_file_size_bytes: Some(10),
            ..cfg
        };
        let err = optimize_image(&img, &impossible, &[], &ImageLimits::default());
        assert!(matches!(
            err,
            Err(PublicationError::SizeLimitUnsatisfied { .. })
        ));
        Ok(())
    }

    #[test]
    fn png_rejects_lossy_configuration() {
        let cfg = ImageOptimizationConfig {
            format: OutputImageFormat::Png,
            mode: CompressionMode::Lossy,
            ..ImageOptimizationConfig::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn resize_and_encode_preserve_requested_dimensions() -> Result<(), Box<dyn std::error::Error>> {
        let img = sample_image(1440, 144)?;
        let resized =
            resize_exact(&img, ImageSize::new(1080, 108)?, Interpolation::Lanczos3)?.image;
        let cfg = ImageOptimizationConfig {
            format: OutputImageFormat::Webp,
            mode: CompressionMode::Lossy,
            policy: CompressionPolicy::FixedQuality,
            quality: 85,
            min_quality: 75,
            ..ImageOptimizationConfig::default()
        };
        let out = optimize_image(&resized, &cfg, &[], &ImageLimits::default())?;
        assert_eq!(
            (out.decoded_buffer.width(), out.decoded_buffer.height()),
            (1080, 108)
        );
        // Existing ruhmanga-image encoding remains available for other engines.
        let _ = encode_image_to_bytes(
            &img,
            OutputFormat::Png {
                compression: ruhmanga_image::PngCompression::Fast,
            },
            [255, 255, 255],
        )?;
        Ok(())
    }
}
