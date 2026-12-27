//! Japanese Manga OCR Vision Encoder-Decoder engine (`mayocream/manga-ocr-onnx` &
//! `l0wgear/manga-ocr-2025-onnx`) with pure-Rust character vocabulary decoding, single-pass
//! ViT encoder, autoregressive greedy decoder, real token probabilities, and truncation/loop guards.

use std::path::Path;
use std::time::{Duration, Instant};

use ruhmanga_core::probe_native_libraries;
use ruhmanga_image::{
    AlphaPolicy, ChannelOrder, ImageBuffer, ImageLimits, ImageSize, Interpolation, Normalization,
    PixelFormat, TensorLayout, TensorPreprocessConfig, image_to_tensor_f32, resize_exact,
};
use ruhmanga_inference::{
    ComputeDevice, InferenceSession, RuntimeConfig, SessionConfig, TensorInput, initialize_runtime,
    provider::is_cudnn9_present,
};
use ruhmanga_models::{ModelManifest, ModelStorage};
use serde::Deserialize;
use tracing::{info, warn};

use crate::error::{OcrError, OcrResultError};
use crate::normalization::normalize_ocr_text;

/// Manga OCR standard ViT input resolution (`224 x 224`, verified from `preprocessor_config.json`).
pub const MANGA_OCR_INPUT_SIZE: u32 = 224;

#[derive(Debug, Deserialize)]
struct GenerationConfigJson {
    decoder_start_token_id: Option<i64>,
    eos_token_id: Option<i64>,
    pad_token_id: Option<i64>,
    max_length: Option<usize>,
}

/// Pure-Rust character-level tokenizer backed by Manga OCR's verified `vocab.txt` and `generation_config.json`.
#[derive(Debug, Clone)]
pub struct MangaOcrTokenizer {
    vocab: Vec<String>,
    pub start_token_id: i64,
    pub eos_token_id: i64,
    pub pad_token_id: i64,
    pub unk_token_id: i64,
    pub default_max_length: usize,
}

impl MangaOcrTokenizer {
    /// Loads `vocab.txt` and `generation_config.json` from a verified model bundle.
    pub fn load(vocab_path: &Path, gen_cfg_path: &Path) -> OcrResultError<Self> {
        let vocab_text =
            std::fs::read_to_string(vocab_path).map_err(|err| OcrError::io(vocab_path, err))?;
        let vocab: Vec<String> = vocab_text.lines().map(ToOwned::to_owned).collect();
        if vocab.len() < 10 {
            return Err(OcrError::VocabularyMismatch {
                model_id: "manga-ocr".to_owned(),
                detail: format!("vocab.txt has suspiciously few entries ({})", vocab.len()),
            });
        }

        let gen_raw =
            std::fs::read_to_string(gen_cfg_path).map_err(|err| OcrError::io(gen_cfg_path, err))?;
        let gen_cfg: GenerationConfigJson =
            serde_json::from_str(&gen_raw).map_err(|err| OcrError::Json {
                detail: format!("invalid generation_config.json: {err}"),
            })?;

        let start_token_id = gen_cfg
            .decoder_start_token_id
            .or_else(|| find_token_id(&vocab, "[CLS]"))
            .unwrap_or(2);
        let eos_token_id = gen_cfg
            .eos_token_id
            .or_else(|| find_token_id(&vocab, "[SEP]"))
            .unwrap_or(3);
        let pad_token_id = gen_cfg
            .pad_token_id
            .or_else(|| find_token_id(&vocab, "[PAD]"))
            .unwrap_or(0);
        let unk_token_id = find_token_id(&vocab, "[UNK]").unwrap_or(1);
        let default_max_length = gen_cfg.max_length.unwrap_or(300).clamp(16, 300);

        Ok(Self {
            vocab,
            start_token_id,
            eos_token_id,
            pad_token_id,
            unk_token_id,
            default_max_length,
        })
    }

    /// Number of entries in `vocab.txt`.
    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    /// Decodes generated token IDs into raw text, skipping special tokens (`[PAD]`, `[CLS]`,
    /// `[SEP]`, `[MASK]`), counting `[UNK]` tokens and validating token ID bounds.
    pub fn decode_tokens(&self, token_ids: &[i64]) -> OcrResultError<(String, usize)> {
        let mut out = String::new();
        let mut unk_count = 0usize;

        for &tid in token_ids {
            if tid == self.start_token_id || tid == self.eos_token_id || tid == self.pad_token_id {
                continue;
            }
            let idx = usize::try_from(tid).map_err(|_| OcrError::InvalidModelOutput {
                detail: format!("negative token ID `{tid}` produced by Manga OCR decoder"),
            })?;
            let tok = self
                .vocab
                .get(idx)
                .ok_or_else(|| OcrError::InvalidModelOutput {
                    detail: format!(
                        "token ID `{tid}` out of vocabulary range ({})",
                        self.vocab.len()
                    ),
                })?;

            if tid == self.unk_token_id || tok == "[UNK]" {
                unk_count += 1;
                continue;
            }
            if tok == "[MASK]" || tok.starts_with("<unused") {
                continue;
            }
            // BERT WordPiece subword marker `##` is stripped if ever encountered.
            let piece = tok.strip_prefix("##").unwrap_or(tok.as_str());
            out.push_str(piece);
        }

        Ok((out, unk_count))
    }
}

fn find_token_id(vocab: &[String], token: &str) -> Option<i64> {
    vocab
        .iter()
        .position(|t| t == token)
        .and_then(|i| i64::try_from(i).ok())
}

/// Output of a single Manga OCR recognition pass over one crop.
#[derive(Debug, Clone)]
pub struct MangaOcrOutput {
    pub raw_text: String,
    pub normalized_text: String,
    pub token_ids: Vec<i64>,
    pub mean_token_probability: Option<f32>,
    pub unknown_token_count: usize,
    pub truncated: bool,
    pub repetition_detected: bool,
    pub preprocess_duration: Duration,
    pub encoder_duration: Duration,
    pub decoder_duration: Duration,
    pub decode_text_duration: Duration,
}

/// Reusable Manga OCR session holding verified ViT encoder + BERT autoregressive decoder.
///
/// NOTE: Upstream ONNX export (`encoder_model.onnx` + `decoder_model.onnx`) does not include
/// a KV-cache graph (`kv_cache_used = false`), reported transparently in result metadata.
#[derive(Debug)]
pub struct MangaOcrSession {
    manifest: ModelManifest,
    encoder: InferenceSession,
    decoder: InferenceSession,
    tokenizer: MangaOcrTokenizer,
    vocab_sha256: Option<String>,
    fallback_reason_override: Option<String>,
    load_duration: Duration,
}

impl MangaOcrSession {
    /// Verifies all files in the Manga OCR bundle and loads both encoder and decoder sessions once.
    pub fn load(
        manifest: &ModelManifest,
        storage: &ModelStorage,
        runtime_config: &RuntimeConfig,
        device: ComputeDevice,
        cuda_device_id: i32,
    ) -> OcrResultError<Self> {
        let started = Instant::now();
        let encoder_path = storage.resolve_verified_file_path(manifest, "encoder_model.onnx")?;
        let decoder_path = storage.resolve_verified_file_path(manifest, "decoder_model.onnx")?;
        let vocab_path = storage.resolve_verified_file_path(manifest, "vocab.txt")?;
        let gen_cfg_path =
            storage.resolve_verified_file_path(manifest, "generation_config.json")?;
        let vocab_sha256 = manifest
            .files
            .iter()
            .find(|f| f.filename == "vocab.txt")
            .map(|f| f.sha256.clone());

        let tokenizer = MangaOcrTokenizer::load(&vocab_path, &gen_cfg_path)?;
        let runtime = initialize_runtime(runtime_config)?;

        let mut effective_request = device;
        let mut fallback_reason_override = None;
        if device == ComputeDevice::Auto {
            let extra_dirs: Vec<std::path::PathBuf> = runtime
                .library_dir()
                .map(|d| vec![d.to_path_buf()])
                .unwrap_or_default();
            let probes = probe_native_libraries(&extra_dirs);
            if !is_cudnn9_present(&probes) {
                let reason = "cuDNN 9 (cudnn64_9.dll) not detected — required for ViT/Conv Manga OCR on CUDAExecutionProvider; fell back to CPUExecutionProvider".to_owned();
                warn!(fallback_reason = %reason, "Auto mode: cuDNN 9 unavailable for Manga OCR; using CPUExecutionProvider");
                effective_request = ComputeDevice::Cpu;
                fallback_reason_override = Some(reason);
            }
        }

        let sess_cfg = SessionConfig {
            device: effective_request,
            cuda_device_id,
            ..SessionConfig::default()
        };

        let encoder = InferenceSession::from_file(&runtime, &encoder_path, &sess_cfg)?;
        let decoder = InferenceSession::from_file(&runtime, &decoder_path, &sess_cfg)?;

        // Validate vocabulary size against decoder output logits last dimension if fixed.
        if let Some(logits_meta) = decoder
            .metadata()
            .outputs
            .iter()
            .find(|o| o.name == "logits")
            && let Some(ruhmanga_inference::TensorDimension::Fixed { size }) =
                logits_meta.dimensions.last()
            && (*size as usize) != tokenizer.vocab_size()
        {
            return Err(OcrError::VocabularyMismatch {
                model_id: manifest.model_id.clone(),
                detail: format!(
                    "decoder logits vocab dimension ({size}) does not match vocab.txt ({})",
                    tokenizer.vocab_size()
                ),
            });
        }

        let load_duration = started.elapsed();
        info!(
            model_id = %manifest.model_id,
            vocab_size = tokenizer.vocab_size(),
            effective_provider = %encoder.effective_provider(),
            load_ms = load_duration.as_secs_f64() * 1000.0,
            "Manga OCR encoder+decoder sessions loaded"
        );

        Ok(Self {
            manifest: manifest.clone(),
            encoder,
            decoder,
            tokenizer,
            vocab_sha256,
            fallback_reason_override,
            load_duration,
        })
    }

    #[must_use]
    pub fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }

    #[must_use]
    pub fn effective_provider(&self) -> String {
        self.encoder.effective_provider().to_string()
    }

    #[must_use]
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason_override
            .as_deref()
            .or_else(|| self.encoder.fallback_reason())
    }

    #[must_use]
    pub fn vocabulary_sha256(&self) -> Option<&str> {
        self.vocab_sha256.as_deref()
    }

    #[must_use]
    pub const fn load_duration(&self) -> Duration {
        self.load_duration
    }

    /// Preprocesses one crop using Manga OCR's verified pipeline:
    /// `Original -> Grayscale -> 3-channel RGB -> 224x224 Bilinear -> (x/255 - 0.5)/0.5 NCHW`.
    pub fn prepare_encoder_tensor(
        crop: &ImageBuffer,
        limits: &ImageLimits,
    ) -> OcrResultError<ruhmanga_image::TensorBufferF32> {
        // Upstream `kha-white/manga-ocr` converts every crop to L (grayscale) then back to RGB.
        let rgb = match crop.format() {
            PixelFormat::Rgb8 => crop.clone(),
            PixelFormat::Rgba8 | PixelFormat::Grayscale8 => crop.to_rgb8(Some([255, 255, 255]))?,
        };
        let gray = rgb.to_grayscale8(Some([255, 255, 255]))?;
        let gray_rgb = gray.to_rgb8(Some([255, 255, 255]))?;

        let target = ImageSize::new(MANGA_OCR_INPUT_SIZE, MANGA_OCR_INPUT_SIZE)?;
        let resized = resize_exact(&gray_rgb, target, Interpolation::Bilinear)?;

        let cfg = TensorPreprocessConfig {
            layout: TensorLayout::Nchw,
            channel_order: ChannelOrder::Rgb,
            include_batch_dim: true,
            normalization: Normalization::ScaleNeg1Pos1,
            alpha_policy: AlphaPolicy::CompositeOver {
                background: [255, 255, 255],
            },
        };
        Ok(image_to_tensor_f32(&resized.image, &cfg, None, limits)?)
    }

    /// Runs ViT encoder ONCE and executes autoregressive greedy decoding until EOS,
    /// repetition guard, or `max_tokens`.
    pub fn recognize_crop(
        &mut self,
        crop: &ImageBuffer,
        max_tokens: usize,
        apply_nfkc: bool,
        limits: &ImageLimits,
    ) -> OcrResultError<MangaOcrOutput> {
        let t_pre = Instant::now();
        let pixel_tensor = Self::prepare_encoder_tensor(crop, limits)?;
        let preprocess_duration = t_pre.elapsed();

        // 1. Run encoder ONCE per crop.
        let enc_out = self.encoder.run_named(&[(
            "pixel_values",
            TensorInput::Float32 {
                shape: &pixel_tensor.shape,
                data: &pixel_tensor.data,
            },
        )])?;
        let encoder_duration = enc_out.duration;
        let (enc_shape, enc_hidden) = enc_out.get_f32("last_hidden_state")?;
        if enc_shape.len() != 3 || enc_shape[0] != 1 {
            return Err(OcrError::InvalidModelOutput {
                detail: format!(
                    "expected encoder last_hidden_state rank-3 [1, seq, dim], got {enc_shape:?}"
                ),
            });
        }

        // 2. Autoregressive greedy decoding loop (reusing `enc_hidden` without re-running encoder).
        let cap = max_tokens.min(self.tokenizer.default_max_length).max(1);
        let mut token_ids: Vec<i64> = Vec::with_capacity(cap.min(64) + 1);
        token_ids.push(self.tokenizer.start_token_id);

        let mut token_probs: Vec<f32> = Vec::new();
        let mut decoder_duration = Duration::ZERO;
        let mut hit_eos = false;
        let mut repetition_detected = false;

        for _step in 0..cap {
            let seq_len = token_ids.len();
            let dec_out = self.decoder.run_named(&[
                (
                    "input_ids",
                    TensorInput::Int64 {
                        shape: &[1, seq_len],
                        data: &token_ids,
                    },
                ),
                (
                    "encoder_hidden_states",
                    TensorInput::Float32 {
                        shape: enc_shape,
                        data: enc_hidden,
                    },
                ),
            ])?;
            decoder_duration += dec_out.duration;

            let (logits_shape, logits_data) = dec_out.get_f32("logits")?;
            if logits_shape.len() != 3 || logits_shape[0] != 1 || logits_shape[1] != seq_len {
                return Err(OcrError::InvalidModelOutput {
                    detail: format!(
                        "unexpected decoder logits shape {logits_shape:?} for seq_len={seq_len}"
                    ),
                });
            }
            let vocab_size = logits_shape[2];
            if vocab_size == 0 {
                return Err(OcrError::InvalidModelOutput {
                    detail: "decoder returned zero-size vocabulary dimension".to_owned(),
                });
            }

            let last_offset = (seq_len - 1) * vocab_size;
            let last_logits = &logits_data[last_offset..last_offset + vocab_size];
            let (next_id, prob) = argmax_and_softmax_prob(last_logits)?;

            if next_id == self.tokenizer.eos_token_id {
                hit_eos = true;
                token_ids.push(next_id);
                break;
            }

            token_ids.push(next_id);
            if next_id != self.tokenizer.pad_token_id && next_id != self.tokenizer.start_token_id {
                token_probs.push(prob);
            }

            if detect_token_repetition_loop(&token_ids) {
                repetition_detected = true;
                break;
            }
        }

        let truncated = !hit_eos && !repetition_detected;

        let t_dec_txt = Instant::now();
        let (raw_text, unknown_token_count) = self.tokenizer.decode_tokens(&token_ids)?;
        let normalized_text = normalize_ocr_text(&raw_text, apply_nfkc);
        let decode_text_duration = t_dec_txt.elapsed();

        let mean_token_probability = if token_probs.is_empty() {
            None
        } else {
            let sum: f64 = token_probs.iter().map(|&p| f64::from(p)).sum();
            Some((sum / (token_probs.len() as f64)) as f32)
        };

        Ok(MangaOcrOutput {
            raw_text,
            normalized_text,
            token_ids,
            mean_token_probability,
            unknown_token_count,
            truncated,
            repetition_detected,
            preprocess_duration,
            encoder_duration,
            decoder_duration,
            decode_text_duration,
        })
    }
}

/// Computes `argmax` and numerically stable softmax probability of the winning token.
pub(crate) fn argmax_and_softmax_prob(logits: &[f32]) -> OcrResultError<(i64, f32)> {
    let mut best_idx = 0usize;
    let mut best_val = f32::NEG_INFINITY;
    for (i, &v) in logits.iter().enumerate() {
        if !v.is_finite() {
            return Err(OcrError::InvalidModelOutput {
                detail: format!("non-finite logit `{v}` at vocab index {i}"),
            });
        }
        if v > best_val {
            best_val = v;
            best_idx = i;
        }
    }
    let mut exp_sum = 0.0_f64;
    for &v in logits {
        exp_sum += f64::from(v - best_val).exp();
    }
    let prob = if exp_sum > 0.0 {
        (1.0_f64 / exp_sum) as f32
    } else {
        0.0
    };
    Ok((best_idx as i64, prob.clamp(0.0, 1.0)))
}

/// Detects degenerate autoregressive repetition loops without falsely clipping natural Japanese
/// expressions like `・・・` or `あああ`:
/// - `>= 8` identical consecutive tokens, OR
/// - a 2-to-4 token n-gram repeating `>= 4` consecutive times.
#[must_use]
pub fn detect_token_repetition_loop(token_ids: &[i64]) -> bool {
    let n = token_ids.len();
    if n >= 8 {
        let last = token_ids[n - 1];
        if token_ids[n - 8..].iter().all(|&t| t == last) {
            return true;
        }
    }
    for gram in 2..=4 {
        if n >= gram * 4 {
            let tail = &token_ids[n - gram..];
            let mut repeats = 1usize;
            for k in 1..4 {
                let start = n - gram * (k + 1);
                if &token_ids[start..start + gram] == tail {
                    repeats += 1;
                } else {
                    break;
                }
            }
            if repeats >= 4 {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_degenerate_token_loops_while_preserving_short_natural_repeats() {
        // Short natural repeat `・・・` (3 tokens) must NOT trigger
        assert!(!detect_token_repetition_loop(&[2, 50, 50, 50]));
        // 8 identical tokens triggers
        assert!(detect_token_repetition_loop(&[
            2, 10, 10, 10, 10, 10, 10, 10, 10
        ]));
        // 2-gram repeating 4 consecutive times triggers
        assert!(detect_token_repetition_loop(&[
            2, 11, 22, 11, 22, 11, 22, 11, 22
        ]));
    }

    #[test]
    fn tokenizer_decodes_japanese_unicode_cleanly_and_counts_unk()
    -> Result<(), Box<dyn std::error::Error>> {
        let tok = MangaOcrTokenizer {
            vocab: vec![
                "[PAD]".to_owned(),
                "[UNK]".to_owned(),
                "[CLS]".to_owned(),
                "[SEP]".to_owned(),
                "[MASK]".to_owned(),
                "待".to_owned(),
                "っ".to_owned(),
                "て".to_owned(),
                "！".to_owned(),
            ],
            start_token_id: 2,
            eos_token_id: 3,
            pad_token_id: 0,
            unk_token_id: 1,
            default_max_length: 300,
        };
        let (text, unks) = tok.decode_tokens(&[2, 5, 6, 7, 1, 8, 3])?;
        assert_eq!(text, "待って！");
        assert_eq!(unks, 1);
        assert!(tok.decode_tokens(&[2, 999]).is_err());
        Ok(())
    }
}
