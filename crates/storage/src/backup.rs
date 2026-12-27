//! Consistent SQLite Online Backup API, backup integrity verification, retention pruning,
//! and verified database restore with pre-restore safety snapshots.
//!
//! Note on scope: Database backups capture SQLite series, chapters, characters, glossary,
//! translation memory, summaries, story facts, and snapshot metadata. External manga images,
//! editor PNG assets, and AI models live on the filesystem and are reconciled on restore.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::database::{now_unix_ms, sha256_file_hex};
use crate::error::{StorageError, StorageResult};
use crate::integrity::{IntegrityReport, verify_connection_integrity};
use crate::migrations::{LATEST_SCHEMA_VERSION, current_schema_version};

/// Companion metadata saved alongside each SQLite online backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupMetadata {
    pub backup_id: String,
    pub label: String,
    pub app_version: String,
    pub schema_version: u32,
    pub created_unix_ms: u64,
    pub sha256: String,
    pub byte_size: u64,
    pub integrity_ok: bool,
    pub backup_path: PathBuf,
    pub scope_note: String,
}

/// Complete report returned after restoring a backup into the live database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReport {
    pub restored_from: PathBuf,
    pub pre_restore_backup: BackupMetadata,
    pub restored_schema_version: u32,
    pub integrity: IntegrityReport,
}

/// Creates a verified SQLite Online Backup into `backups_dir` using `rusqlite::backup::Backup`.
pub fn create_online_backup(
    db_path: &Path,
    backups_dir: &Path,
    label: &str,
    app_version: &str,
) -> StorageResult<BackupMetadata> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(StorageError::from_rusqlite)?;
    let ver = current_schema_version(&conn)?;
    create_online_backup_from_conn(&conn, backups_dir, label, ver, app_version)
}

pub(crate) fn create_online_backup_from_conn(
    src_conn: &Connection,
    backups_dir: &Path,
    label: &str,
    schema_version: u32,
    app_version: &str,
) -> StorageResult<BackupMetadata> {
    fs::create_dir_all(backups_dir).map_err(|e| StorageError::io(backups_dir, e))?;
    let safe_label: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    let ts = now_unix_ms();
    let backup_id = format!("bak-{ts}-{safe_label}");
    let dest = backups_dir.join(format!("{backup_id}.sqlite3"));
    let mut meta = create_online_backup_to_path(src_conn, &dest, schema_version, app_version)?;
    meta.backup_id = backup_id;
    meta.label = safe_label;

    let meta_path = dest.with_extension("backup.json");
    let json = serde_json::to_vec_pretty(&meta).map_err(|e| StorageError::BackupFailed {
        detail: e.to_string(),
    })?;
    fs::write(&meta_path, json).map_err(|e| StorageError::io(&meta_path, e))?;
    Ok(meta)
}

/// Streams a consistent snapshot of `src_conn` (safe under active WAL) atomically into `destination`.
pub(crate) fn create_online_backup_to_path(
    src_conn: &Connection,
    destination: &Path,
    schema_version: u32,
    app_version: &str,
) -> StorageResult<BackupMetadata> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| StorageError::io(parent, e))?;
    }
    let tmp_path = destination.with_extension("sqlite3.tmp");
    let _ = fs::remove_file(&tmp_path);

    {
        let mut dst_conn = Connection::open(&tmp_path).map_err(|e| StorageError::BackupFailed {
            detail: format!("open temp backup `{}`: {e}", tmp_path.display()),
        })?;
        let backup =
            Backup::new(src_conn, &mut dst_conn).map_err(|e| StorageError::BackupFailed {
                detail: format!("init SQLite online backup: {e}"),
            })?;
        backup
            .run_to_completion(256, Duration::from_millis(5), None)
            .map_err(|e| StorageError::BackupFailed {
                detail: format!("SQLite online backup step failed: {e}"),
            })?;
    }

    // Verify integrity of the backup before atomically promoting it.
    let integrity_ok = verify_backup_file(&tmp_path)?.integrity_ok;
    if !integrity_ok {
        let _ = fs::remove_file(&tmp_path);
        return Err(StorageError::BackupFailed {
            detail: "freshly created backup failed PRAGMA integrity_check".to_owned(),
        });
    }

    if destination.exists() {
        let _ = fs::remove_file(destination);
    }
    fs::rename(&tmp_path, destination).map_err(|e| StorageError::io(destination, e))?;
    let (sha256, byte_size) = sha256_file_hex(destination)?;
    let ts = now_unix_ms();

    Ok(BackupMetadata {
        backup_id: destination
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("backup")
            .to_owned(),
        label: "manual".to_owned(),
        app_version: app_version.to_owned(),
        schema_version,
        created_unix_ms: ts,
        sha256,
        byte_size,
        integrity_ok: true,
        backup_path: destination.to_path_buf(),
        scope_note:
            "SQLite veritabanı yedeği (seri, karakter, sözlük, çeviri hafızası). Orijinal manga görsellerini ve yapay zekâ modellerini içermez."
                .to_owned(),
    })
}

/// Verifies an existing SQLite backup file (`integrity_check`, `foreign_key_check`, schema version, SHA-256).
pub fn verify_backup_file(backup_path: &Path) -> StorageResult<BackupMetadata> {
    if !backup_path.is_file() {
        return Err(StorageError::InvalidPath {
            detail: format!("backup file does not exist: {}", backup_path.display()),
        });
    }
    let conn = Connection::open_with_flags(backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(StorageError::from_rusqlite)?;
    let schema_version = current_schema_version(&conn)?;
    if schema_version > LATEST_SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchemaVersion {
            found: schema_version,
            supported: LATEST_SCHEMA_VERSION,
        });
    }
    let integ = verify_connection_integrity(&conn, None)?;
    let (sha256, byte_size) = sha256_file_hex(backup_path)?;

    // Reuse companion metadata if present and checksum matches.
    let meta_path = backup_path.with_extension("backup.json");
    if meta_path.is_file()
        && let Ok(raw) = fs::read_to_string(&meta_path)
        && let Ok(mut saved) = serde_json::from_str::<BackupMetadata>(&raw)
    {
        saved.integrity_ok = integ.ok && saved.sha256 == sha256;
        saved.backup_path = backup_path.to_path_buf();
        return Ok(saved);
    }

    Ok(BackupMetadata {
        backup_id: backup_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("backup")
            .to_owned(),
        label: "external".to_owned(),
        app_version: "unknown".to_owned(),
        schema_version,
        created_unix_ms: now_unix_ms(),
        sha256,
        byte_size,
        integrity_ok: integ.ok,
        backup_path: backup_path.to_path_buf(),
        scope_note: "SQLite veritabanı yedeği (harici görsel ve model dosyalarını içermez)."
            .to_owned(),
    })
}

/// Lists all backup metadata files inside `backups_dir`, newest first.
pub fn list_backups(backups_dir: &Path) -> StorageResult<Vec<BackupMetadata>> {
    if !backups_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(backups_dir).map_err(|e| StorageError::io(backups_dir, e))? {
        let entry = entry.map_err(|e| StorageError::io(backups_dir, e))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("sqlite3") {
            let meta_path = path.with_extension("backup.json");
            if meta_path.is_file()
                && let Ok(raw) = fs::read_to_string(&meta_path)
                && let Ok(mut meta) = serde_json::from_str::<BackupMetadata>(&raw)
            {
                meta.backup_path = path;
                out.push(meta);
                continue;
            }
            if let Ok(meta) = verify_backup_file(&path) {
                out.push(meta);
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.created_unix_ms));
    Ok(out)
}

/// Removes oldest backups beyond `max_keep` while always keeping the newest verified backups.
pub fn prune_old_backups(backups_dir: &Path, max_keep: usize) -> StorageResult<usize> {
    if max_keep == 0 {
        return Ok(0);
    }
    let backups = list_backups(backups_dir)?;
    let mut removed = 0usize;
    for old in backups.into_iter().skip(max_keep) {
        let _ = fs::remove_file(&old.backup_path);
        let _ = fs::remove_file(old.backup_path.with_extension("backup.json"));
        removed += 1;
    }
    Ok(removed)
}

/// Standalone restore helper for offline recovery when the live DB is closed or corrupted.
pub fn restore_from_backup(
    backup_path: &Path,
    target_db_path: &Path,
    backups_dir: &Path,
    app_version: &str,
    jobs_dir: Option<&Path>,
) -> StorageResult<RestoreReport> {
    let verified = verify_backup_file(backup_path)?;
    if !verified.integrity_ok {
        return Err(StorageError::RestoreFailed {
            detail: format!(
                "refusing to restore unverified/corrupted backup `{}`",
                backup_path.display()
            ),
        });
    }

    let safety_backup = if target_db_path.is_file() {
        create_online_backup(target_db_path, backups_dir, "pre_restore", app_version)
            .unwrap_or_else(|_| {
                // If current live DB is corrupted, copy raw bytes aside before replacing.
                let ts = now_unix_ms();
                let raw_bak = backups_dir.join(format!("corrupted-before-restore-{ts}.sqlite3"));
                let _ = fs::create_dir_all(backups_dir);
                let _ = fs::copy(target_db_path, &raw_bak);
                BackupMetadata {
                    backup_id: format!("corrupted-{ts}"),
                    label: "pre_restore_corrupted".to_owned(),
                    app_version: app_version.to_owned(),
                    schema_version: 0,
                    created_unix_ms: ts,
                    sha256: String::new(),
                    byte_size: fs::metadata(&raw_bak).map(|m| m.len()).unwrap_or(0),
                    integrity_ok: false,
                    backup_path: raw_bak,
                    scope_note: "Bozuk veritabanının geri yükleme öncesi ham kopyası.".to_owned(),
                }
            })
    } else {
        verified.clone()
    };

    // Remove stale WAL/SHM sidecars if replacing offline file directly.
    for suffix in ["-wal", "-shm"] {
        let mut side = target_db_path.as_os_str().to_os_string();
        side.push(suffix);
        let _ = fs::remove_file(PathBuf::from(side));
    }

    // Stream into a clean staging file first so a corrupted target file header never blocks restore!
    let tmp_restore = target_db_path.with_extension("sqlite3.restore_tmp");
    let _ = fs::remove_file(&tmp_restore);
    let integrity = {
        let mut dst_conn = Connection::open(&tmp_restore).map_err(StorageError::from_rusqlite)?;
        let src_conn = Connection::open_with_flags(backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(StorageError::from_rusqlite)?;
        {
            let backup =
                Backup::new(&src_conn, &mut dst_conn).map_err(|e| StorageError::RestoreFailed {
                    detail: e.to_string(),
                })?;
            backup
                .run_to_completion(256, Duration::from_millis(5), None)
                .map_err(|e| StorageError::RestoreFailed {
                    detail: e.to_string(),
                })?;
        }
        dst_conn
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(StorageError::from_rusqlite)?;
        verify_connection_integrity(&dst_conn, jobs_dir)?
    };
    if target_db_path.exists() {
        let _ = fs::remove_file(target_db_path);
    }
    fs::rename(&tmp_restore, target_db_path).map_err(|e| StorageError::io(target_db_path, e))?;
    Ok(RestoreReport {
        restored_from: backup_path.to_path_buf(),
        pre_restore_backup: safety_backup,
        restored_schema_version: verified.schema_version,
        integrity,
    })
}

pub(crate) fn restore_into_live_connection(
    live_conn: &mut Connection,
    backup_path: &Path,
    backups_dir: &Path,
    app_version: &str,
    jobs_dir: Option<&Path>,
) -> StorageResult<RestoreReport> {
    let verified = verify_backup_file(backup_path)?;
    if !verified.integrity_ok {
        return Err(StorageError::RestoreFailed {
            detail: "backup failed integrity check; restore aborted".to_owned(),
        });
    }
    let cur_ver = current_schema_version(live_conn)?;
    let pre_restore_backup = create_online_backup_from_conn(
        live_conn,
        backups_dir,
        "pre_restore",
        cur_ver,
        app_version,
    )?;

    let src_conn = Connection::open_with_flags(backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(StorageError::from_rusqlite)?;
    {
        let backup =
            Backup::new(&src_conn, live_conn).map_err(|e| StorageError::RestoreFailed {
                detail: format!("init online restore: {e}"),
            })?;
        backup
            .run_to_completion(256, Duration::from_millis(5), None)
            .map_err(|e| StorageError::RestoreFailed {
                detail: format!("online restore failed: {e}"),
            })?;
    }
    live_conn
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(StorageError::from_rusqlite)?;
    let integrity = verify_connection_integrity(live_conn, jobs_dir)?;

    Ok(RestoreReport {
        restored_from: backup_path.to_path_buf(),
        pre_restore_backup,
        restored_schema_version: verified.schema_version,
        integrity,
    })
}
