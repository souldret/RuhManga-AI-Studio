//! Streaming SHA-256 hashing and binary integrity verification for local model files.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{ModelError, ModelResult};
use crate::manifest::{ModelFileSpec, ModelFormat, ModelManifest};

const HASH_CHUNK_BYTES: usize = 64 * 1024;
const HEADER_INSPECT_BYTES: usize = 512;

/// Outcome of verifying one file belonging to a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVerificationReport {
    pub filename: String,
    pub expected_size_bytes: u64,
    pub actual_size_bytes: u64,
    pub expected_sha256: String,
    pub actual_sha256: String,
    pub matched: bool,
}

/// Aggregated verification result for all files in a `ModelManifest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelVerificationReport {
    pub model_id: String,
    pub revision: String,
    pub verified: bool,
    pub from_cache: bool,
    pub files: Vec<FileVerificationReport>,
}

/// Computes lowercase hex SHA-256 and exact byte count by streaming the file in 64 KiB chunks.
pub fn compute_file_sha256_streaming(path: &Path) -> ModelResult<(String, u64)> {
    let file = File::open(path).map_err(|err| ModelError::io(path, err))?;
    let mut reader = BufReader::with_capacity(HASH_CHUNK_BYTES, file);
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; HASH_CHUNK_BYTES];
    let mut total_bytes = 0_u64;
    let mut header_buf = Vec::with_capacity(HEADER_INSPECT_BYTES);

    loop {
        let read_n = reader
            .read(&mut buf)
            .map_err(|err| ModelError::io(path, err))?;
        if read_n == 0 {
            break;
        }
        if header_buf.len() < HEADER_INSPECT_BYTES {
            let need = (HEADER_INSPECT_BYTES - header_buf.len()).min(read_n);
            header_buf.extend_from_slice(&buf[..need]);
        }
        hasher.update(&buf[..read_n]);
        total_bytes =
            total_bytes
                .checked_add(read_n as u64)
                .ok_or_else(|| ModelError::CorruptedModel {
                    model_id: path.display().to_string(),
                    detail: "file size overflow during streaming hash".to_owned(),
                })?;
    }

    reject_pointer_or_html_header(path, &header_buf)?;

    let digest = hasher.finalize();
    Ok((bytes_to_lower_hex(&digest), total_bytes))
}

/// Inspects leading bytes to reject Git LFS pointers or HTML error pages before using a file.
pub fn reject_pointer_or_html_header(path: &Path, header: &[u8]) -> ModelResult<()> {
    if header.starts_with(b"version https://git-lfs.github.com/spec/") {
        return Err(ModelError::GitLfsPointerDetected {
            path: path.to_path_buf(),
        });
    }

    let trimmed = header
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(32)
        .collect::<Vec<u8>>();
    if let Ok(prefix) = std::str::from_utf8(&trimmed) {
        let lower = prefix.to_ascii_lowercase();
        if lower.starts_with("<!doctype html")
            || lower.starts_with("<html")
            || lower.starts_with("<?xml")
        {
            return Err(ModelError::HtmlErrorPageDetected {
                path: path.to_path_buf(),
            });
        }
    }

    Ok(())
}

/// Performs full streaming size + SHA-256 + basic format verification on a single model file.
pub fn verify_model_file(
    manifest: &ModelManifest,
    file_spec: &ModelFileSpec,
    path: &Path,
) -> ModelResult<FileVerificationReport> {
    if !path.is_file() {
        return Err(ModelError::ModelNotInstalled {
            model_id: manifest.model_id.clone(),
        });
    }

    let (actual_sha256, actual_size_bytes) = compute_file_sha256_streaming(path)?;

    if actual_size_bytes != file_spec.file_size_bytes {
        return Err(ModelError::SizeMismatch {
            model_id: manifest.model_id.clone(),
            filename: file_spec.filename.clone(),
            expected: file_spec.file_size_bytes,
            actual: actual_size_bytes,
        });
    }

    let expected_lower = file_spec.sha256.to_ascii_lowercase();
    if actual_sha256 != expected_lower {
        return Err(ModelError::HashMismatch {
            model_id: manifest.model_id.clone(),
            filename: file_spec.filename.clone(),
            expected: expected_lower,
            actual: actual_sha256,
        });
    }

    // Format magic sanity check for GGUF (ONNX is protobuf without fixed 4-byte magic).
    if file_spec.role == crate::manifest::ModelFileRole::PrimaryModel
        && manifest.model_format == ModelFormat::Gguf
    {
        let mut magic = [0_u8; 4];
        let mut f = File::open(path).map_err(|err| ModelError::io(path, err))?;
        f.read_exact(&mut magic)
            .map_err(|err| ModelError::io(path, err))?;
        if &magic != b"GGUF" {
            return Err(ModelError::CorruptedModel {
                model_id: manifest.model_id.clone(),
                detail: "GGUF model file is missing `GGUF` magic header".to_owned(),
            });
        }
    }

    Ok(FileVerificationReport {
        filename: file_spec.filename.clone(),
        expected_size_bytes: file_spec.file_size_bytes,
        actual_size_bytes,
        expected_sha256: expected_lower,
        actual_sha256,
        matched: true,
    })
}

/// Metadata summary parsed safely from a GGUF file header (without loading weights).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GgufHeaderInfo {
    pub version: u32,
    pub tensor_count: u64,
    pub metadata_kv_count: u64,
    pub architecture: Option<String>,
    pub model_name: Option<String>,
    pub context_length: Option<u32>,
    pub tokenizer_model: Option<String>,
    pub has_chat_template: bool,
}

/// Parses GGUF v2/v3 magic header and selected top-level metadata keys safely via streaming reads.
pub fn inspect_gguf_header(path: &Path) -> ModelResult<GgufHeaderInfo> {
    use std::io::BufReader;

    let f = File::open(path).map_err(|err| ModelError::io(path, err))?;
    let mut r = BufReader::new(f);

    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)
        .map_err(|err| ModelError::io(path, err))?;
    if &magic != b"GGUF" {
        return Err(ModelError::CorruptedModel {
            model_id: path.display().to_string(),
            detail: "file does not begin with `GGUF` magic bytes".to_owned(),
        });
    }

    let version = read_u32_le(&mut r, path)?;
    if version != 2 && version != 3 {
        return Err(ModelError::CorruptedModel {
            model_id: path.display().to_string(),
            detail: format!("unsupported GGUF version `{version}` (expected 2 or 3)"),
        });
    }
    let tensor_count = read_u64_le(&mut r, path)?;
    let metadata_kv_count = read_u64_le(&mut r, path)?;

    let mut architecture = None;
    let mut model_name = None;
    let mut context_length = None;
    let mut tokenizer_model = None;
    let mut has_chat_template = false;

    // Inspect up to 256 metadata entries safely (skipping huge arrays like vocab token lists).
    let inspect_limit = metadata_kv_count.min(256);
    for _ in 0..inspect_limit {
        let Ok(key) = read_gguf_string(&mut r, path, 512) else {
            break;
        };
        let Ok(vtype) = read_u32_le(&mut r, path) else {
            break;
        };
        match vtype {
            // GGUF_TYPE_STRING = 8
            8 => {
                let want_value = matches!(
                    key.as_str(),
                    "general.architecture" | "general.name" | "tokenizer.ggml.model"
                );
                if key == "tokenizer.chat_template" {
                    has_chat_template = true;
                }
                if want_value {
                    if let Ok(val) = read_gguf_string(&mut r, path, 4096) {
                        match key.as_str() {
                            "general.architecture" => architecture = Some(val),
                            "general.name" => model_name = Some(val),
                            "tokenizer.ggml.model" => tokenizer_model = Some(val),
                            _ => {}
                        }
                    } else {
                        break;
                    }
                } else if skip_gguf_value(&mut r, vtype, path).is_err() {
                    break;
                }
            }
            // GGUF_TYPE_UINT32 = 4, INT32 = 5
            4 | 5 => {
                let Ok(val) = read_u32_le(&mut r, path) else {
                    break;
                };
                if key.ends_with(".context_length") {
                    context_length = Some(val);
                }
            }
            // GGUF_TYPE_UINT64 = 10, INT64 = 11
            10 | 11 => {
                let Ok(val) = read_u64_le(&mut r, path) else {
                    break;
                };
                if key.ends_with(".context_length") {
                    context_length = u32::try_from(val).ok();
                }
            }
            _ => {
                if skip_gguf_value(&mut r, vtype, path).is_err() {
                    break;
                }
            }
        }
    }

    Ok(GgufHeaderInfo {
        version,
        tensor_count,
        metadata_kv_count,
        architecture,
        model_name,
        context_length,
        tokenizer_model,
        has_chat_template,
    })
}

fn read_u32_le<R: Read>(r: &mut R, path: &Path) -> ModelResult<u32> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)
        .map_err(|err| ModelError::io(path, err))?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64_le<R: Read>(r: &mut R, path: &Path) -> ModelResult<u64> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf)
        .map_err(|err| ModelError::io(path, err))?;
    Ok(u64::from_le_bytes(buf))
}

fn read_gguf_string<R: Read>(r: &mut R, path: &Path, max_len: usize) -> ModelResult<String> {
    let len_u64 = read_u64_le(r, path)?;
    let len = usize::try_from(len_u64).map_err(|_| ModelError::CorruptedModel {
        model_id: path.display().to_string(),
        detail: "GGUF string length overflow".to_owned(),
    })?;
    if len > max_len {
        return Err(ModelError::CorruptedModel {
            model_id: path.display().to_string(),
            detail: format!("GGUF string length {len} exceeds limit {max_len}"),
        });
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)
        .map_err(|err| ModelError::io(path, err))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn skip_bytes<R: Read>(r: &mut R, mut count: u64, path: &Path) -> ModelResult<()> {
    let mut scratch = [0u8; 4096];
    while count > 0 {
        let take = usize::try_from(count.min(scratch.len() as u64)).unwrap_or(scratch.len());
        r.read_exact(&mut scratch[..take])
            .map_err(|err| ModelError::io(path, err))?;
        count -= take as u64;
    }
    Ok(())
}

fn skip_gguf_value<R: Read>(r: &mut R, vtype: u32, path: &Path) -> ModelResult<()> {
    match vtype {
        0 | 1 | 7 => skip_bytes(r, 1, path), // u8, i8, bool
        2 | 3 => skip_bytes(r, 2, path),     // u16, i16
        4..=6 => skip_bytes(r, 4, path),     // u32, i32, f32
        10..=12 => skip_bytes(r, 8, path),   // u64, i64, f64
        8 => {
            let len = read_u64_le(r, path)?;
            if len > 64 * 1024 * 1024 {
                return Err(ModelError::CorruptedModel {
                    model_id: path.display().to_string(),
                    detail: "GGUF string exceeds 64 MiB safety bound".to_owned(),
                });
            }
            skip_bytes(r, len, path)
        }
        9 => {
            // GGUF_TYPE_ARRAY
            let elem_type = read_u32_le(r, path)?;
            let count = read_u64_le(r, path)?;
            if count > 2_000_000 {
                return Err(ModelError::CorruptedModel {
                    model_id: path.display().to_string(),
                    detail: "GGUF array exceeds safety count limit".to_owned(),
                });
            }
            match elem_type {
                0 | 1 | 7 => skip_bytes(r, count, path),
                2 | 3 => skip_bytes(r, count.saturating_mul(2), path),
                4..=6 => skip_bytes(r, count.saturating_mul(4), path),
                10..=12 => skip_bytes(r, count.saturating_mul(8), path),
                _ => {
                    for _ in 0..count {
                        skip_gguf_value(r, elem_type, path)?;
                    }
                    Ok(())
                }
            }
        }
        _ => Err(ModelError::CorruptedModel {
            model_id: path.display().to_string(),
            detail: format!("unknown GGUF metadata value type `{vtype}`"),
        }),
    }
}

/// Encodes raw hash bytes to a lowercase hexadecimal string.
#[must_use]
pub fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_git_lfs_pointer_and_html_pages() {
        let p = Path::new("detector.onnx");
        assert!(matches!(
            reject_pointer_or_html_header(
                p,
                b"version https://git-lfs.github.com/spec/v1\noid sha256:abc\n"
            ),
            Err(ModelError::GitLfsPointerDetected { .. })
        ));
        assert!(matches!(
            reject_pointer_or_html_header(p, b"  <!DOCTYPE html><html>404</html>"),
            Err(ModelError::HtmlErrorPageDetected { .. })
        ));
        assert!(reject_pointer_or_html_header(p, b"\x08\x09\x12\x04onnx").is_ok());
    }
}
