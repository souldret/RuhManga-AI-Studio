//! Controlled HTTPS model downloader with streaming disk writes, SHA-256 verification
//! prior to publication, temporary-file cleanup, and existing-verified-file preservation.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tracing::{info, warn};
use ureq::Agent;
use ureq::tls::{TlsConfig, TlsProvider};

use crate::error::{ModelError, ModelResult};
use crate::manifest::{ModelFileSpec, ModelManifest};
use crate::storage::{ModelStatus, ModelStorage};
use crate::verification::{bytes_to_lower_hex, reject_pointer_or_html_header};

const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const HEADER_SNIFF_BYTES: usize = 512;

/// Progress snapshot emitted while streaming a model file to disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Download policy and safety bounds.
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub connect_timeout: Duration,
    pub response_timeout: Duration,
    pub read_timeout: Duration,
    pub max_redirects: u32,
    /// Hard upper bound on any single downloaded file (default: 4 GiB).
    pub max_download_bytes: u64,
    /// Re-download even if a verified local copy already exists.
    pub force: bool,
    /// Production downloads MUST enforce HTTPS; loopback HTTP may only be enabled in tests.
    pub https_only: bool,
    /// Optional cooperative cancellation flag polled between chunks.
    pub cancel_flag: Option<Arc<AtomicBool>>,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(20),
            response_timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(120),
            max_redirects: 10,
            max_download_bytes: 16 * 1024 * 1024 * 1024,
            force: false,
            https_only: true,
            cancel_flag: None,
        }
    }
}

/// Summary returned after downloading and verifying a model bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadReport {
    pub model_id: String,
    pub revision: String,
    pub primary_path: PathBuf,
    pub total_bytes: u64,
    pub already_verified: bool,
}

/// Downloads all registered files of `manifest` into `storage`, verifies exact size and
/// SHA-256 on temporary files, and only publishes into final model paths upon full verification.
///
/// An existing verified model file is NEVER overwritten if a download fails, truncates,
/// or fails SHA-256 validation.
pub fn download_model<F>(
    manifest: &ModelManifest,
    storage: &ModelStorage,
    options: &DownloadOptions,
    mut on_progress: F,
) -> ModelResult<DownloadReport>
where
    F: FnMut(&str, DownloadProgress),
{
    manifest.validate()?;

    if !options.force && storage.inspect_status(manifest) == ModelStatus::Verified {
        let primary_path = storage.primary_model_path(manifest)?;
        return Ok(DownloadReport {
            model_id: manifest.model_id.clone(),
            revision: manifest.revision.clone(),
            primary_path,
            total_bytes: manifest.total_expected_bytes()?,
            already_verified: true,
        });
    }

    let _root = storage.ensure_root()?;
    let model_dir = storage.model_dir(&manifest.model_id)?;
    if !model_dir.exists() {
        std::fs::create_dir_all(&model_dir).map_err(|err| ModelError::io(&model_dir, err))?;
    }

    let agent = build_http_agent(options);
    let mut staged_pairs: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(manifest.files.len());

    let stage_result = (|| -> ModelResult<()> {
        for file_spec in &manifest.files {
            let final_path = storage.resolve_file_path(&manifest.model_id, &file_spec.filename)?;
            let temp_path = make_part_path(&model_dir, &file_spec.filename);
            download_and_verify_single_file(
                &agent,
                &manifest.model_id,
                file_spec,
                &temp_path,
                options,
                &mut on_progress,
            )?;
            staged_pairs.push((temp_path, final_path));
        }
        Ok(())
    })();

    if let Err(err) = stage_result {
        for (tmp, _) in &staged_pairs {
            let _ = std::fs::remove_file(tmp);
        }
        return Err(err);
    }

    for (temp_path, final_path) in staged_pairs {
        if let Err(err) = publish_verified_temp_file(&temp_path, &final_path) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }
    }

    storage.write_verified_receipt_for_manifest(manifest)?;
    let primary_path = storage.primary_model_path(manifest)?;

    info!(
        model_id = %manifest.model_id,
        revision = %manifest.revision,
        total_bytes = manifest.total_expected_bytes()?,
        "model downloaded and SHA-256 verified"
    );

    Ok(DownloadReport {
        model_id: manifest.model_id.clone(),
        revision: manifest.revision.clone(),
        primary_path,
        total_bytes: manifest.total_expected_bytes()?,
        already_verified: false,
    })
}

fn build_http_agent(options: &DownloadOptions) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .disable_verification(false)
        .build();

    Agent::config_builder()
        .tls_config(tls)
        .https_only(options.https_only)
        .max_redirects(options.max_redirects)
        .http_status_as_error(false)
        .timeout_connect(Some(options.connect_timeout))
        .timeout_recv_response(Some(options.response_timeout))
        .timeout_per_read(Some(options.read_timeout))
        .build()
        .into()
}

fn download_and_verify_single_file<F>(
    agent: &Agent,
    model_id: &str,
    file_spec: &ModelFileSpec,
    temp_path: &Path,
    options: &DownloadOptions,
    on_progress: &mut F,
) -> ModelResult<()>
where
    F: FnMut(&str, DownloadProgress),
{
    if options.https_only && !file_spec.source_url.starts_with("https://") {
        return Err(ModelError::DownloadFailed {
            url: file_spec.source_url.clone(),
            reason: "only HTTPS URLs are permitted for model downloads".to_owned(),
        });
    }

    if file_spec.file_size_bytes > options.max_download_bytes {
        return Err(ModelError::DownloadOversized {
            filename: file_spec.filename.clone(),
            max_bytes: options.max_download_bytes,
        });
    }

    let mut response = agent
        .get(&file_spec.source_url)
        .header("User-Agent", "RuhManga-AI-Studio/0.1")
        .call()
        .map_err(|err| ModelError::DownloadFailed {
            url: file_spec.source_url.clone(),
            reason: err.to_string(),
        })?;

    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(ModelError::HttpStatus {
            url: file_spec.source_url.clone(),
            status,
        });
    }

    if let Some(content_len) = response.body().content_length() {
        if content_len > options.max_download_bytes {
            return Err(ModelError::DownloadOversized {
                filename: file_spec.filename.clone(),
                max_bytes: options.max_download_bytes,
            });
        }
        if content_len != file_spec.file_size_bytes {
            return Err(ModelError::SizeMismatch {
                model_id: model_id.to_owned(),
                filename: file_spec.filename.clone(),
                expected: file_spec.file_size_bytes,
                actual: content_len,
            });
        }
    }

    let stream_res = (|| -> ModelResult<(String, u64)> {
        let file = File::create(temp_path).map_err(|err| ModelError::io(temp_path, err))?;
        let mut writer = BufWriter::with_capacity(DOWNLOAD_CHUNK_BYTES, file);
        let mut reader = response.body_mut().as_reader();
        let mut hasher = Sha256::new();
        let mut buf = [0_u8; DOWNLOAD_CHUNK_BYTES];
        let mut header_buf = Vec::with_capacity(HEADER_SNIFF_BYTES);
        let mut downloaded = 0_u64;
        let max_allowed = options.max_download_bytes.min(file_spec.file_size_bytes);

        loop {
            if let Some(ref flag) = options.cancel_flag
                && flag.load(Ordering::Relaxed)
            {
                return Err(ModelError::DownloadCancelled {
                    model_id: model_id.to_owned(),
                });
            }
            let n = reader
                .read(&mut buf)
                .map_err(|err| ModelError::DownloadFailed {
                    url: file_spec.source_url.clone(),
                    reason: format!("stream read failed after {downloaded} bytes: {err}"),
                })?;
            if n == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > max_allowed {
                return Err(ModelError::DownloadOversized {
                    filename: file_spec.filename.clone(),
                    max_bytes: max_allowed,
                });
            }
            if header_buf.len() < HEADER_SNIFF_BYTES {
                let take = (HEADER_SNIFF_BYTES - header_buf.len()).min(n);
                header_buf.extend_from_slice(&buf[..take]);
            }
            hasher.update(&buf[..n]);
            writer
                .write_all(&buf[..n])
                .map_err(|err| ModelError::io(temp_path, err))?;
            on_progress(
                &file_spec.filename,
                DownloadProgress {
                    downloaded_bytes: downloaded,
                    total_bytes: file_spec.file_size_bytes,
                },
            );
        }

        writer
            .flush()
            .map_err(|err| ModelError::io(temp_path, err))?;
        let inner = writer
            .into_inner()
            .map_err(|err| ModelError::io(temp_path, err.into_error()))?;
        inner
            .sync_all()
            .map_err(|err| ModelError::io(temp_path, err))?;

        reject_pointer_or_html_header(temp_path, &header_buf)?;
        Ok((bytes_to_lower_hex(&hasher.finalize()), downloaded))
    })();

    let (actual_sha256, actual_bytes) = match stream_res {
        Ok(v) => v,
        Err(err) => {
            let _ = std::fs::remove_file(temp_path);
            return Err(err);
        }
    };

    if actual_bytes != file_spec.file_size_bytes {
        let _ = std::fs::remove_file(temp_path);
        return Err(ModelError::SizeMismatch {
            model_id: model_id.to_owned(),
            filename: file_spec.filename.clone(),
            expected: file_spec.file_size_bytes,
            actual: actual_bytes,
        });
    }

    let expected_lower = file_spec.sha256.to_ascii_lowercase();
    if actual_sha256 != expected_lower {
        warn!(
            model_id = %model_id,
            filename = %file_spec.filename,
            "downloaded model failed SHA-256 verification; deleting temporary file"
        );
        let _ = std::fs::remove_file(temp_path);
        return Err(ModelError::HashMismatch {
            model_id: model_id.to_owned(),
            filename: file_spec.filename.clone(),
            expected: expected_lower,
            actual: actual_sha256,
        });
    }

    Ok(())
}

fn publish_verified_temp_file(temp_path: &Path, final_path: &Path) -> ModelResult<()> {
    if !final_path.exists() {
        return std::fs::rename(temp_path, final_path)
            .map_err(|err| ModelError::io(final_path, err));
    }

    let parent = final_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let backup = make_part_path(parent, "backup");
    std::fs::rename(final_path, &backup).map_err(|err| ModelError::io(final_path, err))?;
    match std::fs::rename(temp_path, final_path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::rename(&backup, final_path);
            Err(ModelError::io(final_path, err))
        }
    }
}

fn make_part_path(dir: &Path, filename: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dir.join(format!(
        ".{filename}.ruhmanga_download_part_{}_{nanos}",
        std::process::id()
    ))
}
