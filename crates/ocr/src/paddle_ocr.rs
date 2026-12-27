//! PaddleOCR v5 recognition engine (`korean`, `english`, `chinese` Simplified + Traditional)
//! with verified dictionary loading, dynamic-width height-48 preprocessing, automatic
//! probability-vs-logits detection (zero double softmax), and strict CTC greedy decoding.

use std::path::Path;
use std::time::{Duration, Instant};

use ruhmanga_core::probe_native_libraries;
use ruhmanga_image::{
    AlphaPolicy, ChannelOrder, ImageBuffer, ImageLimits, ImageSize, Interpolation, Normalization,
    PixelFormat, TensorLayout, TensorPreprocessConfig, image_to_tensor_f32, resize_exact,
};
use ruhmanga_inference::{
    ComputeDevice, InferenceSession, RuntimeConfig, SessionConfig, TensorDimension, TensorInput,
    initialize_runtime, provider::is_cudnn9_present,
};
use ruhmanga_models::{ModelManifest, ModelStorage};
use tracing::{info, warn};

use crate::error::{OcrError, OcrResultError};
use crate::normalization::normalize_ocr_text;

/// Maximum dynamic width sent to PaddleOCR recognition to prevent pathological allocations.
const PADDLE_MAX_DYNAMIC_WIDTH: u32 = 2048;

/// Verified CTC character vocabulary bound to one PaddleOCR recognition model.
#[derive(Debug, Clone)]
pub struct PaddleVocabulary {
    /// Index `0` is always CTC blank (`""`), `1..=N` are verbatim `dict.txt` lines,
    /// and optional trailing index `N + 1` is `" "` when `num_classes == dict_len + 2`.
    tokens: Vec<String>,
    pub blank_index: usize,
    pub has_trailing_space: bool,
}

impl PaddleVocabulary {
    /// Loads `dict.txt` preserving every character line verbatim (never stripping real space lines!)
    /// and validates its entry count against the loaded ONNX model's `num_classes`.
    pub fn load_and_validate(
        dict_path: &Path,
        model_id: &str,
        expected_num_classes: Option<usize>,
    ) -> OcrResultError<Self> {
        let raw = std::fs::read_to_string(dict_path).map_err(|err| OcrError::io(dict_path, err))?;

        // Split strictly on `\n` and strip only trailing `\r` so real space/ideographic-space
        // dictionary lines (`" "` or `"\u{3000}"`) are NEVER accidentally stripped!
        let mut dict_lines: Vec<String> = raw
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
            .collect();
        // Remove single trailing empty element produced by a final newline at EOF.
        if dict_lines.last().is_some_and(String::is_empty) {
            dict_lines.pop();
        }
        if dict_lines.is_empty() {
            return Err(OcrError::VocabularyMismatch {
                model_id: model_id.to_owned(),
                detail: "dictionary file is empty".to_owned(),
            });
        }

        let dict_len = dict_lines.len();
        let has_trailing_space = match expected_num_classes {
            Some(c) if c == dict_len + 2 => true,
            Some(c) if c == dict_len + 1 => false,
            Some(c) => {
                return Err(OcrError::VocabularyMismatch {
                    model_id: model_id.to_owned(),
                    detail: format!(
                        "ONNX model output num_classes ({c}) incompatible with dict.txt ({dict_len} entries; expected {} or {})",
                        dict_len + 1,
                        dict_len + 2
                    ),
                });
            }
            None => true,
        };

        let mut tokens = Vec::with_capacity(dict_len + 2);
        tokens.push(String::new()); // index 0 = CTC blank
        tokens.extend(dict_lines);
        if has_trailing_space {
            tokens.push(" ".to_owned());
        }

        Ok(Self {
            tokens,
            blank_index: 0,
            has_trailing_space,
        })
    }

    #[must_use]
    pub fn num_classes(&self) -> usize {
        self.tokens.len()
    }

    #[must_use]
    pub fn token_at(&self, index: usize) -> Option<&str> {
        self.tokens.get(index).map(String::as_str)
    }
}

/// Decoded CTC sequence with per-decoded-token mean probability.
#[derive(Debug, Clone)]
pub struct CtcDecodedOutput {
    pub raw_text: String,
    pub normalized_text: String,
    pub decoded_token_ids: Vec<usize>,
    pub mean_non_blank_probability: Option<f32>,
    pub probabilities_were_pre_normalized: bool,
}

/// Performs CTC greedy decoding over a `[seq_len, num_classes]` float matrix.
///
/// Automatically detects whether rows are already softmax probabilities (`sum ≈ 1.0`, `[0, 1]`)
/// or raw logits (applying stable softmax ONLY if raw logits — never double softmax!).
pub fn ctc_greedy_decode(
    data: &[f32],
    seq_len: usize,
    num_classes: usize,
    vocab: &PaddleVocabulary,
    apply_nfkc: bool,
) -> OcrResultError<CtcDecodedOutput> {
    if num_classes != vocab.num_classes() {
        return Err(OcrError::VocabularyMismatch {
            model_id: "paddle-ocr".to_owned(),
            detail: format!(
                "CTC output class dimension ({num_classes}) != vocabulary size ({})",
                vocab.num_classes()
            ),
        });
    }
    let expected_len =
        seq_len
            .checked_mul(num_classes)
            .ok_or_else(|| OcrError::InvalidModelOutput {
                detail: "CTC output shape overflow".to_owned(),
            })?;
    if data.len() != expected_len {
        return Err(OcrError::InvalidModelOutput {
            detail: format!(
                "CTC output data length ({}) != seq_len*num_classes ({expected_len})",
                data.len()
            ),
        });
    }
    if seq_len == 0 {
        return Ok(CtcDecodedOutput {
            raw_text: String::new(),
            normalized_text: String::new(),
            decoded_token_ids: Vec::new(),
            mean_non_blank_probability: None,
            probabilities_were_pre_normalized: true,
        });
    }

    // Check first row to determine if ONNX graph already includes Softmax (PP-OCRv5 does!).
    let row0 = &data[..num_classes];
    let mut r0_min = f32::INFINITY;
    let mut r0_max = f32::NEG_INFINITY;
    let mut r0_sum = 0.0_f64;
    for &v in row0 {
        if !v.is_finite() {
            return Err(OcrError::InvalidModelOutput {
                detail: format!("non-finite CTC output value `{v}`"),
            });
        }
        r0_min = r0_min.min(v);
        r0_max = r0_max.max(v);
        r0_sum += f64::from(v);
    }
    let pre_normalized = r0_min >= -1e-3 && r0_max <= 1.0 + 1e-3 && (r0_sum - 1.0).abs() < 0.05;

    let mut raw_text = String::new();
    let mut decoded_token_ids = Vec::new();
    let mut non_blank_probs = Vec::new();
    let mut prev_idx: Option<usize> = None;

    for t in 0..seq_len {
        let row = &data[t * num_classes..(t + 1) * num_classes];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (c, &v) in row.iter().enumerate() {
            if !v.is_finite() {
                return Err(OcrError::InvalidModelOutput {
                    detail: format!("non-finite CTC value at timestep {t}, class {c}"),
                });
            }
            if v > best_val {
                best_val = v;
                best_idx = c;
            }
        }

        let is_duplicate = prev_idx == Some(best_idx);
        prev_idx = Some(best_idx);

        if best_idx == vocab.blank_index || is_duplicate {
            continue;
        }

        let prob = if pre_normalized {
            best_val.clamp(0.0, 1.0)
        } else {
            let mut denom = 0.0_f64;
            for &v in row {
                denom += f64::from(v - best_val).exp();
            }
            if denom > 0.0 {
                (1.0_f64 / denom) as f32
            } else {
                0.0
            }
        };

        if let Some(tok) = vocab.token_at(best_idx) {
            raw_text.push_str(tok);
            decoded_token_ids.push(best_idx);
            non_blank_probs.push(prob);
        }
    }

    let normalized_text = normalize_ocr_text(&raw_text, apply_nfkc);
    let mean_non_blank_probability = if non_blank_probs.is_empty() {
        None
    } else {
        let sum: f64 = non_blank_probs.iter().map(|&p| f64::from(p)).sum();
        Some((sum / (non_blank_probs.len() as f64)) as f32)
    };

    Ok(CtcDecodedOutput {
        raw_text,
        normalized_text,
        decoded_token_ids,
        mean_non_blank_probability,
        probabilities_were_pre_normalized: pre_normalized,
    })
}

/// Output of one PaddleOCR single-line recognition pass.
#[derive(Debug, Clone)]
pub struct PaddleRecognitionOutput {
    pub decoded: CtcDecodedOutput,
    pub resized_width: u32,
    pub target_height: u32,
    pub preprocess_duration: Duration,
    pub inference_duration: Duration,
    pub ctc_decode_duration: Duration,
}

/// Reusable PaddleOCR v5 ONNX recognition session bound to its verified `dict.txt`.
#[derive(Debug)]
pub struct PaddleRecognizerSession {
    manifest: ModelManifest,
    session: InferenceSession,
    vocab: PaddleVocabulary,
    vocab_sha256: Option<String>,
    input_name: String,
    output_name: String,
    target_height: u32,
    fixed_width: Option<u32>,
    fallback_reason_override: Option<String>,
    load_duration: Duration,
}

impl PaddleRecognizerSession {
    /// Verifies `rec.onnx` + `dict.txt` and loads a single reusable recognition session.
    pub fn load(
        manifest: &ModelManifest,
        storage: &ModelStorage,
        runtime_config: &RuntimeConfig,
        device: ComputeDevice,
        cuda_device_id: i32,
    ) -> OcrResultError<Self> {
        let started = Instant::now();
        let model_path = storage.resolve_verified_primary_path(manifest)?;
        let dict_path = storage.resolve_verified_file_path(manifest, "dict.txt")?;
        let vocab_sha256 = manifest
            .files
            .iter()
            .find(|f| f.filename == "dict.txt")
            .map(|f| f.sha256.clone());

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
                let reason = "cuDNN 9 (cudnn64_9.dll) not detected — required for Conv/SVTR PaddleOCR on CUDAExecutionProvider; fell back to CPUExecutionProvider".to_owned();
                warn!(fallback_reason = %reason, "Auto mode: cuDNN 9 unavailable for PaddleOCR; using CPUExecutionProvider");
                effective_request = ComputeDevice::Cpu;
                fallback_reason_override = Some(reason);
            }
        }

        let sess_cfg = SessionConfig {
            device: effective_request,
            cuda_device_id,
            ..SessionConfig::default()
        };
        let session = InferenceSession::from_file(&runtime, &model_path, &sess_cfg)?;

        let in_meta =
            session
                .metadata()
                .inputs
                .first()
                .ok_or_else(|| OcrError::InvalidModelContract {
                    detail: format!("model `{}` exposes no inputs", manifest.model_id),
                })?;
        let out_meta =
            session
                .metadata()
                .outputs
                .first()
                .ok_or_else(|| OcrError::InvalidModelContract {
                    detail: format!("model `{}` exposes no outputs", manifest.model_id),
                })?;

        let target_height = match in_meta.dimensions.get(2) {
            Some(TensorDimension::Fixed { size }) if *size > 0 => *size as u32,
            _ => manifest
                .preprocessing
                .as_ref()
                .and_then(|p| p.target_height)
                .unwrap_or(48),
        };
        let fixed_width = match in_meta.dimensions.get(3) {
            Some(TensorDimension::Fixed { size }) if *size > 0 => Some(*size as u32),
            _ => None,
        };
        let expected_classes = match out_meta.dimensions.get(2) {
            Some(TensorDimension::Fixed { size }) if *size > 0 => Some(*size as usize),
            _ => None,
        };

        let vocab =
            PaddleVocabulary::load_and_validate(&dict_path, &manifest.model_id, expected_classes)?;

        let input_name = in_meta.name.clone();
        let output_name = out_meta.name.clone();
        let load_duration = started.elapsed();

        info!(
            model_id = %manifest.model_id,
            target_height,
            fixed_width = ?fixed_width,
            vocab_classes = vocab.num_classes(),
            effective_provider = %session.effective_provider(),
            load_ms = load_duration.as_secs_f64() * 1000.0,
            "PaddleOCR recognition session loaded"
        );

        Ok(Self {
            manifest: manifest.clone(),
            session,
            vocab,
            vocab_sha256,
            input_name,
            output_name,
            target_height,
            fixed_width,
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
        self.session.effective_provider().to_string()
    }

    #[must_use]
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason_override
            .as_deref()
            .or_else(|| self.session.fallback_reason())
    }

    #[must_use]
    pub fn vocabulary_sha256(&self) -> Option<&str> {
        self.vocab_sha256.as_deref()
    }

    #[must_use]
    pub const fn target_height(&self) -> u32 {
        self.target_height
    }

    #[must_use]
    pub const fn load_duration(&self) -> Duration {
        self.load_duration
    }

    /// Preprocesses a single text line image preserving aspect ratio to `target_height`
    /// with dynamic width (or right-padded to `fixed_width` if a fixed-width model is loaded).
    pub fn prepare_line_tensor(
        line_img: &ImageBuffer,
        target_height: u32,
        fixed_width: Option<u32>,
        limits: &ImageLimits,
    ) -> OcrResultError<(ruhmanga_image::TensorBufferF32, u32)> {
        let rgb = match line_img.format() {
            PixelFormat::Rgb8 => line_img.clone(),
            PixelFormat::Rgba8 | PixelFormat::Grayscale8 => {
                line_img.to_rgb8(Some([255, 255, 255]))?
            }
        };

        let ratio = f64::from(rgb.width()) / f64::from(rgb.height());
        let scaled_w = ((f64::from(target_height) * ratio).ceil() as u32)
            .clamp(target_height, PADDLE_MAX_DYNAMIC_WIDTH);

        let prepared_img = if let Some(fw) = fixed_width {
            let content_w = scaled_w.min(fw);
            let resized = resize_exact(
                &rgb,
                ImageSize::new(content_w, target_height)?,
                Interpolation::Bilinear,
            )?;
            if content_w < fw {
                ruhmanga_image::pad_image(
                    &resized.image,
                    ruhmanga_image::Padding {
                        left: 0,
                        right: fw - content_w,
                        top: 0,
                        bottom: 0,
                    },
                    [0, 0, 0, 255],
                )?
            } else {
                resized.image
            }
        } else {
            resize_exact(
                &rgb,
                ImageSize::new(scaled_w, target_height)?,
                Interpolation::Bilinear,
            )?
            .image
        };

        let final_w = prepared_img.width();
        let cfg = TensorPreprocessConfig {
            layout: TensorLayout::Nchw,
            channel_order: ChannelOrder::Rgb,
            include_batch_dim: true,
            normalization: Normalization::ScaleNeg1Pos1,
            alpha_policy: AlphaPolicy::CompositeOver {
                background: [255, 255, 255],
            },
        };
        let tensor = image_to_tensor_f32(&prepared_img, &cfg, None, limits)?;
        Ok((tensor, final_w))
    }

    /// Recognizes a single horizontal text line image via ONNX inference + CTC greedy decode.
    pub fn recognize_line(
        &mut self,
        line_img: &ImageBuffer,
        apply_nfkc: bool,
        limits: &ImageLimits,
    ) -> OcrResultError<PaddleRecognitionOutput> {
        let t_pre = Instant::now();
        let (tensor, resized_width) =
            Self::prepare_line_tensor(line_img, self.target_height, self.fixed_width, limits)?;
        let preprocess_duration = t_pre.elapsed();

        let raw_out = self.session.run_named(&[(
            self.input_name.as_str(),
            TensorInput::Float32 {
                shape: &tensor.shape,
                data: &tensor.data,
            },
        )])?;
        let inference_duration = raw_out.duration;

        let t_ctc = Instant::now();
        let (out_shape, out_data) = raw_out.get_f32(&self.output_name)?;
        if out_shape.len() != 3 || out_shape[0] != 1 {
            return Err(OcrError::InvalidModelOutput {
                detail: format!(
                    "expected PaddleOCR output shape [1, seq_len, num_classes], got {out_shape:?}"
                ),
            });
        }
        let decoded = ctc_greedy_decode(
            out_data,
            out_shape[1],
            out_shape[2],
            &self.vocab,
            apply_nfkc,
        )?;
        let ctc_decode_duration = t_ctc.elapsed();

        Ok(PaddleRecognitionOutput {
            decoded,
            resized_width,
            target_height: self.target_height,
            preprocess_duration,
            inference_duration,
            ctc_decode_duration,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctc_greedy_decoder_collapses_duplicates_separates_by_blank_and_preserves_space()
    -> Result<(), Box<dyn std::error::Error>> {
        let vocab = PaddleVocabulary {
            tokens: vec![
                String::new(), // 0 = blank
                "A".to_owned(),
                "B".to_owned(),
                " ".to_owned(), // 3 = space
            ],
            blank_index: 0,
            has_trailing_space: true,
        };
        // Sequence: A, A, blank, A, space, B, B -> expected "A AB" (and A,A,blank,A,B,B -> "AAB")
        let seq_ids = [1usize, 1, 0, 1, 2, 2];
        let mut probs = vec![0.01_f32; seq_ids.len() * 4];
        for (t, &id) in seq_ids.iter().enumerate() {
            probs[t * 4 + id] = 0.97;
        }
        let out = ctc_greedy_decode(&probs, seq_ids.len(), 4, &vocab, false)?;
        assert_eq!(out.raw_text, "AAB");
        assert!(out.probabilities_were_pre_normalized);
        assert_eq!(out.decoded_token_ids, vec![1, 1, 2]);
        assert!((out.mean_non_blank_probability.unwrap_or(0.0) - 0.97).abs() < 1e-4);

        // Test space token preservation + raw logits handling (not summing to 1.0)
        let space_ids = [1usize, 3, 2];
        let mut logits = vec![-2.0_f32; space_ids.len() * 4];
        for (t, &id) in space_ids.iter().enumerate() {
            logits[t * 4 + id] = 5.0;
        }
        let out2 = ctc_greedy_decode(&logits, space_ids.len(), 4, &vocab, false)?;
        assert_eq!(out2.raw_text, "A B");
        assert!(!out2.probabilities_were_pre_normalized);
        assert!(out2.mean_non_blank_probability.unwrap_or(0.0) > 0.99);
        Ok(())
    }
}
