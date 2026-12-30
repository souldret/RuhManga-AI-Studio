//! Multilingual local OCR engine (Japanese Manga OCR ViT encoder-decoder + Korean,
//! Simplified/Traditional Chinese, and English PP-OCRv5 CTC), line extraction, language
//! routing, and OCR quality control for RuhManga AI Studio.

pub mod config;
pub mod engine;
pub mod error;
pub mod lines;
pub mod manga_ocr;
pub mod normalization;
pub mod paddle_ocr;
pub mod quality;
pub mod types;

pub use config::{
    OcrConfig, OcrFreeTextPolicy, OcrLanguage, OcrPreset, OcrQualityThresholds, TextOrientation,
};
pub use engine::OcrEngine;
pub use error::{OcrError, OcrResultError};
pub use lines::{
    ExtractedLine, OCR_LINE_EXTRACTION_VERSION, enhance_contrast_for_retry, estimate_crop_ink_std,
    extract_text_lines, rotate_90_ccw,
};
pub use manga_ocr::{
    MANGA_OCR_INPUT_SIZE, MangaOcrOutput, MangaOcrSession, MangaOcrTokenizer,
    detect_token_repetition_loop,
};
pub use normalization::{ScriptCounts, analyze_unicode_script, normalize_ocr_text};
pub use paddle_ocr::{
    CtcDecodedOutput, PaddleRecognitionOutput, PaddleRecognizerSession, PaddleVocabulary,
    ctc_greedy_decode,
};
pub use quality::{detect_char_repetition, evaluate_ocr_quality, prefer_candidate_b};
pub use types::{
    DetectedScript, LoadedOcrModelSummary, OCR_SCHEMA_VERSION, OcrCandidateRecord,
    OcrConfidenceKind, OcrImageIdentity, OcrLanguageSummary, OcrLineRecord, OcrQualityReport,
    OcrRegionRecord, OcrRegionStatus, OcrResult, OcrReviewReason, OcrStatistics, OcrTimingMs,
    OcrUpstreamRef,
};
