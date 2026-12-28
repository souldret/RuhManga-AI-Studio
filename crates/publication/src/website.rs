//! Website integration architecture for `ruhmanga.net` (Phases AH–AM).
//!
//! IMPORTANT:
//! - No verified `ruhmanga.net` upload API documentation or credentials exist in this repository.
//! - Production mode therefore defaults honestly to `LocalExportOnlyAdapter` (`not_configured`).
//! - Endpoints are NEVER guessed or probed, TLS verification is NEVER disabled, and credentials
//!   are NEVER stored in plaintext SQLite, JSON, manifests, frontend stores, or logs.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ruhmanga_batch::generate_entity_id;
use ruhmanga_storage::rusqlite::{OptionalExtension, params};
use ruhmanga_storage::{StorageDatabase, StorageError, now_unix_ms};
use serde::{Deserialize, Serialize};

use crate::config::PUBLICATION_TARGET;
use crate::error::{PublicationError, PublicationResult};
use crate::types::{PublicationManifest, UploadReceipt};

/// Explicit operational state of website integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebsiteIntegrationMode {
    LocalExportOnly,
    ConfiguredVerifiedApi,
}

/// Capabilities reported by a website adapter (never fabricated).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteCapabilities {
    pub adapter_id: String,
    pub mode: WebsiteIntegrationMode,
    pub target_origin: String,
    pub configured: bool,
    pub supports_drafts: bool,
    pub supports_remote_verification: bool,
    pub supports_idempotency_key: bool,
    pub max_file_size_bytes: Option<u64>,
    pub max_parallel_uploads: usize,
    pub allowed_formats: Vec<String>,
    pub missing_requirements: Vec<String>,
}

/// Honest status surfaced to CLI and Desktop `Site Bağlantısı` tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteIntegrationStatus {
    pub target_site: String,
    pub mode: WebsiteIntegrationMode,
    pub status_label: String,
    pub configured: bool,
    pub api_documentation_verified: bool,
    pub credential_store_status: String,
    pub message: String,
    pub capabilities: WebsiteCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSeriesRef {
    pub remote_series_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteChapterRef {
    pub remote_chapter_id: String,
    pub chapter_label: String,
    pub exists_remotely: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDraftReceipt {
    pub remote_draft_id: String,
    pub status: String,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteVerificationResult {
    pub remote_draft_id: String,
    pub verified: bool,
    pub expected_images: usize,
    pub confirmed_images: usize,
    pub detail: String,
}

/// Upload security policy enforced before any network call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadSecurityPolicy {
    pub allowed_origin: String,
    pub require_https: bool,
    pub allow_cross_origin_redirects: bool,
    pub require_explicit_user_authorization: bool,
    pub draft_first_only: bool,
    pub max_parallel_uploads: usize,
    pub request_timeout_ms: u64,
    pub max_retries: u32,
}

impl Default for UploadSecurityPolicy {
    fn default() -> Self {
        Self {
            allowed_origin: format!("https://{PUBLICATION_TARGET}"),
            require_https: true,
            allow_cross_origin_redirects: false,
            require_explicit_user_authorization: true,
            draft_first_only: true,
            max_parallel_uploads: 2,
            request_timeout_ms: 30_000,
            max_retries: 2,
        }
    }
}

impl UploadSecurityPolicy {
    /// Validates a target URL against HTTPS and approved-origin rules.
    pub fn validate_url(&self, url: &str) -> PublicationResult<()> {
        let trimmed = url.trim();
        if self.require_https && !trimmed.starts_with("https://") {
            return Err(PublicationError::UploadRejected {
                code: "insecure_scheme".to_owned(),
                message: format!(
                    "upload URL must use HTTPS (TLS verification cannot be disabled); got `{}`",
                    redact_url_userinfo(trimmed)
                ),
            });
        }
        if !trimmed.starts_with(&self.allowed_origin) {
            return Err(PublicationError::UploadRejected {
                code: "origin_mismatch".to_owned(),
                message: format!(
                    "upload URL origin does not match approved origin `{}`",
                    self.allowed_origin
                ),
            });
        }
        Ok(())
    }
}

/// Persisted upload attempt metadata for duplicate-upload prevention & idempotency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadAttemptRecord {
    pub attempt_id: String,
    pub publication_id: String,
    pub target_series_identity: String,
    pub target_chapter_identity: String,
    pub package_checksum: String,
    pub request_identity: String,
    pub idempotency_key: Option<String>,
    pub remote_draft_identity: Option<String>,
    pub upload_status: String,
    pub last_confirmed_remote_state: Option<String>,
    pub error_code: Option<String>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

/// Redacts sensitive tokens/secrets so they never appear in logs, errors, or UI strings.
#[must_use]
pub fn redact_secret(secret: &str) -> String {
    if secret.is_empty() {
        return "<empty>".to_owned();
    }
    if secret.len() <= 8 {
        return "[REDACTED]".to_owned();
    }
    format!("[REDACTED:len={}]", secret.len())
}

/// Strips any embedded `user:pass@` from URLs before logging.
#[must_use]
pub fn redact_url_userinfo(url: &str) -> String {
    if let Some(scheme_end) = url.find("://") {
        let rest = &url[scheme_end + 3..];
        if let Some(at_pos) = rest.find('@') {
            let slash_pos = rest.find('/').unwrap_or(rest.len());
            if at_pos < slash_pos {
                return format!(
                    "{}://[REDACTED]@{}",
                    &url[..scheme_end],
                    &rest[at_pos + 1..]
                );
            }
        }
    }
    url.to_owned()
}

/// Safe credential storage abstraction (NO plaintext file/SQLite/JSON fallback permitted).
pub trait CredentialStore: Send + Sync {
    fn store_name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn store_token(&self, account: &str, token: &str) -> PublicationResult<()>;
    fn has_token(&self, account: &str) -> PublicationResult<bool>;
    fn delete_token(&self, account: &str) -> PublicationResult<()>;
}

/// Production default when OS credential backend is not configured/enabled: refuses plaintext fallback.
#[derive(Debug, Default)]
pub struct NoPlaintextCredentialStore;

impl CredentialStore for NoPlaintextCredentialStore {
    fn store_name(&self) -> &'static str {
        "os_credential_manager_unconfigured (plaintext fallback disabled)"
    }

    fn is_available(&self) -> bool {
        false
    }

    fn store_token(&self, _account: &str, _token: &str) -> PublicationResult<()> {
        Err(PublicationError::CredentialStoreUnavailable)
    }

    fn has_token(&self, _account: &str) -> PublicationResult<bool> {
        Ok(false)
    }

    fn delete_token(&self, _account: &str) -> PublicationResult<()> {
        Err(PublicationError::CredentialStoreUnavailable)
    }
}

/// Contract for a verified website integration adapter (Phase AI).
pub trait WebsiteAdapter: Send + Sync {
    fn adapter_id(&self) -> &'static str;
    fn get_capabilities(&self) -> WebsiteCapabilities;
    fn check_connection(&self) -> PublicationResult<WebsiteIntegrationStatus>;
    fn resolve_series(&self, series_title: &str) -> PublicationResult<RemoteSeriesRef>;
    fn resolve_chapter(
        &self,
        remote_series_id: &str,
        chapter_label: &str,
    ) -> PublicationResult<RemoteChapterRef>;
    fn validate_upload_requirements(&self, manifest: &PublicationManifest)
    -> PublicationResult<()>;
    fn prepare_draft(
        &self,
        remote_series_id: &str,
        chapter_label: &str,
        idempotency_key: &str,
    ) -> PublicationResult<RemoteDraftReceipt>;
    fn upload_images(
        &self,
        remote_draft_id: &str,
        manifest: &PublicationManifest,
        cancel_flag: &AtomicBool,
    ) -> PublicationResult<usize>;
    fn verify_remote_images(
        &self,
        remote_draft_id: &str,
        manifest: &PublicationManifest,
    ) -> PublicationResult<RemoteVerificationResult>;
    fn finalize_draft(
        &self,
        remote_draft_id: &str,
        explicit_publish: bool,
    ) -> PublicationResult<String>;
    fn get_remote_publication_status(&self, remote_draft_id: &str) -> PublicationResult<String>;
}

/// Production default adapter when no verified `ruhmanga.net` API contract is configured.
#[derive(Debug, Default)]
pub struct LocalExportOnlyAdapter;

impl LocalExportOnlyAdapter {
    #[must_use]
    pub fn missing_api_requirements() -> Vec<String> {
        vec![
            "Doğrulanmış ruhmanga.net resmi/özel bölüm yükleme API dokümantasyonu".to_owned(),
            "Seri ve bölüm kimliği çözümleme endpoint sözleşmesi (CMS/panel türü ve şeması)".to_owned(),
            "Kapsamı sınırlandırılmış API token kimlik doğrulama akışı ve OS Credential Manager entegrasyonu".to_owned(),
            "Taslak oluşturma (draft-first), görsel yükleme boyutu/format limitleri ve idempotency-key sözleşmesi".to_owned(),
            "Yükleme sonrası uzak görsel doğrulama (checksum/sayfa sayısı) endpoint sözleşmesi".to_owned(),
        ]
    }
}

impl WebsiteAdapter for LocalExportOnlyAdapter {
    fn adapter_id(&self) -> &'static str {
        "local_export_only"
    }

    fn get_capabilities(&self) -> WebsiteCapabilities {
        WebsiteCapabilities {
            adapter_id: self.adapter_id().to_owned(),
            mode: WebsiteIntegrationMode::LocalExportOnly,
            target_origin: format!("https://{PUBLICATION_TARGET}"),
            configured: false,
            supports_drafts: false,
            supports_remote_verification: false,
            supports_idempotency_key: false,
            max_file_size_bytes: None,
            max_parallel_uploads: 0,
            allowed_formats: vec!["webp".to_owned(), "png".to_owned(), "jpeg".to_owned()],
            missing_requirements: Self::missing_api_requirements(),
        }
    }

    fn check_connection(&self) -> PublicationResult<WebsiteIntegrationStatus> {
        Ok(WebsiteIntegrationStatus {
            target_site: format!("https://{PUBLICATION_TARGET}"),
            mode: WebsiteIntegrationMode::LocalExportOnly,
            status_label: "Yapılandırılmadı — Yalnızca Yerel Dışa Aktarma".to_owned(),
            configured: false,
            api_documentation_verified: false,
            credential_store_status: NoPlaintextCredentialStore.store_name().to_owned(),
            message: "ruhmanga.net için doğrulanmış bir yükleme API sözleşmesi mevcut değil. Tüm yayın paketleri çevrimdışı olarak yerel klasör ve doğrulanmış ZIP halinde güvenle hazırlanır.".to_owned(),
            capabilities: self.get_capabilities(),
        })
    }

    fn resolve_series(&self, _series_title: &str) -> PublicationResult<RemoteSeriesRef> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn resolve_chapter(
        &self,
        _remote_series_id: &str,
        _chapter_label: &str,
    ) -> PublicationResult<RemoteChapterRef> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn validate_upload_requirements(
        &self,
        _manifest: &PublicationManifest,
    ) -> PublicationResult<()> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn prepare_draft(
        &self,
        _remote_series_id: &str,
        _chapter_label: &str,
        _idempotency_key: &str,
    ) -> PublicationResult<RemoteDraftReceipt> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn upload_images(
        &self,
        _remote_draft_id: &str,
        _manifest: &PublicationManifest,
        _cancel_flag: &AtomicBool,
    ) -> PublicationResult<usize> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn verify_remote_images(
        &self,
        _remote_draft_id: &str,
        _manifest: &PublicationManifest,
    ) -> PublicationResult<RemoteVerificationResult> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn finalize_draft(
        &self,
        _remote_draft_id: &str,
        _explicit_publish: bool,
    ) -> PublicationResult<String> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }

    fn get_remote_publication_status(&self, _remote_draft_id: &str) -> PublicationResult<String> {
        Err(PublicationError::WebsiteNotConfigured {
            detail: "no verified ruhmanga.net API configured (LocalExportOnly mode)".to_owned(),
        })
    }
}

// ---------------------------------------------------------------------------
// Upload attempt persistence & idempotent draft-first workflow
// ---------------------------------------------------------------------------

pub fn save_upload_attempt(
    db: &StorageDatabase,
    attempt: &UploadAttemptRecord,
) -> PublicationResult<()> {
    db.with_transaction_generic::<(), PublicationError, _>(|tx| {
        tx.execute(
            "INSERT INTO publication_upload_attempts
             (attempt_id, publication_id, target_series_identity, target_chapter_identity,
              package_checksum, request_identity, idempotency_key, remote_draft_identity,
              upload_status, last_confirmed_remote_state, error_code, created_unix_ms, updated_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(attempt_id) DO UPDATE SET
               remote_draft_identity = excluded.remote_draft_identity,
               upload_status = excluded.upload_status,
               last_confirmed_remote_state = excluded.last_confirmed_remote_state,
               error_code = excluded.error_code,
               updated_unix_ms = excluded.updated_unix_ms",
            params![
                attempt.attempt_id,
                attempt.publication_id,
                attempt.target_series_identity,
                attempt.target_chapter_identity,
                attempt.package_checksum,
                attempt.request_identity,
                attempt.idempotency_key,
                attempt.remote_draft_identity,
                attempt.upload_status,
                attempt.last_confirmed_remote_state,
                attempt.error_code,
                attempt.created_unix_ms as i64,
                attempt.updated_unix_ms as i64,
            ],
        )
        .map_err(|e| PublicationError::Storage(StorageError::from_rusqlite(e)))?;
        Ok(())
    })
}

pub fn find_existing_upload_attempt(
    db: &StorageDatabase,
    publication_id: &str,
    package_checksum: &str,
) -> PublicationResult<Option<UploadAttemptRecord>> {
    db.with_conn(|conn| {
        conn.query_row(
            "SELECT attempt_id, publication_id, target_series_identity, target_chapter_identity,
                    package_checksum, request_identity, idempotency_key, remote_draft_identity,
                    upload_status, last_confirmed_remote_state, error_code, created_unix_ms, updated_unix_ms
             FROM publication_upload_attempts
             WHERE publication_id = ?1 AND package_checksum = ?2
             ORDER BY created_unix_ms DESC LIMIT 1",
            params![publication_id, package_checksum],
            |row| {
                Ok(UploadAttemptRecord {
                    attempt_id: row.get(0)?,
                    publication_id: row.get(1)?,
                    target_series_identity: row.get(2)?,
                    target_chapter_identity: row.get(3)?,
                    package_checksum: row.get(4)?,
                    request_identity: row.get(5)?,
                    idempotency_key: row.get(6)?,
                    remote_draft_identity: row.get(7)?,
                    upload_status: row.get(8)?,
                    last_confirmed_remote_state: row.get(9)?,
                    error_code: row.get(10)?,
                    created_unix_ms: row.get::<_, i64>(11)?.max(0) as u64,
                    updated_unix_ms: row.get::<_, i64>(12)?.max(0) as u64,
                })
            },
        )
        .optional()
        .map_err(StorageError::from_rusqlite)
    })
    .map_err(PublicationError::from)
}

/// Runs a safe, draft-first, idempotent upload through a supplied `WebsiteAdapter`.
///
/// Requires explicit user authorization and persists attempt metadata before touching the adapter.
pub fn execute_draft_first_upload(
    db: &StorageDatabase,
    adapter: &dyn WebsiteAdapter,
    manifest: &PublicationManifest,
    user_authorized: bool,
    explicit_publish: bool,
    cancel_flag: &AtomicBool,
) -> PublicationResult<UploadReceipt> {
    if !user_authorized {
        return Err(PublicationError::UploadRejected {
            code: "unauthorized".to_owned(),
            message: "remote upload requires explicit user authorization".to_owned(),
        });
    }
    if cancel_flag.load(Ordering::SeqCst) {
        return Err(PublicationError::Cancelled);
    }

    let caps = adapter.get_capabilities();
    if !caps.configured || caps.mode == WebsiteIntegrationMode::LocalExportOnly {
        return Err(PublicationError::WebsiteNotConfigured {
            detail: "active adapter is LocalExportOnly; remote upload is disabled".to_owned(),
        });
    }

    let pkg_checksum = manifest
        .archive
        .as_ref()
        .map(|a| a.sha256.clone())
        .unwrap_or_else(|| manifest.plan_fingerprint.clone());

    // Duplicate upload protection: check previous confirmed upload attempt for identical package.
    if let Some(prev) = find_existing_upload_attempt(db, &manifest.publication_id, &pkg_checksum)?
        && matches!(
            prev.upload_status.as_str(),
            "uploaded_as_draft" | "published"
        )
    {
        return Err(PublicationError::UploadRejected {
            code: "duplicate_upload".to_owned(),
            message: format!(
                "publication `{}` with checksum `{}` was already uploaded (remote draft {:?}, state {:?})",
                manifest.publication_id,
                &pkg_checksum[..pkg_checksum.len().min(12)],
                prev.remote_draft_identity,
                prev.last_confirmed_remote_state
            ),
        });
    }

    adapter.validate_upload_requirements(manifest)?;
    let series_title = manifest.series_title.as_deref().unwrap_or("Series");
    let remote_series = adapter.resolve_series(series_title)?;
    let _remote_chapter =
        adapter.resolve_chapter(&remote_series.remote_series_id, &manifest.chapter_label)?;

    let attempt_id = generate_entity_id("upl");
    let request_identity = generate_entity_id("req");
    let idempotency_key = format!(
        "pub:{}:{}",
        manifest.publication_id,
        &pkg_checksum[..pkg_checksum.len().min(16)]
    );
    let now = now_unix_ms();

    let mut attempt = UploadAttemptRecord {
        attempt_id: attempt_id.clone(),
        publication_id: manifest.publication_id.clone(),
        target_series_identity: remote_series.remote_series_id.clone(),
        target_chapter_identity: manifest.chapter_label.clone(),
        package_checksum: pkg_checksum,
        request_identity,
        idempotency_key: Some(idempotency_key.clone()),
        remote_draft_identity: None,
        upload_status: "pending".to_owned(),
        last_confirmed_remote_state: None,
        error_code: None,
        created_unix_ms: now,
        updated_unix_ms: now,
    };
    save_upload_attempt(db, &attempt)?;

    let draft = match adapter.prepare_draft(
        &remote_series.remote_series_id,
        &manifest.chapter_label,
        &idempotency_key,
    ) {
        Ok(d) => d,
        Err(e) => {
            attempt.upload_status = "failed".to_owned();
            attempt.error_code = Some("prepare_draft_failed".to_owned());
            attempt.updated_unix_ms = now_unix_ms();
            let _ = save_upload_attempt(db, &attempt);
            return Err(e);
        }
    };

    attempt.remote_draft_identity = Some(draft.remote_draft_id.clone());
    attempt.upload_status = "uploading".to_owned();
    attempt.last_confirmed_remote_state = Some(draft.status.clone());
    attempt.updated_unix_ms = now_unix_ms();
    save_upload_attempt(db, &attempt)?;

    if let Err(e) = adapter.upload_images(&draft.remote_draft_id, manifest, cancel_flag) {
        attempt.upload_status = if e.is_cancelled() {
            "cancelled".to_owned()
        } else {
            "failed".to_owned()
        };
        attempt.error_code = Some("upload_images_failed".to_owned());
        attempt.updated_unix_ms = now_unix_ms();
        let _ = save_upload_attempt(db, &attempt);
        return Err(e);
    }

    let verify = adapter.verify_remote_images(&draft.remote_draft_id, manifest)?;
    if !verify.verified {
        attempt.upload_status = "failed".to_owned();
        attempt.error_code = Some("remote_verification_failed".to_owned());
        attempt.updated_unix_ms = now_unix_ms();
        let _ = save_upload_attempt(db, &attempt);
        return Err(PublicationError::UploadRejected {
            code: "remote_verification_failed".to_owned(),
            message: verify.detail,
        });
    }

    let final_state = adapter.finalize_draft(&draft.remote_draft_id, explicit_publish)?;
    attempt.upload_status = if explicit_publish {
        "published".to_owned()
    } else {
        "uploaded_as_draft".to_owned()
    };
    attempt.last_confirmed_remote_state = Some(final_state.clone());
    attempt.updated_unix_ms = now_unix_ms();
    save_upload_attempt(db, &attempt)?;

    Ok(UploadReceipt {
        adapter_id: adapter.adapter_id().to_owned(),
        remote_draft_id: draft.remote_draft_id,
        remote_status: final_state,
        upload_attempt_id: attempt_id,
        verified_unix_ms: now_unix_ms(),
    })
}

/// Isolated test-only mock adapter (NEVER registered in production or claimed as `ruhmanga.net`).
pub mod mock_testing {
    use super::*;

    #[derive(Debug, Clone, Default)]
    pub struct MockAdapterBehavior {
        pub fail_auth: bool,
        pub simulate_timeout: bool,
        pub fail_remote_verify: bool,
        pub invalid_remote_response: bool,
    }

    #[derive(Debug, Default)]
    pub struct MockWebsiteAdapter {
        pub behavior: MockAdapterBehavior,
        drafts: Arc<Mutex<BTreeMap<String, (String, usize)>>>,
    }

    impl MockWebsiteAdapter {
        #[must_use]
        pub fn new(behavior: MockAdapterBehavior) -> Self {
            Self {
                behavior,
                drafts: Arc::new(Mutex::new(BTreeMap::new())),
            }
        }
    }

    impl WebsiteAdapter for MockWebsiteAdapter {
        fn adapter_id(&self) -> &'static str {
            "isolated_test_mock_adapter"
        }

        fn get_capabilities(&self) -> WebsiteCapabilities {
            WebsiteCapabilities {
                adapter_id: self.adapter_id().to_owned(),
                mode: WebsiteIntegrationMode::ConfiguredVerifiedApi,
                target_origin: "https://mock.local.test".to_owned(),
                configured: true,
                supports_drafts: true,
                supports_remote_verification: true,
                supports_idempotency_key: true,
                max_file_size_bytes: Some(25 * 1024 * 1024),
                max_parallel_uploads: 2,
                allowed_formats: vec!["webp".to_owned(), "png".to_owned(), "jpeg".to_owned()],
                missing_requirements: Vec::new(),
            }
        }

        fn check_connection(&self) -> PublicationResult<WebsiteIntegrationStatus> {
            if self.behavior.fail_auth {
                return Err(PublicationError::UploadRejected {
                    code: "auth_failed".to_owned(),
                    message: "mock authentication rejected (401)".to_owned(),
                });
            }
            Ok(WebsiteIntegrationStatus {
                target_site: "https://mock.local.test".to_owned(),
                mode: WebsiteIntegrationMode::ConfiguredVerifiedApi,
                status_label: "TEST-ONLY MOCK ADAPTER".to_owned(),
                configured: true,
                api_documentation_verified: false,
                credential_store_status: "test_only_ephemeral".to_owned(),
                message: "Isolated test-only mock adapter; NOT real ruhmanga.net.".to_owned(),
                capabilities: self.get_capabilities(),
            })
        }

        fn resolve_series(&self, series_title: &str) -> PublicationResult<RemoteSeriesRef> {
            if self.behavior.fail_auth {
                return Err(PublicationError::UploadRejected {
                    code: "auth_failed".to_owned(),
                    message: "mock auth rejected".to_owned(),
                });
            }
            Ok(RemoteSeriesRef {
                remote_series_id: "mock-series-1".to_owned(),
                title: series_title.to_owned(),
            })
        }

        fn resolve_chapter(
            &self,
            _remote_series_id: &str,
            chapter_label: &str,
        ) -> PublicationResult<RemoteChapterRef> {
            Ok(RemoteChapterRef {
                remote_chapter_id: "mock-ch-1".to_owned(),
                chapter_label: chapter_label.to_owned(),
                exists_remotely: false,
            })
        }

        fn validate_upload_requirements(
            &self,
            manifest: &PublicationManifest,
        ) -> PublicationResult<()> {
            if manifest.pages.is_empty() {
                return Err(PublicationError::ValidationFailed {
                    detail: "cannot upload empty chapter".to_owned(),
                });
            }
            Ok(())
        }

        fn prepare_draft(
            &self,
            _remote_series_id: &str,
            _chapter_label: &str,
            idempotency_key: &str,
        ) -> PublicationResult<RemoteDraftReceipt> {
            if self.behavior.simulate_timeout {
                return Err(PublicationError::UploadRejected {
                    code: "timeout".to_owned(),
                    message: "mock remote request timed out".to_owned(),
                });
            }
            if self.behavior.invalid_remote_response {
                return Err(PublicationError::UploadRejected {
                    code: "invalid_remote_response".to_owned(),
                    message: "mock remote returned malformed payload".to_owned(),
                });
            }
            let draft_id = format!("mock-draft-{idempotency_key}");
            if let Ok(mut guard) = self.drafts.lock() {
                guard
                    .entry(draft_id.clone())
                    .or_insert_with(|| ("draft".to_owned(), 0));
            }
            Ok(RemoteDraftReceipt {
                remote_draft_id: draft_id,
                status: "draft".to_owned(),
                idempotency_key: idempotency_key.to_owned(),
            })
        }

        fn upload_images(
            &self,
            remote_draft_id: &str,
            manifest: &PublicationManifest,
            cancel_flag: &AtomicBool,
        ) -> PublicationResult<usize> {
            let mut uploaded = 0usize;
            for _page in &manifest.pages {
                if cancel_flag.load(Ordering::SeqCst) {
                    return Err(PublicationError::Cancelled);
                }
                uploaded += 1;
            }
            if let Ok(mut guard) = self.drafts.lock()
                && let Some(entry) = guard.get_mut(remote_draft_id)
            {
                entry.1 = uploaded;
            }
            Ok(uploaded)
        }

        fn verify_remote_images(
            &self,
            remote_draft_id: &str,
            manifest: &PublicationManifest,
        ) -> PublicationResult<RemoteVerificationResult> {
            if self.behavior.fail_remote_verify {
                return Ok(RemoteVerificationResult {
                    remote_draft_id: remote_draft_id.to_owned(),
                    verified: false,
                    expected_images: manifest.pages.len(),
                    confirmed_images: 0,
                    detail: "mock remote checksum verification mismatch".to_owned(),
                });
            }
            let confirmed = self
                .drafts
                .lock()
                .ok()
                .and_then(|g| g.get(remote_draft_id).map(|v| v.1))
                .unwrap_or(0);
            Ok(RemoteVerificationResult {
                remote_draft_id: remote_draft_id.to_owned(),
                verified: confirmed == manifest.pages.len(),
                expected_images: manifest.pages.len(),
                confirmed_images: confirmed,
                detail: "mock verified".to_owned(),
            })
        }

        fn finalize_draft(
            &self,
            remote_draft_id: &str,
            explicit_publish: bool,
        ) -> PublicationResult<String> {
            let state = if explicit_publish {
                "published"
            } else {
                "draft"
            };
            if let Ok(mut guard) = self.drafts.lock()
                && let Some(entry) = guard.get_mut(remote_draft_id)
            {
                entry.0 = state.to_owned();
            }
            Ok(state.to_owned())
        }

        fn get_remote_publication_status(
            &self,
            remote_draft_id: &str,
        ) -> PublicationResult<String> {
            let state = self
                .drafts
                .lock()
                .ok()
                .and_then(|g| g.get(remote_draft_id).map(|v| v.0.clone()))
                .unwrap_or_else(|| "unknown".to_owned());
            Ok(state)
        }
    }
}
