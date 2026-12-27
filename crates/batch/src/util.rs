//! Hashing, safe path helpers, bounded copying, and atomic file utilities.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{BatchError, BatchResult};

/// Lowercase hex encoding.
#[must_use]
pub fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Streaming SHA-256 of a file with a hard byte cap (`None` = unlimited).
pub fn sha256_file_capped(path: &Path, max_bytes: Option<u64>) -> BatchResult<(String, u64)> {
    let mut f = File::open(path).map_err(|e| BatchError::io(path, &e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| BatchError::io(path, &e))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if let Some(cap) = max_bytes
            && total > cap
        {
            return Err(BatchError::ArchiveLimitExceeded {
                limit: "max_file_bytes".to_owned(),
                detail: format!("`{}` exceeded {cap} bytes while hashing", path.display()),
            });
        }
        hasher.update(&buf[..n]);
    }
    Ok((bytes_to_hex(&hasher.finalize()), total))
}

/// SHA-256 of raw bytes.
#[must_use]
pub fn sha256_bytes(bytes: &[u8]) -> String {
    bytes_to_hex(Sha256::digest(bytes).as_slice())
}

/// SHA-256 of a UTF-8 string.
#[must_use]
pub fn sha256_str(s: &str) -> String {
    sha256_bytes(s.as_bytes())
}

/// File modification timestamp in Unix milliseconds (for source-change checks).
#[must_use]
pub fn mtime_unix_ms(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
}

/// Writes bytes atomically using a unique temporary sibling then rename (Windows-safe).
pub fn write_bytes_atomically(dest: &Path, bytes: &[u8]) -> BatchResult<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| BatchError::io(parent, &e))?;
    }
    let tmp = temp_sibling(dest, "tmp");
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| BatchError::io(&tmp, &e))?;
        f.write_all(bytes).map_err(|e| BatchError::io(&tmp, &e))?;
        f.sync_all().map_err(|e| BatchError::io(&tmp, &e))?;
    }
    if dest.exists() {
        fs::remove_file(dest).map_err(|e| BatchError::io(dest, &e))?;
    }
    match fs::rename(&tmp, dest) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(BatchError::io(dest, &err))
        }
    }
}

/// Copies a file to `dest` via a temporary sibling then atomic rename.
pub fn copy_file_atomically(src: &Path, dest: &Path) -> BatchResult<u64> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| BatchError::io(parent, &e))?;
    }
    let tmp = temp_sibling(dest, "copy");
    let mut input = File::open(src).map_err(|e| BatchError::io(src, &e))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .map_err(|e| BatchError::io(&tmp, &e))?;
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buf).map_err(|e| BatchError::io(src, &e))?;
        if n == 0 {
            break;
        }
        output
            .write_all(&buf[..n])
            .map_err(|e| BatchError::io(&tmp, &e))?;
        total = total.saturating_add(n as u64);
    }
    output.sync_all().map_err(|e| BatchError::io(&tmp, &e))?;
    drop(output);
    if dest.exists() {
        fs::remove_file(dest).map_err(|e| BatchError::io(dest, &e))?;
    }
    match fs::rename(&tmp, dest) {
        Ok(()) => Ok(total),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(BatchError::io(dest, &err))
        }
    }
}

static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[must_use]
pub fn temp_sibling(dest: &Path, tag: &str) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let now = ruhmanga_storage::now_unix_ms();
    let base = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let name = format!(".{base}.{tag}.{pid}.{now}.{n}");
    match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

/// Ensures `rel` is a safe relative path (no parent dirs, roots, prefixes, or empty components).
pub fn safe_relative_path(rel: &str) -> BatchResult<PathBuf> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err(BatchError::invalid_input("relative path cannot be empty"));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(BatchError::invalid_input(format!(
            "absolute path `{rel}` is forbidden"
        )));
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => {
                return Err(BatchError::invalid_input(format!(
                    "path `{rel}` contains forbidden component"
                )));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(BatchError::invalid_input("relative path resolves empty"));
    }
    Ok(out)
}

/// Returns true when `child` is strictly inside `parent` after lexical normalization.
#[must_use]
pub fn is_inside_directory(child: &Path, parent: &Path) -> bool {
    let c = fs::canonicalize(child).unwrap_or_else(|_| child.to_path_buf());
    let p = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    c.starts_with(&p) && c != p
}
