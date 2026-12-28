//! Publication quality verification (Phase X) & Compression quality checks (Phase Y).
//!
//! Integrates with Task 016's `PublicationManifest`, `PublicationPlan`, `verify_zip_against_manifest`,
//! `verify_folder_against_manifest`, and `ruhmanga_publication::quality::evaluate_quality`.
//!
//! Hard laws:
//! - Branding pages and webtoon slices are NEVER miscounted as translated pages.
//! - Lossless outputs enforce exact pixel equality; lossy outputs check text-region & high-edge SSIM/PSNR.
//! - Missing pages, duplicate page mappings, wrong page order, corrupted archives, checksum
//!   mismatches, and stale master revisions produce deterministic `Critical` blockers.

use std::collections::BTreeSet;
use std::path::Path;

use ruhmanga_image::{ImageLimits, PixelRect, decode_image_file};
use ruhmanga_publication::export::{verify_folder_against_manifest, verify_zip_against_manifest};
use ruhmanga_publication::quality::{QualityThresholds as PubQualityThresholds, evaluate_quality};
use ruhmanga_publication::{
    OutputImageFormat, PageType, PublicationManifest, PublicationPlan, PublicationRecord,
};
use ruhmanga_storage::{now_unix_ms, sha256_file_hex};
use serde_json::json;

use crate::config::QualityConfig;
use crate::types::{
    CorrectionEligibility, EvidenceKind, IssueStatus, QualityCategory, QualityIssue,
    QualityIssueId, QualitySeverity,
};

#[derive(Debug, Clone)]
pub struct PublicationCheckContext<'a> {
    pub scope_anchor: &'a str,
    pub series_id: Option<&'a str>,
    pub chapter_id: Option<&'a str>,
    pub batch_chapter_id: Option<&'a str>,
    pub publication_id: Option<&'a str>,
    pub expected_translated_page_count: Option<usize>,
    /// Live disk SHA-256 of each translated master (`task_id -> live_sha256`) for stale revision detection.
    pub live_master_hashes: &'a [(String, String)],
}

#[allow(clippy::too_many_arguments)]
fn make_pub_issue(
    ctx: &PublicationCheckContext<'_>,
    rule_id: &str,
    severity: QualitySeverity,
    evidence_kind: EvidenceKind,
    page_id: Option<&str>,
    discriminator: &str,
    rect: Option<PixelRect>,
    explanation: String,
    evidence: serde_json::Value,
    suggested_action: &str,
    eligibility: CorrectionEligibility,
    deterministic_blocking: bool,
) -> QualityIssue {
    let now = now_unix_ms();
    QualityIssue {
        issue_id: QualityIssueId::compute(rule_id, ctx.scope_anchor, page_id, None, discriminator),
        rule_id: rule_id.to_owned(),
        rule_version: "1.0.0".to_owned(),
        category: QualityCategory::Publication,
        severity,
        evidence_kind,
        status: IssueStatus::Open,
        series_id: ctx.series_id.map(str::to_owned),
        chapter_id: ctx.chapter_id.map(str::to_owned),
        batch_chapter_id: ctx.batch_chapter_id.map(str::to_owned),
        page_id: page_id.map(str::to_owned),
        job_id: None,
        publication_id: ctx.publication_id.map(str::to_owned),
        region_id: None,
        layer_id: None,
        document_id: None,
        document_revision: None,
        source_fingerprint: ctx.scope_anchor.to_owned(),
        root_cause_issue_id: None,
        affected_rect: rect,
        explanation,
        technical_evidence: evidence,
        detection_method: "publication_package_and_manifest_verifier".to_owned(),
        confidence: None,
        confidence_note: None,
        suggested_action: suggested_action.to_owned(),
        correction_eligibility: eligibility,
        deterministic_blocking,
        evidence_items: Vec::new(),
        created_unix_ms: now,
        updated_unix_ms: now,
    }
}

/// Validates a `PublicationPlan` (pre-export) for completeness, slice coverage, and watermark collisions.
#[must_use]
pub fn check_publication_plan(
    ctx: &PublicationCheckContext<'_>,
    plan: &PublicationPlan,
    config: &QualityConfig,
) -> Vec<QualityIssue> {
    let mut issues = Vec::new();
    let t = &config.thresholds;

    // 1. Expected translated page count (strictly master_pages, NEVER branding or slices!).
    if let Some(expected) = ctx.expected_translated_page_count
        && plan.master_pages.len() != expected
    {
        issues.push(make_pub_issue(
            ctx,
            "publication.chapter_completeness",
            QualitySeverity::Critical,
            EvidenceKind::DeterministicViolation,
            None,
            "page_count_mismatch",
            None,
            format!(
                "Yayın planındaki çevrilmiş sayfa sayısı ({}) beklenen bölüm sayfa sayısıyla ({expected}) uyuşmuyor.",
                plan.master_pages.len()
            ),
            json!({ "expected_pages": expected, "plan_master_pages": plan.master_pages.len() }),
            "Eksik veya fazla sayfaları tamamlayıp yayın planını yeniden oluşturun.",
            CorrectionEligibility::ManualActionOnly,
            true,
        ));
    }

    // 2. Check master page ordering, duplicate task mapping, and stale master hashes.
    let mut seen_tasks = BTreeSet::new();
    let mut prev_order: Option<i64> = None;
    for mp in &plan.master_pages {
        if !seen_tasks.insert(mp.task_id.clone()) {
            issues.push(make_pub_issue(
                ctx,
                "publication.chapter_completeness",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(&mp.task_id),
                "duplicate_page_mapping",
                None,
                format!(
                    "Sayfa görevi `{}` yayın planında birden fazla kez yer alıyor.",
                    mp.task_id
                ),
                json!({ "task_id": mp.task_id }),
                "Yinelenen sayfa eşleştirmesini düzeltin.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }
        if let Some(po) = prev_order
            && mp.page_order < po
        {
            issues.push(make_pub_issue(
                ctx,
                "publication.chapter_completeness",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(&mp.task_id),
                "wrong_page_order",
                None,
                format!(
                    "Sayfa sırası bozuk: `{}` (sıra={}) önceki sayfadan (sıra={po}) küçük.",
                    mp.task_id, mp.page_order
                ),
                json!({ "task_id": mp.task_id, "page_order": mp.page_order, "prev_order": po }),
                "Sayfa sıralamasını doğrulayıp yayın planını yenileyin.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }
        prev_order = Some(mp.page_order);

        // Stale master revision check.
        if let Some((_, live_sha)) = ctx
            .live_master_hashes
            .iter()
            .find(|(tid, _)| tid == &mp.task_id)
            && !mp.master_sha256.is_empty()
            && live_sha != &mp.master_sha256
        {
            issues.push(make_pub_issue(
                ctx,
                "publication.chapter_completeness",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(&mp.task_id),
                "stale_master_revision",
                None,
                format!(
                    "Sayfa `{}` çevrilmiş master dosyası yayın planından sonra değişmiş (eski revizyon).",
                    mp.task_id
                ),
                json!({ "task_id": mp.task_id, "plan_sha256": mp.master_sha256, "live_sha256": live_sha }),
                "Güncel çevrilmiş master ile yayın planını yeniden oluşturun.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }

        // 3. Watermark text collision check!
        if !config.is_rule_disabled("publication.watermark_collision")
            && mp.watermark.applied
            && (mp.watermark.collision_count > 0
                || mp.watermark.overlap_ratio > t.watermark_max_text_overlap_ratio)
        {
            issues.push(make_pub_issue(
                ctx,
                "publication.watermark_collision",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                Some(&mp.task_id),
                "watermark_text_collision",
                mp.watermark.rect_processed,
                format!(
                    "Sayfa `{}` watermark konumu korunan metin/konuşma alanı ile çakışıyor (çakışma={}, örtüşme=%{:.1}).",
                    mp.task_id,
                    mp.watermark.collision_count,
                    mp.watermark.overlap_ratio * 100.0
                ),
                json!({
                    "task_id": mp.task_id,
                    "collision_count": mp.watermark.collision_count,
                    "overlap_ratio": mp.watermark.overlap_ratio,
                    "watermark_rect": mp.watermark.rect_processed
                }),
                "Watermark konumunu otomatik güvenli köşeye taşıyın veya manuel olarak kaydırın.",
                CorrectionEligibility::SafeTechnicalAuto,
                false,
            ));
        }

        // 4. Slice coverage check (mandatory): verify slices cover `[0, resized_height)` continuously.
        if !mp.slices.is_empty() {
            let mut cursor_y = 0u32;
            let mut gap_or_invalid = false;
            for sl in &mp.slices {
                if sl.source_rect.y0() != cursor_y || sl.output_height == 0 {
                    gap_or_invalid = true;
                    break;
                }
                cursor_y = sl.source_rect.y1();
            }
            if gap_or_invalid || cursor_y != mp.resize.resized_height {
                issues.push(make_pub_issue(
                    ctx,
                    "publication.slice_coverage",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    Some(&mp.task_id),
                    "invalid_slice_coverage",
                    None,
                    format!(
                        "Sayfa `{}` webtoon dilimleri işlenmiş yüksekliği ({} px) kesintisiz kapsamıyor (kapsanan={cursor_y} px).",
                        mp.task_id, mp.resize.resized_height
                    ),
                    json!({ "task_id": mp.task_id, "expected_height": mp.resize.resized_height, "covered_height": cursor_y }),
                    "Dilimleme planını yeniden hesaplayın.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    true,
                ));
            }
        }
    }

    // Check chapter-end ordering: ChapterEnd must not precede Translated pages.
    let mut seen_chapter_end = false;
    for out in &plan.planned_outputs {
        if out.page_type == PageType::ChapterEnd {
            seen_chapter_end = true;
        } else if seen_chapter_end && matches!(out.page_type, PageType::Translated) {
            issues.push(make_pub_issue(
                ctx,
                "publication.chapter_completeness",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                out.source_task_id.as_deref(),
                "chapter_end_order_invalid",
                None,
                format!(
                    "Bölüm sonu görseli çevrilmiş sayfa `{}` öncesine yerleştirilmiş.",
                    out.filename
                ),
                json!({ "output_order": out.output_order, "filename": out.filename }),
                "Bölüm sonu görselinin sırasını son sayfadan sonraya alın.",
                CorrectionEligibility::SafeTechnicalAuto,
                false,
            ));
        }
    }

    issues
}

/// Verifies a built `PublicationManifest` plus optional on-disk Folder / ZIP package,
/// master checksums, archive integrity, duplicate watermark guards, and compression quality.
#[must_use]
pub fn check_publication_package(
    ctx: &PublicationCheckContext<'_>,
    manifest: &PublicationManifest,
    record: Option<&PublicationRecord>,
    folder_path: Option<&Path>,
    zip_path: Option<&Path>,
    config: &QualityConfig,
) -> Vec<QualityIssue> {
    let mut issues = Vec::new();
    let t = &config.thresholds;

    // 1. Expected translated page count (strictly counting masters, never branding/slices).
    if let Some(expected) = ctx.expected_translated_page_count
        && manifest.masters.len() != expected
    {
        issues.push(make_pub_issue(
            ctx,
            "publication.chapter_completeness",
            QualitySeverity::Critical,
            EvidenceKind::DeterministicViolation,
            None,
            "manifest_page_count_mismatch",
            None,
            format!(
                "Yayın manifestindeki çevrilmiş sayfa sayısı ({}) beklenenle ({expected}) uyuşmuyor.",
                manifest.masters.len()
            ),
            json!({
                "expected_pages": expected,
                "manifest_master_pages": manifest.masters.len(),
                "total_output_images": manifest.pages.len()
            }),
            "Eksik sayfaları tamamlayıp yayını yeniden oluşturun.",
            CorrectionEligibility::ManualActionOnly,
            true,
        ));
    }

    // 2. Stale master revision check against live disk files.
    for mr in &manifest.masters {
        let live_sha = ctx
            .live_master_hashes
            .iter()
            .find(|(tid, _)| tid == &mr.task_id)
            .map(|(_, s)| s.clone())
            .or_else(|| {
                let p = Path::new(&mr.master_path);
                if p.exists() {
                    sha256_file_hex(p).ok().map(|(s, _)| s)
                } else {
                    None
                }
            });
        if let Some(live) = live_sha
            && !mr.master_sha256.is_empty()
            && live != mr.master_sha256
        {
            issues.push(make_pub_issue(
                ctx,
                "publication.chapter_completeness",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                Some(&mr.task_id),
                "stale_publication_master",
                None,
                format!(
                    "Yayın paketi eski çevrilmiş master sürümünden (`{}`) üretilmiş; diskteki güncel master değişmiş.",
                    mr.task_id
                ),
                json!({ "task_id": mr.task_id, "manifest_master_sha256": mr.master_sha256, "live_sha256": live }),
                "Güncel master dosyalarından yayın paketini yeniden üretin.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }
    }

    // 3. Output filenames, ordering, duplicate watermark & compression quality from manifest.
    let mut seen_filenames = BTreeSet::new();
    for (idx, p) in manifest.pages.iter().enumerate() {
        let expected_ord = idx + 1;
        if p.output_order != expected_ord {
            issues.push(make_pub_issue(
                ctx,
                "publication.chapter_completeness",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                p.source_task_id.as_deref(),
                &format!("output_order_{idx}"),
                None,
                format!(
                    "Çıktı sayfası `{}` sırası bozuk (beklenen={expected_ord}, bulunan={}).",
                    p.filename, p.output_order
                ),
                json!({ "filename": p.filename, "expected_order": expected_ord, "actual_order": p.output_order }),
                "Yayın paketini deterministik sıralama ile yeniden üretin.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }
        if p.filename.contains("..")
            || p.filename.contains('/')
            || p.filename.contains('\\')
            || !seen_filenames.insert(p.filename.clone())
        {
            issues.push(make_pub_issue(
                ctx,
                "publication.archive_and_manifest",
                QualitySeverity::Critical,
                EvidenceKind::DeterministicViolation,
                p.source_task_id.as_deref(),
                &format!("bad_filename_{idx}"),
                None,
                format!(
                    "Geçersiz veya yinelenen yayın çıktı dosya adı: `{}`.",
                    p.filename
                ),
                json!({ "filename": p.filename }),
                "Dosya adlandırma politikasını doğrulayıp yayını yeniden üretin.",
                CorrectionEligibility::SafeTechnicalAuto,
                true,
            ));
        }

        // Watermark collision check on built page.
        if !config.is_rule_disabled("publication.watermark_collision")
            && let Some(ref wm) = p.watermark
            && wm.applied
            && (wm.collision_count > 0 || wm.overlap_ratio > t.watermark_max_text_overlap_ratio)
        {
            issues.push(make_pub_issue(
                ctx,
                "publication.watermark_collision",
                QualitySeverity::Major,
                EvidenceKind::DeterministicViolation,
                p.source_task_id.as_deref(),
                &format!("wm_collision_{}", p.filename),
                wm.rect_processed,
                format!(
                    "Yayın çıktısı `{}` üzerinde watermark metin alanıyla çakışıyor (çakışma={}, örtüşme=%{:.1}).",
                    p.filename,
                    wm.collision_count,
                    wm.overlap_ratio * 100.0
                ),
                json!({ "filename": p.filename, "collision_count": wm.collision_count, "overlap_ratio": wm.overlap_ratio }),
                "Watermark konumunu güvenli alana yeniden yerleştirip yayını güncelleyin.",
                CorrectionEligibility::SafeTechnicalAuto,
                false,
            ));
        }

        // Compression quality check (Phase Y: lossless vs lossy separated!).
        if !config.is_rule_disabled("publication.compression_quality") {
            let q = &p.quality;
            if !q.format_matches || !q.dimensions_preserved {
                issues.push(make_pub_issue(
                    ctx,
                    "publication.archive_and_manifest",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    p.source_task_id.as_deref(),
                    &format!("format_or_dim_{}", p.filename),
                    None,
                    format!(
                        "Çıktı `{}` format veya boyut doğrulamasından geçemedi (format_ok={}, boyut_ok={}).",
                        p.filename, q.format_matches, q.dimensions_preserved
                    ),
                    json!({ "filename": p.filename, "quality": q }),
                    "Görseli doğru formatla yeniden kodlayın.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    true,
                ));
            }
            if q.lossless_exact == Some(false) {
                issues.push(make_pub_issue(
                    ctx,
                    "publication.compression_quality",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    p.source_task_id.as_deref(),
                    &format!("lossless_mismatch_{}", p.filename),
                    None,
                    format!(
                        "Kayıpsız çıktı `{}` piksel eşitliği doğrulamasından geçemedi.",
                        p.filename
                    ),
                    json!({ "filename": p.filename, "max_abs_channel_diff": q.max_abs_channel_diff }),
                    "Görseli kayıpsız modda yeniden kodlayın.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    true,
                ));
            }
            if q.lossless_exact.is_none() {
                let text_ssim_low = q
                    .text_region_ssim
                    .is_some_and(|s| s < t.compression_min_text_ssim);
                let text_psnr_low = q
                    .text_region_psnr_db
                    .is_some_and(|db| db < t.compression_min_text_psnr_db);
                if text_ssim_low || text_psnr_low || q.full_ssim < 0.90 {
                    issues.push(make_pub_issue(
                        ctx,
                        "publication.compression_quality",
                        QualitySeverity::Major,
                        EvidenceKind::MeasuredQualityRisk,
                        p.source_task_id.as_deref(),
                        &format!("excessive_compression_{}", p.filename),
                        None,
                        format!(
                            "Çıktı `{}` sıkıştırma kalitesi düşük (full_ssim={:.4}, text_ssim={:?}, text_psnr={:?} dB).",
                            p.filename, q.full_ssim, q.text_region_ssim, q.text_region_psnr_db
                        ),
                        json!({ "filename": p.filename, "quality": q }),
                        "Kalite tabanını (min_quality) yükselterek görseli yeniden kodlayın.",
                        CorrectionEligibility::SafeTechnicalAuto,
                        false,
                    ));
                }
            }
        }
    }

    // 4. Verify actual on-disk Folder against manifest checksums.
    if let Some(dir) = folder_path {
        match verify_folder_against_manifest(dir, manifest) {
            Ok(rep) if rep.verified => {}
            Ok(rep) => {
                issues.push(make_pub_issue(
                    ctx,
                    "publication.archive_and_manifest",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    None,
                    "folder_verification_failed",
                    None,
                    format!(
                        "Yayın klasörü manifest doğrulamasından geçemedi: {}",
                        rep.issues.join("; ")
                    ),
                    json!({ "issues": rep.issues, "actual_image_count": rep.actual_image_count }),
                    "Yayın klasörünü yeniden dışa aktarın.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    true,
                ));
            }
            Err(e) => {
                issues.push(make_pub_issue(
                    ctx,
                    "publication.archive_and_manifest",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    None,
                    "folder_unreadable",
                    None,
                    format!("Yayın klasörü okunamadı: {e}"),
                    json!({ "error": e.to_string() }),
                    "Klasör yolunu kontrol edip yayını yeniden oluşturun.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    true,
                ));
            }
        }
    }

    // 5. Verify actual on-disk ZIP archive against manifest checksums & zip integrity!
    if let Some(zp) = zip_path {
        let expected_zip_sha = record.and_then(|r| r.output_archive_sha256.as_deref());
        match verify_zip_against_manifest(zp, manifest) {
            Ok(rep) => {
                let sha_mismatch = expected_zip_sha.is_some_and(|exp| {
                    rep.archive_sha256
                        .as_deref()
                        .is_some_and(|actual| actual != exp)
                });
                if !rep.verified || sha_mismatch {
                    let mut errs = rep.issues.clone();
                    if sha_mismatch {
                        errs.push(
                            "ZIP archive SHA-256 differs from recorded publication checksum"
                                .to_owned(),
                        );
                    }
                    issues.push(make_pub_issue(
                        ctx,
                        "publication.archive_and_manifest",
                        QualitySeverity::Critical,
                        EvidenceKind::DeterministicViolation,
                        None,
                        "zip_verification_failed",
                        None,
                        format!(
                            "Yayın ZIP arşivi bütünlük/manifest doğrulamasından geçemedi: {}",
                            errs.join("; ")
                        ),
                        json!({ "issues": errs, "actual_image_count": rep.actual_image_count }),
                        "Bozuk ZIP paketini silip yayını yeniden dışa aktarın.",
                        CorrectionEligibility::SafeTechnicalAuto,
                        true,
                    ));
                }
            }
            Err(e) => {
                issues.push(make_pub_issue(
                    ctx,
                    "publication.archive_and_manifest",
                    QualitySeverity::Critical,
                    EvidenceKind::DeterministicViolation,
                    None,
                    "zip_corrupted",
                    None,
                    format!("Yayın ZIP arşivi bozuk veya açılamıyor: {e}"),
                    json!({ "error": e.to_string() }),
                    "ZIP arşivini yeniden oluşturun.",
                    CorrectionEligibility::SafeTechnicalAuto,
                    true,
                ));
            }
        }
    }

    issues
}

/// Standalone direct compression check helper comparing a translated master image file
/// against an encoded publication output file (reusing Task 016's `evaluate_quality`).
pub fn check_encoded_image_pair(
    master_path: &Path,
    output_path: &Path,
    expected_format: OutputImageFormat,
    lossless: bool,
    text_rects: &[PixelRect],
) -> Result<ruhmanga_publication::ImageQualityReport, String> {
    let limits = ImageLimits::default();
    let master = decode_image_file(master_path, &limits).map_err(|e| e.to_string())?;
    let output = decode_image_file(output_path, &limits).map_err(|e| e.to_string())?;
    let meta =
        ruhmanga_image::inspect_image_file(output_path, &limits).map_err(|e| e.to_string())?;
    Ok(evaluate_quality(
        &master.buffer,
        &output.buffer,
        expected_format,
        meta.format,
        lossless,
        text_rects,
        &PubQualityThresholds::default(),
    ))
}
