//! Typed Tauri 2 IPC bridge for the Non-Destructive Publication Pipeline (`ruhmanga-publication`, Task 016).
//!
//! Security boundary:
//! - Operates strictly on verified translated masters; never mutates Original Source or Translated Master.
//! - Zero AI models or ONNX workers are initialized during publication.
//! - Website status honestly reports `LocalExportOnly` (`not_configured`) when no verified `ruhmanga.net` API exists.
//! - Previews are served via `PreviewService` (`ruhmanga-preview://`) so full-resolution pages never bloat JS memory.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ruhmanga_publication::{
    AssetType, BatchPublicationOutcome, BatchPublicationRequest, BrandingAsset,
    BrandingAssetImportResult, BrandingAssetUsage, ChapterPublicationResult,
    PackageVerificationReport, PublicationError, PublicationEvent, PublicationHistoryEntry,
    PublicationPlan, PublicationPlanEdit, PublicationPreviewReport, PublicationProfile,
    PublicationProfileConfig, PublicationRecord, PublicationRequest, PublicationTemplate,
    PublicationValidationReport, SeriesPublicationSettings, WebsiteIntegrationStatus,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::error::{DesktopError, DesktopResult};
use crate::preview::PreviewDescriptor;
use crate::state::DesktopAppState;

impl DesktopError {
    #[must_use]
    pub fn from_publication(err: &PublicationError) -> Self {
        let (code, message, action) = match err {
            PublicationError::NotFound { .. } => (
                "not_found",
                "İstenen yayın profili, planı, kaydı veya marka görseli bulunamadı.",
                "Listeyi yenileyip tekrar deneyin.",
            ),
            PublicationError::InvalidInput { .. } | PublicationError::InvalidConfig { .. } => (
                "invalid_config",
                "Yayın yapılandırması veya profil ayarı geçersiz.",
                "Format, kalite, bölme ve watermark parametrelerini kontrol edin.",
            ),
            PublicationError::RevisionConflict { .. } => (
                "revision_conflict",
                "Yayın planı başka bir işlem tarafından güncellenmiş.",
                "Planı yenileyip değişikliği tekrar uygulayın.",
            ),
            PublicationError::InvalidAsset { .. } | PublicationError::MissingAsset { .. } => (
                "invalid_asset",
                "Marka görseli geçersiz, bozuk veya diskte eksik.",
                "Geçerli bir PNG/JPEG/WebP görselini kütüphaneye yeniden aktarın.",
            ),
            PublicationError::AssetInUse { .. } => (
                "asset_in_use",
                "Bu marka görseli mevcut profiller, şablonlar veya yayın kayıtları tarafından kullanılıyor.",
                "Silmeden önce ilgili profil veya şablon referanslarını kaldırın.",
            ),
            PublicationError::MasterChanged { .. } => (
                "master_changed",
                "Çevrilmiş master görseli plan oluşturulduktan sonra değişmiş.",
                "Güncel master dosyalarıyla yayın planını yeniden oluşturun.",
            ),
            PublicationError::PublicationBlocked { .. } => (
                "publication_blocked",
                "Bölüm eksik/hatalı sayfalar veya onaylanmamış inceleme uyarıları nedeniyle yayına hazır değil.",
                "Doğrulama raporundaki eksikleri giderin veya inceleme onayını işaretleyin.",
            ),
            PublicationError::SizeLimitUnsatisfied { .. } => (
                "size_limit_unsatisfied",
                "Katı maksimum dosya boyutu limiti kalite tabanı korunarak sağlanamadı.",
                "Maksimum boyutu artırın, çözünürlüğü düşürün veya katı limiti kapatın.",
            ),
            PublicationError::DestinationExists { .. } => (
                "destination_exists",
                "Hedef klasör veya ZIP dosyası zaten mevcut.",
                "Farklı bir konum seçin veya üzerine yazma seçeneğini etkinleştirin.",
            ),
            PublicationError::ArchiveVerificationFailed { .. } => (
                "archive_verification_failed",
                "Oluşturulan yayın klasörü veya ZIP paketi bütünlük doğrulamasından geçemedi.",
                "Disk alanını kontrol edip yayını yeniden oluşturun.",
            ),
            PublicationError::WebsiteNotConfigured { .. } => (
                "website_not_configured",
                "ruhmanga.net için doğrulanmış bir site yükleme API'si yapılandırılmamış.",
                "Yayın paketini yerel klasör veya doğrulanmış ZIP olarak dışa aktarın.",
            ),
            PublicationError::Cancelled => (
                "cancelled",
                "Yayın hazırlama işlemi kullanıcı tarafından iptal edildi.",
                "İsterseniz işlemi kaldığı yerden sürdürebilir veya yeniden başlatabilirsiniz.",
            ),
            _ => (
                "publication_error",
                "Yayın hattında beklenmeyen bir hata oluştu.",
                "Teknik detayları ve yayın geçmişini kontrol edin.",
            ),
        };
        Self::new(
            code,
            message,
            Some(err.to_string()),
            true,
            Some(action.to_owned()),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopPublicationPreviewResponse {
    pub report: PublicationPreviewReport,
    pub master_preview: PreviewDescriptor,
    pub output_preview: PreviewDescriptor,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopBrandingAssetInspect {
    pub asset: BrandingAsset,
    pub usage: BrandingAssetUsage,
    pub preview: Option<PreviewDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopBrandingAssetImportResponse {
    pub import: BrandingAssetImportResult,
    pub preview: Option<PreviewDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicationFinishedEvent {
    pub publication_id: Option<String>,
    pub plan_id: String,
    pub success: bool,
    pub cancelled: bool,
    pub result: Option<ChapterPublicationResult>,
    pub error: Option<DesktopError>,
}

// ---------------------------------------------------------------------------
// Profiles, templates, series overrides
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_publication_profiles(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<Vec<PublicationProfile>> {
    state
        .publication
        .list_profiles()
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn create_publication_profile(
    state: State<'_, Arc<DesktopAppState>>,
    name: String,
    description: String,
    config: PublicationProfileConfig,
) -> DesktopResult<PublicationProfile> {
    state
        .publication
        .create_profile(&name, &description, &config)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn update_publication_profile(
    state: State<'_, Arc<DesktopAppState>>,
    profile_id: String,
    name: Option<String>,
    description: Option<String>,
    config: PublicationProfileConfig,
) -> DesktopResult<PublicationProfile> {
    state
        .publication
        .update_profile(
            &profile_id,
            name.as_deref(),
            description.as_deref(),
            &config,
        )
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn duplicate_publication_profile(
    state: State<'_, Arc<DesktopAppState>>,
    profile_id: String,
    new_name: Option<String>,
) -> DesktopResult<PublicationProfile> {
    state
        .publication
        .duplicate_profile(&profile_id, new_name.as_deref())
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn list_publication_templates(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<Vec<PublicationTemplate>> {
    state
        .publication
        .list_templates()
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn save_publication_template(
    state: State<'_, Arc<DesktopAppState>>,
    template: PublicationTemplate,
) -> DesktopResult<PublicationTemplate> {
    state
        .publication
        .save_template(&template)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn get_series_publication_settings(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: String,
) -> DesktopResult<Option<SeriesPublicationSettings>> {
    state
        .publication
        .get_series_settings(&series_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn save_series_publication_settings(
    state: State<'_, Arc<DesktopAppState>>,
    settings: SeriesPublicationSettings,
) -> DesktopResult<SeriesPublicationSettings> {
    state
        .publication
        .save_series_settings(&settings)
        .map_err(|e| DesktopError::from_publication(&e))
}

// ---------------------------------------------------------------------------
// Branding Asset Library
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_branding_assets(
    state: State<'_, Arc<DesktopAppState>>,
    asset_type: Option<AssetType>,
) -> DesktopResult<Vec<BrandingAsset>> {
    state
        .publication
        .list_branding_assets(asset_type)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn import_branding_asset(
    state: State<'_, Arc<DesktopAppState>>,
    input_path: PathBuf,
    asset_type: AssetType,
    display_name: Option<String>,
    existing_asset_id: Option<String>,
    license_info: Option<String>,
) -> DesktopResult<DesktopBrandingAssetImportResponse> {
    let import = state
        .publication
        .import_branding_asset(
            &input_path,
            asset_type,
            display_name.as_deref(),
            existing_asset_id.as_deref(),
            license_info,
        )
        .map_err(|e| DesktopError::from_publication(&e))?;
    let preview = import.preview_path.as_deref().and_then(|p| {
        state
            .preview
            .register_image_file_preview(PathBuf::from(p).as_path(), 384, "pub-asset")
            .ok()
    });
    Ok(DesktopBrandingAssetImportResponse { import, preview })
}

#[tauri::command]
pub fn inspect_branding_asset(
    state: State<'_, Arc<DesktopAppState>>,
    asset_id: String,
    revision: Option<u32>,
) -> DesktopResult<DesktopBrandingAssetInspect> {
    let (asset, usage) = state
        .publication
        .inspect_branding_asset(&asset_id, revision)
        .map_err(|e| DesktopError::from_publication(&e))?;
    let preview = asset
        .preview_ref
        .as_deref()
        .and_then(|r| state.publication.asset_absolute_path(r).ok())
        .and_then(|p| {
            state
                .preview
                .register_image_file_preview(&p, 384, "pub-asset")
                .ok()
        });
    Ok(DesktopBrandingAssetInspect {
        asset,
        usage,
        preview,
    })
}

#[tauri::command]
pub fn remove_branding_asset(
    state: State<'_, Arc<DesktopAppState>>,
    asset_id: String,
) -> DesktopResult<BrandingAssetUsage> {
    state
        .publication
        .remove_branding_asset(&asset_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

// ---------------------------------------------------------------------------
// Planning, Validation & Real Preview
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn create_publication_plan(
    state: State<'_, Arc<DesktopAppState>>,
    request: PublicationRequest,
) -> DesktopResult<PublicationPlan> {
    state
        .publication
        .create_publication_plan(request)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn get_publication_plan(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
) -> DesktopResult<PublicationPlan> {
    state
        .publication
        .get_publication_plan(&plan_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn update_publication_plan(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
    expected_revision: u64,
    edit: PublicationPlanEdit,
) -> DesktopResult<PublicationPlan> {
    state
        .publication
        .update_publication_plan(&plan_id, expected_revision, edit)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn validate_publication_plan(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
) -> DesktopResult<PublicationValidationReport> {
    state
        .publication
        .validate_publication_plan(&plan_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn render_publication_preview(
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
    page_task_id: String,
    slice_index: Option<u32>,
    max_edge: Option<u32>,
) -> DesktopResult<DesktopPublicationPreviewResponse> {
    let rendered = state
        .publication
        .render_publication_preview(&plan_id, &page_task_id, slice_index.unwrap_or(0))
        .map_err(|e| DesktopError::from_publication(&e))?;
    let edge = max_edge.unwrap_or(1600).clamp(256, 3200);
    let master_preview = state.preview.register_image_file_preview(
        &rendered.master_image_path,
        edge,
        "pub-master",
    )?;
    let output_preview = state.preview.register_image_file_preview(
        &rendered.preview_image_path,
        edge,
        "pub-output",
    )?;
    Ok(DesktopPublicationPreviewResponse {
        report: rendered.report,
        master_preview,
        output_preview,
    })
}

// ---------------------------------------------------------------------------
// Preparation, Batch, Cancel, Resume, Export, Verify, History, Website
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn prepare_publication(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    plan_id: String,
    expected_revision: Option<u64>,
) -> DesktopResult<ChapterPublicationResult> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let app_for_events = app.clone();
    let sink = Arc::new(move |evt: PublicationEvent| {
        let _ = app_for_events.emit("publication://event", &evt);
    });
    let res = state.publication.prepare_publication(
        &plan_id,
        expected_revision,
        Some(sink),
        Some(cancel_flag),
    );
    match res {
        Ok(ok) => {
            let _ = app.emit(
                "publication://finished",
                PublicationFinishedEvent {
                    publication_id: Some(ok.publication_id.clone()),
                    plan_id,
                    success: true,
                    cancelled: false,
                    result: Some(ok.clone()),
                    error: None,
                },
            );
            Ok(ok)
        }
        Err(err) => {
            let de = DesktopError::from_publication(&err);
            let _ = app.emit(
                "publication://finished",
                PublicationFinishedEvent {
                    publication_id: None,
                    plan_id,
                    success: false,
                    cancelled: err.is_cancelled(),
                    result: None,
                    error: Some(de.clone()),
                },
            );
            Err(de)
        }
    }
}

#[tauri::command]
pub fn prepare_batch_publication(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    request: BatchPublicationRequest,
) -> DesktopResult<BatchPublicationOutcome> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let app_for_events = app.clone();
    let sink = Arc::new(move |evt: PublicationEvent| {
        let _ = app_for_events.emit("publication://event", &evt);
    });
    state
        .publication
        .prepare_batch_publication(request, Some(sink), Some(cancel_flag))
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn cancel_publication(
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
) -> DesktopResult<()> {
    state
        .publication
        .cancel_publication(&publication_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn resume_publication(
    app: AppHandle,
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
) -> DesktopResult<ChapterPublicationResult> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let app_for_events = app.clone();
    let sink = Arc::new(move |evt: PublicationEvent| {
        let _ = app_for_events.emit("publication://event", &evt);
    });
    state
        .publication
        .resume_publication(&publication_id, Some(sink), Some(cancel_flag))
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn get_publication_status(
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
) -> DesktopResult<PublicationRecord> {
    state
        .publication
        .get_publication_status(&publication_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn export_publication_folder(
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
    destination_dir: PathBuf,
    overwrite_existing: Option<bool>,
) -> DesktopResult<ChapterPublicationResult> {
    state
        .publication
        .export_publication_folder(
            &publication_id,
            &destination_dir,
            overwrite_existing.unwrap_or(false),
        )
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn export_publication_zip(
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
    destination_path: PathBuf,
    overwrite_existing: Option<bool>,
) -> DesktopResult<ChapterPublicationResult> {
    state
        .publication
        .export_publication_zip(
            &publication_id,
            &destination_path,
            overwrite_existing.unwrap_or(false),
        )
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn verify_publication_package(
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
) -> DesktopResult<PackageVerificationReport> {
    state
        .publication
        .verify_publication_package(&publication_id)
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn list_publication_history(
    state: State<'_, Arc<DesktopAppState>>,
    series_id: Option<String>,
    chapter_id: Option<String>,
    limit: Option<usize>,
) -> DesktopResult<Vec<PublicationHistoryEntry>> {
    state
        .publication
        .list_publication_history(
            series_id.as_deref(),
            chapter_id.as_deref(),
            limit.unwrap_or(100),
        )
        .map_err(|e| DesktopError::from_publication(&e))
}

#[tauri::command]
pub fn get_website_integration_status(
    state: State<'_, Arc<DesktopAppState>>,
) -> DesktopResult<WebsiteIntegrationStatus> {
    state
        .publication
        .website_integration_status()
        .map_err(|e| DesktopError::from_publication(&e))
}

/// Safely reveals an existing publication's exported ZIP archive or output folder in Windows Explorer.
/// Strictly constrained to a validated `publication_id` — NEVER accepts arbitrary user paths.
#[tauri::command]
pub fn reveal_publication_output(
    state: State<'_, Arc<DesktopAppState>>,
    publication_id: String,
) -> DesktopResult<PathBuf> {
    let record = state
        .publication
        .get_publication_status(&publication_id)
        .map_err(|e| DesktopError::from_publication(&e))?;

    let target = record
        .output_zip
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| record.output_dir.map(PathBuf::from).filter(|p| p.is_dir()))
        .or_else(|| {
            record
                .generation_dir
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
        })
        .or_else(|| {
            record
                .manifest_path
                .map(PathBuf::from)
                .and_then(|p| p.parent().map(PathBuf::from))
                .filter(|p| p.is_dir())
        })
        .ok_or_else(|| {
            DesktopError::not_found(
                "Yayın çıktı klasörü veya ZIP dosyası bulunamadı.",
                format!("no output file or folder for publication `{publication_id}`"),
            )
        })?;

    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("explorer.exe");
        if target.is_file() {
            cmd.arg(format!("/select,{}", target.display()));
        } else {
            cmd.arg(&target);
        }
        cmd.spawn()
            .map_err(|e| DesktopError::internal("Dosya Gezgini açılamadı.", e.to_string()))?;
    }

    Ok(target)
}
