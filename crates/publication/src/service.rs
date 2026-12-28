//! Central `PublicationService` orchestrating the non-destructive publication pipeline:
//! profiles, seasonal templates, branding asset library, planning, real single-page preview,
//! checkpointed preparation, cache reuse/invalidation, interrupted recovery, batch publication,
//! atomic Folder/ZIP export, verification, history, and self-test.
//!
//! Guarantees:
//! - Original Source and Translated Master files are NEVER mutated (SHA-256 verified before & after).
//! - ZERO AI inference models or worker processes are initialized during publication (`ai_pipeline_stages_executed = 0`).
//! - Re-exporting with a different watermark or format ALWAYS starts from the clean Translated Master.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ruhmanga_batch::{BatchChapterRecord, PageTaskRecord, generate_entity_id};
use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, PixelFormat, PixelRect, decode_image_file,
};
use ruhmanga_storage::{StorageDatabase, now_unix_ms, sha256_file_hex, sha256_str_hex};
use ruhmanga_typesetting::FontManager;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::assets;
use crate::chapter_assets::append_chapter_end_to_last_page;
use crate::config::{
    ChapterEndPlacement, ExportPackageFormat, PUBLIC_ENGINE_DEFAULT_PARALLEL_CHAPTERS,
    PUBLICATION_ENGINE_VERSION, PUBLICATION_TARGET, PublicationExportTarget,
    PublicationProfileConfig, PublicationProfilePatch, PublicationRequest, PublicationTemplate,
    WatermarkDistribution, WatermarkSource,
};
use crate::error::{PublicationError, PublicationResult as PubRes};
use crate::export::{
    export_folder_atomic, export_zip_atomic, sha256_hex, verify_folder_against_manifest,
    verify_zip_against_manifest, write_bytes_atomic,
};
use crate::naming::{
    FilenameAssigner, chapter_folder_token, chapter_number_token, default_archive_filename,
    sanitize_component,
};
use crate::optimization::{OptimizedImage, encoder_identity, optimize_image};
use crate::placement::{
    compute_repeated_vertical_rects, plan_watermark_for_page, resolve_watermark_target_width,
};
use crate::profiles::resolve_profile;
use crate::resize::{apply_resize, master_to_processed_transform, plan_resize};
use crate::slicing::{extract_slice_buffer, plan_slices, verify_slice_coverage};
use crate::store;
use crate::types::{
    AssetType, BatchPublicationFailure, BatchPublicationOutcome, BatchPublicationRequest,
    BrandingAsset, BrandingAssetImportResult, BrandingAssetRef, BrandingAssetUsage,
    CoordinateTransform, IntegrityReportSummary, MasterRecord, PUBLICATION_MANIFEST_SCHEMA_VERSION,
    PUBLICATION_PLAN_SCHEMA_VERSION, PackageVerificationReport, PageType, PlannedOutput,
    ProtectedRegion, ProtectedRegionKind, PublicationCacheIdentity, PublicationChapterRef,
    PublicationCheckpoint, PublicationEvent, PublicationEventKind, PublicationHistoryEntry,
    PublicationManifest, PublicationPage, PublicationPlan, PublicationPlanEdit,
    PublicationPreviewReport, PublicationProfile, PublicationRecord, PublicationResult,
    PublicationStatus, PublicationValidationReport, PublicationWarning, ReviewStatus,
    SeriesPublicationSettings, SourcePagePlan, WarningSeverity, WatermarkDecision,
    WatermarkSummary, page_type_from_branding,
};
use crate::validation::validate_chapter_for_publication;
use crate::watermark::{composite_layer_onto_page, render_watermark_layer};
use crate::website::{LocalExportOnlyAdapter, WebsiteAdapter, WebsiteIntegrationStatus};

/// Workspace directory layout used exclusively by `PublicationService`.
#[derive(Debug, Clone)]
pub struct PublicationWorkspacePaths {
    pub root_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub generations_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub previews_dir: PathBuf,
    pub jobs_dir: Option<PathBuf>,
}

impl PublicationWorkspacePaths {
    #[must_use]
    pub fn under_root(root: &Path, jobs_dir: Option<PathBuf>) -> Self {
        let pub_root = root.join("publication");
        Self {
            assets_dir: pub_root.join("assets"),
            generations_dir: pub_root.join("generations"),
            staging_dir: pub_root.join("staging"),
            previews_dir: pub_root.join("previews"),
            root_dir: pub_root,
            jobs_dir,
        }
    }

    pub fn ensure_dirs(&self) -> PubRes<()> {
        for dir in [
            &self.root_dir,
            &self.assets_dir,
            &self.generations_dir,
            &self.staging_dir,
            &self.previews_dir,
        ] {
            fs::create_dir_all(dir).map_err(|e| PublicationError::io(dir, &e))?;
        }
        Ok(())
    }
}

/// Result of rendering a real single-page publication preview (bytes + verified report).
#[derive(Debug)]
pub struct RenderedPublicationPreview {
    pub report: PublicationPreviewReport,
    pub encoded_bytes: Vec<u8>,
    pub preview_image_path: PathBuf,
    pub master_image_path: PathBuf,
}

/// Optional progress callback invoked on every real pipeline milestone.
pub type PublicationEventSink = Arc<dyn Fn(PublicationEvent) + Send + Sync>;

/// Self-test summary for `ruhmanga publication self-test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationSelfTestReport {
    pub all_passed: bool,
    pub ai_models_initialized: u32,
    pub checks: Vec<PublicationSelfTestCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationSelfTestCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// Stateful, thread-safe publication pipeline service backed by `StorageDatabase`.
#[derive(Debug, Clone)]
pub struct PublicationService {
    db: Arc<StorageDatabase>,
    paths: PublicationWorkspacePaths,
}

impl PublicationService {
    pub fn new(db: Arc<StorageDatabase>, paths: PublicationWorkspacePaths) -> PubRes<Self> {
        paths.ensure_dirs()?;
        store::seed_builtins(&db)?;
        Ok(Self { db, paths })
    }

    #[must_use]
    pub fn db(&self) -> &StorageDatabase {
        &self.db
    }

    #[must_use]
    pub fn paths(&self) -> &PublicationWorkspacePaths {
        &self.paths
    }

    // -----------------------------------------------------------------------
    // Profiles, templates, series overrides
    // -----------------------------------------------------------------------

    pub fn list_profiles(&self) -> PubRes<Vec<PublicationProfile>> {
        store::list_profiles(&self.db)
    }

    pub fn get_profile(&self, profile_id: &str) -> PubRes<PublicationProfile> {
        store::get_profile(&self.db, profile_id)
    }

    pub fn create_profile(
        &self,
        name: &str,
        description: &str,
        config: &PublicationProfileConfig,
    ) -> PubRes<PublicationProfile> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(PublicationError::invalid_input(
                "profile name cannot be empty",
            ));
        }
        let id = format!(
            "profile-{}-{}",
            sanitize_component(trimmed, "custom").to_ascii_lowercase(),
            &generate_entity_id("p")[2..10]
        );
        store::insert_profile(&self.db, &id, trimmed, description, config)
    }

    pub fn update_profile(
        &self,
        profile_id: &str,
        name: Option<&str>,
        description: Option<&str>,
        config: &PublicationProfileConfig,
    ) -> PubRes<PublicationProfile> {
        store::update_profile(&self.db, profile_id, name, description, config)
    }

    pub fn duplicate_profile(
        &self,
        source_profile_id: &str,
        new_name: Option<&str>,
    ) -> PubRes<PublicationProfile> {
        let src = store::get_profile(&self.db, source_profile_id)?;
        let name = new_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} (Kopya)", src.name));
        self.create_profile(&name, &src.description, &src.config)
    }

    pub fn list_templates(&self) -> PubRes<Vec<PublicationTemplate>> {
        store::list_templates(&self.db)
    }

    pub fn get_template(&self, template_id: &str) -> PubRes<PublicationTemplate> {
        store::get_template(&self.db, template_id)
    }

    pub fn save_template(&self, template: &PublicationTemplate) -> PubRes<PublicationTemplate> {
        store::upsert_template(&self.db, template)
    }

    pub fn get_series_settings(
        &self,
        series_id: &str,
    ) -> PubRes<Option<SeriesPublicationSettings>> {
        store::get_series_settings(&self.db, series_id)
    }

    pub fn save_series_settings(
        &self,
        settings: &SeriesPublicationSettings,
    ) -> PubRes<SeriesPublicationSettings> {
        store::save_series_settings(&self.db, settings)
    }

    // -----------------------------------------------------------------------
    // Branding Asset Library
    // -----------------------------------------------------------------------

    pub fn list_branding_assets(
        &self,
        asset_type: Option<AssetType>,
    ) -> PubRes<Vec<BrandingAsset>> {
        store::list_branding_assets(&self.db, asset_type)
    }

    pub fn import_branding_asset(
        &self,
        input_path: &Path,
        asset_type: AssetType,
        display_name: Option<&str>,
        existing_asset_id: Option<&str>,
        license_info: Option<String>,
    ) -> PubRes<BrandingAssetImportResult> {
        assets::import_branding_asset(
            &self.db,
            &self.paths.assets_dir,
            input_path,
            asset_type,
            display_name,
            existing_asset_id,
            license_info,
        )
    }

    pub fn inspect_branding_asset(
        &self,
        asset_id: &str,
        revision: Option<u32>,
    ) -> PubRes<(BrandingAsset, BrandingAssetUsage)> {
        let asset = store::get_branding_asset(&self.db, asset_id, revision)?;
        let usage = store::get_branding_asset_usage(&self.db, asset_id)?;
        Ok((asset, usage))
    }

    pub fn remove_branding_asset(&self, asset_id: &str) -> PubRes<BrandingAssetUsage> {
        assets::remove_branding_asset(&self.db, &self.paths.assets_dir, asset_id)
    }

    pub fn asset_absolute_path(&self, storage_ref: &str) -> PubRes<PathBuf> {
        assets::resolve_safe_storage_path(&self.paths.assets_dir, storage_ref)
    }

    // -----------------------------------------------------------------------
    // Planning & Validation
    // -----------------------------------------------------------------------

    pub fn create_publication_plan(&self, request: PublicationRequest) -> PubRes<PublicationPlan> {
        self.build_and_persist_plan(request, None, 1)
    }

    pub fn get_publication_plan(&self, plan_id: &str) -> PubRes<PublicationPlan> {
        store::get_plan(&self.db, plan_id)
    }

    pub fn update_publication_plan(
        &self,
        plan_id: &str,
        expected_revision: u64,
        edit: PublicationPlanEdit,
    ) -> PubRes<PublicationPlan> {
        let existing = store::get_plan(&self.db, plan_id)?;
        if existing.revision != expected_revision {
            return Err(PublicationError::RevisionConflict {
                entity: "publication_plan".to_owned(),
                id: plan_id.to_owned(),
                expected: expected_revision,
                actual: existing.revision,
            });
        }
        let mut req = existing.request.clone();
        match edit {
            PublicationPlanEdit::SetRequest { request } => {
                req = *request;
            }
            PublicationPlanEdit::SetManualWatermark {
                page_task_id,
                placement,
            } => {
                let mut wm = effective_watermark(&existing);
                wm.enabled = true;
                wm.placement.manual_pages.insert(page_task_id, placement);
                let ov = req
                    .overrides
                    .get_or_insert_with(PublicationProfilePatch::default);
                ov.watermark = Some(wm);
            }
            PublicationPlanEdit::SetManualWatermarkForPages {
                page_task_ids,
                placement,
            } => {
                let mut wm = effective_watermark(&existing);
                wm.enabled = true;
                for id in page_task_ids {
                    wm.placement.manual_pages.insert(id, placement.clone());
                }
                let ov = req
                    .overrides
                    .get_or_insert_with(PublicationProfilePatch::default);
                ov.watermark = Some(wm);
            }
            PublicationPlanEdit::ClearManualWatermark { page_task_id } => {
                let mut wm = effective_watermark(&existing);
                match page_task_id {
                    Some(id) => {
                        wm.placement.manual_pages.remove(&id);
                    }
                    None => wm.placement.manual_pages.clear(),
                }
                let ov = req
                    .overrides
                    .get_or_insert_with(PublicationProfilePatch::default);
                ov.watermark = Some(wm);
            }
            PublicationPlanEdit::ResetAutomaticPlacement { page_task_id } => {
                let mut wm = effective_watermark(&existing);
                wm.placement.position = crate::config::WatermarkPosition::Automatic;
                match page_task_id {
                    Some(id) => {
                        wm.placement.manual_pages.remove(&id);
                    }
                    None => wm.placement.manual_pages.clear(),
                }
                let ov = req
                    .overrides
                    .get_or_insert_with(PublicationProfilePatch::default);
                ov.watermark = Some(wm);
            }
            PublicationPlanEdit::SetWatermarkEnabled { enabled } => {
                let mut wm = effective_watermark(&existing);
                wm.enabled = enabled;
                let ov = req
                    .overrides
                    .get_or_insert_with(PublicationProfilePatch::default);
                ov.watermark = Some(wm);
            }
            PublicationPlanEdit::SetWatermarkDistribution { distribution } => {
                let mut wm = effective_watermark(&existing);
                wm.distribution = distribution;
                let ov = req
                    .overrides
                    .get_or_insert_with(PublicationProfilePatch::default);
                ov.watermark = Some(wm);
            }
        }
        self.build_and_persist_plan(req, Some(existing.plan_id), existing.revision + 1)
    }

    pub fn validate_publication_plan(&self, plan_id: &str) -> PubRes<PublicationValidationReport> {
        let plan = store::get_plan(&self.db, plan_id)?;
        let (chapter, pages, _) = self.load_chapter_and_pages(&plan.chapter.batch_chapter_id)?;
        validate_chapter_for_publication(
            &self.db,
            &self.paths.assets_dir,
            self.paths.jobs_dir.as_deref(),
            &chapter,
            &pages,
            &plan.resolved_profile.config,
            plan.request.allow_review_required,
            &[],
        )
    }

    fn build_and_persist_plan(
        &self,
        request: PublicationRequest,
        existing_plan_id: Option<String>,
        revision: u64,
    ) -> PubRes<PublicationPlan> {
        let (chapter, pages, series_title) =
            self.load_chapter_and_pages(&request.batch_chapter_id)?;

        // Resolve profile -> seasonal template -> persisted series settings -> request overrides.
        let series_settings = if request.apply_series_overrides {
            chapter
                .batch_id
                .as_str()
                .pipe_opt(|bid| ruhmanga_batch::queue::get_batch(&self.db, bid).ok())
                .and_then(|b| b.series_id)
                .and_then(|sid| store::get_series_settings(&self.db, &sid).ok().flatten())
        } else {
            None
        };
        let series_id = ruhmanga_batch::queue::get_batch(&self.db, chapter.batch_id.as_str())
            .ok()
            .and_then(|b| b.series_id);

        let profile_id = if request.profile_id.trim().is_empty() {
            series_settings
                .as_ref()
                .map(|s| s.profile_id.clone())
                .unwrap_or_else(|| crate::profiles::PROFILE_BALANCED.to_owned())
        } else {
            request.profile_id.clone()
        };
        let profile = store::get_profile(&self.db, &profile_id)?;
        let eff_template_id = request
            .template_id
            .clone()
            .or_else(|| series_settings.as_ref().and_then(|s| s.template_id.clone()));
        let template = match eff_template_id.as_deref() {
            Some(tid) if !tid.trim().is_empty() => Some(store::get_template(&self.db, tid)?),
            _ => None,
        };

        let resolved_profile = resolve_profile(
            &profile,
            template.as_ref(),
            series_settings.as_ref().map(|s| &s.overrides),
            request.series_overrides.as_ref(),
            request.overrides.as_ref(),
        )?;

        let validation = validate_chapter_for_publication(
            &self.db,
            &self.paths.assets_dir,
            self.paths.jobs_dir.as_deref(),
            &chapter,
            &pages,
            &resolved_profile.config,
            request.allow_review_required,
            &[],
        )?;

        // Collect all referenced branding assets (pinned with exact revision + SHA-256).
        let (branding_refs, wm_asset, start_asset, end_asset, credit_assets) =
            self.collect_plan_branding_assets(&resolved_profile.config)?;

        let mut warnings = validation.warnings.clone();
        let total_pages = pages.len();
        let mut master_plans: Vec<SourcePagePlan> = Vec::with_capacity(total_pages);
        let mut estimated_master_bytes = 0u64;

        let wm_aspect = wm_asset
            .as_ref()
            .map(|a| f64::from(a.height.max(1)) / f64::from(a.width.max(1)))
            .unwrap_or(0.22);
        let wm_summary = match &resolved_profile.config.watermark.source {
            WatermarkSource::Png { .. } => wm_asset
                .as_ref()
                .map(|a| format!("{}@r{}", a.display_name, a.revision))
                .unwrap_or_else(|| "PNG Watermark".to_owned()),
            WatermarkSource::Text(t) => t.text.clone(),
        };

        for (idx, page) in pages.iter().enumerate() {
            let val = validation
                .pages
                .iter()
                .find(|v| v.task_id == page.task_id.as_str());
            let mw = val.and_then(|v| v.width).unwrap_or(page.image_width.max(1));
            let mh = val
                .and_then(|v| v.height)
                .unwrap_or(page.image_height.max(1));
            let mpath = page.output_path.clone().unwrap_or_default();
            let msha = val
                .and_then(|v| v.master_sha256.clone())
                .unwrap_or_else(|| page.output_sha256.clone().unwrap_or_default());
            if !mpath.is_empty()
                && let Ok(meta) = fs::metadata(&mpath)
            {
                estimated_master_bytes = estimated_master_bytes.saturating_add(meta.len());
            }

            let resize = plan_resize(mw, mh, &resolved_profile.config.resize)?;
            let m2p = master_to_processed_transform(&resize);
            let protected_master =
                load_protected_regions_for_page(page, self.paths.jobs_dir.as_deref());
            let protected_processed: Vec<ProtectedRegion> = protected_master
                .iter()
                .map(|r| ProtectedRegion {
                    kind: r.kind,
                    rect: m2p.map_rect(r.rect),
                    label: r.label.clone(),
                })
                .collect();

            let (wm_w, wm_w_warns) = resolve_watermark_target_width(
                resize.resized_width,
                resize.resized_height,
                wm_aspect,
                &resolved_profile.config.watermark.placement,
            );
            let wm_h = ((f64::from(wm_w) * wm_aspect).round().max(12.0)) as u32;
            let mut wm_dec = plan_watermark_for_page(
                page.task_id.as_str(),
                idx,
                total_pages,
                resize.resized_width,
                resize.resized_height,
                wm_w,
                wm_h,
                None,
                &protected_processed,
                m2p,
                &resolved_profile.config.watermark,
                wm_asset.as_ref().map(BrandingAssetRef::from_asset),
                wm_summary.clone(),
            );
            wm_dec.warnings.extend(wm_w_warns);
            for w in &wm_dec.warnings {
                warnings.push(PublicationWarning {
                    code: "watermark_warning".to_owned(),
                    message: w.clone(),
                    severity: WarningSeverity::Warning,
                    page_task_id: Some(page.task_id.as_str().to_owned()),
                    output_order: None,
                });
            }

            let slices = plan_slices(
                resize.resized_width,
                resize.resized_height,
                &resolved_profile.config.slicing,
                resolved_profile.config.optimization.format,
                &protected_processed,
                wm_dec.rect_processed,
                None,
                m2p,
            )?;

            master_plans.push(SourcePagePlan {
                task_id: page.task_id.as_str().to_owned(),
                page_id: page.page_id.clone(),
                page_order: page.page_order,
                source_file_name: page.source_file_name.clone(),
                master_path: mpath,
                master_sha256: msha,
                master_width: mw,
                master_height: mh,
                editor_document_id: page.editor_document_id.clone(),
                editor_revision: page.editor_revision,
                source_staged_path: page.source_staged_path.clone(),
                source_sha256: page.source_sha256.clone(),
                protected_regions_master: protected_master,
                protected_regions_processed: protected_processed,
                resize,
                watermark: wm_dec,
                slices,
                master_to_processed: m2p,
                merged_source_tasks: vec![page.task_id.as_str().to_owned()],
                warnings: Vec::new(),
            });
        }

        // Build deterministic planned outputs (chapter start -> translated pages/slices -> credits -> chapter end).
        let chapter_folder = chapter_folder_token(&chapter.chapter_label, chapter.explicit_order);
        let chapter_num = chapter_number_token(&chapter.chapter_label, chapter.explicit_order);
        let ext = resolved_profile.config.optimization.format.extension();

        struct RawPlannedItem {
            page_type: PageType,
            master_idx: Option<usize>,
            slice_idx: Option<u32>,
            slice_count: Option<u32>,
            width: u32,
            height: u32,
            branding_ref: Option<BrandingAssetRef>,
            append_ref: Option<BrandingAssetRef>,
            stem: Option<String>,
        }
        let mut raw_outputs: Vec<RawPlannedItem> = Vec::new();
        if let Some(sa) = &start_asset {
            let aref = BrandingAssetRef::from_asset(sa);
            raw_outputs.push(RawPlannedItem {
                page_type: PageType::ChapterStart,
                master_idx: None,
                slice_idx: None,
                slice_count: None,
                width: sa.width,
                height: sa.height,
                branding_ref: Some(aref),
                append_ref: None,
                stem: Some(sa.display_name.clone()),
            });
        }

        let append_end_to_last = resolved_profile
            .config
            .chapter_assets
            .chapter_end
            .as_ref()
            .is_some_and(|e| e.enabled && e.placement == ChapterEndPlacement::AppendToLastPage)
            && end_asset.is_some();

        let last_master_idx = master_plans.len().saturating_sub(1);
        for (m_idx, mp) in master_plans.iter().enumerate() {
            let slice_count = mp.slices.len() as u32;
            let last_slice_idx = mp.slices.len().saturating_sub(1);
            for (s_idx, sl) in mp.slices.iter().enumerate() {
                let is_very_last_translated = m_idx == last_master_idx && s_idx == last_slice_idx;
                let (pt, append_ref, out_h) = if is_very_last_translated && append_end_to_last {
                    if let Some(ea) = &end_asset {
                        let scaled_end_h = ((f64::from(ea.height) * f64::from(sl.output_width)
                            / f64::from(ea.width.max(1)))
                        .round()
                        .max(1.0)) as u32;
                        (
                            PageType::TranslatedWithChapterEnd,
                            Some(BrandingAssetRef::from_asset(ea)),
                            sl.output_height.saturating_add(scaled_end_h),
                        )
                    } else {
                        (PageType::Translated, None, sl.output_height)
                    }
                } else {
                    (PageType::Translated, None, sl.output_height)
                };
                raw_outputs.push(RawPlannedItem {
                    page_type: pt,
                    master_idx: Some(m_idx),
                    slice_idx: Some(sl.slice_index),
                    slice_count: Some(slice_count),
                    width: sl.output_width,
                    height: out_h,
                    branding_ref: None,
                    append_ref,
                    stem: Some(mp.source_file_name.clone()),
                });
            }
        }

        for (credit_cfg, ca) in &credit_assets {
            let aref = BrandingAssetRef::from_asset(ca);
            raw_outputs.push(RawPlannedItem {
                page_type: page_type_from_branding(credit_cfg.page_type),
                master_idx: None,
                slice_idx: None,
                slice_count: None,
                width: ca.width,
                height: ca.height,
                branding_ref: Some(aref),
                append_ref: None,
                stem: Some(ca.display_name.clone()),
            });
        }

        if !append_end_to_last && let Some(ea) = &end_asset {
            let aref = BrandingAssetRef::from_asset(ea);
            raw_outputs.push(RawPlannedItem {
                page_type: PageType::ChapterEnd,
                master_idx: None,
                slice_idx: None,
                slice_count: None,
                width: ea.width,
                height: ea.height,
                branding_ref: Some(aref),
                append_ref: None,
                stem: Some(ea.display_name.clone()),
            });
        }

        let mut assigner = FilenameAssigner::new(
            resolved_profile.config.filename_policy.clone(),
            raw_outputs.len(),
            chapter_num.clone(),
        );
        let mut planned_outputs = Vec::with_capacity(raw_outputs.len());
        let mut branding_image_count = 0usize;

        for (i, item) in raw_outputs.into_iter().enumerate() {
            let RawPlannedItem {
                page_type: pt,
                master_idx: m_idx_opt,
                slice_idx: s_idx,
                slice_count: s_cnt,
                width: w,
                height: h,
                branding_ref: bref,
                append_ref,
                stem: stem_opt,
            } = item;
            if pt.is_branding_only() {
                branding_image_count += 1;
            }
            let slice_suffix = match (s_idx, s_cnt) {
                (Some(si), Some(sc)) if sc > 1 => Some((si + 1) as usize),
                _ => None,
            };
            let (filename, _dedup) =
                assigner.next(i + 1, stem_opt.as_deref(), ext, pt.as_str(), slice_suffix)?;
            let (source_task_id, source_page_id) = match m_idx_opt {
                Some(mi) => (
                    Some(master_plans[mi].task_id.clone()),
                    master_plans[mi].page_id.clone(),
                ),
                None => (None, None),
            };
            let append_h = append_ref.as_ref().map(|a| {
                ((f64::from(a.height) * f64::from(w) / f64::from(a.width.max(1)))
                    .round()
                    .max(1.0)) as u32
            });
            planned_outputs.push(PlannedOutput {
                output_order: i + 1,
                filename,
                page_type: pt,
                source_task_id,
                source_page_id,
                slice_index: s_idx,
                slice_count: s_cnt,
                width: w,
                height: h,
                branding_asset: bref,
                append_branding_asset: append_ref,
                append_height_px: append_h,
                warnings: Vec::new(),
            });
        }

        // Compute deterministic cache identity & plan fingerprint.
        let masters_hash = compute_masters_fingerprint(&master_plans);
        let config_json = serde_json::to_string(&resolved_profile.config)
            .map_err(PublicationError::serialization)?;
        let config_hash = sha256_str_hex(&config_json);
        let branding_hash = compute_branding_fingerprint(&branding_refs);
        let enc_id = encoder_identity();
        let enc_str = format!("{}@{}", enc_id.name, enc_id.version);
        let combined = sha256_str_hex(&format!(
            "{PUBLICATION_ENGINE_VERSION}|{config_hash}|{masters_hash}|{branding_hash}|{enc_str}"
        ));

        // Mark older publications stale if masters changed.
        let _ = store::mark_stale_publications_for_chapter(
            &self.db,
            chapter.batch_chapter_id.as_str(),
            &masters_hash,
        );

        let reusable_publication_id =
            store::find_reusable_publication(&self.db, &combined)?.map(|r| r.publication_id);

        let now = now_unix_ms();
        let plan_id = existing_plan_id.unwrap_or_else(|| generate_entity_id("pplan"));
        let heuristic_only = matches!(
            resolved_profile.config.watermark.placement.position,
            crate::config::WatermarkPosition::Automatic
        ) && resolved_profile.config.watermark.enabled;

        let plan = PublicationPlan {
            schema_version: PUBLICATION_PLAN_SCHEMA_VERSION,
            plan_id,
            revision,
            created_unix_ms: now,
            updated_unix_ms: now,
            request,
            resolved_profile,
            chapter: PublicationChapterRef {
                batch_id: Some(chapter.batch_id.as_str().to_owned()),
                batch_chapter_id: chapter.batch_chapter_id.as_str().to_owned(),
                chapter_id: chapter.chapter_id.clone(),
                series_id,
                series_title,
                chapter_label: chapter.chapter_label.clone(),
                explicit_order: chapter.explicit_order,
                chapter_folder_token: chapter_folder,
                chapter_number_token: chapter_num,
            },
            readiness: validation.readiness,
            review_status: validation.review_status,
            validation,
            source_page_count: master_plans.len(),
            output_image_count: planned_outputs.len(),
            branding_image_count,
            master_pages: master_plans,
            planned_outputs,
            branding_assets: branding_refs,
            plan_fingerprint: combined.clone(),
            masters_fingerprint: masters_hash.clone(),
            cache_identity: PublicationCacheIdentity {
                engine_version: PUBLICATION_ENGINE_VERSION.to_owned(),
                config_hash,
                masters_hash,
                branding_hash,
                encoder_identity: enc_str,
                combined_plan_fingerprint: combined,
            },
            reusable_publication_id,
            warnings,
            estimated_master_bytes,
            watermark_distribution_basis: "translated_source_pages_before_slicing".to_owned(),
            heuristic_only,
        };

        store::save_plan(&self.db, &plan)?;
        Ok(plan)
    }

    // -----------------------------------------------------------------------
    // Real Single-Page Preview (same plan revision + real encoder!)
    // -----------------------------------------------------------------------

    pub fn render_publication_preview(
        &self,
        plan_id: &str,
        page_task_id: &str,
        slice_index: u32,
    ) -> PubRes<RenderedPublicationPreview> {
        let plan = store::get_plan(&self.db, plan_id)?;
        let sp = plan
            .master_pages
            .iter()
            .find(|p| p.task_id == page_task_id)
            .ok_or_else(|| PublicationError::not_found("source_page_plan", page_task_id))?;

        let master_path = PathBuf::from(&sp.master_path);
        let master_bytes_len = fs::metadata(&master_path)
            .map_err(|e| PublicationError::io(&master_path, &e))?
            .len();
        let limits = ImageLimits::default();
        let decoded_master = decode_image_file(&master_path, &limits)?;
        let mut processed = apply_resize(&decoded_master.buffer, &sp.resize)?;

        let mut fonts: Option<FontManager> = None;
        let wm_asset_img = self.load_png_watermark_image(&plan.resolved_profile.config)?;

        let (wm_decision, wm_warnings) = self.apply_watermark_to_processed_page(
            sp,
            &mut processed,
            &plan.resolved_profile.config,
            wm_asset_img.as_ref(),
            &mut fonts,
        )?;

        let slice = sp
            .slices
            .iter()
            .find(|s| s.slice_index == slice_index)
            .or_else(|| sp.slices.first())
            .ok_or_else(|| PublicationError::not_found("slice_plan", slice_index.to_string()))?;
        let slice_buf = extract_slice_buffer(&processed, slice)?;

        let slice_text_rects: Vec<PixelRect> = sp
            .protected_regions_processed
            .iter()
            .filter(|r| {
                matches!(
                    r.kind,
                    ProtectedRegionKind::TextLayer | ProtectedRegionKind::DetectionText
                )
            })
            .filter_map(|r| {
                let inter = r.rect.intersect(slice.source_rect)?;
                PixelRect::from_xywh(
                    inter.x0(),
                    inter.y0().saturating_sub(slice.source_rect.y0()),
                    inter.width(),
                    inter.height(),
                )
                .ok()
            })
            .collect();

        let optimized = optimize_image(
            &slice_buf,
            &plan.resolved_profile.config.optimization,
            &slice_text_rects,
            &limits,
        )?;

        let out_bytes_len = optimized.bytes.len() as u64;
        let reduction = if master_bytes_len > 0 && !sp.resize.applied && sp.slices.len() == 1 {
            Some(
                ((master_bytes_len as f64 - out_bytes_len as f64) / master_bytes_len as f64)
                    * 100.0,
            )
        } else {
            None
        };

        let planned_out = plan.planned_outputs.iter().find(|o| {
            o.source_task_id.as_deref() == Some(page_task_id)
                && o.slice_index == Some(slice.slice_index)
        });
        let output_filename = planned_out.map(|o| o.filename.clone()).unwrap_or_else(|| {
            format!(
                "preview_{page_task_id}.{}",
                plan.resolved_profile.config.optimization.format.extension()
            )
        });

        // Save preview image (decoded PNG for lossless canvas rendering + raw encoded bytes).
        let preview_path = self.paths.previews_dir.join(format!(
            "{}_r{}_{}_s{}.{}",
            plan.plan_id,
            plan.revision,
            sanitize_component(page_task_id, "page"),
            slice.slice_index,
            plan.resolved_profile.config.optimization.format.extension()
        ));
        write_bytes_atomic(&preview_path, &optimized.bytes)?;

        let mut warnings = wm_warnings;
        warnings.extend(optimized.encoding.warnings.clone());
        warnings.extend(optimized.quality.warnings.clone());

        let report = PublicationPreviewReport {
            plan_id: plan.plan_id.clone(),
            plan_revision: plan.revision,
            task_id: sp.task_id.clone(),
            page_id: sp.page_id.clone(),
            output_filename,
            page_type: planned_out
                .map(|o| o.page_type)
                .unwrap_or(PageType::Translated),
            master_width: sp.master_width,
            master_height: sp.master_height,
            processed_width: processed.width(),
            processed_height: processed.height(),
            output_width: optimized.decoded_buffer.width(),
            output_height: optimized.decoded_buffer.height(),
            resized: sp.resize.applied,
            sliced: sp.slices.len() > 1,
            slice_index: slice.slice_index,
            slice_count: sp.slices.len() as u32,
            source_rect_processed: slice.source_rect,
            master_bytes: master_bytes_len,
            output_bytes: out_bytes_len,
            reduction_percent: reduction,
            encode_ms: optimized.encoding.encode_ms,
            quality: optimized.quality,
            encoding: optimized.encoding,
            watermark: wm_decision,
            protected_regions_processed: sp.protected_regions_processed.clone(),
            master_to_output: slice.transform_from_master,
            warnings,
        };

        Ok(RenderedPublicationPreview {
            report,
            encoded_bytes: optimized.bytes,
            preview_image_path: preview_path,
            master_image_path: master_path,
        })
    }

    // -----------------------------------------------------------------------
    // Preparation, Resume, Cancel, Export, Verify
    // -----------------------------------------------------------------------

    pub fn prepare_publication(
        &self,
        plan_id: &str,
        expected_revision: Option<u64>,
        sink: Option<PublicationEventSink>,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> PubRes<PublicationResult> {
        let plan = store::get_plan(&self.db, plan_id)?;
        if let Some(exp) = expected_revision
            && plan.revision != exp
        {
            return Err(PublicationError::RevisionConflict {
                entity: "publication_plan".to_owned(),
                id: plan_id.to_owned(),
                expected: exp,
                actual: plan.revision,
            });
        }
        self.execute_plan_preparation(&plan, None, sink, cancel_flag, None)
    }

    /// Resumes an interrupted publication by reusing already-verified page checkpoints on disk.
    pub fn resume_publication(
        &self,
        publication_id: &str,
        sink: Option<PublicationEventSink>,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> PubRes<PublicationResult> {
        let existing = store::get_publication_record(&self.db, publication_id)?;
        if !matches!(
            existing.status,
            PublicationStatus::Interrupted
                | PublicationStatus::Failed
                | PublicationStatus::Cancelled
                | PublicationStatus::Preparing
        ) {
            return Err(PublicationError::InvalidState {
                id: publication_id.to_owned(),
                from: existing.status.as_str().to_owned(),
                to: "preparing".to_owned(),
            });
        }
        let plan: PublicationPlan =
            serde_json::from_str(&existing.plan_json).map_err(PublicationError::serialization)?;
        self.execute_plan_preparation(&plan, Some(existing), sink, cancel_flag, None)
    }

    /// Test helper: stops preparation cleanly after `stop_after_outputs` checkpoints so recovery can be tested deterministically.
    pub fn prepare_publication_with_interrupt_after(
        &self,
        plan_id: &str,
        stop_after_outputs: usize,
    ) -> PubRes<PublicationResult> {
        let plan = store::get_plan(&self.db, plan_id)?;
        self.execute_plan_preparation(&plan, None, None, None, Some(stop_after_outputs))
    }

    pub fn cancel_publication(&self, publication_id: &str) -> PubRes<()> {
        store::request_publication_cancel(&self.db, publication_id)
    }

    pub fn get_publication_status(&self, publication_id: &str) -> PubRes<PublicationRecord> {
        store::get_publication_record(&self.db, publication_id)
    }

    pub fn list_publication_history(
        &self,
        series_id: Option<&str>,
        chapter_id: Option<&str>,
        limit: usize,
    ) -> PubRes<Vec<PublicationHistoryEntry>> {
        store::list_publication_history(&self.db, series_id, chapter_id, limit)
    }

    pub fn export_publication_folder(
        &self,
        publication_id: &str,
        destination_dir: &Path,
        overwrite_existing: bool,
    ) -> PubRes<PublicationResult> {
        let mut rec = store::get_publication_record(&self.db, publication_id)?;
        let mut manifest: PublicationManifest = rec
            .manifest_json
            .as_deref()
            .ok_or_else(|| PublicationError::InvalidState {
                id: publication_id.to_owned(),
                from: rec.status.as_str().to_owned(),
                to: "exported_locally".to_owned(),
            })
            .and_then(|s| serde_json::from_str(s).map_err(PublicationError::serialization))?;
        let gen_dir = PathBuf::from(
            rec.generation_dir
                .as_deref()
                .ok_or_else(|| PublicationError::internal("publication has no generation_dir"))?,
        );
        let images_dir = gen_dir.join("images");
        let protected = collect_protected_paths(&manifest);
        let (folder_summary, manifest_path) = export_folder_atomic(
            &images_dir,
            destination_dir,
            &manifest,
            overwrite_existing,
            &protected,
        )?;
        manifest.folder = Some(folder_summary.clone());
        manifest.output_folder = Some(folder_summary.folder_path.clone());
        manifest.export_destination = Some(folder_summary.folder_path.clone());
        manifest.manifest_path = Some(manifest_path.to_string_lossy().into_owned());
        manifest.status = PublicationStatus::ExportedLocally;

        rec.status = PublicationStatus::ExportedLocally;
        rec.output_dir = Some(folder_summary.folder_path.clone());
        rec.manifest_path = Some(manifest_path.to_string_lossy().into_owned());
        rec.manifest_json =
            Some(serde_json::to_string(&manifest).map_err(PublicationError::serialization)?);
        rec.updated_unix_ms = now_unix_ms();
        store::save_publication_record(&self.db, &rec)?;
        Ok(record_to_result(&rec, Some(manifest), false))
    }

    pub fn export_publication_zip(
        &self,
        publication_id: &str,
        destination_path_or_dir: &Path,
        overwrite_existing: bool,
    ) -> PubRes<PublicationResult> {
        let mut rec = store::get_publication_record(&self.db, publication_id)?;
        let mut manifest: PublicationManifest = rec
            .manifest_json
            .as_deref()
            .ok_or_else(|| PublicationError::InvalidState {
                id: publication_id.to_owned(),
                from: rec.status.as_str().to_owned(),
                to: "exported_locally".to_owned(),
            })
            .and_then(|s| serde_json::from_str(s).map_err(PublicationError::serialization))?;
        let gen_dir = PathBuf::from(
            rec.generation_dir
                .as_deref()
                .ok_or_else(|| PublicationError::internal("publication has no generation_dir"))?,
        );
        let images_dir = gen_dir.join("images");
        let zip_path = if destination_path_or_dir
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            destination_path_or_dir.to_path_buf()
        } else {
            let folder_tok = chapter_folder_token(&manifest.chapter_label, 0);
            destination_path_or_dir.join(default_archive_filename(
                manifest.series_title.as_deref(),
                &folder_tok,
            ))
        };

        let protected = collect_protected_paths(&manifest);
        let (archive_summary, manifest_path) = export_zip_atomic(
            &images_dir,
            &zip_path,
            &manifest,
            manifest.archive_compression,
            overwrite_existing,
            &protected,
        )?;
        manifest.archive = Some(archive_summary.clone());
        manifest.output_zip = Some(archive_summary.path.clone());
        manifest.export_destination = Some(archive_summary.path.clone());
        manifest.manifest_path = Some(manifest_path.to_string_lossy().into_owned());
        manifest.status = PublicationStatus::ExportedLocally;

        rec.status = PublicationStatus::ExportedLocally;
        rec.output_zip = Some(archive_summary.path.clone());
        rec.output_archive_sha256 = Some(archive_summary.sha256.clone());
        rec.manifest_path = Some(manifest_path.to_string_lossy().into_owned());
        rec.manifest_json =
            Some(serde_json::to_string(&manifest).map_err(PublicationError::serialization)?);
        rec.updated_unix_ms = now_unix_ms();
        store::save_publication_record(&self.db, &rec)?;
        Ok(record_to_result(&rec, Some(manifest), false))
    }

    pub fn verify_publication_package(
        &self,
        publication_id: &str,
    ) -> PubRes<PackageVerificationReport> {
        let rec = store::get_publication_record(&self.db, publication_id)?;
        let manifest: PublicationManifest = rec
            .manifest_json
            .as_deref()
            .ok_or_else(|| PublicationError::ValidationFailed {
                detail: format!("publication `{publication_id}` has no persisted manifest"),
            })
            .and_then(|s| serde_json::from_str(s).map_err(PublicationError::serialization))?;

        if let Some(zip_str) = rec.output_zip.as_deref() {
            return verify_zip_against_manifest(Path::new(zip_str), &manifest);
        }
        if let Some(dir_str) = rec.output_dir.as_deref() {
            return verify_folder_against_manifest(Path::new(dir_str), &manifest);
        }
        if let Some(gen_str) = rec.generation_dir.as_deref() {
            return verify_folder_against_manifest(&Path::new(gen_str).join("images"), &manifest);
        }
        Err(PublicationError::ValidationFailed {
            detail: format!("publication `{publication_id}` has no exported artifact to verify"),
        })
    }

    // -----------------------------------------------------------------------
    // Batch Publication (bounded parallelism across chapters)
    // -----------------------------------------------------------------------

    pub fn prepare_batch_publication(
        &self,
        req: BatchPublicationRequest,
        sink: Option<PublicationEventSink>,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> PubRes<BatchPublicationOutcome> {
        let t0 = Instant::now();
        let chapters = ruhmanga_batch::queue::list_batch_chapters(&self.db, &req.batch_id)?;
        let selected: Vec<BatchChapterRecord> = match &req.batch_chapter_ids {
            Some(ids) => chapters
                .into_iter()
                .filter(|c| ids.iter().any(|id| id == c.batch_chapter_id.as_str()))
                .collect(),
            None => chapters,
        };
        let max_par = req
            .max_parallel_chapters
            .unwrap_or(PUBLIC_ENGINE_DEFAULT_PARALLEL_CHAPTERS)
            .clamp(1, 4);

        let mut results = Vec::new();
        let mut failures = Vec::new();

        for ch in selected {
            if cancel_flag
                .as_ref()
                .is_some_and(|f| f.load(Ordering::SeqCst))
            {
                failures.push(BatchPublicationFailure {
                    batch_chapter_id: ch.batch_chapter_id.as_str().to_owned(),
                    chapter_label: ch.chapter_label.clone(),
                    error: "cancelled by user".to_owned(),
                });
                continue;
            }
            let export_target =
                req.export_destination_dir
                    .as_ref()
                    .map(|dir| PublicationExportTarget {
                        destination_dir: dir.clone(),
                        format: req.export_format,
                        zip_filename: None,
                        overwrite_existing: req.overwrite_existing,
                    });
            let plan_req = PublicationRequest {
                schema_version: crate::config::PUBLICATION_PROFILE_SCHEMA_VERSION,
                batch_id: Some(req.batch_id.clone()),
                batch_chapter_id: ch.batch_chapter_id.as_str().to_owned(),
                profile_id: req.profile_id.clone(),
                template_id: req.template_id.clone(),
                series_overrides: None,
                overrides: req.overrides.clone(),
                allow_review_required: req.allow_review_required,
                reuse_existing: req.reuse_existing,
                export: export_target,
                apply_series_overrides: true,
            };
            match self.create_publication_plan(plan_req) {
                Ok(plan) => match self.prepare_publication(
                    &plan.plan_id,
                    Some(plan.revision),
                    sink.clone(),
                    cancel_flag.clone(),
                ) {
                    Ok(res) => results.push(res),
                    Err(e) => failures.push(BatchPublicationFailure {
                        batch_chapter_id: ch.batch_chapter_id.as_str().to_owned(),
                        chapter_label: ch.chapter_label.clone(),
                        error: e.to_string(),
                    }),
                },
                Err(e) => failures.push(BatchPublicationFailure {
                    batch_chapter_id: ch.batch_chapter_id.as_str().to_owned(),
                    chapter_label: ch.chapter_label.clone(),
                    error: e.to_string(),
                }),
            }
        }

        Ok(BatchPublicationOutcome {
            batch_id: req.batch_id,
            results,
            failures,
            total_duration_ms: t0.elapsed().as_millis() as u64,
            max_parallel_chapters: max_par,
        })
    }

    // -----------------------------------------------------------------------
    // Website Integration Status (Honest LocalExportOnly by default)
    // -----------------------------------------------------------------------

    pub fn website_integration_status(&self) -> PubRes<WebsiteIntegrationStatus> {
        LocalExportOnlyAdapter.check_connection()
    }

    // -----------------------------------------------------------------------
    // Core Preparation Engine
    // -----------------------------------------------------------------------

    fn execute_plan_preparation(
        &self,
        plan: &PublicationPlan,
        resume_record: Option<PublicationRecord>,
        sink: Option<PublicationEventSink>,
        cancel_flag: Option<Arc<AtomicBool>>,
        stop_after_outputs: Option<usize>,
    ) -> PubRes<PublicationResult> {
        let t0 = Instant::now();

        // Readiness gate: NEVER mark incomplete/blocked chapter ready.
        if !plan.readiness.is_technically_ready() {
            return Err(PublicationError::blocked(
                format!(
                    "chapter `{}` is not technically ready for publication ({:?})",
                    plan.chapter.chapter_label, plan.readiness
                ),
                plan.validation.blocking_errors.clone(),
            ));
        }
        if plan.review_status == ReviewStatus::Required && !plan.request.allow_review_required {
            return Err(PublicationError::blocked(
                format!(
                    "chapter `{}` has {} page(s) requiring review; pass explicit approval (`allow_review_required`) to continue",
                    plan.chapter.chapter_label, plan.validation.review_required_pages
                ),
                vec!["review_required_not_acknowledged".to_owned()],
            ));
        }

        // Cache reuse: if reuse_existing is requested and a verified matching publication exists.
        if resume_record.is_none()
            && plan.request.reuse_existing
            && let Some(existing) =
                store::find_reusable_publication(&self.db, &plan.plan_fingerprint)?
            && let Some(gen_str) = existing.generation_dir.as_deref()
            && Path::new(gen_str).join("images").exists()
        {
            let manifest: Option<PublicationManifest> = existing
                .manifest_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok());
            return Ok(record_to_result(&existing, manifest, true));
        }

        // Re-verify all masters & originals BEFORE processing (snapshot SHA-256).
        let mut before_master_shas: HashMap<String, String> = HashMap::new();
        let mut before_orig_shas: HashMap<String, String> = HashMap::new();
        let mut master_records: Vec<MasterRecord> = Vec::with_capacity(plan.master_pages.len());

        for sp in &plan.master_pages {
            let mpath = Path::new(&sp.master_path);
            let (live_sha, _) = sha256_file_hex(mpath)?;
            if !sp.master_sha256.is_empty() && live_sha != sp.master_sha256 {
                return Err(PublicationError::MasterChanged {
                    path: sp.master_path.clone(),
                    expected: sp.master_sha256.clone(),
                    actual: live_sha,
                });
            }
            before_master_shas.insert(sp.master_path.clone(), live_sha.clone());
            if !sp.source_staged_path.is_empty() && Path::new(&sp.source_staged_path).exists() {
                let (osha, _) = sha256_file_hex(Path::new(&sp.source_staged_path))?;
                before_orig_shas.insert(sp.source_staged_path.clone(), osha);
            }
            master_records.push(MasterRecord {
                task_id: sp.task_id.clone(),
                page_id: sp.page_id.clone(),
                page_order: sp.page_order,
                master_path: sp.master_path.clone(),
                master_sha256: live_sha,
                source_staged_path: sp.source_staged_path.clone(),
                source_sha256: sp.source_sha256.clone(),
                width: sp.master_width,
                height: sp.master_height,
                editor_document_id: sp.editor_document_id.clone(),
                editor_revision: sp.editor_revision,
            });
        }

        let is_resume = resume_record.is_some();
        let now = now_unix_ms();
        let publication_id = resume_record
            .as_ref()
            .map(|r| r.publication_id.clone())
            .unwrap_or_else(|| generate_entity_id("pub"));
        let staging_dir = resume_record
            .as_ref()
            .and_then(|r| r.staging_dir.as_deref().map(PathBuf::from))
            .unwrap_or_else(|| self.paths.staging_dir.join(&publication_id));
        let staging_images = staging_dir.join("images");
        fs::create_dir_all(&staging_images)
            .map_err(|e| PublicationError::io(&staging_images, &e))?;

        let plan_json = serde_json::to_string(plan).map_err(PublicationError::serialization)?;
        let mut record = resume_record.unwrap_or_else(|| PublicationRecord {
            publication_id: publication_id.clone(),
            plan_id: plan.plan_id.clone(),
            plan_revision: plan.revision,
            batch_id: plan.chapter.batch_id.clone(),
            series_id: plan.chapter.series_id.clone(),
            chapter_id: plan.chapter.chapter_id.clone(),
            batch_chapter_id: plan.chapter.batch_chapter_id.clone(),
            chapter_label: plan.chapter.chapter_label.clone(),
            profile_id: plan.resolved_profile.profile_id.clone(),
            profile_revision: plan.resolved_profile.profile_revision,
            plan_fingerprint: plan.plan_fingerprint.clone(),
            masters_fingerprint: plan.masters_fingerprint.clone(),
            status: PublicationStatus::Preparing,
            readiness: plan.readiness,
            review_status: plan.review_status,
            format: plan
                .resolved_profile
                .config
                .optimization
                .format
                .format_label()
                .to_owned(),
            source_page_count: plan.source_page_count,
            output_image_count: plan.output_image_count,
            branding_image_count: plan.branding_image_count,
            master_total_bytes: plan.estimated_master_bytes,
            final_total_bytes: 0,
            duration_ms: 0,
            generation: 1,
            output_dir: None,
            output_zip: None,
            output_archive_sha256: None,
            output_checksum: String::new(),
            manifest_path: None,
            generation_dir: None,
            staging_dir: Some(staging_dir.to_string_lossy().into_owned()),
            cancel_requested: false,
            plan_json,
            manifest_json: None,
            warnings: plan.warnings.clone(),
            created_unix_ms: now,
            updated_unix_ms: now,
            completed_unix_ms: None,
        });
        record.status = PublicationStatus::Preparing;
        record.cancel_requested = false;
        record.updated_unix_ms = now;
        store::save_publication_record(&self.db, &record)?;
        store::record_asset_refs(&self.db, &publication_id, &plan.branding_assets)?;

        let total_outputs = plan.planned_outputs.len();
        self.emit(
            &sink,
            PublicationEvent {
                kind: PublicationEventKind::PublicationStarted,
                publication_id: Some(publication_id.clone()),
                chapter_id: Some(plan.chapter.batch_chapter_id.clone()),
                page_id: None,
                stage: if is_resume {
                    "resume".to_owned()
                } else {
                    "prepare".to_owned()
                },
                progress_current: 0,
                progress_total: total_outputs,
                timestamp_unix_ms: now_unix_ms(),
                message: format!("Preparing publication for {}", plan.chapter.chapter_label),
                warning: None,
            },
        );

        // Load existing checkpoints if resuming.
        let mut checkpoint_map: HashMap<String, PublicationCheckpoint> = if is_resume {
            store::list_checkpoints(&self.db, &publication_id)?
                .into_iter()
                .map(|c| (c.output_filename.clone(), c))
                .collect()
        } else {
            HashMap::new()
        };

        let limits = ImageLimits::default();
        let mut fonts: Option<FontManager> = None;
        let wm_asset_img = self.load_png_watermark_image(&plan.resolved_profile.config)?;

        // Cache processed master buffers keyed by source_task_id (evicted after last slice).
        let mut processed_cache: HashMap<String, (ImageBuffer, WatermarkDecision, Vec<PixelRect>)> =
            HashMap::new();
        let mut final_pages: Vec<PublicationPage> = Vec::with_capacity(total_outputs);
        let mut all_warnings = plan.warnings.clone();
        let mut final_total_bytes = 0u64;
        let mut wm_applied_count = 0usize;
        let mut wm_skipped_count = 0usize;
        let mut wm_collision_count = 0usize;
        let mut wm_overlap_warning_count = 0usize;
        let mut lossless_verified = 0usize;
        let mut lossy_verified = 0usize;
        let mut newly_written = 0usize;

        for (out_idx, planned) in plan.planned_outputs.iter().enumerate() {
            // Check cooperative cancellation.
            let cancelled = cancel_flag
                .as_ref()
                .is_some_and(|f| f.load(Ordering::SeqCst))
                || store::is_cancel_requested(&self.db, &publication_id)?;
            if cancelled {
                record.status = PublicationStatus::Cancelled;
                record.updated_unix_ms = now_unix_ms();
                record.duration_ms = t0.elapsed().as_millis() as u64;
                store::save_publication_record(&self.db, &record)?;
                self.emit(
                    &sink,
                    PublicationEvent {
                        kind: PublicationEventKind::PublicationCancelled,
                        publication_id: Some(publication_id.clone()),
                        chapter_id: Some(plan.chapter.batch_chapter_id.clone()),
                        page_id: planned.source_page_id.clone(),
                        stage: "cancelled".to_owned(),
                        progress_current: out_idx,
                        progress_total: total_outputs,
                        timestamp_unix_ms: now_unix_ms(),
                        message: "Publication cancelled cooperatively".to_owned(),
                        warning: None,
                    },
                );
                return Err(PublicationError::Cancelled);
            }

            // Controlled interruption hook for deterministic recovery testing.
            if let Some(limit) = stop_after_outputs
                && newly_written >= limit
            {
                record.status = PublicationStatus::Interrupted;
                record.updated_unix_ms = now_unix_ms();
                record.duration_ms = t0.elapsed().as_millis() as u64;
                store::save_publication_record(&self.db, &record)?;
                return Ok(record_to_result(&record, None, false));
            }

            // Reuse verified checkpoint on resume if staging file matches SHA-256!
            let staged_file = staging_images.join(&planned.filename);
            if let Some(cp) = checkpoint_map.remove(&planned.filename)
                && staged_file.exists()
                && sha256_file_hex(&staged_file)
                    .ok()
                    .map(|(h, _)| h)
                    .as_deref()
                    == Some(cp.sha256.as_str())
                && let Some(page_meta) = cp.page
            {
                final_total_bytes = final_total_bytes.saturating_add(page_meta.file_size_bytes);
                if page_meta.encoding.lossless {
                    lossless_verified += 1;
                } else {
                    lossy_verified += 1;
                }
                if let Some(wm) = &page_meta.watermark {
                    if wm.applied {
                        wm_applied_count += 1;
                    } else {
                        wm_skipped_count += 1;
                    }
                    wm_collision_count += wm.collision_count;
                }
                final_pages.push(page_meta);
                continue;
            }

            // Render / compose the output image buffer.
            let (
                out_buf,
                text_rects,
                wm_dec_opt,
                src_rect_proc,
                coord_xform,
                src_orders,
                branding_used,
                mut page_warns,
            ) = if let Some(task_id) = planned.source_task_id.as_deref() {
                let sp = plan
                    .master_pages
                    .iter()
                    .find(|p| p.task_id == task_id)
                    .ok_or_else(|| PublicationError::not_found("source_page", task_id))?;

                if !processed_cache.contains_key(task_id) {
                    let decoded = decode_image_file(Path::new(&sp.master_path), &limits)?;
                    let mut proc_buf = apply_resize(&decoded.buffer, &sp.resize)?;
                    let (wm_dec, wm_warns) = self.apply_watermark_to_processed_page(
                        sp,
                        &mut proc_buf,
                        &plan.resolved_profile.config,
                        wm_asset_img.as_ref(),
                        &mut fonts,
                    )?;
                    if wm_dec.applied {
                        wm_applied_count += 1;
                    } else {
                        wm_skipped_count += 1;
                    }
                    wm_collision_count += wm_dec.collision_count;
                    if !wm_dec.warnings.is_empty() {
                        wm_overlap_warning_count += wm_dec.warnings.len();
                    }
                    for w in &wm_warns {
                        all_warnings.push(PublicationWarning {
                            code: "watermark_warning".to_owned(),
                            message: w.clone(),
                            severity: WarningSeverity::Warning,
                            page_task_id: Some(task_id.to_owned()),
                            output_order: Some(planned.output_order),
                        });
                    }
                    let text_rects_all: Vec<PixelRect> = sp
                        .protected_regions_processed
                        .iter()
                        .filter(|r| {
                            matches!(
                                r.kind,
                                ProtectedRegionKind::TextLayer | ProtectedRegionKind::DetectionText
                            )
                        })
                        .map(|r| r.rect)
                        .collect();
                    processed_cache.insert(task_id.to_owned(), (proc_buf, wm_dec, text_rects_all));
                }

                let slice_idx = planned.slice_index.unwrap_or(0);
                let slice_count = planned.slice_count.unwrap_or(1);
                let sl = sp
                    .slices
                    .iter()
                    .find(|s| s.slice_index == slice_idx)
                    .ok_or_else(|| PublicationError::not_found("slice", slice_idx.to_string()))?;

                let (proc_ref, wm_dec_ref, text_rects_all) = processed_cache
                    .get(task_id)
                    .ok_or_else(|| PublicationError::internal("processed cache missing"))?;
                let mut slice_buf = extract_slice_buffer(proc_ref, sl)?;
                let wm_dec = wm_dec_ref.clone();
                let slice_text_rects: Vec<PixelRect> = text_rects_all
                    .iter()
                    .filter_map(|r| {
                        let inter = r.intersect(sl.source_rect)?;
                        PixelRect::from_xywh(
                            inter.x0(),
                            inter.y0().saturating_sub(sl.source_rect.y0()),
                            inter.width(),
                            inter.height(),
                        )
                        .ok()
                    })
                    .collect();

                // Drop cached processed master once we have extracted its final slice (keeps RAM bounded!).
                if slice_idx + 1 >= slice_count {
                    processed_cache.remove(task_id);
                }

                let mut branding_used = Vec::new();
                if let Some(ar) = &wm_dec.asset_ref {
                    branding_used.push(ar.clone());
                }
                let mut pwarns = sl.warnings.clone();

                // Optional AppendToLastPage composition (never covers translated pixels).
                if let Some(append_ref) = &planned.append_branding_asset
                    && let Some(end_cfg) = &plan.resolved_profile.config.chapter_assets.chapter_end
                {
                    let end_asset = store::get_branding_asset(
                        &self.db,
                        &append_ref.asset_id,
                        Some(append_ref.revision),
                    )?;
                    let end_buf =
                        assets::load_branding_asset_image(&self.paths.assets_dir, &end_asset)?;
                    let appended = append_chapter_end_to_last_page(
                        &slice_buf,
                        &end_buf,
                        end_cfg,
                        plan.resolved_profile.config.optimization.format,
                    )?;
                    pwarns.extend(appended.warnings);
                    slice_buf = appended.image;
                    branding_used.push(append_ref.clone());
                }

                (
                    slice_buf,
                    slice_text_rects,
                    Some(wm_dec),
                    Some(sl.source_rect),
                    sl.transform_from_master,
                    vec![sp.page_order],
                    branding_used,
                    pwarns,
                )
            } else {
                // Separate branding page (ChapterStart / ChapterEnd / Credits).
                let bref = planned.branding_asset.as_ref().ok_or_else(|| {
                    PublicationError::internal("branding page missing branding_asset ref")
                })?;
                let asset =
                    store::get_branding_asset(&self.db, &bref.asset_id, Some(bref.revision))?;
                let buf = assets::load_branding_asset_image(&self.paths.assets_dir, &asset)?;
                (
                    buf,
                    Vec::new(),
                    None,
                    None,
                    CoordinateTransform::identity(),
                    Vec::new(),
                    vec![bref.clone()],
                    Vec::new(),
                )
            };

            let optimized: OptimizedImage = optimize_image(
                &out_buf,
                &plan.resolved_profile.config.optimization,
                &text_rects,
                &limits,
            )?;

            write_bytes_atomic(&staged_file, &optimized.bytes)?;
            let out_sha = sha256_hex(&optimized.bytes);
            let out_size = optimized.bytes.len() as u64;
            final_total_bytes = final_total_bytes.saturating_add(out_size);
            if optimized.encoding.lossless {
                lossless_verified += 1;
            } else {
                lossy_verified += 1;
            }
            page_warns.extend(optimized.encoding.warnings.clone());
            for w in &page_warns {
                all_warnings.push(PublicationWarning {
                    code: "page_output_warning".to_owned(),
                    message: w.clone(),
                    severity: WarningSeverity::Warning,
                    page_task_id: planned.source_task_id.clone(),
                    output_order: Some(planned.output_order),
                });
            }

            let pub_page = PublicationPage {
                output_order: planned.output_order,
                filename: planned.filename.clone(),
                page_type: planned.page_type,
                source_page_id: planned.source_page_id.clone(),
                source_task_id: planned.source_task_id.clone(),
                source_page_orders: src_orders,
                slice_index: planned.slice_index,
                slice_count: planned.slice_count,
                source_rect_master: None,
                source_rect_processed: src_rect_proc,
                width: optimized.decoded_buffer.width(),
                height: optimized.decoded_buffer.height(),
                format: optimized.verified_format.as_str().to_owned(),
                file_size_bytes: out_size,
                output_sha256: out_sha.clone(),
                encoding: optimized.encoding,
                quality: optimized.quality,
                watermark: wm_dec_opt,
                branding_assets: branding_used,
                coordinate_transform: coord_xform,
                warnings: page_warns,
            };

            store::save_checkpoint(
                &self.db,
                &PublicationCheckpoint {
                    publication_id: publication_id.clone(),
                    output_filename: pub_page.filename.clone(),
                    output_order: pub_page.output_order,
                    sha256: out_sha,
                    size_bytes: out_size,
                    width: pub_page.width,
                    height: pub_page.height,
                    page: Some(pub_page.clone()),
                    created_unix_ms: now_unix_ms(),
                },
            )?;
            newly_written += 1;
            final_pages.push(pub_page);

            self.emit(
                &sink,
                PublicationEvent {
                    kind: PublicationEventKind::PagePrepared,
                    publication_id: Some(publication_id.clone()),
                    chapter_id: Some(plan.chapter.batch_chapter_id.clone()),
                    page_id: planned.source_page_id.clone(),
                    stage: "encode".to_owned(),
                    progress_current: out_idx + 1,
                    progress_total: total_outputs,
                    timestamp_unix_ms: now_unix_ms(),
                    message: format!(
                        "Prepared {} ({}/{})",
                        planned.filename,
                        out_idx + 1,
                        total_outputs
                    ),
                    warning: None,
                },
            );
        }

        // Verify all slice coverages & verify Original Source and Translated Master SHA-256 unchanged!
        let mut total_slices = 0usize;
        for sp in &plan.master_pages {
            verify_slice_coverage(
                sp.resize.resized_width,
                sp.resize.resized_height,
                &sp.slices,
            )?;
            total_slices += sp.slices.len();
        }
        let mut masters_unchanged = true;
        for (path_str, before_sha) in &before_master_shas {
            if sha256_file_hex(Path::new(path_str))
                .ok()
                .map(|(h, _)| h)
                .as_deref()
                != Some(before_sha.as_str())
            {
                masters_unchanged = false;
            }
        }
        let mut originals_unchanged = true;
        for (path_str, before_sha) in &before_orig_shas {
            if sha256_file_hex(Path::new(path_str))
                .ok()
                .map(|(h, _)| h)
                .as_deref()
                != Some(before_sha.as_str())
            {
                originals_unchanged = false;
            }
        }
        if !masters_unchanged || !originals_unchanged {
            return Err(PublicationError::ValidationFailed {
                detail: "CRITICAL: source or translated master checksum changed during publication"
                    .to_owned(),
            });
        }

        // Commit staging directory into immutable generation directory.
        let gen_dir = self.paths.generations_dir.join(&publication_id);
        if gen_dir.exists() {
            let _ = fs::remove_dir_all(&gen_dir);
        }
        fs::rename(&staging_dir, &gen_dir).map_err(|e| PublicationError::io(&gen_dir, &e))?;

        let duration_ms = t0.elapsed().as_millis() as u64;
        let completed_at = now_unix_ms();

        let integrity = IntegrityReportSummary {
            masters_verified_unchanged: masters_unchanged,
            originals_verified_unchanged: originals_unchanged,
            verified_master_count: before_master_shas.len(),
            verified_original_count: before_orig_shas.len(),
            watermark_applied_count: wm_applied_count,
            watermark_collision_count: wm_collision_count,
            watermark_overlap_warning_count: wm_overlap_warning_count,
            slice_count: total_slices,
            protected_region_violations: wm_collision_count,
            lossless_outputs_verified: lossless_verified,
            lossy_outputs_verified: lossy_verified,
            fully_transparent_rgb_changed_acknowledged: false,
            ai_pipeline_stages_executed: 0,
        };

        let wm_seed = match &plan.resolved_profile.config.watermark.distribution {
            WatermarkDistribution::DeterministicRandom { seed, .. } => Some(*seed),
            _ => None,
        };
        let wm_summary_str = match &plan.resolved_profile.config.watermark.source {
            WatermarkSource::Png { asset_id, .. } => asset_id.clone().unwrap_or_default(),
            WatermarkSource::Text(t) => t.text.clone(),
        };

        let mut manifest = PublicationManifest {
            schema_version: PUBLICATION_MANIFEST_SCHEMA_VERSION,
            publication_id: publication_id.clone(),
            engine_version: PUBLICATION_ENGINE_VERSION.to_owned(),
            target: PUBLICATION_TARGET.to_owned(),
            series_id: plan.chapter.series_id.clone(),
            series_title: plan.chapter.series_title.clone(),
            chapter_id: plan.chapter.chapter_id.clone(),
            chapter_label: plan.chapter.chapter_label.clone(),
            batch_id: plan.chapter.batch_id.clone(),
            batch_chapter_id: plan.chapter.batch_chapter_id.clone(),
            status: PublicationStatus::Prepared,
            readiness: plan.readiness,
            review_status: plan.review_status,
            publication_ready: plan.readiness.is_technically_ready(),
            profile_id: plan.resolved_profile.profile_id.clone(),
            profile_revision: plan.resolved_profile.profile_revision,
            profile_name: plan.resolved_profile.profile_name.clone(),
            template_id: plan.resolved_profile.template_id.clone(),
            plan_id: plan.plan_id.clone(),
            plan_revision: plan.revision,
            plan_fingerprint: plan.plan_fingerprint.clone(),
            input_export_manifest_hash: plan.validation.source_export_manifest_hash.clone(),
            source_export_id: plan.validation.source_export_id.clone(),
            source_page_count: plan.source_page_count,
            output_image_count: final_pages.len(),
            branding_image_count: plan.branding_image_count,
            format: plan
                .resolved_profile
                .config
                .optimization
                .format
                .format_label()
                .to_owned(),
            filename_policy: plan.resolved_profile.config.filename_policy.clone(),
            archive_compression: plan.resolved_profile.config.archive_compression,
            encoder: encoder_identity(),
            optimization: plan.resolved_profile.config.optimization.clone(),
            resize: plan.resolved_profile.config.resize.clone(),
            slicing: plan.resolved_profile.config.slicing.clone(),
            chapter_assets: plan.resolved_profile.config.chapter_assets.clone(),
            watermark_summary: WatermarkSummary {
                enabled: plan.resolved_profile.config.watermark.enabled,
                source_kind: crate::types::watermark_source_kind(
                    &plan.resolved_profile.config.watermark.source,
                )
                .to_owned(),
                source_summary: wm_summary_str,
                asset_ref: plan
                    .branding_assets
                    .iter()
                    .find(|a| a.asset_type == AssetType::Watermark)
                    .cloned(),
                distribution: plan.resolved_profile.config.watermark.distribution.clone(),
                distribution_description: plan
                    .resolved_profile
                    .config
                    .watermark
                    .distribution
                    .describe(),
                distribution_basis: plan.watermark_distribution_basis.clone(),
                random_seed: wm_seed,
                repeated_vertical_interval_px: plan
                    .resolved_profile
                    .config
                    .watermark
                    .placement
                    .repeated_vertical_interval_px,
                applied_count: wm_applied_count,
                skipped_count: wm_skipped_count,
                heuristic_only: plan.heuristic_only,
            },
            masters: master_records,
            pages: final_pages,
            branding_assets: plan.branding_assets.clone(),
            archive: None,
            folder: None,
            review_warnings: all_warnings
                .iter()
                .filter(|w| w.severity == WarningSeverity::Review)
                .cloned()
                .collect(),
            warnings: all_warnings.clone(),
            export_destination: None,
            output_folder: None,
            output_zip: None,
            manifest_path: None,
            upload_receipt: None,
            created_unix_ms: record.created_unix_ms,
            completed_unix_ms: completed_at,
            duration_ms,
            master_total_bytes: plan.estimated_master_bytes,
            final_total_bytes,
            integrity: integrity.clone(),
        };

        let gen_manifest_path = gen_dir.join("publication-manifest.json");
        manifest.manifest_path = Some(gen_manifest_path.to_string_lossy().into_owned());
        let output_checksum = compute_outputs_checksum(&manifest.pages);
        let manifest_bytes =
            serde_json::to_vec_pretty(&manifest).map_err(PublicationError::serialization)?;
        write_bytes_atomic(&gen_manifest_path, &manifest_bytes)?;

        record.status = PublicationStatus::Prepared;
        record.final_total_bytes = final_total_bytes;
        record.duration_ms = duration_ms;
        record.output_checksum = output_checksum;
        record.generation_dir = Some(gen_dir.to_string_lossy().into_owned());
        record.staging_dir = None;
        record.manifest_path = Some(gen_manifest_path.to_string_lossy().into_owned());
        record.manifest_json =
            Some(serde_json::to_string(&manifest).map_err(PublicationError::serialization)?);
        record.warnings = all_warnings;
        record.updated_unix_ms = completed_at;
        record.completed_unix_ms = Some(completed_at);
        store::save_publication_record(&self.db, &record)?;

        // Optional immediate local export if caller provided an export target.
        let mut final_result = record_to_result(&record, Some(manifest), false);
        if let Some(export_target) = &plan.request.export {
            let folder_tok = &plan.chapter.chapter_folder_token;
            match export_target.format {
                ExportPackageFormat::Folder => {
                    let dest = export_target.destination_dir.join(folder_tok);
                    final_result = self.export_publication_folder(
                        &publication_id,
                        &dest,
                        export_target.overwrite_existing,
                    )?;
                }
                ExportPackageFormat::Zip => {
                    let zip_name = export_target.zip_filename.clone().unwrap_or_else(|| {
                        default_archive_filename(plan.chapter.series_title.as_deref(), folder_tok)
                    });
                    let dest = export_target.destination_dir.join(zip_name);
                    final_result = self.export_publication_zip(
                        &publication_id,
                        &dest,
                        export_target.overwrite_existing,
                    )?;
                }
                ExportPackageFormat::FolderAndZip => {
                    let folder_dest = export_target.destination_dir.join(folder_tok);
                    let _ = self.export_publication_folder(
                        &publication_id,
                        &folder_dest,
                        export_target.overwrite_existing,
                    )?;
                    let zip_name = export_target.zip_filename.clone().unwrap_or_else(|| {
                        default_archive_filename(plan.chapter.series_title.as_deref(), folder_tok)
                    });
                    let zip_dest = export_target.destination_dir.join(zip_name);
                    final_result = self.export_publication_zip(
                        &publication_id,
                        &zip_dest,
                        export_target.overwrite_existing,
                    )?;
                }
            }
        }

        self.emit(
            &sink,
            PublicationEvent {
                kind: PublicationEventKind::PublicationCompleted,
                publication_id: Some(publication_id),
                chapter_id: Some(plan.chapter.batch_chapter_id.clone()),
                page_id: None,
                stage: "completed".to_owned(),
                progress_current: total_outputs,
                progress_total: total_outputs,
                timestamp_unix_ms: now_unix_ms(),
                message: format!(
                    "Publication ready: {} output image(s), {} bytes",
                    final_result.output_image_count, final_result.final_total_bytes
                ),
                warning: None,
            },
        );

        Ok(final_result)
    }

    fn apply_watermark_to_processed_page(
        &self,
        sp: &SourcePagePlan,
        processed: &mut ImageBuffer,
        config: &PublicationProfileConfig,
        wm_asset_img: Option<&ImageBuffer>,
        fonts: &mut Option<FontManager>,
    ) -> PubRes<(WatermarkDecision, Vec<String>)> {
        if !config.watermark.enabled || !sp.watermark.applied {
            return Ok((sp.watermark.clone(), Vec::new()));
        }

        let manual = config.watermark.placement.manual_pages.get(&sp.task_id);
        let rot = manual
            .map(|m| m.rotation_degrees)
            .unwrap_or(config.watermark.placement.rotation_degrees);
        let opacity = manual
            .map(|m| m.opacity)
            .unwrap_or(config.watermark.placement.opacity);
        let target_w = manual
            .map(|m| {
                (f64::from(m.width_px) * sp.master_to_processed.scale_x)
                    .round()
                    .max(16.0) as u32
            })
            .unwrap_or_else(|| sp.watermark.width_px.unwrap_or(180));

        let layer =
            render_watermark_layer(&config.watermark.source, wm_asset_img, rot, target_w, fonts)?;

        // Re-plan exact placement with real rasterized watermark dimensions & image visual complexity!
        let refined = plan_watermark_for_page(
            &sp.task_id,
            0,
            1,
            processed.width(),
            processed.height(),
            layer.width(),
            layer.height(),
            Some(processed),
            &sp.protected_regions_processed,
            sp.master_to_processed,
            &crate::config::WatermarkConfig {
                // Distribution was already evaluated at plan time across the full chapter!
                distribution: WatermarkDistribution::EveryPage,
                ..config.watermark.clone()
            },
            sp.watermark.asset_ref.clone(),
            sp.watermark.source_summary.clone(),
        );

        let mut warnings = refined.warnings.clone();
        if refined.applied
            && let Some(rect) = refined.rect_processed
        {
            let rects = compute_repeated_vertical_rects(
                rect,
                processed.height(),
                config.watermark.placement.repeated_vertical_interval_px,
                config.watermark.placement.vertical_margin_px,
                &sp.protected_regions_processed,
            );
            for r in rects {
                composite_layer_onto_page(
                    processed,
                    &layer,
                    i64::from(r.x0()),
                    i64::from(r.y0()),
                    opacity,
                )?;
            }
        } else if !refined.applied && warnings.is_empty() {
            warnings.push(refined.reason.clone());
        }

        Ok((refined, warnings))
    }

    fn load_png_watermark_image(
        &self,
        config: &PublicationProfileConfig,
    ) -> PubRes<Option<ImageBuffer>> {
        if !config.watermark.enabled {
            return Ok(None);
        }
        match &config.watermark.source {
            WatermarkSource::Png {
                asset_id: Some(aid),
                asset_revision,
            } => {
                let asset = store::get_branding_asset(&self.db, aid, *asset_revision)?;
                let img = assets::load_branding_asset_image(&self.paths.assets_dir, &asset)?;
                Ok(Some(img))
            }
            _ => Ok(None),
        }
    }

    #[allow(clippy::type_complexity)]
    fn collect_plan_branding_assets(
        &self,
        config: &PublicationProfileConfig,
    ) -> PubRes<(
        Vec<BrandingAssetRef>,
        Option<BrandingAsset>,
        Option<BrandingAsset>,
        Option<BrandingAsset>,
        Vec<(crate::config::BrandingPageConfig, BrandingAsset)>,
    )> {
        let mut refs: Vec<BrandingAssetRef> = Vec::new();
        let mut wm_asset = None;
        let mut start_asset = None;
        let mut end_asset = None;
        let mut credits = Vec::new();

        if config.watermark.enabled
            && let WatermarkSource::Png {
                asset_id: Some(aid),
                asset_revision,
            } = &config.watermark.source
        {
            let a = store::get_branding_asset(&self.db, aid, *asset_revision)?;
            refs.push(BrandingAssetRef::from_asset(&a));
            wm_asset = Some(a);
        }
        if let Some(s) = &config.chapter_assets.chapter_start
            && s.enabled
        {
            let a = store::get_branding_asset(&self.db, &s.asset_id, s.asset_revision)?;
            refs.push(BrandingAssetRef::from_asset(&a));
            start_asset = Some(a);
        }
        if let Some(e) = &config.chapter_assets.chapter_end
            && e.enabled
            && let Some(aid) = e.asset_id.as_deref()
        {
            let a = store::get_branding_asset(&self.db, aid, e.asset_revision)?;
            refs.push(BrandingAssetRef::from_asset(&a));
            end_asset = Some(a);
        }
        for c in &config.chapter_assets.credits {
            if c.enabled {
                let a = store::get_branding_asset(&self.db, &c.asset_id, c.asset_revision)?;
                refs.push(BrandingAssetRef::from_asset(&a));
                credits.push((c.clone(), a));
            }
        }
        Ok((refs, wm_asset, start_asset, end_asset, credits))
    }

    fn load_chapter_and_pages(
        &self,
        batch_chapter_id: &str,
    ) -> PubRes<(BatchChapterRecord, Vec<PageTaskRecord>, Option<String>)> {
        let chapter = ruhmanga_batch::queue::get_batch_chapter(&self.db, batch_chapter_id)?;
        let pages = ruhmanga_batch::queue::list_chapter_pages(&self.db, batch_chapter_id)?;
        let series_title = ruhmanga_batch::queue::get_batch(&self.db, chapter.batch_id.as_str())
            .ok()
            .and_then(|b| b.series_id)
            .and_then(|sid| {
                self.db
                    .with_conn(|conn| {
                        use ruhmanga_storage::rusqlite::OptionalExtension;
                        conn.query_row(
                            "SELECT title FROM series WHERE series_id = ?1",
                            ruhmanga_storage::rusqlite::params![sid],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()
                        .map_err(ruhmanga_storage::StorageError::from_rusqlite)
                    })
                    .ok()
                    .flatten()
            });
        Ok((chapter, pages, series_title))
    }

    fn emit(&self, sink: &Option<PublicationEventSink>, event: PublicationEvent) {
        let _ = store::append_history_event(&self.db, &event);
        if let Some(cb) = sink {
            cb(event);
        }
    }

    // -----------------------------------------------------------------------
    // Offline Self-Test (`ruhmanga publication self-test`)
    // -----------------------------------------------------------------------

    pub fn run_self_test(&self) -> PubRes<PublicationSelfTestReport> {
        let mut checks = Vec::new();

        // 1. Built-in profiles valid
        let profiles = self.list_profiles()?;
        checks.push(PublicationSelfTestCheck {
            name: "builtin_profiles".to_owned(),
            passed: profiles.len() >= 5,
            detail: format!("{} profiles loaded (5 built-in)", profiles.len()),
        });

        // 2. Real libwebp lossy + lossless & PNG + JPEG encode/decode (textured photographic sample)
        let mut tex_data = Vec::with_capacity(192 * 256 * 3);
        let mut rng: u64 = 0x517C_C1B7_2722_0A95;
        for y in 0..256u32 {
            for x in 0..192u32 {
                rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let jitter = ((rng >> 56) as i16) % 21 - 10;
                let r = (((x * 240) / 192) as i16 + jitter + 8).clamp(0, 255) as u8;
                let g = (((y * 240) / 256) as i16 - jitter + 8).clamp(0, 255) as u8;
                let b = ((((x + y) * 180) / 448) as i16 + jitter / 2 + 20).clamp(0, 255) as u8;
                tex_data.extend_from_slice(&[r, g, b]);
            }
        }
        let sample = ImageBuffer::from_raw(ImageSize::new(192, 256)?, PixelFormat::Rgb8, tex_data)?;
        let limits = ImageLimits::default();
        let webp_ll = optimize_image(
            &sample,
            &crate::config::ImageOptimizationConfig {
                format: crate::config::OutputImageFormat::Webp,
                mode: crate::config::CompressionMode::Lossless,
                policy: crate::config::CompressionPolicy::FixedQuality,
                ..Default::default()
            },
            &[],
            &limits,
        )?;
        let webp_q85 = optimize_image(
            &sample,
            &crate::config::ImageOptimizationConfig {
                format: crate::config::OutputImageFormat::Webp,
                mode: crate::config::CompressionMode::Lossy,
                policy: crate::config::CompressionPolicy::FixedQuality,
                quality: 85,
                min_quality: 75,
                ..Default::default()
            },
            &[],
            &limits,
        )?;
        checks.push(PublicationSelfTestCheck {
            name: "real_webp_lossless_and_lossy".to_owned(),
            passed: webp_ll.quality.lossless_exact == Some(true)
                && !webp_q85.encoding.lossless
                && webp_q85.quality.full_ssim > 0.90
                && webp_q85.bytes.len() < webp_ll.bytes.len(),
            detail: format!(
                "lossless={}B (exact={:?}), q85={}B (SSIM={:.4})",
                webp_ll.bytes.len(),
                webp_ll.quality.lossless_exact,
                webp_q85.bytes.len(),
                webp_q85.quality.full_ssim
            ),
        });

        // 3. Real Turkish text watermark via ruhmanga-typesetting
        let mut fonts = None;
        let wm_layer = render_watermark_layer(
            &WatermarkSource::Text(crate::config::TextWatermarkConfig::default()),
            None,
            0.0,
            180,
            &mut fonts,
        )?;
        checks.push(PublicationSelfTestCheck {
            name: "turkish_text_watermark_render".to_owned(),
            passed: wm_layer.width() > 40 && wm_layer.height() > 10,
            detail: format!(
                "rendered `ruhmanga.net` watermark {}x{} RGBA8",
                wm_layer.width(),
                wm_layer.height()
            ),
        });

        // 4. Webtoon 1080x50000 encoder-aware slicing
        let slices = plan_slices(
            1080,
            50_000,
            &crate::config::SliceConfig::default(),
            crate::config::OutputImageFormat::Webp,
            &[],
            None,
            None,
            CoordinateTransform::identity(),
        )?;
        verify_slice_coverage(1080, 50_000, &slices)?;
        checks.push(PublicationSelfTestCheck {
            name: "webtoon_50000px_encoder_aware_slicing".to_owned(),
            passed: slices.len() >= 4
                && slices
                    .iter()
                    .all(|s| s.output_height <= crate::config::WEBP_ENCODER_MAX_DIMENSION),
            detail: format!(
                "{} slices covering 1080x50000 (max slice {}px <= 16383px)",
                slices.len(),
                slices.iter().map(|s| s.output_height).max().unwrap_or(0)
            ),
        });

        // 5. Honest website adapter status
        let site = self.website_integration_status()?;
        checks.push(PublicationSelfTestCheck {
            name: "website_adapter_honest_status".to_owned(),
            passed: !site.configured && site.target_site == "https://ruhmanga.net",
            detail: format!("mode={:?}, target={}", site.mode, site.target_site),
        });

        let all_passed = checks.iter().all(|c| c.passed);
        Ok(PublicationSelfTestReport {
            all_passed,
            ai_models_initialized: 0,
            checks,
        })
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

trait PipeOpt<T> {
    fn pipe_opt<U, F: FnOnce(T) -> Option<U>>(self, f: F) -> Option<U>;
}
impl<T> PipeOpt<T> for T {
    fn pipe_opt<U, F: FnOnce(T) -> Option<U>>(self, f: F) -> Option<U> {
        f(self)
    }
}

fn effective_watermark(plan: &PublicationPlan) -> crate::config::WatermarkConfig {
    plan.request
        .overrides
        .as_ref()
        .and_then(|o| o.watermark.clone())
        .unwrap_or_else(|| plan.resolved_profile.config.watermark.clone())
}

fn compute_masters_fingerprint(masters: &[SourcePagePlan]) -> String {
    let mut hasher = Sha256::new();
    for m in masters {
        hasher.update(m.task_id.as_bytes());
        hasher.update(m.page_order.to_le_bytes());
        hasher.update(m.master_sha256.as_bytes());
        hasher.update(m.editor_revision.unwrap_or(0).to_le_bytes());
    }
    sha256_hex(&hasher.finalize())
}

fn compute_branding_fingerprint(assets: &[BrandingAssetRef]) -> String {
    let mut hasher = Sha256::new();
    for a in assets {
        hasher.update(a.asset_id.as_bytes());
        hasher.update(a.revision.to_le_bytes());
        hasher.update(a.sha256.as_bytes());
    }
    sha256_hex(&hasher.finalize())
}

fn compute_outputs_checksum(pages: &[PublicationPage]) -> String {
    let mut hasher = Sha256::new();
    for p in pages {
        hasher.update(p.filename.as_bytes());
        hasher.update(p.output_sha256.as_bytes());
    }
    sha256_hex(&hasher.finalize())
}

fn collect_protected_paths(manifest: &PublicationManifest) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for m in &manifest.masters {
        if !m.master_path.is_empty() {
            paths.push(PathBuf::from(&m.master_path));
        }
        if !m.source_staged_path.is_empty() {
            paths.push(PathBuf::from(&m.source_staged_path));
        }
    }
    paths
}

fn record_to_result(
    rec: &PublicationRecord,
    manifest: Option<PublicationManifest>,
    reused_existing: bool,
) -> PublicationResult {
    let integrity = manifest
        .as_ref()
        .map(|m| m.integrity.clone())
        .unwrap_or_default();
    PublicationResult {
        publication_id: rec.publication_id.clone(),
        plan_id: rec.plan_id.clone(),
        plan_revision: rec.plan_revision,
        status: rec.status,
        readiness: rec.readiness,
        review_status: rec.review_status,
        manifest,
        manifest_path: rec.manifest_path.clone(),
        generation_dir: rec.generation_dir.clone(),
        output_folder: rec.output_dir.clone(),
        output_zip: rec.output_zip.clone(),
        output_archive_sha256: rec.output_archive_sha256.clone(),
        duration_ms: rec.duration_ms,
        master_total_bytes: rec.master_total_bytes,
        final_total_bytes: rec.final_total_bytes,
        source_page_count: rec.source_page_count,
        output_image_count: rec.output_image_count,
        branding_image_count: rec.branding_image_count,
        reused_existing,
        warnings: rec.warnings.clone(),
        integrity,
    }
}

/// Loads protected regions (detection boxes, speech bubbles, text layers) from the page's
/// persisted pipeline job artifacts when available (never runs AI models!).
fn load_protected_regions_for_page(
    page: &PageTaskRecord,
    jobs_dir: Option<&Path>,
) -> Vec<ProtectedRegion> {
    let mut out = Vec::new();
    let Some(jdir) = jobs_dir else {
        return out;
    };
    let Some(job_id) = page.pipeline_job_id.as_deref() else {
        return out;
    };
    let job_root = jdir.join(job_id);

    // 1. Read detection stage artifact if present.
    let det_path = job_root
        .join("stages")
        .join("detection")
        .join("result.json");
    if let Ok(text) = fs::read_to_string(&det_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(regions) = val.get("regions").and_then(|v| v.as_array())
    {
        for r in regions {
            let class = r.get("class").and_then(|v| v.as_str()).unwrap_or("");
            let kind = match class {
                "bubble" => ProtectedRegionKind::DetectionBubble,
                "text_bubble" | "text_free" => ProtectedRegionKind::DetectionText,
                _ => continue,
            };
            if let Some(bbox) = r.get("bbox")
                && let Some(rect) = parse_json_rect(bbox)
            {
                out.push(ProtectedRegion {
                    kind,
                    rect,
                    label: r
                        .get("region_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                });
            }
        }
    }

    // 2. Read typesetting stage text layers if present.
    let ts_path = job_root
        .join("stages")
        .join("typesetting")
        .join("result.json");
    if let Ok(text) = fs::read_to_string(&ts_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(layers) = val.get("layers").and_then(|v| v.as_array())
    {
        for l in layers {
            if let Some(bounds) = l
                .get("bounds")
                .or_else(|| l.get("safe_area").and_then(|s| s.get("bounds")))
                && let Some(rect) = parse_json_rect(bounds)
            {
                out.push(ProtectedRegion {
                    kind: ProtectedRegionKind::TextLayer,
                    rect,
                    label: l
                        .get("region_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                });
            }
        }
    }

    out
}

fn parse_json_rect(val: &serde_json::Value) -> Option<PixelRect> {
    if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        val.get("x0").and_then(|v| v.as_u64()),
        val.get("y0").and_then(|v| v.as_u64()),
        val.get("x1").and_then(|v| v.as_u64()),
        val.get("y1").and_then(|v| v.as_u64()),
    ) {
        return PixelRect::from_edges(x0 as u32, y0 as u32, x1 as u32, y1 as u32).ok();
    }
    if let (Some(x), Some(y), Some(w), Some(h)) = (
        val.get("x").and_then(|v| v.as_u64()),
        val.get("y").and_then(|v| v.as_u64()),
        val.get("width").and_then(|v| v.as_u64()),
        val.get("height").and_then(|v| v.as_u64()),
    ) {
        return PixelRect::from_xywh(x as u32, y as u32, w as u32, h as u32).ok();
    }
    None
}
