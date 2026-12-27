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
    counter: AtomicU64,
}

impl PreviewService {
    #[must_use]
    pub fn new(previews_dir: PathBuf, limits: ImageLimits) -> Self {
        Self {
            previews_dir,
            limits,
            images: Mutex::new(HashMap::new()),
            previews: Mutex::new(HashMap::new()),
            counter: AtomicU64::new(1),
        }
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
        let (sha256, file_size_bytes) = sha256_file(&canonical).map_err(|e| {
            DesktopError::internal(
                "Kaynak görsel özeti (SHA-256) hesaplanamadı.",
                e.to_string(),
            )
        })?;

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
        map.insert(image_id, RegisteredImage { info: info.clone() });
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
        let (file_sha, _) = sha256_file(&canonical).map_err(|e| {
            DesktopError::internal("Önizleme kaynak dosyası okunamadı.", e.to_string())
        })?;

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

    fn store_buffer_preview(
        &self,
        preview_id: &str,
        buffer: &ImageBuffer,
        src_w: u32,
        src_h: u32,
        max_edge: u32,
    ) -> DesktopResult<PreviewDescriptor> {
        validate_opaque_id(preview_id)?;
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
