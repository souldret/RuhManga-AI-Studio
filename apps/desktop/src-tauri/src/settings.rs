//! Versioned desktop settings persistence (`schema_version = 1`), backend validation,
//! atomic file writes, corruption recovery, and shared CLI/Desktop storage path resolution.

use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{DEFAULT_TRANSLATION_MODEL_ID, ModelStorage};
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_pipeline::{
    ExecutionMode, FailurePolicy, PipelineConfig, PipelineOutputFormat, PipelinePreset,
    PipelineWorkspacePaths, write_bytes_atomically,
};
use ruhmanga_resources::HardwareProfile;
use ruhmanga_translation::TranslationProfile;
use serde::{Deserialize, Serialize};

use crate::error::{DesktopError, DesktopResult};

pub const DESKTOP_SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Resolved application storage directories shared cleanly with the CLI, or isolated in portable mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPathsInfo {
    pub app_data_dir: PathBuf,
    pub models_dir: PathBuf,
    pub jobs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub previews_dir: PathBuf,
    pub settings_file: PathBuf,
    pub user_fonts_dir: Option<PathBuf>,
    pub bundled_fonts_dir: Option<PathBuf>,
    pub shared_with_cli: bool,
    #[serde(default)]
    pub portable_mode: bool,
}

impl AppPathsInfo {
    /// Detects portable mode when a `portable.toml` marker file exists alongside the executable.
    #[must_use]
    pub fn discover_portable_from_dir(exe_dir: &Path) -> Option<Self> {
        let marker = exe_dir.join("portable.toml");
        if !marker.is_file() {
            return None;
        }
        let data_dir = exe_dir.join("data");
        let configured_models = fs::read_to_string(&marker).ok().and_then(|raw| {
            for line in raw.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("models_dir")
                    && let Some((_, rhs)) = rest.split_once('=')
                {
                    let val = rhs.trim().trim_matches('"').trim_matches('\'').trim();
                    if !val.is_empty() {
                        let p = PathBuf::from(val);
                        return Some(if p.is_absolute() { p } else { exe_dir.join(p) });
                    }
                }
            }
            None
        });

        let models_dir = configured_models.unwrap_or_else(|| {
            let local_models = data_dir.join("models");
            if local_models.is_dir() {
                local_models
            } else {
                ModelStorage::resolve(None)
                    .ok()
                    .map(|s| s.root_dir().to_path_buf())
                    .filter(|p| p.is_dir())
                    .unwrap_or(local_models)
            }
        });

        let bundled_fonts_dir = [exe_dir.join("assets").join("fonts")]
            .into_iter()
            .find(|p| p.is_dir())
            .or_else(ruhmanga_typesetting::discover_bundled_fonts_dir);

        Some(Self {
            app_data_dir: data_dir.clone(),
            models_dir,
            jobs_dir: data_dir.join("jobs"),
            cache_dir: data_dir.join("cache").join("pipeline"),
            previews_dir: data_dir.join("previews"),
            settings_file: data_dir.join("settings").join("desktop-settings.json"),
            user_fonts_dir: Some(data_dir.join("fonts")),
            bundled_fonts_dir,
            shared_with_cli: false,
            portable_mode: true,
        })
    }

    /// Resolves local storage directories consistent with CLI defaults (`models/` & `%LOCALAPPDATA%\RuhManga\RuhMangaAIStudio`),
    /// or isolated `<exe_dir>/data` when `portable.toml` is present beside the executable.
    #[must_use]
    pub fn discover_default() -> Self {
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
            && let Some(portable) = Self::discover_portable_from_dir(exe_dir)
        {
            return portable;
        }

        let app_data_dir = ProjectDirs::from("com", "RuhManga", "RuhMangaAIStudio")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| std::env::temp_dir().join("ruhmanga-ai-studio"));

        let models_dir = ModelStorage::resolve(None)
            .map(|s| s.root_dir().to_path_buf())
            .unwrap_or_else(|_| app_data_dir.join("models"));

        let pipeline_paths = PipelineWorkspacePaths::discover_default();
        let previews_dir = app_data_dir.join("previews");
        let settings_file = app_data_dir.join("settings").join("desktop-settings.json");
        let user_fonts_dir = ruhmanga_typesetting::resolve_user_fonts_dir();
        let bundled_fonts_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("assets").join("fonts")))
            .filter(|p| p.is_dir())
            .or_else(ruhmanga_typesetting::discover_bundled_fonts_dir);

        Self {
            app_data_dir,
            models_dir,
            jobs_dir: pipeline_paths.jobs_dir,
            cache_dir: pipeline_paths.cache_dir,
            previews_dir,
            settings_file,
            user_fonts_dir,
            bundled_fonts_dir,
            shared_with_cli: true,
            portable_mode: false,
        }
    }

    /// Creates an isolated path tree rooted at `root` (used by automated tests).
    #[must_use]
    pub fn under_root(root: &Path) -> Self {
        Self {
            app_data_dir: root.to_path_buf(),
            models_dir: root.join("models"),
            jobs_dir: root.join("jobs"),
            cache_dir: root.join("cache").join("pipeline"),
            previews_dir: root.join("previews"),
            settings_file: root.join("settings").join("desktop-settings.json"),
            user_fonts_dir: Some(root.join("fonts")),
            bundled_fonts_dir: ruhmanga_typesetting::discover_bundled_fonts_dir(),
            shared_with_cli: false,
            portable_mode: false,
        }
    }

    pub fn ensure_writable_dirs(&self) -> DesktopResult<()> {
        for dir in [
            &self.app_data_dir,
            &self.models_dir,
            &self.jobs_dir,
            &self.cache_dir,
            &self.previews_dir,
        ] {
            fs::create_dir_all(dir).map_err(|e| {
                DesktopError::internal(
                    "Uygulama veri klasörü oluşturulamadı.",
                    format!("failed to create `{}`: {e}", dir.display()),
                )
            })?;
        }
        if let Some(parent) = self.settings_file.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                DesktopError::internal(
                    "Ayarlar klasörü oluşturulamadı.",
                    format!("failed to create `{}`: {e}", parent.display()),
                )
            })?;
        }
        Ok(())
    }
}

/// Output format preference stored in `DesktopSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DesktopOutputFormat {
    #[default]
    Png,
    WebpLossless,
    Jpeg,
}

/// Versioned desktop application settings persisted atomically to JSON (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopSettings {
    pub schema_version: u32,
    pub ui_language: String,
    pub theme: String,
    pub source_language: OcrLanguage,
    pub preset: PipelinePreset,
    pub translation_profile: TranslationProfile,
    pub translation_model_id: String,
    pub compute_device: ComputeDevice,
    pub hardware_profile: HardwareProfile,
    pub execution_mode: ExecutionMode,
    pub failure_policy: FailurePolicy,
    pub default_font_family: String,
    pub include_system_fonts: bool,
    pub output_format: DesktopOutputFormat,
    pub jpeg_quality: u8,
    pub cache_enabled: bool,
    pub checkpoint_enabled: bool,
    pub debug_outputs_enabled: bool,
    pub keep_vision_worker_warm: bool,
    pub retain_translation_server: bool,
    pub vram_budget_ratio: f32,
    pub ram_budget_ratio: f32,
    pub max_cpu_threads: Option<usize>,
    pub telemetry_poll_interval_ms: u64,
    pub offline_mode_strict: bool,
    pub confirm_before_delete_job: bool,
    pub default_export_dir: Option<PathBuf>,
    pub external_api_enabled: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            schema_version: DESKTOP_SETTINGS_SCHEMA_VERSION,
            ui_language: "tr".to_owned(),
            theme: "dark".to_owned(),
            source_language: OcrLanguage::Auto,
            preset: PipelinePreset::Balanced,
            translation_profile: TranslationProfile::General,
            translation_model_id: DEFAULT_TRANSLATION_MODEL_ID.to_owned(),
            compute_device: ComputeDevice::Auto,
            hardware_profile: HardwareProfile::Auto,
            execution_mode: ExecutionMode::IsolatedWorker,
            failure_policy: FailurePolicy::PreserveAndReview,
            default_font_family: "Balsamiq Sans".to_owned(),
            include_system_fonts: false,
            output_format: DesktopOutputFormat::Png,
            jpeg_quality: 92,
            cache_enabled: true,
            checkpoint_enabled: true,
            debug_outputs_enabled: false,
            keep_vision_worker_warm: true,
            retain_translation_server: true,
            vram_budget_ratio: 0.78,
            ram_budget_ratio: 0.72,
            max_cpu_threads: None,
            telemetry_poll_interval_ms: 2000,
            offline_mode_strict: false,
            confirm_before_delete_job: true,
            default_export_dir: None,
            external_api_enabled: false,
        }
    }
}

/// Validation report returned by `validate_settings`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsValidationReport {
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Result of loading settings from disk, surfacing corruption recovery honestly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedSettings {
    pub settings: DesktopSettings,
    pub recovered_from_corruption: bool,
    pub recovery_warning: Option<String>,
}

impl DesktopSettings {
    /// Validates every desktop setting field before persistence or execution.
    #[must_use]
    pub fn validate(&self) -> SettingsValidationReport {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();

        if self.schema_version != DESKTOP_SETTINGS_SCHEMA_VERSION {
            errors.push(format!(
                "Desteklenmeyen ayar şema sürümü: {} (beklenen {}).",
                self.schema_version, DESKTOP_SETTINGS_SCHEMA_VERSION
            ));
        }
        if self.ui_language != "tr" {
            warnings.push(
                "Masaüstü arayüzü şu anda yalnızca Türkçe (tr) dilini desteklemektedir.".to_owned(),
            );
        }
        if self.theme != "dark" && self.theme != "high_contrast_dark" {
            errors.push(format!("Geçersiz tema seçimi: `{}`.", self.theme));
        }
        if self.translation_model_id.trim().is_empty() {
            errors.push("Çeviri modeli kimliği boş olamaz.".to_owned());
        }
        if self.default_font_family.trim().is_empty() {
            errors.push("Varsayılan yazı tipi ailesi boş olamaz.".to_owned());
        }
        if !(50..=100).contains(&self.jpeg_quality) {
            errors.push("JPEG kalitesi 50 ile 100 arasında olmalıdır.".to_owned());
        }
        if !self.vram_budget_ratio.is_finite() || !(0.30..=0.92).contains(&self.vram_budget_ratio) {
            errors.push("VRAM bütçe oranı 0.30 ile 0.92 arasında olmalıdır.".to_owned());
        }
        if !self.ram_budget_ratio.is_finite() || !(0.30..=0.90).contains(&self.ram_budget_ratio) {
            errors.push("RAM bütçe oranı 0.30 ile 0.90 arasında olmalıdır.".to_owned());
        }
        if let Some(t) = self.max_cpu_threads
            && (t == 0 || t > 256)
        {
            errors.push("Maksimum CPU iş parçacığı 1 ile 256 arasında olmalıdır.".to_owned());
        }
        if !(1000..=30_000).contains(&self.telemetry_poll_interval_ms) {
            errors.push(
                "Telemetri yenileme aralığı 1000 ms ile 30000 ms arasında olmalıdır.".to_owned(),
            );
        }
        if self.execution_mode == ExecutionMode::InProcess {
            warnings.push(
                "Süreç içi (in-process) yürütme modu çökme yalıtımını devre dışı bırakır; yalnızca hata ayıklama içindir."
                    .to_owned(),
            );
        }
        if self.external_api_enabled {
            warnings.push(
                "Harici API modu açık: yalnızca açık onayınızla ve yerel olmayan çeviri sağlayıcısıyla veri paylaşılır."
                    .to_owned(),
            );
        }

        SettingsValidationReport {
            valid: errors.is_empty(),
            errors,
            warnings,
        }
    }

    /// Converts desktop settings plus optional per-job overrides into a real validated `PipelineConfig`.
    #[allow(clippy::too_many_arguments)]
    pub fn to_pipeline_config(
        &self,
        source_language_override: Option<OcrLanguage>,
        preset_override: Option<PipelinePreset>,
        translation_profile_override: Option<TranslationProfile>,
        translation_model_override: Option<&str>,
        compute_device_override: Option<ComputeDevice>,
        font_family_override: Option<&str>,
        output_format_override: Option<DesktopOutputFormat>,
    ) -> DesktopResult<PipelineConfig> {
        let preset = preset_override.unwrap_or(self.preset);
        let mut cfg = PipelineConfig::for_preset(preset);
        cfg.source_language = source_language_override.unwrap_or(self.source_language);
        cfg.compute_device = compute_device_override.unwrap_or(self.compute_device);
        cfg.hardware_profile = self.hardware_profile;
        cfg.execution_mode = self.execution_mode;
        cfg.failure_policy = self.failure_policy;
        cfg.cache_enabled = self.cache_enabled;
        cfg.checkpoint_enabled = self.checkpoint_enabled;
        cfg.debug_enabled = self.debug_outputs_enabled;
        cfg.overwrite_output = true;
        cfg.translation.profile = translation_profile_override.unwrap_or(self.translation_profile);
        cfg.translation.model_id = Some(
            translation_model_override
                .unwrap_or(&self.translation_model_id)
                .to_owned(),
        );
        cfg.typesetting.default_style.font_family = Some(
            font_family_override
                .unwrap_or(&self.default_font_family)
                .to_owned(),
        );
        cfg.typesetting.include_system_fonts = self.include_system_fonts;
        cfg.resource_budget.maximum_cpu_threads = self.max_cpu_threads;

        let fmt = output_format_override.unwrap_or(self.output_format);
        cfg.output_format = match fmt {
            DesktopOutputFormat::Png => PipelineOutputFormat::Png,
            DesktopOutputFormat::WebpLossless => PipelineOutputFormat::WebpLossless,
            DesktopOutputFormat::Jpeg => PipelineOutputFormat::Jpeg {
                quality: self.jpeg_quality,
            },
        };

        cfg.sync_downstream_engine_configs();
        cfg.validate()
            .map_err(|e| DesktopError::from_pipeline(&e))?;
        Ok(cfg)
    }
}

/// Loads desktop settings from disk; recovers gracefully to defaults if file is missing or corrupted.
pub fn load_settings_with_recovery(path: &Path) -> LoadedSettings {
    if !path.is_file() {
        return LoadedSettings {
            settings: DesktopSettings::default(),
            recovered_from_corruption: false,
            recovery_warning: None,
        };
    }

    match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<DesktopSettings>(&raw) {
            Ok(parsed) => {
                let validation = parsed.validate();
                if validation.valid {
                    LoadedSettings {
                        settings: parsed,
                        recovered_from_corruption: false,
                        recovery_warning: None,
                    }
                } else {
                    backup_corrupted_settings(path);
                    LoadedSettings {
                        settings: DesktopSettings::default(),
                        recovered_from_corruption: true,
                        recovery_warning: Some(format!(
                            "Ayar dosyası doğrulama hatası içerdiği için varsayılanlara döndürüldü: {}",
                            validation.errors.join("; ")
                        )),
                    }
                }
            }
            Err(err) => {
                backup_corrupted_settings(path);
                LoadedSettings {
                    settings: DesktopSettings::default(),
                    recovered_from_corruption: true,
                    recovery_warning: Some(format!(
                        "Bozuk ayar dosyası yedeklendi ve güvenli varsayılan ayarlar yüklendi ({err})."
                    )),
                }
            }
        },
        Err(err) => LoadedSettings {
            settings: DesktopSettings::default(),
            recovered_from_corruption: true,
            recovery_warning: Some(format!(
                "Ayar dosyası okunamadı, varsayılan ayarlar kullanılıyor ({err})."
            )),
        },
    }
}

/// Saves validated desktop settings atomically (`tmp` + `sync_all` + `rename`).
pub fn save_settings_atomically(path: &Path, settings: &DesktopSettings) -> DesktopResult<()> {
    let report = settings.validate();
    if !report.valid {
        return Err(DesktopError::invalid_input(
            "Ayarlar doğrulamadan geçemedi.",
            report.errors.join(" | "),
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            DesktopError::internal(
                "Ayarlar klasörü oluşturulamadı.",
                format!("create_dir_all `{}`: {e}", parent.display()),
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(settings).map_err(|e| {
        DesktopError::internal("Ayarlar JSON olarak serileştirilemedi.", e.to_string())
    })?;
    write_bytes_atomically(path, &bytes).map_err(|e| DesktopError::from_pipeline(&e))
}

fn backup_corrupted_settings(path: &Path) {
    let backup = path.with_extension("json.corrupted.bak");
    let _ = fs::copy(path, backup);
}
