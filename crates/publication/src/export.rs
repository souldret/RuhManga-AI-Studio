//! Atomic publication folder and clean image-only ZIP export with post-write
//! reopen verification (entry list, order, CRC/decode, dimensions, format, SHA-256),
//! plus strict source/master output-alias protection.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use ruhmanga_image::{ImageLimits, decode_image_bytes};
use ruhmanga_storage::{now_unix_ms, sha256_file_hex};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::config::PublicationArchiveCompression;
use crate::error::{PublicationError, PublicationResult};
use crate::types::{
    ArchiveVerificationSummary, FolderVerificationSummary, PackageVerificationReport,
    PublicationManifest,
};

/// Rejects any export destination that aliases or overlaps an original source or translated master path.
pub fn guard_no_source_or_master_alias(
    destination: &Path,
    protected_paths: &[PathBuf],
) -> PublicationResult<()> {
    let dest_norm = normalize_path_for_compare(destination);
    for protected in protected_paths {
        let prot_norm = normalize_path_for_compare(protected);
        if dest_norm == prot_norm
            || prot_norm.starts_with(&dest_norm)
            || dest_norm.starts_with(&prot_norm)
        {
            return Err(PublicationError::invalid_input(format!(
                "refusing to write publication output to `{}` because it aliases protected source/master path `{}`",
                destination.display(),
                protected.display()
            )));
        }
    }
    Ok(())
}

fn normalize_path_for_compare(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Exports verified generated images from `generation_images_dir` into a clean target folder
/// and writes the separate `publication-manifest.json` alongside it (never inside the site image list).
pub fn export_folder_atomic(
    generation_images_dir: &Path,
    destination_dir: &Path,
    manifest: &PublicationManifest,
    overwrite_existing: bool,
    protected_paths: &[PathBuf],
) -> PublicationResult<(FolderVerificationSummary, PathBuf)> {
    guard_no_source_or_master_alias(destination_dir, protected_paths)?;
    if destination_dir.exists() && !overwrite_existing {
        let has_entries = fs::read_dir(destination_dir)
            .map_err(|e| PublicationError::io(destination_dir, &e))?
            .next()
            .is_some();
        if has_entries {
            return Err(PublicationError::DestinationExists {
                path: destination_dir.to_path_buf(),
            });
        }
    }

    let parent = destination_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| PublicationError::io(parent, &e))?;
    let staging = parent.join(format!(
        ".pub-stage-{}-{}",
        manifest.publication_id,
        now_unix_ms()
    ));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    fs::create_dir_all(&staging).map_err(|e| PublicationError::io(&staging, &e))?;

    let mut total_bytes = 0u64;
    for page in &manifest.pages {
        let src = generation_images_dir.join(&page.filename);
        let dst = staging.join(&page.filename);
        let bytes = fs::read(&src).map_err(|e| PublicationError::io(&src, &e))?;
        let actual_sha = sha256_hex(&bytes);
        if actual_sha != page.output_sha256 {
            let _ = fs::remove_dir_all(&staging);
            return Err(PublicationError::ArchiveVerificationFailed {
                detail: format!(
                    "staging image `{}` SHA-256 mismatch before folder export",
                    page.filename
                ),
            });
        }
        fs::write(&dst, &bytes).map_err(|e| PublicationError::io(&dst, &e))?;
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
    }

    // Commit staged folder into destination atomically (swap if overwriting).
    if destination_dir.exists() {
        let backup = parent.join(format!(
            ".pub-old-{}-{}",
            manifest.publication_id,
            now_unix_ms()
        ));
        fs::rename(destination_dir, &backup)
            .map_err(|e| PublicationError::io(destination_dir, &e))?;
        if let Err(e) = fs::rename(&staging, destination_dir) {
            let _ = fs::rename(&backup, destination_dir);
            return Err(PublicationError::io(destination_dir, &e));
        }
        let _ = fs::remove_dir_all(&backup);
    } else {
        fs::rename(&staging, destination_dir)
            .map_err(|e| PublicationError::io(destination_dir, &e))?;
    }

    // Write manifest outside the clean image folder as sibling `<folder>.publication-manifest.json`.
    let folder_name = destination_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("publication");
    let manifest_path = parent.join(format!("{folder_name}.publication-manifest.json"));
    let manifest_bytes =
        serde_json::to_vec_pretty(manifest).map_err(PublicationError::serialization)?;
    write_bytes_atomic(&manifest_path, &manifest_bytes)?;

    let summary = FolderVerificationSummary {
        folder_path: destination_dir.to_string_lossy().into_owned(),
        image_count: manifest.pages.len(),
        total_bytes,
        entries_verified: true,
        verified_unix_ms: now_unix_ms(),
    };
    Ok((summary, manifest_path))
}

/// Exports a clean image-only ZIP publication package (NO manifest/logs inside the ZIP),
/// reopens it, verifies every entry's order, CRC, format, dimensions, and SHA-256, and writes
/// the companion `<zip>.publication-manifest.json` outside the ZIP.
pub fn export_zip_atomic(
    generation_images_dir: &Path,
    zip_path: &Path,
    manifest: &PublicationManifest,
    compression: PublicationArchiveCompression,
    overwrite_existing: bool,
    protected_paths: &[PathBuf],
) -> PublicationResult<(ArchiveVerificationSummary, PathBuf)> {
    guard_no_source_or_master_alias(zip_path, protected_paths)?;
    if zip_path.exists() && !overwrite_existing {
        return Err(PublicationError::DestinationExists {
            path: zip_path.to_path_buf(),
        });
    }
    let parent = zip_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| PublicationError::io(parent, &e))?;

    let tmp_zip = parent.join(format!(
        ".pub-zip-{}-{}.tmp",
        manifest.publication_id,
        now_unix_ms()
    ));

    let method = match compression {
        PublicationArchiveCompression::Stored => CompressionMethod::Stored,
        PublicationArchiveCompression::Deflate => CompressionMethod::Deflated,
    };
    let options = SimpleFileOptions::default().compression_method(method);

    {
        let file = File::create(&tmp_zip).map_err(|e| PublicationError::io(&tmp_zip, &e))?;
        let mut writer = ZipWriter::new(file);
        for page in &manifest.pages {
            let src = generation_images_dir.join(&page.filename);
            let bytes = fs::read(&src).map_err(|e| PublicationError::io(&src, &e))?;
            writer.start_file(&page.filename, options)?;
            writer
                .write_all(&bytes)
                .map_err(|e| PublicationError::io(&tmp_zip, &e))?;
        }
        writer.finish()?;
    }

    // Verify staged ZIP BEFORE moving into final destination.
    let verify_report = verify_zip_against_manifest(&tmp_zip, manifest)?;
    if !verify_report.verified {
        let _ = fs::remove_file(&tmp_zip);
        return Err(PublicationError::ArchiveVerificationFailed {
            detail: verify_report.issues.join("; "),
        });
    }

    if zip_path.exists() {
        let _ = fs::remove_file(zip_path);
    }
    fs::rename(&tmp_zip, zip_path).map_err(|e| PublicationError::io(zip_path, &e))?;

    let (archive_sha, _) = sha256_file_hex(zip_path)?;
    let byte_size = fs::metadata(zip_path)
        .map_err(|e| PublicationError::io(zip_path, &e))?
        .len();

    let summary = ArchiveVerificationSummary {
        path: zip_path.to_string_lossy().into_owned(),
        byte_size,
        sha256: archive_sha,
        entry_count: manifest.pages.len(),
        compression,
        entries_verified: verify_report.entries_match_manifest,
        crc_verified: verify_report.checksums_match,
        formats_verified: verify_report.formats_match,
        verified_unix_ms: now_unix_ms(),
    };

    let manifest_path = PathBuf::from(format!("{}.publication-manifest.json", zip_path.display()));
    let mut updated_manifest = manifest.clone();
    updated_manifest.archive = Some(summary.clone());
    updated_manifest.output_zip = Some(zip_path.to_string_lossy().into_owned());
    updated_manifest.manifest_path = Some(manifest_path.to_string_lossy().into_owned());
    let manifest_bytes =
        serde_json::to_vec_pretty(&updated_manifest).map_err(PublicationError::serialization)?;
    write_bytes_atomic(&manifest_path, &manifest_bytes)?;

    Ok((summary, manifest_path))
}

/// Reopens a ZIP package and verifies exact entry order, count, CRC/SHA-256, decoded format, and dimensions.
pub fn verify_zip_against_manifest(
    zip_path: &Path,
    manifest: &PublicationManifest,
) -> PublicationResult<PackageVerificationReport> {
    let mut issues = Vec::new();
    let file = File::open(zip_path).map_err(|e| PublicationError::io(zip_path, &e))?;
    let mut archive = ZipArchive::new(file)?;
    let actual_count = archive.len();
    let expected_count = manifest.pages.len();
    let mut entries_match = actual_count == expected_count;
    let mut dims_match = true;
    let mut formats_match = true;
    let mut checksums_match = true;
    let limits = ImageLimits::default();

    if actual_count != expected_count {
        issues.push(format!(
            "ZIP entry count {actual_count} != manifest page count {expected_count}"
        ));
    }

    for (idx, page) in manifest.pages.iter().enumerate() {
        if idx >= actual_count {
            entries_match = false;
            break;
        }
        let mut entry = archive.by_index(idx)?;
        let entry_name = entry.name()?.into_owned();
        if entry_name != page.filename {
            entries_match = false;
            issues.push(format!(
                "ZIP entry #{idx} name `{entry_name}` != manifest `{}`",
                page.filename
            ));
        }
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| PublicationError::io(zip_path, &e))?;
        let sha = sha256_hex(&buf);
        if sha != page.output_sha256 {
            checksums_match = false;
            issues.push(format!(
                "ZIP entry `{}` SHA-256 mismatch (expected {}, actual {sha})",
                page.filename, page.output_sha256
            ));
        }
        match decode_image_bytes(&buf, Some(buf.len() as u64), &limits) {
            Ok(dec) => {
                if dec.buffer.width() != page.width || dec.buffer.height() != page.height {
                    dims_match = false;
                    issues.push(format!(
                        "ZIP entry `{}` decoded {}x{} != manifest {}x{}",
                        page.filename,
                        dec.buffer.width(),
                        dec.buffer.height(),
                        page.width,
                        page.height
                    ));
                }
                if dec.metadata.format.as_str() != page.format {
                    formats_match = false;
                    issues.push(format!(
                        "ZIP entry `{}` decoded format `{}` != manifest `{}`",
                        page.filename,
                        dec.metadata.format.as_str(),
                        page.format
                    ));
                }
            }
            Err(e) => {
                formats_match = false;
                dims_match = false;
                issues.push(format!(
                    "ZIP entry `{}` failed decode verification: {e}",
                    page.filename
                ));
            }
        }
    }

    let archive_sha = sha256_file_hex(zip_path).ok().map(|(h, _)| h);
    let verified =
        issues.is_empty() && entries_match && dims_match && formats_match && checksums_match;

    Ok(PackageVerificationReport {
        publication_id: manifest.publication_id.clone(),
        verified,
        package_kind: "zip".to_owned(),
        package_path: zip_path.to_string_lossy().into_owned(),
        expected_image_count: expected_count,
        actual_image_count: actual_count,
        entries_match_manifest: entries_match,
        dimensions_match: dims_match,
        formats_match,
        checksums_match,
        archive_sha256: archive_sha,
        issues,
        verified_unix_ms: now_unix_ms(),
    })
}

/// Verifies an exported publication folder against its `PublicationManifest`.
pub fn verify_folder_against_manifest(
    folder_path: &Path,
    manifest: &PublicationManifest,
) -> PublicationResult<PackageVerificationReport> {
    let mut issues = Vec::new();
    if !folder_path.exists() || !folder_path.is_dir() {
        return Err(PublicationError::ArchiveVerificationFailed {
            detail: format!(
                "publication folder does not exist: `{}`",
                folder_path.display()
            ),
        });
    }
    let mut disk_files: HashSet<String> = HashSet::new();
    for entry in fs::read_dir(folder_path).map_err(|e| PublicationError::io(folder_path, &e))? {
        let entry = entry.map_err(|e| PublicationError::io(folder_path, &e))?;
        if entry.path().is_file()
            && let Some(name) = entry.file_name().to_str()
        {
            disk_files.insert(name.to_owned());
        }
    }

    let expected_count = manifest.pages.len();
    let actual_count = disk_files.len();
    let mut entries_match = actual_count == expected_count;
    let mut dims_match = true;
    let mut formats_match = true;
    let mut checksums_match = true;
    let limits = ImageLimits::default();

    if actual_count != expected_count {
        issues.push(format!(
            "folder file count {actual_count} != manifest page count {expected_count}"
        ));
    }

    for page in &manifest.pages {
        if !disk_files.contains(&page.filename) {
            entries_match = false;
            issues.push(format!("missing exported image `{}`", page.filename));
            continue;
        }
        let p = folder_path.join(&page.filename);
        let bytes = fs::read(&p).map_err(|e| PublicationError::io(&p, &e))?;
        let sha = sha256_hex(&bytes);
        if sha != page.output_sha256 {
            checksums_match = false;
            issues.push(format!("folder image `{}` SHA-256 mismatch", page.filename));
        }
        match decode_image_bytes(&bytes, Some(bytes.len() as u64), &limits) {
            Ok(dec) => {
                if dec.buffer.width() != page.width || dec.buffer.height() != page.height {
                    dims_match = false;
                    issues.push(format!(
                        "folder image `{}` dimension mismatch",
                        page.filename
                    ));
                }
                if dec.metadata.format.as_str() != page.format {
                    formats_match = false;
                    issues.push(format!("folder image `{}` format mismatch", page.filename));
                }
            }
            Err(e) => {
                formats_match = false;
                dims_match = false;
                issues.push(format!(
                    "folder image `{}` failed decode: {e}",
                    page.filename
                ));
            }
        }
    }

    let verified =
        issues.is_empty() && entries_match && dims_match && formats_match && checksums_match;

    Ok(PackageVerificationReport {
        publication_id: manifest.publication_id.clone(),
        verified,
        package_kind: "folder".to_owned(),
        package_path: folder_path.to_string_lossy().into_owned(),
        expected_image_count: expected_count,
        actual_image_count: actual_count,
        entries_match_manifest: entries_match,
        dimensions_match: dims_match,
        formats_match,
        checksums_match,
        archive_sha256: None,
        issues,
        verified_unix_ms: now_unix_ms(),
    })
}

pub fn write_bytes_atomic(dest: &Path, bytes: &[u8]) -> PublicationResult<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| PublicationError::io(parent, &e))?;
    }
    let tmp = dest.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| PublicationError::io(&tmp, &e))?;
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&tmp, dest).map_err(|e| PublicationError::io(dest, &e))?;
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let mut hex = String::with_capacity(64);
    for b in hasher.finalize() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
