//! Built-in publication profiles, built-in seasonal branding templates,
//! and hierarchical profile resolution (`base profile -> template -> series -> request`).

use ruhmanga_image::Interpolation;

use crate::config::{
    CompressionMode, CompressionPolicy, FilenamePolicy, ImageOptimizationConfig, OutputImageFormat,
    PageMergeConfig, PngEffort, PublicationArchiveCompression, PublicationProfileConfig,
    PublicationProfilePatch, PublicationTemplate, ResizeConfig, ResizeModeConfig,
    SeasonalTemplateCategory, SeasonalTemplateConfig, SliceConfig, SliceMode, TextWatermarkConfig,
    WatermarkConfig, WatermarkDistribution, WatermarkPlacementConfig, WatermarkPosition,
    WatermarkSource,
};
use crate::error::PublicationResult;
use crate::types::{PublicationProfile, ResolvedProfile};

pub const PROFILE_BALANCED: &str = "ruhmanga-balanced";
pub const PROFILE_HIGH_QUALITY: &str = "ruhmanga-high-quality";
pub const PROFILE_COMPACT: &str = "ruhmanga-compact";
pub const PROFILE_ARCHIVE: &str = "ruhmanga-archive";
pub const PROFILE_CUSTOM: &str = "ruhmanga-custom";

pub const TEMPLATE_NORMAL: &str = "template-normal";
pub const TEMPLATE_WINTER: &str = "template-winter-season";
pub const TEMPLATE_NEW_YEAR: &str = "template-new-year";
pub const TEMPLATE_SUMMER: &str = "template-summer-season";
pub const TEMPLATE_SPECIAL_EVENT: &str = "template-special-event";
pub const TEMPLATE_CUSTOM: &str = "template-custom";

/// Returns the 5 built-in publication profiles required by RuhManga AI Studio.
#[must_use]
pub fn builtin_profiles(now_ms: u64) -> Vec<PublicationProfile> {
    vec![
        // 1. RuhManga — Dengeli (Default web profile)
        PublicationProfile {
            profile_id: PROFILE_BALANCED.to_owned(),
            name: "RuhManga — Dengeli".to_owned(),
            description: "RuhManga.net web yayını için dengeli WebP kalite ve dosya boyutu profili (akıllı watermark, encoder-aware bölme)."
                .to_owned(),
            is_builtin: true,
            revision: 1,
            config: PublicationProfileConfig {
                watermark: WatermarkConfig {
                    enabled: true,
                    source: WatermarkSource::Text(TextWatermarkConfig::default()),
                    placement: WatermarkPlacementConfig {
                        position: WatermarkPosition::Automatic,
                        opacity: 0.80,
                        ..WatermarkPlacementConfig::default()
                    },
                    distribution: WatermarkDistribution::EveryPage,
                },
                optimization: ImageOptimizationConfig {
                    format: OutputImageFormat::Webp,
                    mode: CompressionMode::Adaptive,
                    policy: CompressionPolicy::AdaptiveByContent,
                    quality: 85,
                    min_quality: 78,
                    target_file_size_bytes: None,
                    max_file_size_bytes: None,
                    strict_max_file_size: false,
                    max_encode_attempts: 6,
                    png_effort: PngEffort::Best,
                    jpeg_background_rgb: [255, 255, 255],
                },
                resize: ResizeConfig {
                    mode: ResizeModeConfig::MaximumWidth { max_width: 1600 },
                    allow_upscale: false,
                    interpolation: Interpolation::Lanczos3,
                },
                slicing: SliceConfig {
                    enabled: true,
                    mode: SliceMode::EncoderAware,
                    max_height_px: 12_000,
                    min_slice_height_px: 128,
                    boundary_search_radius_px: 180,
                },
                ..PublicationProfileConfig::default()
            },
            created_unix_ms: now_ms,
            updated_unix_ms: now_ms,
        },
        // 2. RuhManga — Yüksek Kalite
        PublicationProfile {
            profile_id: PROFILE_HIGH_QUALITY.to_owned(),
            name: "RuhManga — Yüksek Kalite".to_owned(),
            description: "Orijinal çözünürlüğü koruyan yüksek kaliteli WebP (q92) profili; ince çizgiler ve küçük Türkçe yazılar için."
                .to_owned(),
            is_builtin: true,
            revision: 1,
            config: PublicationProfileConfig {
                watermark: WatermarkConfig {
                    enabled: true,
                    source: WatermarkSource::Text(TextWatermarkConfig::default()),
                    placement: WatermarkPlacementConfig {
                        position: WatermarkPosition::Automatic,
                        opacity: 0.78,
                        ..WatermarkPlacementConfig::default()
                    },
                    distribution: WatermarkDistribution::EveryPage,
                },
                optimization: ImageOptimizationConfig {
                    format: OutputImageFormat::Webp,
                    mode: CompressionMode::Lossy,
                    policy: CompressionPolicy::QualityFirst,
                    quality: 92,
                    min_quality: 86,
                    target_file_size_bytes: None,
                    max_file_size_bytes: None,
                    strict_max_file_size: false,
                    max_encode_attempts: 5,
                    png_effort: PngEffort::Best,
                    jpeg_background_rgb: [255, 255, 255],
                },
                resize: ResizeConfig::default(),
                slicing: SliceConfig {
                    enabled: true,
                    mode: SliceMode::EncoderAware,
                    max_height_px: 16_000,
                    min_slice_height_px: 128,
                    boundary_search_radius_px: 200,
                },
                ..PublicationProfileConfig::default()
            },
            created_unix_ms: now_ms,
            updated_unix_ms: now_ms,
        },
        // 3. RuhManga — Düşük Dosya Boyutu
        PublicationProfile {
            profile_id: PROFILE_COMPACT.to_owned(),
            name: "RuhManga — Düşük Dosya Boyutu".to_owned(),
            description: "Hızlı yüklenen mobil/web okuma için kontrollü hedef boyutlu kompakt WebP profili (q80, taban q72, max 1280px)."
                .to_owned(),
            is_builtin: true,
            revision: 1,
            config: PublicationProfileConfig {
                watermark: WatermarkConfig {
                    enabled: true,
                    source: WatermarkSource::Text(TextWatermarkConfig::default()),
                    placement: WatermarkPlacementConfig {
                        position: WatermarkPosition::Automatic,
                        opacity: 0.75,
                        ..WatermarkPlacementConfig::default()
                    },
                    distribution: WatermarkDistribution::EveryPage,
                },
                optimization: ImageOptimizationConfig {
                    format: OutputImageFormat::Webp,
                    mode: CompressionMode::Adaptive,
                    policy: CompressionPolicy::TargetFileSize,
                    quality: 80,
                    min_quality: 72,
                    target_file_size_bytes: Some(380_000),
                    max_file_size_bytes: Some(600_000),
                    strict_max_file_size: false,
                    max_encode_attempts: 6,
                    png_effort: PngEffort::Best,
                    jpeg_background_rgb: [255, 255, 255],
                },
                resize: ResizeConfig {
                    mode: ResizeModeConfig::MaximumWidth { max_width: 1280 },
                    allow_upscale: false,
                    interpolation: Interpolation::Lanczos3,
                },
                slicing: SliceConfig {
                    enabled: true,
                    mode: SliceMode::SmartBoundary,
                    max_height_px: 8_000,
                    min_slice_height_px: 128,
                    boundary_search_radius_px: 180,
                },
                ..PublicationProfileConfig::default()
            },
            created_unix_ms: now_ms,
            updated_unix_ms: now_ms,
        },
        // 4. Arşiv (Lossless PNG, original resolution, no watermark by default)
        PublicationProfile {
            profile_id: PROFILE_ARCHIVE.to_owned(),
            name: "Arşiv".to_owned(),
            description: "Kayıpsız optimize PNG arşiv profili; orijinal çözünürlük korunur, piksel-birebir doğrulama uygulanır."
                .to_owned(),
            is_builtin: true,
            revision: 1,
            config: PublicationProfileConfig {
                watermark: WatermarkConfig {
                    enabled: false,
                    source: WatermarkSource::Text(TextWatermarkConfig::default()),
                    placement: WatermarkPlacementConfig::default(),
                    distribution: WatermarkDistribution::Disabled,
                },
                optimization: ImageOptimizationConfig {
                    format: OutputImageFormat::Png,
                    mode: CompressionMode::Lossless,
                    policy: CompressionPolicy::FixedQuality,
                    quality: 100,
                    min_quality: 100,
                    target_file_size_bytes: None,
                    max_file_size_bytes: None,
                    strict_max_file_size: false,
                    max_encode_attempts: 1,
                    png_effort: PngEffort::Best,
                    jpeg_background_rgb: [255, 255, 255],
                },
                resize: ResizeConfig::default(),
                slicing: SliceConfig {
                    enabled: false,
                    mode: SliceMode::EncoderAware,
                    max_height_px: 16_000,
                    min_slice_height_px: 128,
                    boundary_search_radius_px: 160,
                },
                merge: PageMergeConfig::default(),
                filename_policy: FilenamePolicy::Sequential,
                archive_compression: PublicationArchiveCompression::Stored,
                export_zip_default: true,
                ..PublicationProfileConfig::default()
            },
            created_unix_ms: now_ms,
            updated_unix_ms: now_ms,
        },
        // 5. Özel (Customizable user baseline)
        PublicationProfile {
            profile_id: PROFILE_CUSTOM.to_owned(),
            name: "Özel".to_owned(),
            description: "Tüm watermark, format, boyutlandırma ve isimlendirme parametrelerinin serbestçe özelleştirilebildiği profil."
                .to_owned(),
            is_builtin: true,
            revision: 1,
            config: PublicationProfileConfig::default(),
            created_unix_ms: now_ms,
            updated_unix_ms: now_ms,
        },
    ]
}

/// Returns built-in seasonal branding templates (no fabricated assets; user binds real assets).
#[must_use]
pub fn builtin_templates(now_ms: u64) -> Vec<PublicationTemplate> {
    let entries = [
        (
            TEMPLATE_NORMAL,
            "Normal",
            SeasonalTemplateCategory::Normal,
            "Standart sezon şablonu; profil ayarlarını değiştirmez.",
        ),
        (
            TEMPLATE_WINTER,
            "Kış Sezonu",
            SeasonalTemplateCategory::WinterSeason,
            "Kış temalı watermark ve bölüm sonu görselleri için sezon şablonu.",
        ),
        (
            TEMPLATE_NEW_YEAR,
            "Yılbaşı",
            SeasonalTemplateCategory::NewYear,
            "Yılbaşı özel marka görselleri için sezon şablonu.",
        ),
        (
            TEMPLATE_SUMMER,
            "Yaz Sezonu",
            SeasonalTemplateCategory::SummerSeason,
            "Yaz sezonu marka görselleri için sezon şablonu.",
        ),
        (
            TEMPLATE_SPECIAL_EVENT,
            "Özel Etkinlik",
            SeasonalTemplateCategory::SpecialEvent,
            "Özel etkinlik ve duyuru görselleri için şablon.",
        ),
        (
            TEMPLATE_CUSTOM,
            "Özel Tasarım",
            SeasonalTemplateCategory::Custom,
            "Kullanıcı tanımlı marka şablonu.",
        ),
    ];
    entries
        .into_iter()
        .map(|(id, name, cat, desc)| PublicationTemplate {
            template_id: id.to_owned(),
            name: name.to_owned(),
            category: cat,
            description: desc.to_owned(),
            is_builtin: true,
            revision: 1,
            config: SeasonalTemplateConfig {
                watermark: None,
                chapter_assets: None,
                optimization: None,
            },
            created_unix_ms: now_ms,
            updated_unix_ms: now_ms,
        })
        .collect()
}

/// Resolves the effective publication configuration in deterministic precedence order:
/// `base profile -> seasonal template -> persisted series overrides -> request series overrides -> request overrides`.
pub fn resolve_profile(
    profile: &PublicationProfile,
    template: Option<&PublicationTemplate>,
    persisted_series_overrides: Option<&PublicationProfilePatch>,
    request_series_overrides: Option<&PublicationProfilePatch>,
    request_overrides: Option<&PublicationProfilePatch>,
) -> PublicationResult<ResolvedProfile> {
    let mut cfg = profile.config.clone();
    let mut chain = vec![format!(
        "profile:{}@r{}",
        profile.profile_id, profile.revision
    )];

    if let Some(tpl) = template {
        tpl.to_patch().apply_to(&mut cfg);
        chain.push(format!("template:{}@r{}", tpl.template_id, tpl.revision));
    }

    let mut series_applied = false;
    if let Some(patch) = persisted_series_overrides {
        patch.apply_to(&mut cfg);
        series_applied = true;
        chain.push("series_settings".to_owned());
    }
    if let Some(patch) = request_series_overrides {
        patch.apply_to(&mut cfg);
        series_applied = true;
        chain.push("request_series_overrides".to_owned());
    }
    if let Some(patch) = request_overrides {
        patch.apply_to(&mut cfg);
        chain.push("request_overrides".to_owned());
    }

    cfg.validate()?;

    Ok(ResolvedProfile {
        profile_id: profile.profile_id.clone(),
        profile_name: profile.name.clone(),
        profile_revision: profile.revision,
        template_id: template.map(|t| t.template_id.clone()),
        template_name: template.map(|t| t.name.clone()),
        template_category: template.map(|t| t.category),
        series_overrides_applied: series_applied,
        resolution_chain: chain,
        config: cfg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_profiles_validate_cleanly() -> PublicationResult<()> {
        let profiles = builtin_profiles(1_700_000_000_000);
        assert_eq!(profiles.len(), 5);
        for p in &profiles {
            p.config.validate()?;
            assert_eq!(p.config.target, "ruhmanga.net");
        }
        Ok(())
    }

    #[test]
    fn resolution_precedence_applies_series_and_request_overrides() -> PublicationResult<()> {
        let profiles = builtin_profiles(1);
        let base = &profiles[0];
        let series_patch = PublicationProfilePatch {
            optimization: Some(ImageOptimizationConfig {
                format: OutputImageFormat::Webp,
                mode: CompressionMode::Lossy,
                policy: CompressionPolicy::FixedQuality,
                quality: 90,
                min_quality: 80,
                ..ImageOptimizationConfig::default()
            }),
            ..PublicationProfilePatch::default()
        };
        let req_patch = PublicationProfilePatch {
            filename_policy: Some(FilenamePolicy::ChapterAndPage {
                chapter_prefix: Some("Ch101".to_owned()),
            }),
            ..PublicationProfilePatch::default()
        };
        let resolved = resolve_profile(base, None, Some(&series_patch), None, Some(&req_patch))?;
        assert!(resolved.series_overrides_applied);
        assert_eq!(resolved.config.optimization.quality, 90);
        assert!(matches!(
            resolved.config.filename_policy,
            FilenamePolicy::ChapterAndPage { .. }
        ));
        Ok(())
    }
}
