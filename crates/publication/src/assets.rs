//! Branding Asset Library: safe import, magic-byte validation, alpha detection,
//! SHA-256 deduplication, revision tracking, thumbnail preview generation, and
//! in-use deletion protection.

use std::fs;
use std::path::{Component, Path, PathBuf};

use ruhmanga_batch::generate_entity_id;
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, Interpolation, OutputFormat, PixelFormat, PngCompression,
    ResizeMode, decode_image_bytes, encode_image_to_bytes, resize_with_mode,
};
use ruhmanga_storage::{StorageDatabase, now_unix_ms};
use sha2::{Digest, Sha256};

use crate::error::{PublicationError, PublicationResult};
use crate::naming::sanitize_component;
use crate::store;
use crate::types::{AssetType, BrandingAsset, BrandingAssetImportResult, BrandingAssetUsage};

pub const MAX_BRANDING_ASSET_BYTES: u64 = 64 * 1024 * 1024;
pub const PREVIEW_MAX_DIM: u32 = 384;

/// Rejects empty, non-existent, or path-traversal-tainted storage refs.
pub fn resolve_safe_storage_path(base_dir: &Path, storage_ref: &str) -> PublicationResult<PathBuf> {
    if storage_ref.trim().is_empty() {
        return Err(PublicationError::InvalidAsset {
            detail: "empty asset storage reference".to_owned(),
        });
    }
    let rel = Path::new(storage_ref);
    if rel.is_absolute() {
        return Err(PublicationError::InvalidAsset {
            detail: format!("asset storage reference must be relative, got `{storage_ref}`"),
        });
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(PublicationError::InvalidAsset {
                    detail: format!("path traversal component rejected in `{storage_ref}`"),
                });
            }
        }
    }
    Ok(base_dir.join(rel))
}

/// Validates and imports a local image file into the managed branding asset library.
///
/// - Validates magic bytes & decodes image via `ruhmanga-image` (never trusts filename extension).
/// - Preserves original bytes untouched inside `<assets_dir>/<asset_id>/r<rev>.<ext>`.
/// - Detects duplicate SHA-256 within the same `AssetType` (returns existing asset cleanly).
/// - Generates a bounded PNG preview thumbnail for fast UI display.
pub fn import_branding_asset(
    db: &StorageDatabase,
    assets_dir: &Path,
    input_path: &Path,
    asset_type: AssetType,
    display_name: Option<&str>,
    existing_asset_id: Option<&str>,
    license_info: Option<String>,
) -> PublicationResult<BrandingAssetImportResult> {
    if !input_path.exists() {
        return Err(PublicationError::InvalidAsset {
            detail: format!("asset file does not exist: `{}`", input_path.display()),
        });
    }
    let meta = fs::metadata(input_path).map_err(|e| PublicationError::io(input_path, &e))?;
    if !meta.is_file() {
        return Err(PublicationError::InvalidAsset {
            detail: format!(
                "asset path is not a regular file: `{}`",
                input_path.display()
            ),
        });
    }
    if meta.len() == 0 || meta.len() > MAX_BRANDING_ASSET_BYTES {
        return Err(PublicationError::InvalidAsset {
            detail: format!(
                "asset file size {} bytes out of allowed bounds (1..={MAX_BRANDING_ASSET_BYTES})",
                meta.len()
            ),
        });
    }

    let raw_bytes = fs::read(input_path).map_err(|e| PublicationError::io(input_path, &e))?;
    let mut hasher = Sha256::new();
    hasher.update(&raw_bytes);
    let sha256 = hex_string(&hasher.finalize());

    // Decode & verify real image content via magic bytes (ignores untrusted extension).
    let limits = ImageLimits::default();
    let decoded =
        decode_image_bytes(&raw_bytes, Some(raw_bytes.len() as u64), &limits).map_err(|e| {
            PublicationError::InvalidAsset {
                detail: format!("asset is not a valid PNG/JPEG/WebP image: {e}"),
            }
        })?;

    let has_alpha = decoded.buffer.format() == PixelFormat::Rgba8
        && decoded
            .buffer
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] < 255);

    // Duplicate detection (only when not explicitly uploading a new revision of an existing asset).
    if existing_asset_id.is_none()
        && let Some(existing) = store::find_branding_asset_by_sha(db, &sha256, asset_type)?
    {
        let preview_path = existing
            .preview_ref
            .as_deref()
            .and_then(|r| resolve_safe_storage_path(assets_dir, r).ok())
            .map(|p| p.to_string_lossy().into_owned());
        return Ok(BrandingAssetImportResult {
            asset: existing,
            duplicate: true,
            preview_path,
        });
    }

    let asset_id = match existing_asset_id {
        Some(id) if !id.trim().is_empty() => sanitize_component(id, "asset"),
        _ => generate_entity_id("asset"),
    };
    let revision = store::next_branding_asset_revision(db, &asset_id)?;
    let ext = match decoded.metadata.format {
        ruhmanga_image::ImageFormat::Png => "png",
        ruhmanga_image::ImageFormat::Jpeg => "jpg",
        ruhmanga_image::ImageFormat::Webp => "webp",
    };

    let rel_dir = PathBuf::from(&asset_id);
    let rel_file = rel_dir.join(format!("r{revision}.{ext}"));
    let rel_preview = rel_dir.join(format!("r{revision}_preview.png"));
    let storage_ref = rel_file.to_string_lossy().replace('\\', "/");
    let preview_ref = rel_preview.to_string_lossy().replace('\\', "/");

    let abs_file = resolve_safe_storage_path(assets_dir, &storage_ref)?;
    let abs_preview = resolve_safe_storage_path(assets_dir, &preview_ref)?;
    if let Some(parent) = abs_file.parent() {
        fs::create_dir_all(parent).map_err(|e| PublicationError::io(parent, &e))?;
    }
    write_atomic(&abs_file, &raw_bytes)?;

    // Generate bounded PNG thumbnail preview preserving alpha.
    let preview_buf =
        if decoded.buffer.width() > PREVIEW_MAX_DIM || decoded.buffer.height() > PREVIEW_MAX_DIM {
            let scale = (f64::from(PREVIEW_MAX_DIM) / f64::from(decoded.buffer.width()))
                .min(f64::from(PREVIEW_MAX_DIM) / f64::from(decoded.buffer.height()));
            let tw = (f64::from(decoded.buffer.width()) * scale).round().max(1.0) as u32;
            let th = (f64::from(decoded.buffer.height()) * scale)
                .round()
                .max(1.0) as u32;
            resize_with_mode(
                &decoded.buffer,
                ImageSize::new(tw, th)?,
                ResizeMode::Exact,
                Interpolation::Lanczos3,
                [0, 0, 0, 0],
            )?
            .image
        } else {
            decoded.buffer.clone()
        };
    let preview_bytes = encode_image_to_bytes(
        &preview_buf,
        OutputFormat::Png {
            compression: PngCompression::Fast,
        },
        [255, 255, 255],
    )?;
    write_atomic(&abs_preview, &preview_bytes)?;

    let fallback_name = input_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Branding Asset");
    let final_name = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_owned();

    let asset = BrandingAsset {
        asset_id,
        revision,
        display_name: final_name,
        asset_type,
        original_format: decoded.metadata.format.as_str().to_owned(),
        width: decoded.buffer.width(),
        height: decoded.buffer.height(),
        has_alpha,
        sha256,
        storage_ref,
        license_info,
        preview_ref: Some(preview_ref),
        created_unix_ms: now_unix_ms(),
        is_current: true,
    };
    store::insert_branding_asset(db, &asset)?;

    Ok(BrandingAssetImportResult {
        asset,
        duplicate: false,
        preview_path: Some(abs_preview.to_string_lossy().into_owned()),
    })
}

/// Loads and verifies an imported branding asset image from disk (re-checking SHA-256).
pub fn load_branding_asset_image(
    assets_dir: &Path,
    asset: &BrandingAsset,
) -> PublicationResult<ImageBuffer> {
    let abs = resolve_safe_storage_path(assets_dir, &asset.storage_ref)?;
    if !abs.exists() {
        return Err(PublicationError::MissingAsset {
            asset_id: format!("{}@r{}", asset.asset_id, asset.revision),
        });
    }
    let bytes = fs::read(&abs).map_err(|e| PublicationError::io(&abs, &e))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let actual_sha = hex_string(&hasher.finalize());
    if actual_sha != asset.sha256 {
        return Err(PublicationError::InvalidAsset {
            detail: format!(
                "branding asset `{}@r{}` checksum mismatch (expected {}, actual {actual_sha})",
                asset.asset_id, asset.revision, asset.sha256
            ),
        });
    }
    let decoded = decode_image_bytes(&bytes, Some(bytes.len() as u64), &ImageLimits::default())
        .map_err(|e| PublicationError::InvalidAsset {
            detail: format!("failed to decode branding asset `{}`: {e}", asset.asset_id),
        })?;
    Ok(decoded.buffer)
}

/// Safely removes an unreferenced branding asset (refuses if referenced by any profile, template, or publication).
pub fn remove_branding_asset(
    db: &StorageDatabase,
    assets_dir: &Path,
    asset_id: &str,
) -> PublicationResult<BrandingAssetUsage> {
    let _existing = store::get_branding_asset(db, asset_id, None)?;
    let usage = store::get_branding_asset_usage(db, asset_id)?;
    if !usage.removable {
        let mut refs = Vec::new();
        if !usage.referenced_by_profiles.is_empty() {
            refs.push(format!("profiles {:?}", usage.referenced_by_profiles));
        }
        if !usage.referenced_by_templates.is_empty() {
            refs.push(format!("templates {:?}", usage.referenced_by_templates));
        }
        if !usage.referenced_by_publications.is_empty() {
            refs.push(format!(
                "publications {:?}",
                usage.referenced_by_publications
            ));
        }
        return Err(PublicationError::AssetInUse {
            asset_id: asset_id.to_owned(),
            used_by: refs.join(", "),
        });
    }
    store::delete_branding_asset_rows(db, asset_id)?;
    let dir = resolve_safe_storage_path(assets_dir, asset_id)?;
    if dir.exists() && dir.is_dir() {
        let _ = fs::remove_dir_all(&dir);
    }
    Ok(usage)
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> PublicationResult<()> {
    let tmp = dest.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| PublicationError::io(&tmp, &e))?;
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&tmp, dest).map_err(|e| PublicationError::io(dest, &e))?;
    Ok(())
}

fn hex_string(digest: &[u8]) -> String {
    let mut s = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}
