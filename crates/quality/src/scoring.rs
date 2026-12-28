//! Transparent, explainable optional Quality Index (Phase AB).
//!
//! Hard epistemic rules:
//! - NEVER presents a score (e.g. `95/100`) as "95% translation accuracy".
//! - NEVER assigns `100` to an unchecked or unavailable category (`index_0_to_100 = None` instead!).
//! - Counts each root-cause cluster cleanly so downstream cascades don't double-penalize.
//! - Critical issues ALWAYS keep `blocked_by_critical = true` regardless of numeric index.

use crate::types::{
    CategoryQualityIndex, CheckExecutionStatus, IssueStatus, QualityCategory, QualityCheckResult,
    QualityIndexSummary, QualityIssue, QualitySeverity,
};

const WEIGHT_OCR: f64 = 0.15;
const WEIGHT_TRANSLATION: f64 = 0.25;
const WEIGHT_TERMINOLOGY: f64 = 0.15;
const WEIGHT_CLEANING: f64 = 0.15;
const WEIGHT_TYPESETTING: f64 = 0.15;
const WEIGHT_PUBLICATION: f64 = 0.15;

fn bucket_for(cat: QualityCategory) -> Option<&'static str> {
    match cat {
        QualityCategory::Ocr | QualityCategory::Detection => Some("OCR"),
        QualityCategory::Translation => Some("Translation"),
        QualityCategory::Terminology => Some("Terminology"),
        QualityCategory::Cleaner | QualityCategory::Segmentation => Some("Cleaning"),
        QualityCategory::Typesetting | QualityCategory::Visual => Some("Typesetting"),
        QualityCategory::Publication | QualityCategory::Integrity => Some("Publication"),
    }
}

/// Computes an optional, fully transparent Quality Index across the 6 documented subcategories.
#[must_use]
pub fn compute_quality_index(
    checks: &[QualityCheckResult],
    issues: &[QualityIssue],
    region_count: usize,
) -> QualityIndexSummary {
    let buckets: [(&str, f64); 6] = [
        ("OCR", WEIGHT_OCR),
        ("Translation", WEIGHT_TRANSLATION),
        ("Terminology", WEIGHT_TERMINOLOGY),
        ("Cleaning", WEIGHT_CLEANING),
        ("Typesetting", WEIGHT_TYPESETTING),
        ("Publication", WEIGHT_PUBLICATION),
    ];

    let denom_regions = (region_count.max(1) as f64).sqrt();
    let mut categories = Vec::with_capacity(buckets.len());
    let mut weighted_sum = 0.0f64;
    let mut total_weight = 0.0f64;

    let blocked_by_critical = issues
        .iter()
        .any(|i| i.severity == QualitySeverity::Critical && i.status.is_active_unresolved());

    for (name, weight) in buckets {
        let mut executed = 0usize;
        let mut unavailable = 0usize;
        for c in checks {
            if bucket_for(c.category) == Some(name) {
                match c.status {
                    CheckExecutionStatus::Passed | CheckExecutionStatus::IssueFound => {
                        executed += 1;
                    }
                    CheckExecutionStatus::Unavailable | CheckExecutionStatus::Failed => {
                        unavailable += 1;
                    }
                    CheckExecutionStatus::NotApplicable | CheckExecutionStatus::Skipped => {}
                }
            }
        }

        // Only count unresolved root issues (avoid double-counting child cascade issues).
        let mut crit = 0usize;
        let mut maj = 0usize;
        let mut min = 0usize;
        for iss in issues {
            if bucket_for(iss.category) != Some(name) {
                continue;
            }
            if !iss.status.is_active_unresolved() {
                continue;
            }
            // Discount cascade children so one root error isn't multiplied 4x.
            if iss.root_cause_issue_id.is_some() && iss.status != IssueStatus::Open {
                continue;
            }
            match iss.severity {
                QualitySeverity::Critical => crit += 1,
                QualitySeverity::Major => maj += 1,
                QualitySeverity::Minor => min += 1,
                QualitySeverity::Information => {}
            }
        }

        // CRITICAL RULE: NEVER assign 100 to an unchecked category!
        let index = if executed == 0 {
            None
        } else {
            let penalty = (crit as f64 * 35.0 + maj as f64 * 12.0 + min as f64 * 4.0)
                / denom_regions.max(1.0);
            // Unavailability reduces ceiling slightly to signal incomplete check coverage.
            let coverage_cap = if unavailable > 0 { 95.0 } else { 100.0 };
            let raw = (coverage_cap - penalty).clamp(0.0, coverage_cap);
            Some((raw * 10.0).round() / 10.0)
        };

        if let Some(val) = index {
            weighted_sum += val * weight;
            total_weight += weight;
        }

        let note = if executed == 0 {
            "Bu kategoride doğrulanmış kontrol çalıştırılmadı (otomatik 100 atanmaz).".to_owned()
        } else if unavailable > 0 {
            format!(
                "{executed} kontrol çalıştırıldı, {unavailable} isteğe bağlı kontrol kullanılamadı."
            )
        } else {
            format!("{executed} kontrol çalıştırıldı.")
        };

        categories.push(CategoryQualityIndex {
            category: name.to_owned(),
            index_0_to_100: index,
            weight,
            checks_executed: executed,
            checks_unavailable: unavailable,
            critical_issues: crit,
            major_issues: maj,
            minor_issues: min,
            note,
        });
    }

    let overall = if total_weight <= 0.0 {
        None
    } else {
        Some(((weighted_sum / total_weight) * 10.0).round() / 10.0)
    };

    QualityIndexSummary {
        overall_index_0_to_100: overall,
        categories,
        formula_description: "index = clamp(coverage_cap - (35*critical + 12*major + 4*minor) / sqrt(max(1, regions)), 0, coverage_cap); weighted across executed categories only (OCR 0.15, Translation 0.25, Terminology 0.15, Cleaning 0.15, Typesetting 0.15, Publication 0.15)."
            .to_owned(),
        disclaimer: "Kalite indeksi yalnızca tespit edilen teknik/sezgisel bulguların özet göstergesidir; gerçek insan doğrulanmış çeviri doğruluk yüzdesi değildir. Kritik hata varsa puan ne olursa olsun yayın kapısı kapalı kalır."
            .to_owned(),
        blocked_by_critical,
    }
}
