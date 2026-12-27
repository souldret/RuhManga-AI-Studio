//! Safe ZIP/CBZ archive inspection and bounded pre-extraction into the controlled staging workspace.
//!
//! Archive content is untrusted input. Every entry is validated before extraction:
//! path traversal, absolute/UNC/drive/ADS paths, reserved Windows names, trailing dots/spaces,
//! invalid/control characters, symlinks/special files, encrypted entries, unsupported compression,
//! duplicate/case-insensitive/Unicode-normalization collisions, entry count, declared sizes,
//! compression ratio, actual bytes read/written, CRC32 authentication, and image content validation.
//!
//! Files are never extracted using archive-provided names: accepted images are stored under
//! generated internal filenames (`e00001.png`) inside the staging workspace, while original entry
//! names are retained strictly as manifest metadata.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use zip::CompressionMethod;
use zip::ZipArchive;

use crate::config::ArchiveLimits;
use crate::error::{BatchError, BatchResult};
use crate::ordering::is_reserved_windows_name;
use crate::util::{bytes_to_hex, sha256_file_capped};

const RATIO_MIN_THRESHOLD_BYTES: u64 = 1024 * 1024;
const MAX_PATH_DEPTH_HARD: usize = 32;

/// Classification of a central-directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveEntryKind {
    Image,
    Directory,
    IgnoredSystemFile,
    NestedArchiveIgnored,
    UnsupportedFile,
}

/// Validated metadata for one archive entry (central directory fields are untrusted claims).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArchiveEntryMetadata {
    pub index: usize,
    pub original_name: String,
    pub normalized_name: String,
    pub internal_name: Option<String>,
    pub kind: ArchiveEntryKind,
    pub encrypted: bool,
    pub is_symlink: bool,
    pub compression: String,
    pub compressed_size: u64,
    pub declared_uncompressed_size: u64,
}

/// Complete inspection metadata of an archive before extraction.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArchiveInspection {
    pub archive_path: String,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub sha256: String,
    pub entries: Vec<ArchiveEntryMetadata>,
    pub image_entry_count: usize,
    pub total_declared_image_bytes: u64,
    pub ignored_system_files: usize,
    pub unsupported_files: usize,
    pub nested_archives_ignored: usize,
}

/// A validated image entry extracted into the staging workspace under a generated internal name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExtractedArchiveEntry {
    pub index: usize,
    pub original_name: String,
    pub display_name: String,
    pub internal_name: String,
    pub relative_path: String,
    pub extracted_path: String,
    pub compressed_size: u64,
    pub extracted_bytes: u64,
    pub declared_uncompressed_size: u64,
    pub sha256: String,
}

/// Full extraction result for one archive.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExtractedArchive {
    pub inspection: ArchiveInspection,
    pub entries: Vec<ExtractedArchiveEntry>,
    pub total_extracted_bytes: u64,
}

/// Normalized validated path components of an archive entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedArchivePath {
    pub normalized: String,
    pub components: Vec<String>,
    pub depth: usize,
}

/// Returns true when an extension is a supported manga page image format.
#[must_use]
pub fn is_supported_image_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp"
    )
}

/// Extracts the lowercased extension (without dot) of a filename; `None` when absent/invalid.
#[must_use]
pub fn lowercase_extension(name: &str) -> Option<String> {
    let base = name.replace('\\', "/");
    let file = base.rsplit('/').next().unwrap_or(&base);
    let (_, ext) = file.rsplit_once('.')?;
    if ext.is_empty() || ext.len() > 16 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Returns true when an entry path is a system/hidden junk file that must be filtered.
#[must_use]
pub fn is_ignored_system_entry(normalized: &str) -> bool {
    let lower = normalized.to_ascii_lowercase();
    let mut parts = lower.split('/').peekable();
    while let Some(part) = parts.next() {
        if part == "__macosx" {
            return true;
        }
        let remaining = parts.peek().is_none();
        if remaining
            && (part == ".ds_store"
                || part == "thumbs.db"
                || part == "desktop.ini"
                || part.starts_with("._")
                || part.starts_with('.')
                || part.ends_with('~')
                || part.ends_with(".tmp")
                || part.ends_with(".bak"))
        {
            return true;
        }
    }
    false
}

/// Returns true for nested archives that are intentionally NOT extracted.
#[must_use]
pub fn is_nested_archive_name(name: &str) -> bool {
    let ext = lowercase_extension(name).unwrap_or_default();
    matches!(
        ext.as_str(),
        "zip" | "cbz" | "rar" | "cbr" | "7z" | "tar" | "gz" | "bz2" | "xz"
    )
}

/// Validates an untrusted archive entry name and converts it to '/' separated NFC components.
pub fn validate_archive_entry_path(
    raw: &str,
    limits: &ArchiveLimits,
) -> BatchResult<NormalizedArchivePath> {
    let reject = |reason: &str| -> BatchError {
        BatchError::UnsafeArchiveEntry {
            entry: raw.chars().take(120).collect(),
            reason: reason.to_owned(),
        }
    };
    if raw.is_empty() {
        return Err(reject("empty entry name"));
    }
    if raw.contains('\0') {
        return Err(reject("embedded NUL character"));
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err(reject("control character in filename"));
    }
    // Normalize Windows separators for validation; traversal/absolute checks treat both identically.
    let replaced = raw.replace('\\', "/");
    let trimmed_trailing = replaced.trim_end_matches('/');
    if trimmed_trailing.is_empty() {
        return Err(reject("empty path after trimming separators"));
    }
    if replaced.starts_with('/') {
        return Err(reject("absolute or UNC path"));
    }
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(reject("Windows drive-qualified path"));
    }
    // Drive-relative (`C:foo`) and ADS (`file:stream`) both contain ':'.
    if replaced.contains(':') {
        return Err(reject("colon/drive-relative/ADS path"));
    }
    let normalized_full: String = replaced.nfc().collect();
    let trimmed: &str = normalized_full.trim_end_matches('/');
    let mut components = Vec::new();
    for comp in trimmed.split('/') {
        if comp.is_empty() {
            return Err(reject("empty path component"));
        }
        if comp == "." || comp == ".." {
            return Err(reject("path traversal component"));
        }
        if comp.ends_with('.') || comp.ends_with(' ') {
            return Err(reject("trailing dot or space in component"));
        }
        if comp
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(reject("invalid Windows filename character"));
        }
        if is_reserved_windows_name(comp) {
            return Err(reject("reserved Windows device name"));
        }
        let comp_chars = comp.chars().count();
        if comp_chars > 200 {
            return Err(reject("component excessively long"));
        }
        components.push(comp.to_owned());
    }
    let total_chars = normalized_full.trim_end_matches('/').chars().count();
    if total_chars > limits.max_entry_name_chars {
        return Err(reject("entry path exceeds maximum length"));
    }
    if components.len() > limits.max_path_depth.min(MAX_PATH_DEPTH_HARD) {
        return Err(reject("entry path exceeds maximum depth"));
    }
    let normalized = components.join("/");
    Ok(NormalizedArchivePath {
        normalized,
        depth: components.len(),
        components,
    })
}

/// Inspects a ZIP/CBZ central directory and enforces all structural/security limits without
/// extracting any bytes. Used for validation and tests.
pub fn inspect_archive(
    archive_path: &Path,
    limits: &ArchiveLimits,
) -> BatchResult<ArchiveInspection> {
    limits.validate()?;
    let meta = fs::metadata(archive_path).map_err(|e| BatchError::io(archive_path, &e))?;
    if !meta.is_file() {
        return Err(BatchError::ArchiveRejected {
            detail: format!("`{}` is not a regular file", archive_path.display()),
        });
    }
    if meta.len() > limits.max_archive_file_size_bytes {
        return Err(BatchError::ArchiveLimitExceeded {
            limit: "max_archive_file_size_bytes".to_owned(),
            detail: format!(
                "archive size {} exceeds limit {}",
                meta.len(),
                limits.max_archive_file_size_bytes
            ),
        });
    }
    let (sha256, file_size_bytes) =
        sha256_file_capped(archive_path, Some(limits.max_archive_file_size_bytes))?;
    let file = File::open(archive_path).map_err(|e| BatchError::io(archive_path, &e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| BatchError::ArchiveRejected {
        detail: format!("not a valid ZIP/CBZ archive: {e}"),
    })?;
    let len = archive.len();
    if len == 0 {
        return Err(BatchError::ArchiveRejected {
            detail: "archive is empty (0 entries)".to_owned(),
        });
    }
    if len > limits.max_entries {
        return Err(BatchError::ArchiveLimitExceeded {
            limit: "max_entries".to_owned(),
            detail: format!(
                "archive contains {len} entries (maximum {})",
                limits.max_entries
            ),
        });
    }

    let mut entries = Vec::with_capacity(len);
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut declared_total: u64 = 0;
    let mut image_entry_count = 0usize;
    let mut total_declared_image_bytes = 0u64;
    let mut ignored_system_files = 0usize;
    let mut unsupported_files = 0usize;
    let mut nested_archives_ignored = 0usize;

    for i in 0..len {
        let file = archive
            .by_index(i)
            .map_err(|e| BatchError::ArchiveRejected {
                detail: format!("failed to read central-directory entry #{i}: {e}"),
            })?;
        let raw_name = file.name().map_err(|e| BatchError::ArchiveRejected {
            detail: format!("entry #{i} has invalid filename encoding: {e}"),
        })?;
        let raw_name = raw_name.into_owned();
        let encrypted = file.encrypted();
        let is_symlink = file.is_symlink();
        let compression_method = file.compression();
        let compressed_size = file.compressed_size();
        let declared_uncompressed_size = file.size();
        let unix_mode = file.unix_mode();
        let is_dir = file.is_dir() || raw_name.ends_with('/') || raw_name.ends_with('\\');
        let enclosed_ok = file.enclosed_name().is_some();
        drop(file);

        if encrypted {
            return Err(BatchError::ArchiveRejected {
                detail: format!("encrypted archive entry `{raw_name}` is not supported"),
            });
        }
        if is_symlink {
            return Err(BatchError::UnsafeArchiveEntry {
                entry: raw_name,
                reason: "symbolic link entries are rejected".to_owned(),
            });
        }
        if let Some(mode) = unix_mode {
            let file_type = mode & 0o170000;
            // Accept regular files (0o100000), directories (0o040000), or unspecified DOS-style (0).
            if file_type != 0 && file_type != 0o100000 && file_type != 0o040000 {
                return Err(BatchError::UnsafeArchiveEntry {
                    entry: raw_name,
                    reason: format!("special file entry (unix mode {:o}) is rejected", mode),
                });
            }
        }
        let normalized = validate_archive_entry_path(&raw_name, limits)?;
        if !enclosed_ok {
            return Err(BatchError::UnsafeArchiveEntry {
                entry: raw_name,
                reason: "zip enclosed_name safety check rejected path".to_owned(),
            });
        }
        let collision_key = normalized
            .normalized
            .to_lowercase()
            .nfc()
            .collect::<String>();
        if !seen_names.insert(collision_key) {
            return Err(BatchError::ArchiveRejected {
                detail: format!(
                    "duplicate or case/Unicode-normalization colliding entry `{}`",
                    normalized.normalized
                ),
            });
        }

        if is_dir {
            entries.push(ArchiveEntryMetadata {
                index: i,
                original_name: raw_name,
                normalized_name: normalized.normalized,
                internal_name: None,
                kind: ArchiveEntryKind::Directory,
                encrypted,
                is_symlink,
                compression: "directory".to_owned(),
                compressed_size,
                declared_uncompressed_size,
            });
            continue;
        }

        match compression_method {
            CompressionMethod::Stored => {}
            CompressionMethod::Deflated => {}
            other => {
                return Err(BatchError::ArchiveRejected {
                    detail: format!(
                        "entry `{raw_name}` uses unsupported compression method `{other:?}` (only Stored and Deflate are supported)"
                    ),
                });
            }
        }

        if declared_uncompressed_size > limits.max_single_entry_uncompressed_bytes {
            return Err(BatchError::ArchiveLimitExceeded {
                limit: "max_single_entry_uncompressed_bytes".to_owned(),
                detail: format!(
                    "entry `{raw_name}` declares {} bytes (limit {})",
                    declared_uncompressed_size, limits.max_single_entry_uncompressed_bytes
                ),
            });
        }
        declared_total = declared_total.saturating_add(declared_uncompressed_size);
        if declared_total > limits.max_total_extracted_bytes {
            return Err(BatchError::ArchiveLimitExceeded {
                limit: "max_total_extracted_bytes".to_owned(),
                detail: format!(
                    "declared total uncompressed bytes {declared_total} exceed limit {}",
                    limits.max_total_extracted_bytes
                ),
            });
        }
        if declared_uncompressed_size > RATIO_MIN_THRESHOLD_BYTES
            && compressed_size > 0
            && declared_uncompressed_size / compressed_size > limits.max_compression_ratio
        {
            return Err(BatchError::ArchiveLimitExceeded {
                limit: "max_compression_ratio".to_owned(),
                detail: format!(
                    "entry `{raw_name}` declared ratio {} exceeds limit {}",
                    declared_uncompressed_size / compressed_size,
                    limits.max_compression_ratio
                ),
            });
        }

        let ext = lowercase_extension(&normalized.normalized);
        let kind = if is_ignored_system_entry(&normalized.normalized) {
            ignored_system_files += 1;
            ArchiveEntryKind::IgnoredSystemFile
        } else if is_nested_archive_name(&normalized.normalized) {
            nested_archives_ignored += 1;
            ArchiveEntryKind::NestedArchiveIgnored
        } else if ext.as_deref().is_some_and(is_supported_image_extension) {
            image_entry_count += 1;
            total_declared_image_bytes =
                total_declared_image_bytes.saturating_add(declared_uncompressed_size);
            ArchiveEntryKind::Image
        } else {
            unsupported_files += 1;
            ArchiveEntryKind::UnsupportedFile
        };
        let internal_name = match kind {
            ArchiveEntryKind::Image => {
                let ext = ext.unwrap_or_else(|| "png".to_owned());
                Some(format!("e{i:05}.{ext}"))
            }
            _ => None,
        };
        entries.push(ArchiveEntryMetadata {
            index: i,
            original_name: raw_name,
            normalized_name: normalized.normalized,
            internal_name,
            kind,
            encrypted,
            is_symlink,
            compression: format!("{compression_method:?}"),
            compressed_size,
            declared_uncompressed_size,
        });
    }

    let file_name = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive")
        .to_owned();
    Ok(ArchiveInspection {
        archive_path: archive_path.display().to_string(),
        file_name,
        file_size_bytes,
        sha256,
        entries,
        image_entry_count,
        total_declared_image_bytes,
        ignored_system_files,
        unsupported_files,
        nested_archives_ignored,
    })
}

/// Extracts accepted image entries from `archive_path` into `staging_dir/images` under generated
/// internal filenames with hard byte limits, CRC32 authentication, and cleanup on any failure.
///
/// Non-image entries are never extracted. Symlinks/special files/encrypted/unsupported
/// compression/path attacks are rejected during inspection before any file is written.
pub fn extract_archive_images(
    archive_path: &Path,
    staging_dir: &Path,
    limits: &ArchiveLimits,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<ExtractedArchive> {
    let inspection = inspect_archive(archive_path, limits)?;
    let images_dir = staging_dir.join("images");
    if images_dir.exists() {
        fs::remove_dir_all(&images_dir).map_err(|e| BatchError::io(&images_dir, &e))?;
    }
    fs::create_dir_all(&images_dir).map_err(|e| BatchError::io(&images_dir, &e))?;

    let result = extract_inner(
        archive_path,
        &inspection,
        staging_dir,
        &images_dir,
        limits,
        cancelled,
    );
    match result {
        Ok(extracted) => Ok(extracted),
        Err(err) => {
            let _ = fs::remove_dir_all(&images_dir);
            Err(err)
        }
    }
}

fn extract_inner(
    archive_path: &Path,
    inspection: &ArchiveInspection,
    staging_dir: &Path,
    images_dir: &Path,
    limits: &ArchiveLimits,
    cancelled: &dyn Fn() -> bool,
) -> BatchResult<ExtractedArchive> {
    let file = File::open(archive_path).map_err(|e| BatchError::io(archive_path, &e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| BatchError::ArchiveRejected {
        detail: format!("failed to reopen archive: {e}"),
    })?;
    let mut extracted = Vec::new();
    let mut total_extracted: u64 = 0;

    for meta in &inspection.entries {
        if meta.kind != ArchiveEntryKind::Image {
            continue;
        }
        if cancelled() {
            return Err(BatchError::Cancelled);
        }
        let mut zip_file =
            archive
                .by_index(meta.index)
                .map_err(|e| BatchError::ArchiveRejected {
                    detail: format!("failed to open entry `{}`: {e}", meta.original_name),
                })?;
        if zip_file.encrypted() || zip_file.is_symlink() {
            return Err(BatchError::ArchiveRejected {
                detail: format!(
                    "entry `{}` changed security flags between inspection and extraction",
                    meta.original_name
                ),
            });
        }
        let internal_name = meta
            .internal_name
            .clone()
            .ok_or_else(|| BatchError::Internal {
                detail: "image entry missing internal name".to_owned(),
            })?;
        // Internal name is generated by us (`eNNNNN.ext`), never derived from archive path.
        if internal_name.contains('/')
            || internal_name.contains('\\')
            || internal_name.contains("..")
        {
            return Err(BatchError::Internal {
                detail: format!("invalid generated internal name `{internal_name}`"),
            });
        }
        let dest = images_dir.join(&internal_name);
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .map_err(|e| BatchError::io(&dest, &e))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut entry_bytes: u64 = 0;
        loop {
            if cancelled() {
                return Err(BatchError::Cancelled);
            }
            let n = zip_file
                .read(&mut buf)
                .map_err(|e| BatchError::ArchiveRejected {
                    detail: format!(
                        "archive entry `{}` failed read/CRC32 verification: {e}",
                        meta.original_name
                    ),
                })?;
            if n == 0 {
                break;
            }
            entry_bytes = entry_bytes.saturating_add(n as u64);
            if entry_bytes > limits.max_single_entry_uncompressed_bytes {
                return Err(BatchError::ArchiveLimitExceeded {
                    limit: "max_single_entry_uncompressed_bytes".to_owned(),
                    detail: format!(
                        "entry `{}` exceeded actual single-entry limit {} bytes",
                        meta.original_name, limits.max_single_entry_uncompressed_bytes
                    ),
                });
            }
            total_extracted = total_extracted.saturating_add(n as u64);
            if total_extracted > limits.max_total_extracted_bytes {
                return Err(BatchError::ArchiveLimitExceeded {
                    limit: "max_total_extracted_bytes".to_owned(),
                    detail: format!(
                        "actual extracted total exceeded {} bytes",
                        limits.max_total_extracted_bytes
                    ),
                });
            }
            if entry_bytes > RATIO_MIN_THRESHOLD_BYTES
                && meta.compressed_size > 0
                && entry_bytes / meta.compressed_size > limits.max_compression_ratio
            {
                return Err(BatchError::ArchiveLimitExceeded {
                    limit: "max_compression_ratio".to_owned(),
                    detail: format!(
                        "entry `{}` actual ratio {} exceeds limit {}",
                        meta.original_name,
                        entry_bytes / meta.compressed_size,
                        limits.max_compression_ratio
                    ),
                });
            }
            out.write_all(&buf[..n])
                .map_err(|e| BatchError::io(&dest, &e))?;
            hasher.update(&buf[..n]);
        }
        // The zip reader validates CRC32 on EOF; verify declared size mismatch explicitly too.
        if entry_bytes != meta.declared_uncompressed_size {
            return Err(BatchError::ArchiveLimitExceeded {
                limit: "declared_uncompressed_size_consistency".to_owned(),
                detail: format!(
                    "entry `{}` declared {} bytes but produced {entry_bytes} actual bytes",
                    meta.original_name, meta.declared_uncompressed_size
                ),
            });
        }
        out.sync_all().map_err(|e| BatchError::io(&dest, &e))?;
        drop(out);
        let sha256 = bytes_to_hex(&hasher.finalize());
        let display_name = meta
            .normalized_name
            .rsplit('/')
            .next()
            .unwrap_or(&meta.normalized_name)
            .to_owned();
        let relative_path = format!("images/{internal_name}");
        extracted.push(ExtractedArchiveEntry {
            index: meta.index,
            original_name: meta.original_name.clone(),
            display_name,
            internal_name,
            relative_path,
            extracted_path: dest.display().to_string(),
            compressed_size: meta.compressed_size,
            extracted_bytes: entry_bytes,
            declared_uncompressed_size: meta.declared_uncompressed_size,
            sha256,
        });
    }

    let _ = staging_dir; // staging root retained by caller for cleanup/commit publication
    Ok(ExtractedArchive {
        inspection: inspection.clone(),
        entries: extracted,
        total_extracted_bytes: total_extracted,
    })
}

/// Safe helper returning true when an archive path has `.zip` or `.cbz` extension.
#[must_use]
pub fn is_zip_or_cbz_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("cbz"))
}

/// Returns the import source kind label for an archive path.
#[must_use]
pub fn archive_kind_label(path: &Path) -> &'static str {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
    {
        "cbz"
    } else {
        "zip"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ArchiveLimits {
        ArchiveLimits::default()
    }

    #[test]
    fn rejects_traversal_absolute_unc_drive_ads_reserved_and_trailing_names() {
        let lim = limits();
        let bad = [
            "../outside.png",
            "..\\outside.png",
            "/absolute/path.png",
            "\\\\server\\share\\example.png",
            "//server/share/example.png",
            "C:\\Windows\\example.png",
            "C:relative.png",
            "chapter/page:stream.png",
            "CON",
            "con.png",
            "NUL.png",
            "COM1.png",
            "LPT9.webp",
            "trailing-space ",
            "dir /001.png",
            "trailing-dot.png.",
            "bad<name>.png",
            "bad|name.png",
            "embedded\0null.png",
            "a/../b.png",
            "./a.png",
            "a//b.png",
            "",
        ];
        for entry in bad {
            assert!(
                validate_archive_entry_path(entry, &lim).is_err(),
                "entry `{entry:?}` should be rejected"
            );
        }
        assert!(validate_archive_entry_path("Bölüm 10/001.png", &lim).is_ok());
        if let Ok(ok) = validate_archive_entry_path("Bölüm 10/001.png", &lim) {
            assert_eq!(ok.normalized, "Bölüm 10/001.png");
            assert_eq!(ok.depth, 2);
        }
    }

    #[test]
    fn filters_system_files_and_nested_archives() {
        assert!(is_ignored_system_entry("__MACOSX/._page.png"));
        assert!(is_ignored_system_entry("Thumbs.db"));
        assert!(is_ignored_system_entry("desktop.ini"));
        assert!(is_ignored_system_entry(".DS_Store"));
        assert!(is_ignored_system_entry("folder/._001.png"));
        assert!(!is_ignored_system_entry("Chapter 1/001.png"));
        assert!(is_nested_archive_name("inner.zip"));
        assert!(is_nested_archive_name("inner.CBZ"));
        assert!(!is_nested_archive_name("001.png"));
    }
}
