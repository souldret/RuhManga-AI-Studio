//! Authoritative `EditorService` managing revisioned `EditorDocument` sessions,
//! atomic transactions, stale-revision rejection, incremental invalidation, undo/redo,
//! autosave/recovery, viewport tile rendering, mask overlays, AI candidate staging, and export.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ruhmanga_cleaner::{CleanerResult, CleaningStrategy};
use ruhmanga_detection::{
    DetectionBBox, DetectionClass, DetectionResult, compute_image_fingerprint,
};
use ruhmanga_image::{ImageBuffer, ImageLimits, OutputFormat, decode_image_file};
use ruhmanga_inference::ComputeDevice;
use ruhmanga_models::{ModelRegistry, ModelStorage};
use ruhmanga_ocr::{OcrLanguage, OcrResult};
use ruhmanga_pipeline::{
    CancellationToken, JobId, PipelineStage, WorkerSupervisor, load_job_manifest, load_job_state,
    sha256_file, stage_generation_dir,
};
use ruhmanga_segmentation::SegmentationResult;
use ruhmanga_translation::{TranslationProfile, TranslationResult};
use ruhmanga_typesetting::{FontManager, StylePreset, TextStyle, TsRect, TypesettingResult};
use serde::{Deserialize, Serialize};

use crate::clone_stamp::{CloneSourcePolicy, CloneStampInput, execute_clone_stamp};
use crate::compositor::{
    EditorExportReport, EditorValidationReport, compose_and_validate_document, crop_canvas_tile,
    export_verified_document, render_editable_text_layer,
};
use crate::coordinates::ImageRect;
use crate::document::{
    AiCandidateKind, AiCandidateRecord, BubbleGeometry, EDITOR_DOCUMENT_SCHEMA_VERSION,
    EditProvenance, EditableArtworkPatch, EditableCleaningPatch, EditableMaskState,
    EditableOcrState, EditableRegion, EditableTextLayer, EditableTranslationState, EditorDocument,
    EditorStageMetrics,
};
use crate::error::{EditorError, EditorResult};
use crate::history::{EditorHistory, HistoryEntrySummary};
use crate::masks::{MaskSelectionInput, MaskStrokeInput, RegionMaskPlanes, binary_plane_to_image};
use crate::reprocessing::{
    RegionCleanMethod, RetranslateAction, run_region_cleaning, run_region_ocr_via_worker,
    run_region_retranslation_local,
};
use crate::storage::{EditorWorkspace, RecoveryReport};

/// All revision-checked transactional edit commands accepted by `EditorService::apply_command`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EditorCommand {
    CreateRegion {
        class: DetectionClass,
        bbox: DetectionBBox,
        parent_bubble_id: Option<String>,
        language: Option<OcrLanguage>,
    },
    UpdateRegion {
        region_id: String,
        class: Option<DetectionClass>,
        bbox: Option<DetectionBBox>,
        parent_bubble_id: Option<Option<String>>,
        reading_order: Option<Option<usize>>,
        excluded: Option<bool>,
        review_required: Option<bool>,
    },
    DeleteRegion {
        region_id: String,
    },
    SetBubbleGeometry {
        region_id: String,
        geometry: Option<BubbleGeometry>,
    },
    ApplyMaskStroke {
        stroke: MaskStrokeInput,
    },
    ApplyMaskSelection {
        selection: MaskSelectionInput,
    },
    ApplyCloneStamp {
        stamp: CloneStampInput,
    },
    RestoreOriginalRegion {
        region_id: String,
    },
    UpdateOcrText {
        region_id: String,
        corrected_text: String,
        language: Option<OcrLanguage>,
    },
    RevertOcrToAi {
        region_id: String,
    },
    UpdateTranslationText {
        region_id: String,
        translated_text: String,
        profile: Option<TranslationProfile>,
    },
    RevertTranslationToAi {
        region_id: String,
    },
    SetTranslationLockAndApproval {
        region_id: String,
        locked: Option<bool>,
        approved: Option<bool>,
    },
    MarkHumanReviewed {
        region_id: String,
        reviewed: bool,
    },
    CreateManualTextLayer {
        name: Option<String>,
        text: String,
        bounds: TsRect,
        style_preset: Option<StylePreset>,
        font_family: Option<String>,
    },
    UpdateTextLayer {
        layer_id: String,
        name: Option<String>,
        text: Option<String>,
        bounds: Option<TsRect>,
        style: Option<TextStyle>,
        explicit_font_size_px: Option<Option<f32>>,
        fill_rgb: Option<[u8; 3]>,
        opacity: Option<f32>,
    },
    DuplicateTextLayer {
        layer_id: String,
    },
    DeleteLayer {
        layer_id: String,
    },
    SetLayerVisibility {
        layer_id: String,
        visible: bool,
    },
    SetLayerLocked {
        layer_id: String,
        locked: bool,
    },
    ReorderTextLayer {
        layer_id: String,
        new_index: usize,
    },
    AcceptAiCandidate {
        candidate_id: String,
        force_overwrite_locked: bool,
    },
    DismissAiCandidate {
        candidate_id: String,
    },
}

/// Snapshot returned after opening, mutating, undoing, or redoing a document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditorSessionSnapshot {
    pub document: EditorDocument,
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_count: usize,
    pub redo_count: usize,
    pub history_memory_bytes: usize,
    pub recovery: Option<RecoveryReport>,
}

struct OpenEditorSession {
    document: EditorDocument,
    history: EditorHistory,
    workspace: EditorWorkspace,
}

/// Centralized thread-safe editor coordinator owned by `DesktopAppState`.
pub struct EditorService {
    jobs_dir: PathBuf,
    sessions: Mutex<HashMap<String, OpenEditorSession>>,
}

impl std::fmt::Debug for EditorService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorService")
            .field("jobs_dir", &self.jobs_dir)
            .finish()
    }
}

impl EditorService {
    #[must_use]
    pub fn new(jobs_dir: PathBuf) -> Self {
        Self {
            jobs_dir,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Opens an existing pipeline job as a non-destructive `EditorDocument` (recovering any
    /// previously autosaved editor workspace under `<job_dir>/editor/` cleanly!).
    pub fn open_from_job(
        &self,
        raw_job_id: &str,
        include_system_fonts: bool,
    ) -> EditorResult<EditorSessionSnapshot> {
        let job_id = JobId::parse(raw_job_id).map_err(|e| EditorError::InvalidDocumentId {
            id: raw_job_id.to_owned(),
            reason: e.to_string(),
        })?;
        let job_dir = self.jobs_dir.join(job_id.as_str());
        if !job_dir.is_dir() {
            return Err(EditorError::DocumentNotFound {
                id: raw_job_id.to_owned(),
            });
        }
        let workspace = EditorWorkspace::for_job_dir(&job_dir);

        // If an autosaved editor workspace already exists, recover & verify it!
        if let Some((doc, history, rec)) = workspace.load_with_recovery()? {
            let snap = build_snapshot(&doc, &history, Some(rec));
            let doc_id = doc.document_id.clone();
            let mut map = self.lock_sessions()?;
            map.insert(
                doc_id,
                OpenEditorSession {
                    document: doc,
                    history,
                    workspace,
                },
            );
            return Ok(snap);
        }

        // Otherwise, import the job's committed stage artifacts cleanly into a fresh rev-1 document!
        workspace.ensure_dirs()?;
        let manifest = load_job_manifest(&job_dir).map_err(|e| EditorError::CorruptedAsset {
            asset: "job.json".to_owned(),
            detail: e.to_string(),
        })?;
        let state = load_job_state(&job_dir).map_err(|e| EditorError::CorruptedAsset {
            asset: "state.json".to_owned(),
            detail: e.to_string(),
        })?;

        let source_path = manifest
            .source_local_copy_path
            .clone()
            .unwrap_or_else(|| manifest.source_input_path.clone());
        let (actual_sha, _) =
            sha256_file(&source_path).map_err(|e| EditorError::SourceMismatch {
                detail: e.to_string(),
            })?;
        if actual_sha != manifest.source_file_sha256 {
            return Err(EditorError::SourceMismatch {
                detail: "source file SHA-256 changed since pipeline execution".to_owned(),
            });
        }

        let det: Option<DetectionResult> =
            load_optional_stage_json(&job_dir, &state, PipelineStage::Detect);
        let seg: Option<(SegmentationResult, PathBuf)> =
            load_optional_stage_json_with_dir(&job_dir, &state, PipelineStage::Segment);
        let ocr: Option<OcrResult> =
            load_optional_stage_json(&job_dir, &state, PipelineStage::Recognize);
        let tr: Option<TranslationResult> =
            load_optional_stage_json(&job_dir, &state, PipelineStage::Translate);
        let cln: Option<(CleanerResult, PathBuf)> =
            load_optional_stage_json_with_dir(&job_dir, &state, PipelineStage::Clean);
        let ts: Option<(TypesettingResult, PathBuf)> =
            load_optional_stage_json_with_dir(&job_dir, &state, PipelineStage::Typeset);

        let mut regions = Vec::new();
        if let Some(ref det_res) = det {
            for r in &det_res.regions {
                let ocr_rec = ocr
                    .as_ref()
                    .and_then(|o| o.regions.iter().find(|x| x.source_detection_id == r.id));
                let tr_rec = tr
                    .as_ref()
                    .and_then(|t| t.regions.iter().find(|x| x.source_detection_id == r.id));
                let seg_rec = seg
                    .as_ref()
                    .and_then(|(s, _)| s.regions.iter().find(|x| x.source_detection_id == r.id));

                let mask = if let (Some(sr), Some((_, seg_dir))) = (seg_rec, &seg) {
                    if let Some(ref mref) = sr.mask {
                        let abs_mask = seg_dir.join(&mref.path);
                        if abs_mask.is_file() {
                            if let Ok(asset_rel) = workspace.import_existing_png_file(&abs_mask) {
                                let rect = ImageRect {
                                    x0: mref.origin_x,
                                    y0: mref.origin_y,
                                    x1: mref.origin_x + mref.width,
                                    y1: mref.origin_y + mref.height,
                                };
                                Some(EditableMaskState {
                                    rect,
                                    ai_candidate_asset: Some(asset_rel.clone()),
                                    user_added_asset: None,
                                    user_removed_asset: None,
                                    protected_asset: None,
                                    effective_asset: Some(asset_rel),
                                    effective_pixel_count: sr
                                        .quality
                                        .as_ref()
                                        .map_or(0, |q| q.mask_pixel_count),
                                    protected_pixel_count: 0,
                                    manual_modified: false,
                                    cleaning_stale: false,
                                    review_required: sr
                                        .quality
                                        .as_ref()
                                        .is_some_and(|q| q.requires_review),
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };

                let mut review_reasons = Vec::new();
                if let Some(o) = ocr_rec
                    && o.quality.requires_review
                {
                    for rr in &o.quality.review_reasons {
                        review_reasons.push(format!("ocr:{rr:?}"));
                    }
                }
                if let Some(t) = tr_rec
                    && t.requires_review
                {
                    review_reasons.push("translation:review_required".to_owned());
                }
                if let Some(sr) = seg_rec
                    && sr.quality.as_ref().is_some_and(|q| q.requires_review)
                {
                    review_reasons.push("mask:review_required".to_owned());
                }

                regions.push(EditableRegion {
                    region_id: r.id.clone(),
                    provenance: EditProvenance::AiGenerated,
                    class: r.class,
                    bbox: r.bbox,
                    parent_bubble_id: r.parent_bubble_id.clone(),
                    reading_order: r.reading_order_index,
                    excluded: false,
                    bubble_geometry: None,
                    ocr: EditableOcrState {
                        raw_ai_text: ocr_rec.map_or_else(String::new, |o| o.raw_text.clone()),
                        normalized_ai_text: ocr_rec
                            .map_or_else(String::new, |o| o.normalized_text.clone()),
                        user_corrected_text: None,
                        language: ocr_rec.map_or(OcrLanguage::Auto, |o| o.effective_language),
                        model_id: ocr_rec.map(|o| o.model_id.clone()),
                        confidence: ocr_rec.and_then(|o| o.confidence),
                        stale: false,
                        review_reasons: ocr_rec
                            .map(|o| {
                                o.quality
                                    .review_reasons
                                    .iter()
                                    .map(|x| format!("{x:?}"))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    },
                    translation: EditableTranslationState {
                        ai_translation: tr_rec.and_then(|t| t.translated_text.clone()),
                        user_edited_translation: tr_rec.and_then(|t| t.edited_translation.clone()),
                        model_id: tr.as_ref().map(|t| t.model.id.clone()),
                        profile: tr
                            .as_ref()
                            .map_or(TranslationProfile::General, |t| t.profile),
                        locked: false,
                        approved: false,
                        stale: false,
                        review_reasons: Vec::new(),
                    },
                    mask,
                    review_required: !review_reasons.is_empty(),
                    review_reasons,
                    human_reviewed: false,
                });
            }
        }

        let mut cleaning_patches = Vec::new();
        if let Some((ref cln_res, ref cln_dir)) = cln {
            for p in cln_res.regions.iter().filter_map(|r| r.patch.as_ref()) {
                let c_abs = cln_dir.join(&p.cleaned_pixel_asset);
                let m_abs = cln_dir.join(&p.mask_asset);
                if c_abs.is_file()
                    && m_abs.is_file()
                    && let (Ok(c_rel), Ok(m_rel)) = (
                        workspace.import_existing_png_file(&c_abs),
                        workspace.import_existing_png_file(&m_abs),
                    )
                    && let Some(rid) = p.source_region_ids.first()
                {
                    cleaning_patches.push(EditableCleaningPatch {
                        patch_id: p.patch_id.clone(),
                        region_id: rid.clone(),
                        rect: ImageRect {
                            x0: p.origin_x,
                            y0: p.origin_y,
                            x1: p.origin_x + p.width,
                            y1: p.origin_y + p.height,
                        },
                        cleaned_asset: c_rel,
                        mask_asset: m_rel,
                        strategy: p.selected_strategy,
                        model_id: p.model_id.clone(),
                        enabled: true,
                        stale: false,
                        restored_original: false,
                        transaction_group_id: Some(format!("grp-{}", p.patch_id)),
                    });
                }
            }
        }

        let mut text_layers = Vec::new();
        if let Some((ref ts_res, ref ts_dir)) = ts {
            for l in &ts_res.layers {
                let rendered_asset = l.layer_asset_path.as_ref().and_then(|rel| {
                    let abs = ts_dir.join(rel);
                    if abs.is_file() {
                        workspace.import_existing_png_file(&abs).ok()
                    } else {
                        None
                    }
                });
                let bounds = l
                    .safe_area
                    .as_ref()
                    .map(|sa| sa.bounds)
                    .or(l.render_rect)
                    .unwrap_or(TsRect {
                        x0: 0,
                        y0: 0,
                        x1: 120,
                        y1: 60,
                    });
                text_layers.push(EditableTextLayer {
                    layer_id: l.layer_id.clone(),
                    name: format!("Metin ({})", l.source_detection_id),
                    region_id: Some(l.source_detection_id.clone()),
                    is_manual: false,
                    text: l.translation_text.clone(),
                    style: l.style.clone(),
                    bounds,
                    explicit_font_size_px: l.layout.as_ref().map(|lo| lo.font_size_px),
                    fill_rgb: l.effective_fill_color,
                    opacity: 1.0,
                    visible: l.status == ruhmanga_typesetting::TextLayerStatus::Rendered,
                    locked: false,
                    rendered_asset,
                    rendered_rect: l.render_rect,
                    resolved_font_family: l.font.as_ref().map(|f| f.family.clone()),
                    fallback_used: l.font.as_ref().is_some_and(|f| f.fallback_used),
                    overflow_detected: l.layout.as_ref().is_some_and(|lo| lo.overflow_detected),
                    missing_glyphs: l.layout.as_ref().map_or(0, |lo| lo.missing_glyph_count),
                    dirty: false,
                });
            }
        }

        // If a job had no typesetting output yet, seed initial text layers for translated regions.
        if text_layers.is_empty() {
            let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
                EditorError::ValidationFailed {
                    detail: e.to_string(),
                }
            })?;
            for r in &regions {
                if let Some(txt) = r.translation.effective_text()
                    && !txt.trim().is_empty()
                {
                    let bounds =
                        bbox_to_ts_rect(r.bbox, manifest.image_width, manifest.image_height);
                    let mut tl = EditableTextLayer {
                        layer_id: format!("tl-{}", r.region_id),
                        name: format!("Metin ({})", r.region_id),
                        region_id: Some(r.region_id.clone()),
                        is_manual: false,
                        text: txt.to_owned(),
                        style: TextStyle::for_preset(StylePreset::Dialogue),
                        bounds,
                        explicit_font_size_px: None,
                        fill_rgb: [18, 20, 26],
                        opacity: 1.0,
                        visible: true,
                        locked: false,
                        rendered_asset: None,
                        rendered_rect: None,
                        resolved_font_family: None,
                        fallback_used: false,
                        overflow_detected: false,
                        missing_glyphs: 0,
                        dirty: true,
                    };
                    let _ = render_editable_text_layer(
                        &mut fm,
                        &workspace,
                        manifest.image_width,
                        manifest.image_height,
                        None,
                        &mut tl,
                    );
                    text_layers.push(tl);
                }
            }
        }

        let now = ruhmanga_resources::current_unix_ms();
        let mut doc = EditorDocument {
            schema_version: EDITOR_DOCUMENT_SCHEMA_VERSION,
            document_id: format!("doc-{}", job_id.as_str()),
            job_id: job_id.as_str().to_owned(),
            revision: 1,
            saved_revision: 1,
            dirty: false,
            source_image_path: source_path,
            source_file_sha256: manifest.source_file_sha256,
            source_image_fingerprint: manifest.source_image_fingerprint,
            image_width: manifest.image_width,
            image_height: manifest.image_height,
            regions,
            cleaning_patches,
            artwork_patches: Vec::new(),
            text_layers,
            layer_stack: Vec::new(),
            ai_candidates: Vec::new(),
            stage_metrics: EditorStageMetrics::default(),
            manual_id_counter: 0,
            created_unix_ms: now,
            updated_unix_ms: now,
        };
        doc.sync_layer_stack();

        let history = EditorHistory::default();
        workspace.save_atomic(&mut doc, &history)?;

        let snap = build_snapshot(&doc, &history, None);
        let doc_id = doc.document_id.clone();
        let mut map = self.lock_sessions()?;
        map.insert(
            doc_id,
            OpenEditorSession {
                document: doc,
                history,
                workspace,
            },
        );
        Ok(snap)
    }

    /// Creates a brand-new editable document directly from a standalone image file (for long webtoons
    /// or manual-only editing without needing a prior pipeline job).
    pub fn open_from_image(
        &self,
        document_id: &str,
        image_path: &Path,
        workspace_root: &Path,
    ) -> EditorResult<EditorSessionSnapshot> {
        let (sha, _) = sha256_file(image_path).map_err(|e| EditorError::SourceMismatch {
            detail: e.to_string(),
        })?;
        let decoded = decode_image_file(image_path, &ImageLimits::default()).map_err(|e| {
            EditorError::SourceMismatch {
                detail: e.to_string(),
            }
        })?;
        let fp = compute_image_fingerprint(&decoded.buffer);
        let workspace = EditorWorkspace {
            root_dir: workspace_root.to_path_buf(),
        };
        workspace.ensure_dirs()?;
        let now = ruhmanga_resources::current_unix_ms();
        let mut doc = EditorDocument {
            schema_version: EDITOR_DOCUMENT_SCHEMA_VERSION,
            document_id: document_id.to_owned(),
            job_id: document_id.to_owned(),
            revision: 1,
            saved_revision: 1,
            dirty: false,
            source_image_path: image_path.to_path_buf(),
            source_file_sha256: sha,
            source_image_fingerprint: fp,
            image_width: decoded.buffer.width(),
            image_height: decoded.buffer.height(),
            regions: Vec::new(),
            cleaning_patches: Vec::new(),
            artwork_patches: Vec::new(),
            text_layers: Vec::new(),
            layer_stack: Vec::new(),
            ai_candidates: Vec::new(),
            stage_metrics: EditorStageMetrics::default(),
            manual_id_counter: 0,
            created_unix_ms: now,
            updated_unix_ms: now,
        };
        doc.sync_layer_stack();
        let history = EditorHistory::default();
        workspace.save_atomic(&mut doc, &history)?;
        let snap = build_snapshot(&doc, &history, None);
        let mut map = self.lock_sessions()?;
        map.insert(
            document_id.to_owned(),
            OpenEditorSession {
                document: doc,
                history,
                workspace,
            },
        );
        Ok(snap)
    }

    pub fn get_snapshot(&self, document_id: &str) -> EditorResult<EditorSessionSnapshot> {
        let map = self.lock_sessions()?;
        let sess = map
            .get(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        Ok(build_snapshot(&sess.document, &sess.history, None))
    }

    pub fn get_history_summaries(
        &self,
        document_id: &str,
    ) -> EditorResult<(Vec<HistoryEntrySummary>, Vec<HistoryEntrySummary>)> {
        let map = self.lock_sessions()?;
        let sess = map
            .get(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        Ok(sess.history.summaries())
    }

    /// Applies ONE revision-checked atomic `EditorCommand`, records it in `EditorHistory`,
    /// re-renders ONLY affected text layers (ZERO upstream AI stages!), and returns the new snapshot!
    pub fn apply_command(
        &self,
        document_id: &str,
        expected_revision: u64,
        command: EditorCommand,
        include_system_fonts: bool,
    ) -> EditorResult<EditorSessionSnapshot> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;

        if sess.document.revision != expected_revision {
            return Err(EditorError::StaleRevision {
                expected: expected_revision,
                current: sess.document.revision,
            });
        }

        // Apply onto a cloned candidate document first so any error NEVER leaves half-committed state!
        let before = sess.document.clone();
        let mut next = sess.document.clone();
        let (cmd_kind, label) =
            apply_command_mut(&mut next, &sess.workspace, command, include_system_fonts)?;
        next.revision = before.revision.saturating_add(1);
        next.dirty = true;
        next.updated_unix_ms = ruhmanga_resources::current_unix_ms();
        next.sync_layer_stack();

        // Mark any pending AI candidates whose region was manually edited as stale!
        for cand in &mut next.ai_candidates {
            if cand.base_revision < next.revision && !cand.stale {
                cand.stale = true;
                cand.stale_reason = Some(format!(
                    "Doküman rev {} -> {} arasında değiştirildi; manuel düzenlemeler korunur.",
                    cand.base_revision, next.revision
                ));
            }
        }

        sess.history
            .record_transaction(cmd_kind, label, &before, &next, next.updated_unix_ms)?;
        sess.document = next;
        Ok(build_snapshot(&sess.document, &sess.history, None))
    }

    pub fn undo(&self, document_id: &str) -> EditorResult<EditorSessionSnapshot> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let (restored, _) = sess.history.undo(sess.document.revision)?;
        sess.document = restored;
        sess.document.sync_layer_stack();
        Ok(build_snapshot(&sess.document, &sess.history, None))
    }

    pub fn redo(&self, document_id: &str) -> EditorResult<EditorSessionSnapshot> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let (restored, _) = sess.history.redo(sess.document.revision)?;
        sess.document = restored;
        sess.document.sync_layer_stack();
        Ok(build_snapshot(&sess.document, &sess.history, None))
    }

    /// Atomically persists the current revision & history (used by explicit Save AND Autosave).
    pub fn save(&self, document_id: &str) -> EditorResult<EditorSessionSnapshot> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        sess.workspace
            .save_atomic(&mut sess.document, &sess.history)?;
        Ok(build_snapshot(&sess.document, &sess.history, None))
    }

    /// Loads a verified content-addressed PNG asset from an open document's workspace.
    pub fn load_verified_asset(
        &self,
        document_id: &str,
        relative_asset: &str,
    ) -> EditorResult<ImageBuffer> {
        let map = self.lock_sessions()?;
        let sess = map
            .get(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        sess.workspace.load_verified_png_asset(relative_asset)
    }

    /// Closes an in-memory session (used in reopen / recovery verification).
    pub fn close_session(&self, document_id: &str) {
        if let Ok(mut map) = self.sessions.lock() {
            map.remove(document_id);
        }
    }

    /// Renders a colored RGBA8 overlay PNG for ONE region's editable mask (Red/Orange/Green).
    pub fn render_region_mask_overlay(
        &self,
        document_id: &str,
        region_id: &str,
    ) -> EditorResult<(ImageRect, ImageBuffer)> {
        let map = self.lock_sessions()?;
        let sess = map
            .get(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let region =
            sess.document
                .find_region(region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: document_id.to_owned(),
                    id: region_id.to_owned(),
                })?;
        let planes = load_region_mask_planes(
            region,
            &sess.workspace,
            sess.document.image_width,
            sess.document.image_height,
        )?;
        let rgba = planes.render_overlay_rgba(region.review_required)?;
        Ok((planes.rect, rgba))
    }

    /// Authoritatively composes the current editor document via Rust `compositor` and returns
    /// `(full_image_buffer, validation_report)`.
    pub fn compose_and_validate(
        &self,
        document_id: &str,
        include_system_fonts: bool,
    ) -> EditorResult<(ImageBuffer, EditorValidationReport)> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
            EditorError::ValidationFailed {
                detail: e.to_string(),
            }
        })?;
        compose_and_validate_document(&mut sess.document, &sess.workspace, &mut fm)
    }

    /// Renders ONE bounded viewport tile (`rect`) of the composited image for long webtoons!
    pub fn compose_viewport_tile(
        &self,
        document_id: &str,
        tile_rect: ImageRect,
        include_system_fonts: bool,
    ) -> EditorResult<ImageBuffer> {
        let (full, _) = self.compose_and_validate(document_id, include_system_fonts)?;
        crop_canvas_tile(&full, tile_rect)
    }

    /// Exports the verified Rust-composited final manga image (NEVER uses Konva `toDataURL`!).
    pub fn export_document(
        &self,
        document_id: &str,
        destination: &Path,
        format: OutputFormat,
        allow_review_warnings: bool,
        include_system_fonts: bool,
    ) -> EditorResult<EditorExportReport> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
            EditorError::ValidationFailed {
                detail: e.to_string(),
            }
        })?;
        export_verified_document(
            &mut sess.document,
            &sess.workspace,
            &mut fm,
            destination,
            format,
            allow_review_warnings,
        )
    }

    /// Stages an asynchronous AI candidate (from region OCR, retranslation, or cleaner) into the
    /// live document, automatically marking it `stale = true` if `candidate.base_revision < doc.revision`
    /// so stale AI responses NEVER overwrite newer manual edits!
    pub fn stage_ai_candidate(
        &self,
        document_id: &str,
        mut candidate: AiCandidateRecord,
    ) -> EditorResult<(EditorSessionSnapshot, AiCandidateRecord)> {
        let mut map = self.lock_sessions()?;
        let sess = map
            .get_mut(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;

        if candidate.base_revision != sess.document.revision {
            candidate.stale = true;
            candidate.stale_reason = Some(format!(
                "Yapay zekâ isteği rev {} üzerinden başladı ancak güncel revizyon {}; manuel düzenlemeleriniz korunmuştur.",
                candidate.base_revision, sess.document.revision
            ));
        }

        match candidate.kind {
            AiCandidateKind::RegionOcr => {
                sess.document.stage_metrics.ocr_invocations = sess
                    .document
                    .stage_metrics
                    .ocr_invocations
                    .saturating_add(1);
            }
            AiCandidateKind::RegionTranslation => {
                sess.document.stage_metrics.translation_invocations = sess
                    .document
                    .stage_metrics
                    .translation_invocations
                    .saturating_add(1);
            }
            AiCandidateKind::RegionCleaning => {
                sess.document.stage_metrics.cleaner_invocations = sess
                    .document
                    .stage_metrics
                    .cleaner_invocations
                    .saturating_add(1);
            }
        }

        sess.document.ai_candidates.push(candidate.clone());
        let snap = build_snapshot(&sess.document, &sess.history, None);
        Ok((snap, candidate))
    }

    /// Executes REAL isolated region OCR, stages candidate (stale-checked!), and returns snapshot.
    pub fn request_region_ocr(
        &self,
        document_id: &str,
        region_id: &str,
        supervisor: &Arc<WorkerSupervisor>,
        language_override: Option<OcrLanguage>,
        device: ComputeDevice,
        cancel: &CancellationToken,
    ) -> EditorResult<(EditorSessionSnapshot, AiCandidateRecord)> {
        let (doc_clone, region_clone, ws_clone) =
            self.clone_region_context(document_id, region_id)?;
        let candidate = run_region_ocr_via_worker(
            &doc_clone,
            &region_clone,
            &ws_clone,
            supervisor,
            language_override,
            device,
            cancel,
        )?;
        self.stage_ai_candidate(document_id, candidate)
    }

    /// Executes REAL local `llama-server` region retranslation, stages candidate (stale-checked!).
    #[allow(clippy::too_many_arguments)]
    pub fn request_region_translation(
        &self,
        document_id: &str,
        region_id: &str,
        registry: &ModelRegistry,
        storage: &ModelStorage,
        action: RetranslateAction,
        custom_instruction: Option<&str>,
        profile_override: Option<TranslationProfile>,
        model_id_override: Option<&str>,
    ) -> EditorResult<(EditorSessionSnapshot, AiCandidateRecord)> {
        let (doc_clone, region_clone, _) = self.clone_region_context(document_id, region_id)?;
        let candidate = run_region_retranslation_local(
            &doc_clone,
            &region_clone,
            registry,
            storage,
            action,
            custom_instruction,
            profile_override,
            model_id_override,
        )?;
        self.stage_ai_candidate(document_id, candidate)
    }

    /// Executes REAL single-region cleaning (classical or isolated LaMa AI), stages candidate!
    #[allow(clippy::too_many_arguments)]
    pub fn request_region_cleaning(
        &self,
        document_id: &str,
        region_id: &str,
        supervisor: &Arc<WorkerSupervisor>,
        method: RegionCleanMethod,
        device: ComputeDevice,
        cancel: &CancellationToken,
    ) -> EditorResult<(EditorSessionSnapshot, AiCandidateRecord)> {
        let (doc_clone, region_clone, ws_clone) =
            self.clone_region_context(document_id, region_id)?;
        let candidate = run_region_cleaning(
            &doc_clone,
            &region_clone,
            &ws_clone,
            supervisor,
            method,
            device,
            cancel,
        )?;
        self.stage_ai_candidate(document_id, candidate)
    }

    /// Reads an editor PNG asset (`assets/<sha>.png`) for controlled local preview streaming.
    pub fn read_asset_bytes(
        &self,
        document_id: &str,
        relative_asset: &str,
    ) -> EditorResult<Vec<u8>> {
        let map = self.lock_sessions()?;
        let sess = map
            .get(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let abs = sess.workspace.resolve_safe_asset(relative_asset)?;
        fs::read(&abs).map_err(|e| EditorError::io(&abs, e))
    }

    fn clone_region_context(
        &self,
        document_id: &str,
        region_id: &str,
    ) -> EditorResult<(EditorDocument, EditableRegion, EditorWorkspace)> {
        let map = self.lock_sessions()?;
        let sess = map
            .get(document_id)
            .ok_or_else(|| EditorError::DocumentNotFound {
                id: document_id.to_owned(),
            })?;
        let region = sess
            .document
            .find_region(region_id)
            .cloned()
            .ok_or_else(|| EditorError::RegionNotFound {
                document_id: document_id.to_owned(),
                id: region_id.to_owned(),
            })?;
        Ok((sess.document.clone(), region, sess.workspace.clone()))
    }

    fn lock_sessions(
        &self,
    ) -> EditorResult<std::sync::MutexGuard<'_, HashMap<String, OpenEditorSession>>> {
        self.sessions
            .lock()
            .map_err(|_| EditorError::ValidationFailed {
                detail: "editor sessions mutex poisoned".to_owned(),
            })
    }
}

// ---------------------------------------------------------------------------
// Transactional command executor (pure mutation on candidate document)
// ---------------------------------------------------------------------------

fn apply_command_mut(
    doc: &mut EditorDocument,
    workspace: &EditorWorkspace,
    command: EditorCommand,
    include_system_fonts: bool,
) -> EditorResult<(&'static str, String)> {
    let doc_id = doc.document_id.clone();
    let img_w = doc.image_width;
    let img_h = doc.image_height;
    match command {
        EditorCommand::CreateRegion {
            class,
            bbox,
            parent_bubble_id,
            language,
        } => {
            validate_bbox_in_bounds(bbox, doc.image_width, doc.image_height)?;
            let id = doc.next_manual_id("manual-region");
            let next_order = doc.regions.len();
            let rect = ImageRect::from_float_clamped(
                bbox.x1,
                bbox.y1,
                bbox.x2,
                bbox.y2,
                doc.image_width,
                doc.image_height,
            )?;
            doc.regions.push(EditableRegion {
                region_id: id.clone(),
                provenance: EditProvenance::ManualUser,
                class,
                bbox,
                parent_bubble_id,
                reading_order: Some(next_order),
                excluded: false,
                bubble_geometry: Some(BubbleGeometry::Rectangle { rect }),
                ocr: EditableOcrState {
                    raw_ai_text: String::new(),
                    normalized_ai_text: String::new(),
                    user_corrected_text: None,
                    language: language.unwrap_or(OcrLanguage::Auto),
                    model_id: None,
                    confidence: None,
                    stale: false,
                    review_reasons: Vec::new(),
                },
                translation: EditableTranslationState {
                    ai_translation: None,
                    user_edited_translation: None,
                    model_id: None,
                    profile: TranslationProfile::General,
                    locked: false,
                    approved: false,
                    stale: false,
                    review_reasons: Vec::new(),
                },
                mask: Some(EditableMaskState {
                    rect,
                    ai_candidate_asset: None,
                    user_added_asset: None,
                    user_removed_asset: None,
                    protected_asset: None,
                    effective_asset: None,
                    effective_pixel_count: 0,
                    protected_pixel_count: 0,
                    manual_modified: true,
                    cleaning_stale: false,
                    review_required: false,
                }),
                review_required: false,
                review_reasons: Vec::new(),
                human_reviewed: false,
            });
            Ok(("create_region", format!("Manuel bölge eklendi ({id})")))
        }

        EditorCommand::UpdateRegion {
            region_id,
            class,
            bbox,
            parent_bubble_id,
            reading_order,
            excluded,
            review_required,
        } => {
            if let Some(b) = bbox {
                validate_bbox_in_bounds(b, doc.image_width, doc.image_height)?;
            }
            let r = doc
                .find_region_mut(&region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            if let Some(c) = class {
                r.class = c;
            }
            if let Some(b) = bbox {
                r.bbox = b;
                r.ocr.stale = true;
                if let Some(ref mut m) = r.mask {
                    m.cleaning_stale = true;
                }
            }
            if let Some(pb) = parent_bubble_id {
                r.parent_bubble_id = pb;
            }
            if let Some(ro) = reading_order {
                r.reading_order = ro;
            }
            if let Some(ex) = excluded {
                r.excluded = ex;
            }
            if let Some(rr) = review_required {
                r.review_required = rr;
            }
            Ok(("update_region", format!("Bölge güncellendi ({region_id})")))
        }

        EditorCommand::DeleteRegion { region_id } => {
            let pos = doc
                .regions
                .iter()
                .position(|r| r.region_id == region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            doc.regions.remove(pos);
            // Disable associated cleaning patches so original text is NEVER left blank-erased!
            for p in &mut doc.cleaning_patches {
                if p.region_id == region_id {
                    p.enabled = false;
                    p.restored_original = true;
                }
            }
            doc.text_layers
                .retain(|t| t.region_id.as_deref() != Some(region_id.as_str()));
            Ok(("delete_region", format!("Bölge silindi ({region_id})")))
        }

        EditorCommand::SetBubbleGeometry {
            region_id,
            geometry,
        } => {
            if let Some(ref g) = geometry {
                g.validate(doc.image_width, doc.image_height)?;
            }
            let shape = geometry.as_ref().map(|g| g.to_layout_shape(img_w, img_h));
            let r = doc
                .find_region_mut(&region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            // Expanding/changing bubble layout geometry NEVER expands cleaning mask!
            r.bubble_geometry = geometry;
            // Incrementally re-render ONLY linked text layer!
            rerender_region_text_layer(doc, workspace, &region_id, shape, include_system_fonts)?;
            Ok((
                "set_bubble_geometry",
                format!("Balon geometrisi güncellendi ({region_id})"),
            ))
        }

        EditorCommand::ApplyMaskStroke { stroke } => {
            let rid = stroke.region_id.clone();
            let region = doc
                .find_region(&rid)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: rid.clone(),
                })?;
            let mut planes =
                load_region_mask_planes(region, workspace, doc.image_width, doc.image_height)?;
            planes.apply_stroke(&stroke)?;
            let new_mask = persist_region_mask_planes(&planes, workspace, region.mask.as_ref())?;
            if let Some(r) = doc.find_region_mut(&rid) {
                r.mask = Some(new_mask);
            }
            mark_cleaning_patches_stale(doc, &rid);
            Ok((
                "apply_mask_stroke",
                format!("Maske fırçası/silgisi ({rid})"),
            ))
        }

        EditorCommand::ApplyMaskSelection { selection } => {
            let rid = selection.region_id.clone();
            let region = doc
                .find_region(&rid)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: rid.clone(),
                })?;
            let mut planes =
                load_region_mask_planes(region, workspace, doc.image_width, doc.image_height)?;
            planes.apply_selection(&selection, doc.image_width, doc.image_height)?;
            let new_mask = persist_region_mask_planes(&planes, workspace, region.mask.as_ref())?;
            if let Some(r) = doc.find_region_mut(&rid) {
                r.mask = Some(new_mask);
            }
            mark_cleaning_patches_stale(doc, &rid);
            Ok((
                "apply_mask_selection",
                format!("Seçim maskeye uygulandı ({rid})"),
            ))
        }

        EditorCommand::ApplyCloneStamp { stamp } => {
            // Sample strictly from immutable original OR pre-stroke committed composite snapshot!
            let source_buf = match stamp.source_policy {
                CloneSourcePolicy::ImmutableOriginal => {
                    decode_image_file(&doc.source_image_path, &ImageLimits::default())
                        .map_err(|e| EditorError::SourceMismatch {
                            detail: e.to_string(),
                        })?
                        .buffer
                }
                CloneSourcePolicy::CommittedSnapshot => {
                    let mut fm =
                        FontManager::initialize(None, include_system_fonts).map_err(|e| {
                            EditorError::ValidationFailed {
                                detail: e.to_string(),
                            }
                        })?;
                    let (buf, _) = compose_and_validate_document(doc, workspace, &mut fm)?;
                    buf
                }
            };
            let prot_page = build_page_protected_mask(doc, workspace);
            let res = execute_clone_stamp(&source_buf, prot_page.as_deref(), &stamp)?;
            let rgba_rel = workspace.store_png_asset(&res.rgba_patch)?;
            let mask_rel = workspace.store_png_asset(&res.support_mask)?;
            let patch_id = doc.next_manual_id("art-clone");
            doc.artwork_patches.push(EditableArtworkPatch {
                patch_id: patch_id.clone(),
                name: format!("Klonlama Yaması ({patch_id})"),
                rect: res.rect,
                rgba_asset: rgba_rel,
                mask_asset: mask_rel,
                opacity: 1.0,
                visible: true,
                locked: false,
                source_policy: format!("{:?}", stamp.source_policy),
                allow_protected_override: stamp.allow_protected_override,
            });
            Ok((
                "apply_clone_stamp",
                format!("Klonlama yaması eklendi ({patch_id})"),
            ))
        }

        EditorCommand::RestoreOriginalRegion { region_id } => {
            if doc.find_region(&region_id).is_none() {
                return Err(EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id,
                });
            }
            // Disable cleaning patches for this region AND any shared transaction group!
            let groups: Vec<String> = doc
                .cleaning_patches
                .iter()
                .filter(|p| p.region_id == region_id)
                .filter_map(|p| p.transaction_group_id.clone())
                .collect();
            for p in &mut doc.cleaning_patches {
                if p.region_id == region_id
                    || p.transaction_group_id
                        .as_ref()
                        .is_some_and(|g| groups.contains(g))
                {
                    p.enabled = false;
                    p.restored_original = true;
                }
            }
            // Hide linked translation text layer in the same transaction so text does not overlap original!
            for t in &mut doc.text_layers {
                if t.region_id.as_deref() == Some(region_id.as_str()) {
                    t.visible = false;
                }
            }
            Ok((
                "restore_original_region",
                format!("Orijinal bölge geri yüklendi ({region_id})"),
            ))
        }

        EditorCommand::UpdateOcrText {
            region_id,
            corrected_text,
            language,
        } => {
            let r = doc
                .find_region_mut(&region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            // Preserve raw_ai_text intact; store manual override separately!
            r.ocr.user_corrected_text = Some(corrected_text);
            r.ocr.stale = false;
            if let Some(l) = language {
                r.ocr.language = l;
            }
            // Mark translation stale WITHOUT deleting any existing manual Turkish translation!
            r.translation.stale = true;
            Ok((
                "update_ocr_text",
                format!("OCR metni düzeltildi ({region_id})"),
            ))
        }

        EditorCommand::RevertOcrToAi { region_id } => {
            let r = doc
                .find_region_mut(&region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            r.ocr.user_corrected_text = None;
            r.translation.stale = true;
            Ok((
                "revert_ocr_to_ai",
                format!("AI OCR sonucuna dönüldü ({region_id})"),
            ))
        }

        EditorCommand::UpdateTranslationText {
            region_id,
            translated_text,
            profile,
        } => {
            let bubble_shape = {
                let r =
                    doc.find_region_mut(&region_id)
                        .ok_or_else(|| EditorError::RegionNotFound {
                            document_id: doc_id.clone(),
                            id: region_id.clone(),
                        })?;
                r.translation.user_edited_translation = Some(translated_text.clone());
                r.translation.stale = false;
                if let Some(p) = profile {
                    r.translation.profile = p;
                }
                r.bubble_geometry
                    .as_ref()
                    .map(|g| g.to_layout_shape(img_w, img_h))
            };
            upsert_and_render_region_text_layer(
                doc,
                workspace,
                &region_id,
                &translated_text,
                bubble_shape,
                include_system_fonts,
            )?;
            Ok((
                "update_translation_text",
                format!("Türkçe çeviri güncellendi ({region_id})"),
            ))
        }

        EditorCommand::RevertTranslationToAi { region_id } => {
            let (ai_text, shape) = {
                let r =
                    doc.find_region_mut(&region_id)
                        .ok_or_else(|| EditorError::RegionNotFound {
                            document_id: doc_id.clone(),
                            id: region_id.clone(),
                        })?;
                r.translation.user_edited_translation = None;
                r.translation.locked = false;
                (
                    r.translation.ai_translation.clone(),
                    r.bubble_geometry
                        .as_ref()
                        .map(|g| g.to_layout_shape(img_w, img_h)),
                )
            };
            if let Some(txt) = ai_text {
                upsert_and_render_region_text_layer(
                    doc,
                    workspace,
                    &region_id,
                    &txt,
                    shape,
                    include_system_fonts,
                )?;
            }
            Ok((
                "revert_translation_to_ai",
                format!("AI çevirisine dönüldü ({region_id})"),
            ))
        }

        EditorCommand::SetTranslationLockAndApproval {
            region_id,
            locked,
            approved,
        } => {
            let r = doc
                .find_region_mut(&region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            if let Some(l) = locked {
                r.translation.locked = l;
            }
            if let Some(a) = approved {
                r.translation.approved = a;
            }
            Ok((
                "set_translation_lock",
                format!("Çeviri kilidi/onayı güncellendi ({region_id})"),
            ))
        }

        EditorCommand::MarkHumanReviewed {
            region_id,
            reviewed,
        } => {
            let r = doc
                .find_region_mut(&region_id)
                .ok_or_else(|| EditorError::RegionNotFound {
                    document_id: doc_id.clone(),
                    id: region_id.clone(),
                })?;
            r.human_reviewed = reviewed;
            Ok((
                "mark_human_reviewed",
                format!("İnceleme durumu güncellendi ({region_id})"),
            ))
        }

        EditorCommand::CreateManualTextLayer {
            name,
            text,
            bounds,
            style_preset,
            font_family,
        } => {
            if bounds.width() < 8 || bounds.height() < 8 {
                return Err(EditorError::InvalidGeometry {
                    detail: "manual text box must be at least 8x8 px".to_owned(),
                });
            }
            let layer_id = doc.next_manual_id("manual-text");
            let mut style = TextStyle::for_preset(style_preset.unwrap_or(StylePreset::Dialogue));
            if let Some(fam) = font_family {
                style.font_family = Some(fam);
            }
            let mut layer = EditableTextLayer {
                layer_id: layer_id.clone(),
                name: name.unwrap_or_else(|| format!("Manuel Metin ({layer_id})")),
                region_id: None, // Explicit manual layer — NEVER auto-cleans original text!
                is_manual: true,
                text,
                style,
                bounds,
                explicit_font_size_px: None,
                fill_rgb: [18, 20, 26],
                opacity: 1.0,
                visible: true,
                locked: false,
                rendered_asset: None,
                rendered_rect: None,
                resolved_font_family: None,
                fallback_used: false,
                overflow_detected: false,
                missing_glyphs: 0,
                dirty: true,
            };
            let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
                EditorError::ValidationFailed {
                    detail: e.to_string(),
                }
            })?;
            render_editable_text_layer(
                &mut fm,
                workspace,
                doc.image_width,
                doc.image_height,
                None,
                &mut layer,
            )?;
            doc.stage_metrics.typesetting_renders =
                doc.stage_metrics.typesetting_renders.saturating_add(1);
            doc.text_layers.push(layer);
            Ok((
                "create_manual_text_layer",
                format!("Manuel metin katmanı eklendi ({layer_id})"),
            ))
        }

        EditorCommand::UpdateTextLayer {
            layer_id,
            name,
            text,
            bounds,
            style,
            explicit_font_size_px,
            fill_rgb,
            opacity,
        } => {
            let (doc_w, doc_h) = (doc.image_width, doc.image_height);
            let linked_rid = doc
                .find_text_layer(&layer_id)
                .ok_or_else(|| EditorError::LayerNotFound {
                    document_id: doc_id.clone(),
                    id: layer_id.clone(),
                })?
                .region_id
                .clone();
            let bubble_shape = linked_rid.as_ref().and_then(|rid| {
                doc.find_region(rid)
                    .and_then(|r| r.bubble_geometry.as_ref())
                    .map(|g| g.to_layout_shape(doc_w, doc_h))
            });
            let layer =
                doc.find_text_layer_mut(&layer_id)
                    .ok_or_else(|| EditorError::LayerNotFound {
                        document_id: doc_id.clone(),
                        id: layer_id.clone(),
                    })?;
            if layer.locked {
                return Err(EditorError::LayerLocked { id: layer_id });
            }
            if let Some(n) = name {
                layer.name = n;
            }
            if let Some(t) = text {
                layer.text = t;
            }
            if let Some(b) = bounds {
                if b.width() < 8 || b.height() < 8 {
                    return Err(EditorError::InvalidGeometry {
                        detail: "text box must be >= 8x8 px".to_owned(),
                    });
                }
                layer.bounds = b;
            }
            if let Some(s) = style {
                layer.style = s;
            }
            if let Some(sz) = explicit_font_size_px {
                layer.explicit_font_size_px = sz;
            }
            if let Some(rgb) = fill_rgb {
                layer.fill_rgb = rgb;
            }
            if let Some(op) = opacity {
                layer.opacity = op.clamp(0.05, 1.0);
            }
            layer.dirty = true;

            // Authoritative Rust text layout & rasterization (ZERO upstream OCR/translation/cleaner!).
            let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
                EditorError::ValidationFailed {
                    detail: e.to_string(),
                }
            })?;
            let _ =
                render_editable_text_layer(&mut fm, workspace, doc_w, doc_h, bubble_shape, layer);
            doc.stage_metrics.typesetting_renders =
                doc.stage_metrics.typesetting_renders.saturating_add(1);
            Ok((
                "update_text_layer",
                format!("Metin katmanı güncellendi ({layer_id})"),
            ))
        }

        EditorCommand::DuplicateTextLayer { layer_id } => {
            let mut cloned = doc.find_text_layer(&layer_id).cloned().ok_or_else(|| {
                EditorError::LayerNotFound {
                    document_id: doc_id.clone(),
                    id: layer_id.clone(),
                }
            })?;
            let new_id = doc.next_manual_id("manual-text");
            cloned.layer_id = new_id.clone();
            cloned.name = format!("{} (Kopya)", cloned.name);
            cloned.region_id = None;
            cloned.is_manual = true;
            cloned.locked = false;
            cloned.bounds = TsRect {
                x0: (cloned.bounds.x0 + 16).min(doc.image_width.saturating_sub(16)),
                y0: (cloned.bounds.y0 + 16).min(doc.image_height.saturating_sub(16)),
                x1: (cloned.bounds.x1 + 16).min(doc.image_width),
                y1: (cloned.bounds.y1 + 16).min(doc.image_height),
            };
            cloned.dirty = true;
            let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
                EditorError::ValidationFailed {
                    detail: e.to_string(),
                }
            })?;
            let _ = render_editable_text_layer(
                &mut fm,
                workspace,
                doc.image_width,
                doc.image_height,
                None,
                &mut cloned,
            );
            doc.stage_metrics.typesetting_renders =
                doc.stage_metrics.typesetting_renders.saturating_add(1);
            doc.text_layers.push(cloned);
            Ok((
                "duplicate_text_layer",
                format!("Katman çoğaltıldı ({new_id})"),
            ))
        }

        EditorCommand::DeleteLayer { layer_id } => {
            if layer_id == "layer-original-image" {
                return Err(EditorError::LayerLocked { id: layer_id });
            }
            if let Some(pos) = doc.text_layers.iter().position(|t| t.layer_id == layer_id) {
                if doc.text_layers[pos].locked {
                    return Err(EditorError::LayerLocked { id: layer_id });
                }
                doc.text_layers.remove(pos);
                return Ok((
                    "delete_layer",
                    format!("Metin katmanı silindi ({layer_id})"),
                ));
            }
            if let Some(pos) = doc
                .artwork_patches
                .iter()
                .position(|a| a.patch_id == layer_id)
            {
                if doc.artwork_patches[pos].locked {
                    return Err(EditorError::LayerLocked { id: layer_id });
                }
                doc.artwork_patches.remove(pos);
                return Ok(("delete_layer", format!("Çizim yaması silindi ({layer_id})")));
            }
            if let Some(p) = doc
                .cleaning_patches
                .iter_mut()
                .find(|p| p.patch_id == layer_id)
            {
                p.enabled = false;
                p.restored_original = true;
                return Ok((
                    "delete_layer",
                    format!("Temizleme yaması kaldırıldı ({layer_id})"),
                ));
            }
            Err(EditorError::LayerNotFound {
                document_id: doc.document_id.clone(),
                id: layer_id,
            })
        }

        EditorCommand::SetLayerVisibility { layer_id, visible } => {
            if layer_id == "layer-original-image" {
                return Err(EditorError::LayerLocked { id: layer_id });
            }
            if let Some(t) = doc.find_text_layer_mut(&layer_id) {
                t.visible = visible;
                return Ok((
                    "set_layer_visibility",
                    format!("Katman görünürlüğü ({layer_id})"),
                ));
            }
            if let Some(a) = doc
                .artwork_patches
                .iter_mut()
                .find(|a| a.patch_id == layer_id)
            {
                a.visible = visible;
                return Ok((
                    "set_layer_visibility",
                    format!("Yama görünürlüğü ({layer_id})"),
                ));
            }
            if let Some(p) = doc
                .cleaning_patches
                .iter_mut()
                .find(|p| p.patch_id == layer_id)
            {
                p.enabled = visible;
                p.restored_original = !visible;
                return Ok((
                    "set_layer_visibility",
                    format!("Temizleme görünürlüğü ({layer_id})"),
                ));
            }
            Err(EditorError::LayerNotFound {
                document_id: doc.document_id.clone(),
                id: layer_id,
            })
        }

        EditorCommand::SetLayerLocked { layer_id, locked } => {
            if layer_id == "layer-original-image" {
                return Err(EditorError::LayerLocked { id: layer_id });
            }
            if let Some(t) = doc.find_text_layer_mut(&layer_id) {
                t.locked = locked;
                return Ok(("set_layer_locked", format!("Katman kilidi ({layer_id})")));
            }
            if let Some(a) = doc
                .artwork_patches
                .iter_mut()
                .find(|a| a.patch_id == layer_id)
            {
                a.locked = locked;
                return Ok(("set_layer_locked", format!("Yama kilidi ({layer_id})")));
            }
            Err(EditorError::LayerNotFound {
                document_id: doc.document_id.clone(),
                id: layer_id,
            })
        }

        EditorCommand::ReorderTextLayer {
            layer_id,
            new_index,
        } => {
            let pos = doc
                .text_layers
                .iter()
                .position(|t| t.layer_id == layer_id)
                .ok_or_else(|| EditorError::LayerNotFound {
                    document_id: doc_id.clone(),
                    id: layer_id.clone(),
                })?;
            let item = doc.text_layers.remove(pos);
            let target = new_index.min(doc.text_layers.len());
            doc.text_layers.insert(target, item);
            Ok((
                "reorder_text_layer",
                format!("Katman sırası değiştirildi ({layer_id})"),
            ))
        }

        EditorCommand::AcceptAiCandidate {
            candidate_id,
            force_overwrite_locked,
        } => {
            let pos = doc
                .ai_candidates
                .iter()
                .position(|c| c.candidate_id == candidate_id)
                .ok_or_else(|| EditorError::ValidationFailed {
                    detail: format!("AI candidate `{candidate_id}` not found"),
                })?;
            let cand = doc.ai_candidates.remove(pos);
            match cand.kind {
                AiCandidateKind::RegionOcr => {
                    let txt = cand.proposed_text.unwrap_or_default();
                    let r = doc.find_region_mut(&cand.region_id).ok_or_else(|| {
                        EditorError::RegionNotFound {
                            document_id: doc_id.clone(),
                            id: cand.region_id.clone(),
                        }
                    })?;
                    r.ocr.normalized_ai_text = txt;
                    r.ocr.user_corrected_text = None;
                    r.ocr.stale = false;
                    r.translation.stale = true;
                    Ok((
                        "accept_ai_ocr",
                        format!("Bölgesel OCR adayı kabul edildi ({})", cand.region_id),
                    ))
                }
                AiCandidateKind::RegionTranslation => {
                    let txt = cand.proposed_text.unwrap_or_default();
                    let shape = {
                        let r = doc.find_region_mut(&cand.region_id).ok_or_else(|| {
                            EditorError::RegionNotFound {
                                document_id: doc_id.clone(),
                                id: cand.region_id.clone(),
                            }
                        })?;
                        if r.translation.locked && !force_overwrite_locked {
                            return Err(EditorError::LayerLocked {
                                id: format!("translation:{}", cand.region_id),
                            });
                        }
                        r.translation.ai_translation = Some(txt.clone());
                        r.translation.user_edited_translation = None;
                        r.translation.stale = false;
                        r.provenance = EditProvenance::AiReprocessedAccepted;
                        r.bubble_geometry
                            .as_ref()
                            .map(|g| g.to_layout_shape(img_w, img_h))
                    };
                    upsert_and_render_region_text_layer(
                        doc,
                        workspace,
                        &cand.region_id,
                        &txt,
                        shape,
                        include_system_fonts,
                    )?;
                    Ok((
                        "accept_ai_translation",
                        format!("AI çeviri adayı kabul edildi ({})", cand.region_id),
                    ))
                }
                AiCandidateKind::RegionCleaning => {
                    let cleaned_asset = cand.proposed_cleaned_asset.ok_or_else(|| {
                        EditorError::ValidationFailed {
                            detail: "cleaning candidate missing cleaned asset".to_owned(),
                        }
                    })?;
                    let mask_asset =
                        cand.proposed_mask_asset
                            .ok_or_else(|| EditorError::ValidationFailed {
                                detail: "cleaning candidate missing mask asset".to_owned(),
                            })?;
                    let rect = cand
                        .proposed_rect
                        .ok_or_else(|| EditorError::ValidationFailed {
                            detail: "cleaning candidate missing rect".to_owned(),
                        })?;
                    let strategy = cand
                        .proposed_strategy
                        .unwrap_or(CleaningStrategy::SolidFill);

                    if let Some(existing) = doc
                        .cleaning_patches
                        .iter_mut()
                        .find(|p| p.region_id == cand.region_id)
                    {
                        existing.rect = rect;
                        existing.cleaned_asset = cleaned_asset;
                        existing.mask_asset = mask_asset;
                        existing.strategy = strategy;
                        existing.model_id = cand.model_id;
                        existing.enabled = true;
                        existing.stale = false;
                        existing.restored_original = false;
                    } else {
                        let pid = doc.next_manual_id("clean-patch");
                        doc.cleaning_patches.push(EditableCleaningPatch {
                            patch_id: pid.clone(),
                            region_id: cand.region_id.clone(),
                            rect,
                            cleaned_asset,
                            mask_asset,
                            strategy,
                            model_id: cand.model_id,
                            enabled: true,
                            stale: false,
                            restored_original: false,
                            transaction_group_id: Some(format!("grp-{pid}")),
                        });
                    }
                    if let Some(r) = doc.find_region_mut(&cand.region_id)
                        && let Some(ref mut m) = r.mask
                    {
                        m.cleaning_stale = false;
                    }
                    Ok((
                        "accept_ai_cleaning",
                        format!("Temizleme yaması uygulandı ({})", cand.region_id),
                    ))
                }
            }
        }

        EditorCommand::DismissAiCandidate { candidate_id } => {
            doc.ai_candidates.retain(|c| c.candidate_id != candidate_id);
            Ok(("dismiss_ai_candidate", "AI adayı reddedildi".to_owned()))
        }
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn build_snapshot(
    doc: &EditorDocument,
    history: &EditorHistory,
    recovery: Option<RecoveryReport>,
) -> EditorSessionSnapshot {
    EditorSessionSnapshot {
        document: doc.clone(),
        can_undo: history.can_undo(),
        can_redo: history.can_redo(),
        undo_count: history.undo_stack.len(),
        redo_count: history.redo_stack.len(),
        history_memory_bytes: history.total_memory_bytes(),
        recovery,
    }
}

fn validate_bbox_in_bounds(bbox: DetectionBBox, w: u32, h: u32) -> EditorResult<()> {
    if !bbox.x1.is_finite()
        || !bbox.y1.is_finite()
        || !bbox.x2.is_finite()
        || !bbox.y2.is_finite()
        || bbox.x2 <= bbox.x1
        || bbox.y2 <= bbox.y1
        || bbox.x1 < 0.0
        || bbox.y1 < 0.0
        || bbox.x2 > f64::from(w)
        || bbox.y2 > f64::from(h)
    {
        return Err(EditorError::InvalidGeometry {
            detail: format!("bbox {bbox:?} out of bounds for {w}x{h}"),
        });
    }
    Ok(())
}

fn bbox_to_ts_rect(bbox: DetectionBBox, w: u32, h: u32) -> TsRect {
    let x0 = bbox.x1.floor().clamp(0.0, f64::from(w.saturating_sub(1))) as u32;
    let y0 = bbox.y1.floor().clamp(0.0, f64::from(h.saturating_sub(1))) as u32;
    let x1 = bbox.x2.ceil().clamp(f64::from(x0 + 8), f64::from(w)) as u32;
    let y1 = bbox.y2.ceil().clamp(f64::from(y0 + 8), f64::from(h)) as u32;
    TsRect { x0, y0, x1, y1 }
}

fn load_region_mask_planes(
    region: &EditableRegion,
    workspace: &EditorWorkspace,
    img_w: u32,
    img_h: u32,
) -> EditorResult<RegionMaskPlanes> {
    let rect = match &region.mask {
        Some(m) => m.rect,
        None => ImageRect::from_float_clamped(
            region.bbox.x1,
            region.bbox.y1,
            region.bbox.x2,
            region.bbox.y2,
            img_w,
            img_h,
        )?,
    };
    let mut planes = RegionMaskPlanes::empty(rect);
    let expected = (rect.width() as usize) * (rect.height() as usize);
    if let Some(ref m) = region.mask {
        load_plane_if_present(
            workspace,
            m.ai_candidate_asset.as_deref(),
            &mut planes.ai_candidate,
            expected,
        );
        load_plane_if_present(
            workspace,
            m.user_added_asset.as_deref(),
            &mut planes.user_added,
            expected,
        );
        load_plane_if_present(
            workspace,
            m.user_removed_asset.as_deref(),
            &mut planes.user_removed,
            expected,
        );
        load_plane_if_present(
            workspace,
            m.protected_asset.as_deref(),
            &mut planes.protected,
            expected,
        );
    }
    Ok(planes)
}

fn load_plane_if_present(
    workspace: &EditorWorkspace,
    asset: Option<&str>,
    dst: &mut [u8],
    expected: usize,
) {
    if let Some(rel) = asset
        && let Ok(img) = workspace.load_verified_png_asset(rel)
    {
        let ch = usize::from(img.format().channels());
        let src = img.as_bytes();
        let count = (src.len() / ch).min(expected);
        for (i, slot) in dst.iter_mut().enumerate().take(count) {
            *slot = if src[i * ch] > 127 { 255 } else { 0 };
        }
    }
}

fn persist_region_mask_planes(
    planes: &RegionMaskPlanes,
    workspace: &EditorWorkspace,
    prev: Option<&EditableMaskState>,
) -> EditorResult<EditableMaskState> {
    let w = planes.rect.width();
    let h = planes.rect.height();
    let eff = planes.compute_effective();
    let eff_count = RegionMaskPlanes::count_nonzero(&eff);
    let prot_count = RegionMaskPlanes::count_nonzero(&planes.protected);

    let ai_rel = prev.and_then(|p| p.ai_candidate_asset.clone());
    let added_rel = if RegionMaskPlanes::count_nonzero(&planes.user_added) > 0 {
        Some(workspace.store_png_asset(&binary_plane_to_image(w, h, planes.user_added.clone())?)?)
    } else {
        None
    };
    let removed_rel = if RegionMaskPlanes::count_nonzero(&planes.user_removed) > 0 {
        Some(workspace.store_png_asset(&binary_plane_to_image(
            w,
            h,
            planes.user_removed.clone(),
        )?)?)
    } else {
        None
    };
    let prot_rel = if prot_count > 0 {
        Some(workspace.store_png_asset(&binary_plane_to_image(w, h, planes.protected.clone())?)?)
    } else {
        None
    };
    let eff_rel = if eff_count > 0 {
        Some(workspace.store_png_asset(&binary_plane_to_image(w, h, eff)?)?)
    } else {
        None
    };

    Ok(EditableMaskState {
        rect: planes.rect,
        ai_candidate_asset: ai_rel,
        user_added_asset: added_rel,
        user_removed_asset: removed_rel,
        protected_asset: prot_rel,
        effective_asset: eff_rel,
        effective_pixel_count: eff_count,
        protected_pixel_count: prot_count,
        manual_modified: true,
        cleaning_stale: true,
        review_required: false,
    })
}

fn mark_cleaning_patches_stale(doc: &mut EditorDocument, region_id: &str) {
    for p in &mut doc.cleaning_patches {
        if p.region_id == region_id {
            p.stale = true;
        }
    }
}

fn build_page_protected_mask(doc: &EditorDocument, workspace: &EditorWorkspace) -> Option<Vec<u8>> {
    let mut any = false;
    let total = (doc.image_width as usize) * (doc.image_height as usize);
    let mut mask = vec![0u8; total];
    for r in &doc.regions {
        if let Some(ref m) = r.mask
            && let Some(ref rel) = m.protected_asset
            && let Ok(img) = workspace.load_verified_png_asset(rel)
        {
            any = true;
            let mw = img.width() as usize;
            let mh = img.height() as usize;
            let ch = usize::from(img.format().channels());
            let src = img.as_bytes();
            for ly in 0..mh {
                let py = m.rect.y0 + ly as u32;
                if py >= doc.image_height {
                    continue;
                }
                for lx in 0..mw {
                    let px = m.rect.x0 + lx as u32;
                    if px >= doc.image_width {
                        continue;
                    }
                    if src[(ly * mw + lx) * ch] > 127 {
                        mask[(py as usize) * (doc.image_width as usize) + (px as usize)] = 255;
                    }
                }
            }
        }
    }
    any.then_some(mask)
}

fn rerender_region_text_layer(
    doc: &mut EditorDocument,
    workspace: &EditorWorkspace,
    region_id: &str,
    bubble_shape: Option<(TsRect, ruhmanga_typesetting::LayoutShape)>,
    include_system_fonts: bool,
) -> EditorResult<()> {
    let (w, h) = (doc.image_width, doc.image_height);
    if let Some(layer) = doc
        .text_layers
        .iter_mut()
        .find(|t| t.region_id.as_deref() == Some(region_id))
    {
        if let Some((b, _)) = bubble_shape {
            layer.bounds = b;
        }
        let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
            EditorError::ValidationFailed {
                detail: e.to_string(),
            }
        })?;
        let _ = render_editable_text_layer(&mut fm, workspace, w, h, bubble_shape, layer);
        doc.stage_metrics.typesetting_renders =
            doc.stage_metrics.typesetting_renders.saturating_add(1);
    }
    Ok(())
}

fn upsert_and_render_region_text_layer(
    doc: &mut EditorDocument,
    workspace: &EditorWorkspace,
    region_id: &str,
    text: &str,
    bubble_shape: Option<(TsRect, ruhmanga_typesetting::LayoutShape)>,
    include_system_fonts: bool,
) -> EditorResult<()> {
    let (w, h) = (doc.image_width, doc.image_height);
    let mut fm = FontManager::initialize(None, include_system_fonts).map_err(|e| {
        EditorError::ValidationFailed {
            detail: e.to_string(),
        }
    })?;
    if let Some(layer) = doc
        .text_layers
        .iter_mut()
        .find(|t| t.region_id.as_deref() == Some(region_id))
    {
        layer.text = text.to_owned();
        layer.visible = true;
        layer.dirty = true;
        let _ = render_editable_text_layer(&mut fm, workspace, w, h, bubble_shape, layer);
        doc.stage_metrics.typesetting_renders =
            doc.stage_metrics.typesetting_renders.saturating_add(1);
        return Ok(());
    }

    if let Some(region) = doc.find_region(region_id).cloned() {
        let bounds = bubble_shape
            .as_ref()
            .map_or_else(|| bbox_to_ts_rect(region.bbox, w, h), |(r, _)| *r);
        let mut layer = EditableTextLayer {
            layer_id: format!("tl-{region_id}"),
            name: format!("Metin ({region_id})"),
            region_id: Some(region_id.to_owned()),
            is_manual: false,
            text: text.to_owned(),
            style: TextStyle::for_preset(StylePreset::Dialogue),
            bounds,
            explicit_font_size_px: None,
            fill_rgb: [18, 20, 26],
            opacity: 1.0,
            visible: true,
            locked: false,
            rendered_asset: None,
            rendered_rect: None,
            resolved_font_family: None,
            fallback_used: false,
            overflow_detected: false,
            missing_glyphs: 0,
            dirty: true,
        };
        let _ = render_editable_text_layer(&mut fm, workspace, w, h, bubble_shape, &mut layer);
        doc.stage_metrics.typesetting_renders =
            doc.stage_metrics.typesetting_renders.saturating_add(1);
        doc.text_layers.push(layer);
    }
    Ok(())
}

fn load_optional_stage_json<T: serde::de::DeserializeOwned>(
    job_dir: &Path,
    state: &ruhmanga_pipeline::JobState,
    stage: PipelineStage,
) -> Option<T> {
    load_optional_stage_json_with_dir(job_dir, state, stage).map(|(v, _)| v)
}

fn load_optional_stage_json_with_dir<T: serde::de::DeserializeOwned>(
    job_dir: &Path,
    state: &ruhmanga_pipeline::JobState,
    stage: PipelineStage,
) -> Option<(T, PathBuf)> {
    let stage_gen = state.stages.get(&stage)?.active_generation?;
    let dir = stage_generation_dir(job_dir, stage, stage_gen);
    let raw = fs::read_to_string(dir.join("result.json")).ok()?;
    let parsed = serde_json::from_str(&raw).ok()?;
    Some((parsed, dir))
}
