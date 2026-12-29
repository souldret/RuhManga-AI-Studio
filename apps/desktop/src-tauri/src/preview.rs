//! Secure, bounded, memory-safe image registration and preview generation service.
//!
//! Security & Performance guarantees:
//! - Frontend NEVER passes raw filesystem paths to the custom `ruhmanga-preview://` protocol.
//! - Every imported image is validated with `ruhmanga_image::inspect_image_file` + magic bytes +
//!   `ImageLimits`, assigned an opaque `image_id`, and NEVER mutated in place.
//! - Previews are downscaled cleanly via `ruhmanga_image::resize_fit_aspect` to a bounded
//!   maximum dimension (default `2048 px`, configurable up to `4096 px` for tall webtoons) and
//!   streamed as raw PNG bytes through the Tauri URI scheme protocol — ZERO Base64 inflation in
//!   React state!

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, Interpolation, OutputFormat, PixelFormat, PngCompression,
    decode_image_file, encode_image_to_bytes, inspect_image_file, resize_fit_aspect,
};
use ruhmanga_pipeline::sha256_file;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{DesktopError, DesktopResult};

pub const DEFAULT_PREVIEW_MAX_EDGE: u32 = 2048;
pub const MAX_ALLOWED_PREVIEW_EDGE: u32 = 4096;
pub const MIN_ALLOWED_PREVIEW_EDGE: u32 = 128;

/// Regenerable on-disk preview PNG retention limits.
///
/// Previews are always safe to regenerate from the immutable source/artifact file, so both the
/// directory and the in-memory registration maps are strictly bounded to avoid unbounded growth
/// during long editing sessions (Task 018 — cache retention policy).
pub const PREVIEW_CACHE_MAX_FILES: usize = 256;
pub const PREVIEW_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum opaque input-image registrations kept in memory (oldest evicted first).
pub const MAX_REGISTERED_IMAGES: usize = 256;
/// Maximum cached (path, size, mtime) -> SHA-256 entries used to avoid re-hashing the same
/// immutable source/artifact file on every preview request.
pub const MAX_CACHED_FILE_HASHES: usize = 128;

/// Disk usage and cleanup summary for the regenerable preview PNG cache directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct PreviewCacheStats {
    pub file_count: usize,
    pub total_bytes: u64,
    pub unreferenced_file_count: usize,
    pub unreferenced_bytes: u64,
}

/// Result of removing preview PNGs that are not referenced by the current session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct PreviewPruneReport {
    pub removed_files: usize,
    pub freed_bytes: u64,
}

/// Metadata for an imported source image validated by the Rust backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedImageInfo {
    pub image_id: String,
    pub display_name: String,
    pub file_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub file_size_bytes: u64,
    pub sha256: String,
    pub aspect_ratio: f64,
    pub is_long_webtoon: bool,
    pub estimated_decoded_bytes: u64,
    pub preview: PreviewDescriptor,
}

/// Opaque preview handle returned to the frontend for rendering via `ruhmanga-preview://localhost/<preview_id>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewDescriptor {
    pub preview_id: String,
    pub url_path: String,
    pub source_width: u32,
    pub source_height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    pub scale_factor: f64,
    pub downscaled: bool,
    pub byte_size: u64,
}

#[derive(Debug, Clone)]
struct RegisteredImage {
    info: ImportedImageInfo,
    insert_seq: u64,
}

#[derive(Debug, Clone)]
struct RegisteredPreview {
    png_path: PathBuf,
    descriptor: PreviewDescriptor,
}

/// Manages validated image handles and bounded preview PNG files served to WebView2.
#[derive(Debug)]
pub struct PreviewService {
    previews_dir: PathBuf,
    limits: ImageLimits,
    images: Mutex<HashMap<String, RegisteredImage>>,
    previews: Mutex<HashMap<String, RegisteredPreview>>,
    file_hash_cache: Mutex<HashMap<PathBuf, (u64, u128, String)>>,
    counter: AtomicU64,
}

impl PreviewService {
    #[must_use]
    pub fn new(previews_dir: PathBuf, limits: ImageLimits) -> Self {
        let service = Self {
            previews_dir,
            limits,
            images: Mutex::new(HashMap::new()),
            previews: Mutex::new(HashMap::new()),
            file_hash_cache: Mutex::new(HashMap::new()),
            counter: AtomicU64::new(1),
        };
        // Startup sweep: prune leftover regenerable preview PNGs from previous sessions so the
        // cache starts within its disk budget (never blocks startup on I/O errors).
        if let Ok(mut map) = service.previews.lock() {
            let _ = Self::enforce_preview_cache_budget(
                &service.previews_dir,
                &mut map,
                None,
                PREVIEW_CACHE_MAX_FILES,
                PREVIEW_CACHE_MAX_BYTES,
            );
        }
        service
    }

    /// Scans `previews_dir` for regenerable `prv-*.png` files (never follows symlinks).
    #[must_use]
    pub fn scan_cache(previews_dir: &Path) -> Vec<(String, PathBuf, u64, SystemTime)> {
        let mut files = Vec::new();
        let Ok(entries) = fs::read_dir(previews_dir) else {
            return files;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("prv-") || !name.ends_with(".png") {
                continue;
            }
            let id = name.trim_end_matches(".png").to_owned();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.push((id, path, meta.len(), modified));
        }
        files
    }

    /// Deletes oldest `prv-*.png` files (skipping `protect_id` and symlinks) until the directory
    /// is within `max_files` / `max_bytes`, removing evicted entries from the session map.
    fn enforce_preview_cache_budget(
        previews_dir: &Path,
        previews: &mut HashMap<String, RegisteredPreview>,
        protect_id: Option<&str>,
        max_files: usize,
        max_bytes: u64,
    ) -> usize {
        let mut files = Self::scan_cache(previews_dir);
        if files.is_empty() {
            return 0;
        }
        files.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
        let mut count = files.len();
        let mut total: u64 = files.iter().map(|f| f.2).sum();
        let mut removed = 0usize;
        for (id, path, size, _) in &files {
            if count <= max_files && total <= max_bytes {
                break;
            }
            if protect_id == Some(id.as_str()) {
                continue;
            }
            if fs::remove_file(path).is_ok() {
                count = count.saturating_sub(1);
                total = total.saturating_sub(*size);
                previews.remove(id);
                removed += 1;
            }
        }
        removed
    }

    /// Reports total/regenerable preview cache file count and bytes on disk.
    #[must_use]
    pub fn disk_stats(&self) -> PreviewCacheStats {
        let files = Self::scan_cache(&self.previews_dir);
        let total_bytes: u64 = files.iter().map(|f| f.2).sum();
        let mut unreferenced_file_count = files.len();
        let mut unreferenced_bytes = total_bytes;
        if let Ok(map) = self.previews.lock() {
            unreferenced_file_count = 0;
            unreferenced_bytes = 0;
            for (id, _, size, _) in &files {
                if !map.contains_key(id) {
                    unreferenced_file_count += 1;
                    unreferenced_bytes = unreferenced_bytes.saturating_add(*size);
                }
            }
        }
        PreviewCacheStats {
            file_count: files.len(),
            total_bytes,
            unreferenced_file_count,
            unreferenced_bytes,
        }
    }

    /// Removes preview PNGs on disk that are NOT referenced by the current session
    /// (orphans from previous sessions). Active session previews are preserved.
    pub fn remove_unreferenced_previews(&self) -> PreviewPruneReport {
        let mut report = PreviewPruneReport::default();
        let map = match self.previews.lock() {
            Ok(m) => m,
            Err(_) => return report,
        };
        for (id, path, size, _) in Self::scan_cache(&self.previews_dir) {
            if map.contains_key(&id) {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                report.removed_files += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(size);
            }
        }
        report
    }

    /// Validates an input image file without mutating it, registers an opaque `image_id`,
    /// and generates a bounded preview PNG for immediate UI display.
    pub fn register_input_image(&self, raw_path: &Path) -> DesktopResult<ImportedImageInfo> {
        let canonical = validate_existing_image_path(raw_path)?;
        let meta = inspect_image_file(&canonical, &self.limits).map_err(|e| {
            DesktopError::invalid_input(
                "Seçilen dosya geçerli ve desteklenen bir görsel değil (PNG, JPEG, WebP).",
                format!("inspect_image_file `{}`: {e}", canonical.display()),
            )
        })?;
        let (sha256, file_size_bytes) = self.cached_file_sha256(&canonical)?;

        let display_name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("gorsel")
            .to_owned();

        let short_hash = &sha256[..12.min(sha256.len())];
        let seq = self.counter.fetch_add(1, Ordering::SeqCst);
        let image_id = format!("img-{short_hash}-{seq:04}");

        let preview =
            self.register_image_file_preview(&canonical, DEFAULT_PREVIEW_MAX_EDGE, "src")?;

        let aspect_ratio = f64::from(meta.width) / f64::from(meta.height.max(1));
        let is_long_webtoon =
            meta.height >= 2400 && (f64::from(meta.height) / f64::from(meta.width.max(1))) >= 2.2;
        let estimated_decoded_bytes = u64::from(meta.width)
            .saturating_mul(u64::from(meta.height))
            .saturating_mul(4);

        let info = ImportedImageInfo {
            image_id: image_id.clone(),
            display_name,
            file_path: canonical,
            width: meta.width,
            height: meta.height,
            format: format!("{:?}", meta.format),
            file_size_bytes,
            sha256,
            aspect_ratio,
            is_long_webtoon,
            estimated_decoded_bytes,
            preview,
        };

        let mut map = self.images.lock().map_err(|_| {
            DesktopError::internal("Önizleme deposu kilidi alınamadı.", "images mutex poisoned")
        })?;
        map.insert(
            image_id,
            RegisteredImage {
                info: info.clone(),
                insert_seq: seq,
            },
        );
        // Bound in-memory image registrations (oldest evicted first; metadata only, no pixels).
        while map.len() > MAX_REGISTERED_IMAGES {
            let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, r)| r.insert_seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
        Ok(info)
    }

    /// Looks up a previously registered input image by opaque `image_id`.
    pub fn get_image(&self, image_id: &str) -> DesktopResult<ImportedImageInfo> {
        validate_opaque_id(image_id)?;
        let map = self.images.lock().map_err(|_| {
            DesktopError::internal("Önizleme deposu kilidi alınamadı.", "images mutex poisoned")
        })?;
        map.get(image_id).map(|r| r.info.clone()).ok_or_else(|| {
            DesktopError::not_found(
                "İstenen görsel oturumda kayıtlı değil.",
                format!("unknown image_id `{image_id}`"),
            )
        })
    }

    /// Generates or reuses a bounded PNG preview for any validated image file on disk
    /// (source image, cleaned image, final translated output, etc.).
    pub fn register_image_file_preview(
        &self,
        path: &Path,
        max_edge: u32,
        tag: &str,
    ) -> DesktopResult<PreviewDescriptor> {
        let clamped_edge = max_edge.clamp(MIN_ALLOWED_PREVIEW_EDGE, MAX_ALLOWED_PREVIEW_EDGE);
        let canonical = validate_existing_image_path(path)?;
        let (file_sha, _) = self.cached_file_sha256(&canonical)?;

        let key_hash = short_sha256(&format!("{tag}:{file_sha}:{clamped_edge}"));
        let preview_id = format!("prv-{tag}-{key_hash}");

        // Return already-registered preview if file exists on disk.
        {
            let map = self.previews.lock().map_err(|_| {
                DesktopError::internal("Önizleme kilidi alınamadı.", "previews mutex poisoned")
            })?;
            if let Some(existing) = map.get(&preview_id)
                && existing.png_path.is_file()
            {
                return Ok(existing.descriptor.clone());
            }
        }

        let decoded = decode_image_file(&canonical, &self.limits).map_err(|e| {
            DesktopError::invalid_input(
                "Görsel önizleme için çözümlenemedi.",
                format!("decode `{}`: {e}", canonical.display()),
            )
        })?;

        let src_w = decoded.buffer.width();
        let src_h = decoded.buffer.height();
        self.store_buffer_preview(&preview_id, &decoded.buffer, src_w, src_h, clamped_edge)
    }

    /// Stores an in-memory rendered `ImageBuffer` (e.g., real Turkish font preview PNG)
    /// into `PreviewService` and returns an opaque `PreviewDescriptor`.
    pub fn register_buffer_preview(
        &self,
        tag: &str,
        key_seed: &str,
        buffer: &ImageBuffer,
    ) -> DesktopResult<PreviewDescriptor> {
        self.register_buffer_preview_bounded(tag, key_seed, buffer, MAX_ALLOWED_PREVIEW_EDGE)
    }

    /// Stores an in-memory rendered `ImageBuffer` bounded to `max_edge` and returns an opaque `PreviewDescriptor`.
    pub fn register_buffer_preview_bounded(
        &self,
        tag: &str,
        key_seed: &str,
        buffer: &ImageBuffer,
        max_edge: u32,
    ) -> DesktopResult<PreviewDescriptor> {
        let clamped_edge = max_edge.clamp(MIN_ALLOWED_PREVIEW_EDGE, MAX_ALLOWED_PREVIEW_EDGE);
        let key_hash = short_sha256(&format!("{tag}:{key_seed}:{clamped_edge}"));
        let preview_id = format!("prv-{tag}-{key_hash}");
        self.store_buffer_preview(
            &preview_id,
            buffer,
            buffer.width(),
            buffer.height(),
            clamped_edge,
        )
    }

    /// Reads raw PNG bytes for an opaque `preview_id` (used exclusively by the custom URI protocol).
    pub fn read_preview_png_bytes(&self, preview_id: &str) -> DesktopResult<Vec<u8>> {
        validate_opaque_id(preview_id)?;
        let png_path = {
            let map = self.previews.lock().map_err(|_| {
                DesktopError::internal("Önizleme kilidi alınamadı.", "previews mutex poisoned")
            })?;
            map.get(preview_id)
                .map(|p| p.png_path.clone())
                .ok_or_else(|| {
                    DesktopError::not_found(
                        "İstenen önizleme bulunamadı.",
                        format!("unknown preview_id `{preview_id}`"),
                    )
                })?
        };
        fs::read(&png_path).map_err(|e| {
            DesktopError::internal(
                "Önizleme dosyası diskten okunamadı.",
                format!("read `{}`: {e}", png_path.display()),
            )
        })
    }

    /// Removes cached preview PNGs generated during the session (does not touch source or job outputs).
    pub fn clear_cached_previews(&self) -> DesktopResult<usize> {
        let mut removed = 0usize;
        if let Ok(mut map) = self.previews.lock() {
            for (_, entry) in map.drain() {
                if entry.png_path.is_file() && fs::remove_file(&entry.png_path).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    /// Computes the SHA-256 of `canonical` cached by (path, size, mtime), avoiding repeated full
    /// re-hashing of large immutable source/artifact files on every preview request.
    fn cached_file_sha256(&self, canonical: &Path) -> DesktopResult<(String, u64)> {
        let meta = fs::metadata(canonical).map_err(|e| {
            DesktopError::internal("Önizleme kaynak dosyası okunamadı.", e.to_string())
        })?;
        let len = meta.len();
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        if let Ok(cache) = self.file_hash_cache.lock()
            && let Some((cached_len, cached_mtime, sha)) = cache.get(canonical)
            && *cached_len == len
            && *cached_mtime == mtime_ns
        {
            return Ok((sha.clone(), len));
        }
        let (sha, size) = sha256_file(canonical).map_err(|e| {
            DesktopError::internal(
                "Kaynak görsel özeti (SHA-256) hesaplanamadı.",
                e.to_string(),
            )
        })?;
        if let Ok(mut cache) = self.file_hash_cache.lock() {
            if cache.len() >= MAX_CACHED_FILE_HASHES {
                cache.clear();
            }
            cache.insert(canonical.to_path_buf(), (len, mtime_ns, sha.clone()));
        }
        Ok((sha, size))
    }

    fn store_buffer_preview(
        &self,
        preview_id: &str,
        buffer: &ImageBuffer,
        src_w: u32,
        src_h: u32,
        max_edge: u32,
    ) -> DesktopResult<PreviewDescriptor> {
        validate_opaque_id(preview_id)?;
        // Fast path: the exact same (tag, hardware seed, edge) preview was already rendered and
        // its PNG is still on disk — skip resize + PNG encode + atomic write entirely.
        if let Ok(map) = self.previews.lock()
            && let Some(existing) = map.get(preview_id)
            && existing.png_path.is_file()
        {
            return Ok(existing.descriptor.clone());
        }
        fs::create_dir_all(&self.previews_dir).map_err(|e| {
            DesktopError::internal(
                "Önizleme önbellek klasörü oluşturulamadı.",
                format!("create_dir_all `{}`: {e}", self.previews_dir.display()),
            )
        })?;

        let needs_downscale = src_w > max_edge || src_h > max_edge;
        let preview_buf = if needs_downscale {
            // Preserve aspect ratio cleanly; for ultra-tall webtoons keep width crisp while bounding total pixels.
            let target_box = ImageSize::new(max_edge, max_edge).map_err(|e| {
                DesktopError::internal("Önizleme boyutu hesaplanamadı.", e.to_string())
            })?;
            let resized =
                resize_fit_aspect(buffer, target_box, Interpolation::Bilinear).map_err(|e| {
                    DesktopError::internal("Görsel önizleme ölçeklenemedi.", e.to_string())
                })?;
            resized.image
        } else {
            buffer.clone()
        };

        let preview_w = preview_buf.width();
        let preview_h = preview_buf.height();
        let png_bytes = encode_image_to_bytes(
            &preview_buf,
            OutputFormat::Png {
                compression: PngCompression::Fast,
            },
            [255, 255, 255],
        )
        .map_err(|e| DesktopError::internal("Önizleme PNG kodlanamadı.", e.to_string()))?;

        let png_path = self.previews_dir.join(format!("{preview_id}.png"));
        ruhmanga_pipeline::write_bytes_atomically(&png_path, &png_bytes)
            .map_err(|e| DesktopError::from_pipeline(&e))?;

        let descriptor = PreviewDescriptor {
            preview_id: preview_id.to_owned(),
            url_path: format!("/{preview_id}"),
            source_width: src_w,
            source_height: src_h,
            preview_width: preview_w,
            preview_height: preview_h,
            scale_factor: f64::from(preview_w) / f64::from(src_w.max(1)),
            downscaled: needs_downscale,
            byte_size: png_bytes.len() as u64,
        };

        let mut map = self.previews.lock().map_err(|_| {
            DesktopError::internal(
                "Önizleme deposu kilidi alınamadı.",
                "previews mutex poisoned",
            )
        })?;
        map.insert(
            preview_id.to_owned(),
            RegisteredPreview {
                png_path,
                descriptor: descriptor.clone(),
            },
        );
        // Enforce bounded cache retention (oldest evicted first, current preview always kept).
        let _ = Self::enforce_preview_cache_budget(
            &self.previews_dir,
            &mut map,
            Some(preview_id),
            PREVIEW_CACHE_MAX_FILES,
            PREVIEW_CACHE_MAX_BYTES,
        );
        Ok(descriptor)
    }
}

/// Validates an opaque identifier (`img-*`, `prv-*`) so path traversal is mathematically impossible.
pub fn validate_opaque_id(id: &str) -> DesktopResult<()> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err(DesktopError::security_rejected(
            "Geçersiz kaynak kimliği.",
            format!("opaque id `{id}` length out of bounds"),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(DesktopError::security_rejected(
            "Güvenli olmayan karakter içeren kimlik reddedildi.",
            format!("opaque id `{id}` contains forbidden characters"),
        ));
    }
    Ok(())
}

/// Validates that `path` exists as a regular file (never a directory) and canonicalizes it.
pub fn validate_existing_image_path(path: &Path) -> DesktopResult<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(DesktopError::invalid_input(
            "Görsel dosya yolu boş olamaz.",
            "empty path",
        ));
    }
    if !path.is_file() {
        return Err(DesktopError::not_found(
            "Seçilen görsel dosyası bulunamadı.",
            format!("file does not exist: `{}`", path.display()),
        ));
    }
    let canonical = fs::canonicalize(path).map_err(|e| {
        DesktopError::invalid_input(
            "Görsel dosya yolu çözümlenemedi.",
            format!("canonicalize `{}`: {e}", path.display()),
        )
    })?;
    Ok(canonical)
}

/// Validates that an export destination path does not overwrite an existing source file.
pub fn validate_safe_export_path(source_path: &Path, destination: &Path) -> DesktopResult<PathBuf> {
    if destination.as_os_str().is_empty() {
        return Err(DesktopError::invalid_input(
            "Dışa aktarma dosya yolu boş olamaz.",
            "empty export path",
        ));
    }
    if let (Ok(src_c), Ok(dst_c)) = (fs::canonicalize(source_path), fs::canonicalize(destination))
        && src_c == dst_c
    {
        return Err(DesktopError::security_rejected(
            "Orijinal kaynak görselin üzerine kayıt yapılamaz. Farklı bir dosya adı seçin.",
            format!(
                "export destination `{}` equals source",
                destination.display()
            ),
        ));
    }
    if source_path == destination {
        return Err(DesktopError::security_rejected(
            "Orijinal kaynak görselin üzerine kayıt yapılamaz. Farklı bir dosya adı seçin.",
            format!(
                "export destination `{}` equals source",
                destination.display()
            ),
        ));
    }
    Ok(destination.to_path_buf())
}

/// Helper to create a solid white RGB8 background canvas for real Turkish font preview rendering.
pub fn create_font_preview_canvas(width: u32, height: u32) -> DesktopResult<ImageBuffer> {
    let size = ImageSize::new(width, height)
        .map_err(|e| DesktopError::internal("Önizleme tuvali oluşturulamadı.", e.to_string()))?;
    let data = vec![252u8; (width as usize) * (height as usize) * 3];
    ImageBuffer::from_raw(size, PixelFormat::Rgb8, data)
        .map_err(|e| DesktopError::internal("Önizleme tamponu oluşturulamadı.", e.to_string()))
}

fn short_sha256(seed: &str) -> String {
    let digest = Sha256::digest(seed.as_bytes());
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
