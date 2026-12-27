//! Runtime-independent image processing engine for RuhManga AI Studio.
//!
//! Provides safe decoding/encoding (PNG, JPEG, WebP), configurable memory limits,
//! canonical spatial coordinates & transforms, resize/letterbox preprocessing,
//! smart overlapping tiling, deterministic ownership-based stitching, text masks,
//! and AI tensor preprocessing without depending on ONNX Runtime or CUDA.

pub mod buffer;
pub mod decode;
pub mod encode;
pub mod error;
pub mod geometry;
pub mod limits;
pub mod mask;
pub mod resize;
pub mod stitching;
pub mod tensor;
pub mod tile;
pub mod transform;

pub use buffer::{ImageBuffer, ImageView, PixelFormat};
pub use decode::{
    DecodedImage, ImageFormat, ImageMetadata, decode_image_bytes, decode_image_file,
    detect_format_from_bytes, inspect_image_bytes, inspect_image_file,
};
pub use encode::{
    OutputFormat, PngCompression, SaveOptions, SavedImageInfo, encode_image_to_bytes,
    save_image_file,
};
pub use error::{ImageError, ImageResult};
pub use geometry::{CropBoundsPolicy, FloatPoint, FloatRect, ImageSize, PixelRect};
pub use limits::{
    ImageLimits, MemoryEstimate, checked_buffer_bytes, checked_pixel_offset, checked_row_stride,
};
pub use mask::{MaskBuffer, MaskKind, composite_with_mask};
pub use resize::{
    Interpolation, LetterboxAlignment, Padding, ResizeMode, ResizeResult, fit_aspect_size,
    letterbox_resize, letterbox_resize_aligned, pad_image, resize_exact, resize_fit_aspect,
    resize_with_mode,
};
pub use stitching::{TileStitcher, stitch_from_manifest};
pub use tensor::{
    AlphaPolicy, ChannelOrder, Normalization, TensorBufferF32, TensorBufferU8, TensorLayout,
    TensorPreprocessConfig, image_to_tensor_f32, image_to_tensor_u8,
};
pub use tile::{
    TILE_MANIFEST_SCHEMA_VERSION, TileConfig, TileManifest, TileManifestEntry, TileOverlap,
    TilePlan, TileSpec, TilingMode, extract_tiles_to_dir, load_and_validate_manifest,
    resolve_safe_tile_path,
};
pub use transform::{RoundingPolicy, SpatialTransform, rasterize_float_rect};

/// Generates a deterministic synthetic RGB8 pattern where every `(x, y)` region has
/// unique, position-dependent color structure for pixel-perfect round-trip validation.
pub fn generate_deterministic_pattern(
    size: ImageSize,
    format: PixelFormat,
) -> ImageResult<ImageBuffer> {
    let w = size.width();
    let h = size.height();
    let bpp = usize::from(format.channels());
    let total_bytes = usize::try_from(checked_buffer_bytes(size, format.bytes_per_pixel())?)
        .map_err(|_| ImageError::ArithmeticOverflow {
            context: "generate_deterministic_pattern byte size",
        })?;

    let mut data = Vec::with_capacity(total_bytes);
    for y in 0..h {
        for x in 0..w {
            let r = ((x.wrapping_mul(7) ^ y.wrapping_mul(13)) & 0xFF) as u8;
            let g = ((x.wrapping_add(y.wrapping_mul(3))) & 0xFF) as u8;
            let b = ((x.wrapping_mul(3) ^ y.wrapping_add(17)) & 0xFF) as u8;
            match format {
                PixelFormat::Grayscale8 => data.push(r ^ g),
                PixelFormat::Rgb8 => data.extend_from_slice(&[r, g, b]),
                PixelFormat::Rgba8 => {
                    let a = (((x ^ y) & 0x7F) as u8).saturating_add(128);
                    data.extend_from_slice(&[r, g, b, a]);
                }
            }
        }
    }
    debug_assert_eq!(data.len(), (w as usize) * (h as usize) * bpp);
    ImageBuffer::from_raw(size, format, data)
}
