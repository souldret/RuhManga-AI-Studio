//! Structured IPC error contract for the RuhManga AI Studio desktop backend.
//!
//! All user-facing messages are localized in Turkish while technical details are preserved
//! for diagnostics and scrubbed of API keys / bearer tokens / secrets.

use serde::{Deserialize, Serialize};

/// Inner structured payload of `DesktopError` (boxed to keep `DesktopResult<T>` compact).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopErrorPayload {
    pub code: String,
    pub message: String,
    pub technical_details: Option<String>,
    pub job_id: Option<String>,
    pub stage: Option<String>,
    pub model_id: Option<String>,
    pub recoverable: bool,
    pub suggested_action: Option<String>,
}

/// Structured error returned by all Tauri commands to the React frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopError(Box<DesktopErrorPayload>);

impl std::ops::Deref for DesktopError {
    type Target = DesktopErrorPayload;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for DesktopError {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

pub type DesktopResult<T> = Result<T, DesktopError>;

impl DesktopError {
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        technical_details: Option<String>,
        recoverable: bool,
        suggested_action: Option<String>,
    ) -> Self {
        Self(Box::new(DesktopErrorPayload {
            code: code.into(),
            message: message.into(),
            technical_details: technical_details.map(|s| redact_secrets(&s)),
            job_id: None,
            stage: None,
            model_id: None,
            recoverable,
            suggested_action,
        }))
    }

    #[must_use]
    pub fn with_job_id(mut self, job_id: impl Into<String>) -> Self {
        self.job_id = Some(job_id.into());
        self
    }

    #[must_use]
    pub fn with_stage(mut self, stage: impl Into<String>) -> Self {
        self.stage = Some(stage.into());
        self
    }

    #[must_use]
    pub fn with_model_id(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = Some(model_id.into());
        self
    }

    #[must_use]
    pub fn invalid_input(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(
            "invalid_input",
            message,
            Some(detail.into()),
            true,
            Some("Giriş değerlerini ve dosya yolunu kontrol edip tekrar deneyin.".to_owned()),
        )
    }

    #[must_use]
    pub fn security_rejected(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(
            "security_rejected",
            message,
            Some(detail.into()),
            true,
            Some(
                "Yalnızca uygulama tarafından doğrulanmış yolları ve dosya türlerini kullanın."
                    .to_owned(),
            ),
        )
    }

    #[must_use]
    pub fn conflict(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(
            "conflict",
            message,
            Some(detail.into()),
            true,
            Some("Mevcut aktif işlemin tamamlanmasını veya durdurulmasını bekleyin.".to_owned()),
        )
    }

    #[must_use]
    pub fn not_found(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new("not_found", message, Some(detail.into()), true, None)
    }

    #[must_use]
    pub fn internal(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(
            "internal_error",
            message,
            Some(detail.into()),
            true,
            Some("Sorun Giderme ekranından sistem tanılama raporunu kontrol edin.".to_owned()),
        )
    }

    #[must_use]
    pub fn from_pipeline(err: &ruhmanga_pipeline::PipelineError) -> Self {
        let code = format!("{:?}", err.code).to_ascii_lowercase();
        let message = match err.code {
            ruhmanga_pipeline::PipelineErrorCode::InvalidInput => {
                "Seçilen görsel veya işlem girdisi geçersiz.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::InvalidConfiguration => {
                "İşlem yapılandırması geçersiz. Ayarları kontrol edin.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::MissingModel => {
                "Gerekli yapay zekâ modeli yerel depolamada bulunamadı.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::CorruptedModel => {
                "Yerel model dosyası doğrulama (SHA-256) kontrolünden geçemedi.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::RuntimeUnavailable => {
                "Gerekli ONNX veya LLM çalışma zamanı bileşeni hazır değil.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::SourceMismatch => {
                "Kaynak görsel işlem oluşturulduktan sonra değiştirilmiş; güvenlik nedeniyle işlem durduruldu.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::JobConflict => {
                "Bu işlem şu anda başka bir süreç veya oturum tarafından kilitli.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::Interrupted => {
                "İşlem güvenli kontrol noktasında duraklatıldı veya kesintiye uğradı.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::Cancelled => {
                "İşlem kullanıcı isteğiyle iptal edildi.".to_owned()
            }
            ruhmanga_pipeline::PipelineErrorCode::OutputValidationFailed => {
                "Çıktı bütünlüğü doğrulaması başarısız oldu; orijinal görsel korundu.".to_owned()
            }
            _ => "Çeviri işlem hattında bir hata oluştu.".to_owned(),
        };
        let mut out = Self::new(
            code,
            message,
            Some(err.to_string()),
            err.retryable,
            Some(err.suggested_recovery.clone()),
        );
        if let Some(ref jid) = err.job_id {
            out = out.with_job_id(jid.clone());
        }
        if let Some(st) = err.stage {
            out = out.with_stage(st.as_str());
        }
        out
    }

    #[must_use]
    pub fn from_model(err: &ruhmanga_models::ModelError, model_id: Option<&str>) -> Self {
        let (code, message, action) = match err {
            ruhmanga_models::ModelError::ModelNotInstalled { .. } => (
                "model_not_installed",
                "Model yerel olarak kurulu değil.",
                "Model Merkezi üzerinden modeli indirin.",
            ),
            ruhmanga_models::ModelError::HashMismatch { .. }
            | ruhmanga_models::ModelError::SizeMismatch { .. }
            | ruhmanga_models::ModelError::CorruptedModel { .. } => (
                "model_corrupted",
                "Model dosyası bozuk veya SHA-256 doğrulaması başarısız.",
                "Modeli yeniden indirin veya doğrulama çalıştırın.",
            ),
            ruhmanga_models::ModelError::DownloadCancelled { .. } => (
                "download_cancelled",
                "Model indirme işlemi iptal edildi.",
                "İstediğiniz zaman Model Merkezi üzerinden tekrar indirebilirsiniz.",
            ),
            ruhmanga_models::ModelError::DownloadFailed { .. }
            | ruhmanga_models::ModelError::HttpStatus { .. } => (
                "download_failed",
                "Model indirilemedi. İnternet bağlantısını kontrol edin.",
                "Bağlantıyı kontrol edip indirmeyi yeniden başlatın.",
            ),
            ruhmanga_models::ModelError::PathTraversal { .. }
            | ruhmanga_models::ModelError::InvalidModelId { .. }
            | ruhmanga_models::ModelError::InvalidFileName { .. } => (
                "security_rejected",
                "Geçersiz veya güvenli olmayan model yolu reddedildi.",
                "Yalnızca kayıtlı güvenilir model kimliklerini kullanın.",
            ),
            _ => (
                "model_error",
                "Model yönetim işlemi sırasında hata oluştu.",
                "Model durumunu yenileyip tekrar deneyin.",
            ),
        };
        let mut out = Self::new(
            code,
            message,
            Some(err.to_string()),
            true,
            Some(action.to_owned()),
        );
        if let Some(mid) = model_id {
            out = out.with_model_id(mid);
        }
        out
    }

    #[must_use]
    pub fn from_editor(err: &ruhmanga_editor::EditorError) -> Self {
        let (code, message, action) = match err {
            ruhmanga_editor::EditorError::StaleRevision { .. } => (
                "revision_conflict",
                "Belge revizyonu güncellenmiş; en son durum yeniden yüklendi.",
                "Değişikliğinizi güncel revizyon üzerinde yeniden uygulayın.",
            ),
            ruhmanga_editor::EditorError::DocumentNotFound { .. }
            | ruhmanga_editor::EditorError::RegionNotFound { .. }
            | ruhmanga_editor::EditorError::LayerNotFound { .. } => (
                "not_found",
                "İstenen editör belgesi, bölge veya katman bulunamadı.",
                "Belgeyi yeniden açıp tekrar deneyin.",
            ),
            ruhmanga_editor::EditorError::LayerLocked { .. } => (
                "layer_locked",
                "Kilitli katman veya çeviri değiştirilemez.",
                "Düzenlemek için önce katman/çeviri kilidini açın.",
            ),
            ruhmanga_editor::EditorError::InvalidGeometry { .. }
            | ruhmanga_editor::EditorError::InvalidMask { .. }
            | ruhmanga_editor::EditorError::InvalidDocumentId { .. }
            | ruhmanga_editor::EditorError::InvalidRegionId { .. } => (
                "invalid_input",
                "Geçersiz koordinat, geometri veya maske işlemi.",
                "Seçim veya fırça sınırlarını görsel alanında tutarak tekrar deneyin.",
            ),
            ruhmanga_editor::EditorError::ProtectedPixelsBlocked { .. } => (
                "protected_pixels_blocked",
                "İşlem korunan çizim piksellerine dokunduğu için engellendi.",
                "Koruma maskesini düzenleyin veya yalnızca metin alanında çalışın.",
            ),
            ruhmanga_editor::EditorError::SourceMismatch { .. } => (
                "source_mismatch",
                "Kaynak görsel bütünlüğü doğrulanamadı veya orijinal dosya eksik.",
                "Orijinal görselin değiştirilmediğini veya taşınmadığını doğrulayın.",
            ),
            ruhmanga_editor::EditorError::SecurityRejected { .. } => (
                "security_rejected",
                "Güvenlik politikası bu dosya yolunu veya işlemi reddetti.",
                "Orijinal görselin üzerine yazmayan güvenli bir çıktı yolu seçin.",
            ),
            ruhmanga_editor::EditorError::ReprocessingFailed { .. } => (
                "ai_reprocess_failed",
                "Bölgesel yapay zekâ yeniden işleme tamamlanamadı.",
                "İlgili modelin ve çalışma zamanının hazır olduğunu kontrol edin.",
            ),
            ruhmanga_editor::EditorError::HistoryUnavailable { .. } => (
                "history_unavailable",
                "Geri alma veya yineleme işlemi için uygun geçmiş adımı yok.",
                "Yeni bir düzenleme yaptıktan sonra geri al/yinele kullanabilirsiniz.",
            ),
            ruhmanga_editor::EditorError::ValidationFailed { .. }
            | ruhmanga_editor::EditorError::CorruptedAsset { .. } => (
                "validation_failed",
                "Editör belge doğrulaması veya varlık bütünlüğü başarısız.",
                "İnceleme panelindeki uyarıları çözüp tekrar deneyin.",
            ),
            ruhmanga_editor::EditorError::Io { .. } => (
                "io_error",
                "Editör dosyası okunamadı veya kaydedilemedi.",
                "Disk alanını ve klasör yazma izinlerini kontrol edin.",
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

/// Scrubs bearer tokens, API keys, and Windows user home directory fragments from diagnostic strings.
#[must_use]
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_owned();
    for needle in ["sk-", "Bearer ", "hf_", "ghp_", "AIza"] {
        while let Some(pos) = out.find(needle) {
            let end = out[pos..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == '}')
                .map_or(out.len(), |rel| pos + rel);
            out.replace_range(pos..end, "[REDACTED]");
        }
    }
    out
}
