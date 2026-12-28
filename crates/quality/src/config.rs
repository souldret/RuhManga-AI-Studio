//! Quality profiles, thresholds, and immutable mandatory-check configuration.

use serde::{Deserialize, Serialize};

use crate::error::{QualityError, QualityResult};
use crate::rules::mandatory_rule_ids;
use crate::types::{CorrectionPolicy, QualityProfileId};

pub const DEFAULT_MAX_AUTO_CORRECTION_ATTEMPTS: u32 = 2;

/// Calibrated thresholds for heuristic and measured quality checks.
///
/// NOTE: Heuristic thresholds reduce noise; they never claim 100% precision or recall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityThresholds {
    pub detection_low_confidence: f32,
    pub detection_duplicate_iou: f64,
    pub detection_min_region_px: f64,
    pub detection_max_area_ratio: f64,
    pub detection_edge_margin_px: f64,
    pub segmentation_excessive_coverage: f32,
    pub segmentation_low_coverage: f32,
    pub segmentation_max_components: usize,
    pub segmentation_edge_contact_ratio: f32,
    pub segmentation_excessive_expansion_ratio: f32,
    pub ocr_min_confidence_warning: f32,
    pub ocr_max_length_chars: usize,
    pub typesetting_min_readable_font_px: f32,
    pub typesetting_min_contrast_ratio: f64,
    pub typesetting_max_letter_spacing: f32,
    pub cleaner_seam_threshold: f32,
    pub cleaner_residual_evidence_threshold: f32,
    pub watermark_max_text_overlap_ratio: f32,
    pub compression_min_text_ssim: f64,
    pub compression_min_text_psnr_db: f64,
}

impl Default for QualityThresholds {
    fn default() -> Self {
        Self {
            detection_low_confidence: 0.35,
            detection_duplicate_iou: 0.72,
            detection_min_region_px: 8.0,
            detection_max_area_ratio: 0.65,
            detection_edge_margin_px: 3.0,
            segmentation_excessive_coverage: 0.88,
            segmentation_low_coverage: 0.005,
            segmentation_max_components: 180,
            segmentation_edge_contact_ratio: 0.25,
            segmentation_excessive_expansion_ratio: 3.5,
            ocr_min_confidence_warning: 0.65,
            ocr_max_length_chars: 420,
            typesetting_min_readable_font_px: 11.0,
            typesetting_min_contrast_ratio: 4.5,
            typesetting_max_letter_spacing: 8.0,
            cleaner_seam_threshold: 28.0,
            cleaner_residual_evidence_threshold: 0.12,
            watermark_max_text_overlap_ratio: 0.01,
            compression_min_text_ssim: 0.88,
            compression_min_text_psnr_db: 26.0,
        }
    }
}

/// Complete profile descriptor exposed to CLI and Desktop UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityProfile {
    pub profile_id: QualityProfileId,
    pub display_name_tr: String,
    pub description_tr: String,
    pub enable_detection_heuristics: bool,
    pub enable_missed_text_candidates: bool,
    pub enable_segmentation_heuristics: bool,
    pub enable_ocr_heuristics: bool,
    pub enable_secondary_ocr: bool,
    pub enable_semantic_verification: bool,
    pub enable_cleaner_heuristics: bool,
    pub enable_residual_text_check: bool,
    pub enable_contrast_check: bool,
    pub enable_publication_quality: bool,
    pub enable_detailed_publication_compare: bool,
    pub enable_candidate_generation: bool,
    pub max_semantic_regions_per_page: usize,
    pub max_secondary_ocr_regions_per_page: usize,
}

impl QualityProfile {
    #[must_use]
    pub fn builtin(id: QualityProfileId) -> Self {
        match id {
            QualityProfileId::Fast => Self {
                profile_id: QualityProfileId::Fast,
                display_name_tr: "Hızlı Kontrol".to_owned(),
                description_tr: "Zorunlu kaynak kimliği, bölge eşleştirme, eksik çeviri, kilitli terim, dizgi taşması, font kapsamı, korunan pikseller ve çıktı bütünlüğü kontrolleri.".to_owned(),
                enable_detection_heuristics: false,
                enable_missed_text_candidates: false,
                enable_segmentation_heuristics: false,
                enable_ocr_heuristics: false,
                enable_secondary_ocr: false,
                enable_semantic_verification: false,
                enable_cleaner_heuristics: false,
                enable_residual_text_check: false,
                enable_contrast_check: false,
                enable_publication_quality: true,
                enable_detailed_publication_compare: false,
                enable_candidate_generation: false,
                max_semantic_regions_per_page: 0,
                max_secondary_ocr_regions_per_page: 0,
            },
            QualityProfileId::Balanced => Self {
                profile_id: QualityProfileId::Balanced,
                display_name_tr: "Dengeli Kontrol".to_owned(),
                description_tr: "Hızlı kontrole ek olarak OCR/detection/maske sezgisel kontrolleri, kalıntı metin şüphesi, metin kontrastı, temizleme artefakt analizi, seçili anlamsal doğrulama ve yayın kalitesi.".to_owned(),
                enable_detection_heuristics: true,
                enable_missed_text_candidates: false,
                enable_segmentation_heuristics: true,
                enable_ocr_heuristics: true,
                enable_secondary_ocr: false,
                enable_semantic_verification: true,
                enable_cleaner_heuristics: true,
                enable_residual_text_check: true,
                enable_contrast_check: true,
                enable_publication_quality: true,
                enable_detailed_publication_compare: false,
                enable_candidate_generation: true,
                max_semantic_regions_per_page: 8,
                max_secondary_ocr_regions_per_page: 0,
            },
            QualityProfileId::Deep => Self {
                profile_id: QualityProfileId::Deep,
                display_name_tr: "Derin Kontrol".to_owned(),
                description_tr: "Dengeli kontrole ek olarak hedefli ikincil OCR, kaçırılmış metin adayı analizi, kapsamlı anlamsal inceleme, seri tutarlılığı, ayrıntılı görsel kusur ve yayın karşılaştırması.".to_owned(),
                enable_detection_heuristics: true,
                enable_missed_text_candidates: true,
                enable_segmentation_heuristics: true,
                enable_ocr_heuristics: true,
                enable_secondary_ocr: true,
                enable_semantic_verification: true,
                enable_cleaner_heuristics: true,
                enable_residual_text_check: true,
                enable_contrast_check: true,
                enable_publication_quality: true,
                enable_detailed_publication_compare: true,
                enable_candidate_generation: true,
                max_semantic_regions_per_page: 24,
                max_secondary_ocr_regions_per_page: 8,
            },
        }
    }

    #[must_use]
    pub fn all_builtins() -> Vec<Self> {
        vec![
            Self::builtin(QualityProfileId::Fast),
            Self::builtin(QualityProfileId::Balanced),
            Self::builtin(QualityProfileId::Deep),
        ]
    }
}

/// Validated runtime configuration for executing quality checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityConfig {
    pub profile: QualityProfileId,
    pub correction_policy: CorrectionPolicy,
    pub max_auto_correction_attempts: u32,
    pub use_cache: bool,
    pub compute_quality_index: bool,
    pub generate_visual_evidence: bool,
    /// Optional explicit non-mandatory rules to disable. Attempting to disable a mandatory rule
    /// causes `validate()` to fail with `MandatoryRuleCannotBeDisabled`.
    #[serde(default)]
    pub disabled_rules: Vec<String>,
    /// Optional local general-purpose LLM model ID for independent semantic verification.
    #[serde(default)]
    pub semantic_evaluator_model_id: Option<String>,
    /// Preserved terms/SFX patterns explicitly excluded from untranslated-source warnings.
    #[serde(default)]
    pub preserved_terms: Vec<String>,
    #[serde(default)]
    pub thresholds: QualityThresholds,
}

impl Default for QualityConfig {
    fn default() -> Self {
        Self::for_profile(QualityProfileId::Balanced)
    }
}

impl QualityConfig {
    #[must_use]
    pub fn for_profile(profile: QualityProfileId) -> Self {
        Self {
            profile,
            correction_policy: CorrectionPolicy::SuggestOnly,
            max_auto_correction_attempts: DEFAULT_MAX_AUTO_CORRECTION_ATTEMPTS,
            use_cache: true,
            compute_quality_index: true,
            generate_visual_evidence: true,
            disabled_rules: Vec::new(),
            semantic_evaluator_model_id: None,
            preserved_terms: Vec::new(),
            thresholds: QualityThresholds::default(),
        }
    }

    #[must_use]
    pub fn resolved_profile(&self) -> QualityProfile {
        QualityProfile::builtin(self.profile)
    }

    pub fn validate(&self) -> QualityResult<()> {
        let mandatory = mandatory_rule_ids();
        for rule in &self.disabled_rules {
            if mandatory.contains(&rule.as_str()) {
                return Err(QualityError::MandatoryRuleCannotBeDisabled {
                    rule_id: rule.clone(),
                });
            }
        }
        if self.max_auto_correction_attempts == 0 || self.max_auto_correction_attempts > 5 {
            return Err(QualityError::invalid_config(
                "max_auto_correction_attempts must be in 1..=5",
            ));
        }
        let t = &self.thresholds;
        if !(0.0..=1.0).contains(&t.detection_low_confidence) {
            return Err(QualityError::invalid_config(
                "detection_low_confidence must be in 0.0..=1.0",
            ));
        }
        if !(0.1..=1.0).contains(&t.detection_duplicate_iou) {
            return Err(QualityError::invalid_config(
                "detection_duplicate_iou must be in 0.1..=1.0",
            ));
        }
        if !(4.0..=72.0).contains(&t.typesetting_min_readable_font_px) {
            return Err(QualityError::invalid_config(
                "typesetting_min_readable_font_px must be in 4.0..=72.0",
            ));
        }
        if !(1.0..=21.0).contains(&t.typesetting_min_contrast_ratio) {
            return Err(QualityError::invalid_config(
                "typesetting_min_contrast_ratio must be in 1.0..=21.0",
            ));
        }
        if !(0.0..=1.0).contains(&t.watermark_max_text_overlap_ratio) {
            return Err(QualityError::invalid_config(
                "watermark_max_text_overlap_ratio must be in 0.0..=1.0",
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn is_rule_disabled(&self, rule_id: &str) -> bool {
        if mandatory_rule_ids().contains(&rule_id) {
            return false;
        }
        self.disabled_rules.iter().any(|r| r == rule_id)
    }
}
