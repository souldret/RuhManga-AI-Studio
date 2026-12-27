//! Tauri 2 desktop bridge connecting `DesktopAppState` to the authoritative
//! `ruhmanga-editor` engine, bounded `PreviewService` streaming, and non-blocking
//! background region AI reprocessing (isolated vision worker + local `llama-server`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ruhmanga_editor::{
    AiCandidateKind, AiCandidateRecord, EditorCommand, EditorExportReport, EditorSessionSnapshot,
    EditorValidationReport, HistoryEntrySummary, ImageRect, RegionCleanMethod, RetranslateAction,
};
use ruhmanga_image::{OutputFormat, PngCompression};
use ruhmanga_ocr::OcrLanguage;
use ruhmanga_pipeline::CancellationToken;
use ruhmanga_translation::TranslationProfile;
use serde::{Deserialize, Serialize};

use crate::error::{DesktopError, DesktopResult};
use crate::preview::{DEFAULT_PREVIEW_MAX_EDGE, PreviewDescriptor, validate_safe_export_path};
use crate::settings::DesktopOutputFormat;
use crate::state::DesktopAppState;

static AI_REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_ai_request_id(prefix: &str) -> String {
    let seq = AI_REQUEST_SEQ.fetch_add(1, Ordering::SeqCst);
    format!(
        "{prefix}-{}-{seq:04}",
        ruhmanga_resources::current_unix_ms()
    )
}

/// Complete payload returned when opening a job or standalone image in the interactive editor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorOpenResponse {
    pub snapshot: EditorSessionSnapshot,
    pub source_preview: PreviewDescriptor,
    pub composite_preview: PreviewDescriptor,
    pub validation: EditorValidationReport,
}

/// Authoritative Rust preview composition result served via `ruhmanga-preview://`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorComposeResponse {
    pub document_id: String,
    pub revision: u64,
    pub preview: PreviewDescriptor,
    pub validation: EditorValidationReport,
}

/// Bounded viewport tile PNG for long webtoon editing (`1080×30,000+`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorTileResponse {
    pub document_id: String,
    pub revision: u64,
    pub tile_rect: ImageRect,
    pub preview: PreviewDescriptor,
}

/// Region-local colored RGBA mask overlay PNG (`Red` / `Orange` / `Green`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorMaskOverlayResponse {
    pub document_id: String,
    pub region_id: String,
    pub rect: ImageRect,
    pub preview: PreviewDescriptor,
}

/// History stack payload returned to the editor history UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorHistoryResponse {
    pub document_id: String,
    pub undo_entries: Vec<HistoryEntrySummary>,
    pub redo_entries: Vec<HistoryEntrySummary>,
}

/// Immediate acknowledgement returned when an async regional AI task is dispatched.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorAiRequestAck {
    pub request_id: String,
    pub document_id: String,
    pub region_id: String,
    pub base_revision: u64,
    pub kind: AiCandidateKind,
}

/// Async event emitted over `editor://ai-candidate` when regional OCR/translation/cleaning finishes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopEditorAiEvent {
    pub request_id: String,
    pub document_id: String,
    pub region_id: String,
    pub kind: AiCandidateKind,
    pub base_revision: u64,
    pub snapshot: Option<EditorSessionSnapshot>,
    pub candidate: Option<AiCandidateRecord>,
    pub error: Option<DesktopError>,
}

impl DesktopAppState {
    /// Opens an existing completed/partial pipeline job in the non-destructive editor.
    pub fn open_editor_job(&self, job_id: &str) -> DesktopResult<DesktopEditorOpenResponse> {
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        let snapshot = self
            .editor
            .open_from_job(job_id, include_system_fonts)
            .map_err(|e| DesktopError::from_editor(&e))?;
        self.build_open_response(snapshot, include_system_fonts)
    }

    /// Opens a registered standalone source image in the editor without running full pipeline.
    pub fn open_editor_image(&self, image_id: &str) -> DesktopResult<DesktopEditorOpenResponse> {
        let img = self.preview.get_image(image_id)?;
        let doc_id = format!("img-{}", img.image_id);
        let ws_dir = self.paths.jobs_dir.join("_standalone_editor").join(&doc_id);
        let snapshot = self
            .editor
            .open_from_image(&doc_id, &img.file_path, &ws_dir)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        self.build_open_response(snapshot, include_system_fonts)
    }

    fn build_open_response(
        &self,
        snapshot: EditorSessionSnapshot,
        include_system_fonts: bool,
    ) -> DesktopResult<DesktopEditorOpenResponse> {
        let src_path = Path::new(&snapshot.document.source_image_path);
        let source_preview = self.preview.register_image_file_preview(
            src_path,
            DEFAULT_PREVIEW_MAX_EDGE,
            "edsrc",
        )?;
        let (composed, validation) = self
            .editor
            .compose_and_validate(&snapshot.document.document_id, include_system_fonts)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let composite_preview = self.preview.register_buffer_preview_bounded(
            "edcmp",
            &format!(
                "{}:rev{}:{}",
                snapshot.document.document_id,
                snapshot.document.revision,
                snapshot.document.updated_unix_ms
            ),
            &composed,
            DEFAULT_PREVIEW_MAX_EDGE,
        )?;
        Ok(DesktopEditorOpenResponse {
            snapshot,
            source_preview,
            composite_preview,
            validation,
        })
    }

    pub fn get_editor_snapshot(&self, document_id: &str) -> DesktopResult<EditorSessionSnapshot> {
        self.editor
            .get_snapshot(document_id)
            .map_err(|e| DesktopError::from_editor(&e))
    }

    pub fn get_editor_history(
        &self,
        document_id: &str,
    ) -> DesktopResult<DesktopEditorHistoryResponse> {
        let (undo_entries, redo_entries) = self
            .editor
            .get_history_summaries(document_id)
            .map_err(|e| DesktopError::from_editor(&e))?;
        Ok(DesktopEditorHistoryResponse {
            document_id: document_id.to_owned(),
            undo_entries,
            redo_entries,
        })
    }

    pub fn apply_editor_command(
        &self,
        document_id: &str,
        expected_revision: u64,
        command: EditorCommand,
    ) -> DesktopResult<EditorSessionSnapshot> {
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        self.editor
            .apply_command(
                document_id,
                expected_revision,
                command,
                include_system_fonts,
            )
            .map_err(|e| DesktopError::from_editor(&e))
    }

    pub fn undo_editor_command(&self, document_id: &str) -> DesktopResult<EditorSessionSnapshot> {
        self.editor
            .undo(document_id)
            .map_err(|e| DesktopError::from_editor(&e))
    }

    pub fn redo_editor_command(&self, document_id: &str) -> DesktopResult<EditorSessionSnapshot> {
        self.editor
            .redo(document_id)
            .map_err(|e| DesktopError::from_editor(&e))
    }

    pub fn save_editor_document(&self, document_id: &str) -> DesktopResult<EditorSessionSnapshot> {
        self.editor
            .save(document_id)
            .map_err(|e| DesktopError::from_editor(&e))
    }

    pub fn compose_editor_preview(
        &self,
        document_id: &str,
        max_edge: Option<u32>,
    ) -> DesktopResult<DesktopEditorComposeResponse> {
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        let snap = self
            .editor
            .get_snapshot(document_id)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let (composed, validation) = self
            .editor
            .compose_and_validate(document_id, include_system_fonts)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let preview = self.preview.register_buffer_preview_bounded(
            "edcmp",
            &format!(
                "{}:rev{}:{}",
                document_id, snap.document.revision, snap.document.updated_unix_ms
            ),
            &composed,
            max_edge.unwrap_or(DEFAULT_PREVIEW_MAX_EDGE),
        )?;
        Ok(DesktopEditorComposeResponse {
            document_id: document_id.to_owned(),
            revision: snap.document.revision,
            preview,
            validation,
        })
    }

    pub fn compose_editor_tile(
        &self,
        document_id: &str,
        tile_rect: ImageRect,
    ) -> DesktopResult<DesktopEditorTileResponse> {
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        let snap = self
            .editor
            .get_snapshot(document_id)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let tile = self
            .editor
            .compose_viewport_tile(document_id, tile_rect, include_system_fonts)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let preview = self.preview.register_buffer_preview(
            "edtile",
            &format!(
                "{}:rev{}:{}_{}_{}_{}",
                document_id,
                snap.document.revision,
                tile_rect.x0,
                tile_rect.y0,
                tile_rect.x1,
                tile_rect.y1
            ),
            &tile,
        )?;
        Ok(DesktopEditorTileResponse {
            document_id: document_id.to_owned(),
            revision: snap.document.revision,
            tile_rect,
            preview,
        })
    }

    pub fn render_editor_mask_overlay(
        &self,
        document_id: &str,
        region_id: &str,
    ) -> DesktopResult<DesktopEditorMaskOverlayResponse> {
        let snap = self
            .editor
            .get_snapshot(document_id)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let (rect, rgba) = self
            .editor
            .render_region_mask_overlay(document_id, region_id)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let preview = self.preview.register_buffer_preview(
            "edmsk",
            &format!("{document_id}:{region_id}:rev{}", snap.document.revision),
            &rgba,
        )?;
        Ok(DesktopEditorMaskOverlayResponse {
            document_id: document_id.to_owned(),
            region_id: region_id.to_owned(),
            rect,
            preview,
        })
    }

    pub fn get_editor_asset_preview(
        &self,
        document_id: &str,
        relative_asset: &str,
    ) -> DesktopResult<PreviewDescriptor> {
        let buf = self
            .editor
            .load_verified_asset(document_id, relative_asset)
            .map_err(|e| DesktopError::from_editor(&e))?;
        self.preview.register_buffer_preview(
            "edast",
            &format!("{document_id}:{relative_asset}"),
            &buf,
        )
    }

    pub fn validate_editor_document(
        &self,
        document_id: &str,
    ) -> DesktopResult<EditorValidationReport> {
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        let (_, validation) = self
            .editor
            .compose_and_validate(document_id, include_system_fonts)
            .map_err(|e| DesktopError::from_editor(&e))?;
        Ok(validation)
    }

    pub fn export_editor_document(
        &self,
        document_id: &str,
        destination: &Path,
        format: Option<DesktopOutputFormat>,
        jpeg_quality: Option<u8>,
        allow_review_warnings: bool,
    ) -> DesktopResult<EditorExportReport> {
        let snap = self
            .editor
            .get_snapshot(document_id)
            .map_err(|e| DesktopError::from_editor(&e))?;
        let src_path = PathBuf::from(&snap.document.source_image_path);
        let safe_dest = validate_safe_export_path(&src_path, destination)?;

        let chosen = format.unwrap_or_else(|| {
            match safe_dest
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("webp") => DesktopOutputFormat::WebpLossless,
                Some("jpg" | "jpeg") => DesktopOutputFormat::Jpeg,
                _ => DesktopOutputFormat::Png,
            }
        });
        let quality = jpeg_quality.unwrap_or(92).clamp(60, 100);
        let out_fmt = match chosen {
            DesktopOutputFormat::Png => OutputFormat::Png {
                compression: PngCompression::Default,
            },
            DesktopOutputFormat::Jpeg => OutputFormat::Jpeg { quality },
            DesktopOutputFormat::WebpLossless => OutputFormat::WebpLossless,
        };
        let include_system_fonts = self
            .get_settings()
            .map(|s| s.include_system_fonts)
            .unwrap_or(true);
        self.editor
            .export_document(
                document_id,
                &safe_dest,
                out_fmt,
                allow_review_warnings,
                include_system_fonts,
            )
            .map_err(|e| DesktopError::from_editor(&e))
    }

    /// Dispatches isolated single-region OCR on a background thread (never blocks UI!).
    pub fn start_region_ocr_async<F>(
        self: &Arc<Self>,
        document_id: String,
        region_id: String,
        language_override: Option<OcrLanguage>,
        emit_event: F,
    ) -> DesktopResult<DesktopEditorAiRequestAck>
    where
        F: Fn(DesktopEditorAiEvent) + Send + Sync + 'static,
    {
        let snap = self.get_editor_snapshot(&document_id)?;
        let base_revision = snap.document.revision;
        let request_id = next_ai_request_id("ocr");
        let supervisor = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            Arc::clone(ctrl.supervisor())
        };
        let device = self
            .get_settings()
            .map(|s| s.compute_device)
            .unwrap_or(ruhmanga_inference::ComputeDevice::Auto);

        let ack = DesktopEditorAiRequestAck {
            request_id: request_id.clone(),
            document_id: document_id.clone(),
            region_id: region_id.clone(),
            base_revision,
            kind: AiCandidateKind::RegionOcr,
        };

        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let cancel = CancellationToken::new();
            let res = this.editor.request_region_ocr(
                &document_id,
                &region_id,
                &supervisor,
                language_override,
                device,
                &cancel,
            );
            let event = match res {
                Ok((new_snap, candidate)) => DesktopEditorAiEvent {
                    request_id,
                    document_id,
                    region_id,
                    kind: AiCandidateKind::RegionOcr,
                    base_revision,
                    snapshot: Some(new_snap),
                    candidate: Some(candidate),
                    error: None,
                },
                Err(err) => DesktopEditorAiEvent {
                    request_id,
                    document_id,
                    region_id,
                    kind: AiCandidateKind::RegionOcr,
                    base_revision,
                    snapshot: None,
                    candidate: None,
                    error: Some(DesktopError::from_editor(&err)),
                },
            };
            emit_event(event);
        });

        Ok(ack)
    }

    /// Dispatches local `llama-server` region retranslation on a background thread.
    #[allow(clippy::too_many_arguments)]
    pub fn start_region_translation_async<F>(
        self: &Arc<Self>,
        document_id: String,
        region_id: String,
        action: RetranslateAction,
        custom_instruction: Option<String>,
        profile_override: Option<TranslationProfile>,
        model_id_override: Option<String>,
        emit_event: F,
    ) -> DesktopResult<DesktopEditorAiRequestAck>
    where
        F: Fn(DesktopEditorAiEvent) + Send + Sync + 'static,
    {
        let snap = self.get_editor_snapshot(&document_id)?;
        let base_revision = snap.document.revision;
        let request_id = next_ai_request_id("tr");

        let ack = DesktopEditorAiRequestAck {
            request_id: request_id.clone(),
            document_id: document_id.clone(),
            region_id: region_id.clone(),
            base_revision,
            kind: AiCandidateKind::RegionTranslation,
        };

        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let res = this.editor.request_region_translation(
                &document_id,
                &region_id,
                &this.registry,
                &this.storage,
                action,
                custom_instruction.as_deref(),
                profile_override,
                model_id_override.as_deref(),
            );
            let event = match res {
                Ok((new_snap, candidate)) => DesktopEditorAiEvent {
                    request_id,
                    document_id,
                    region_id,
                    kind: AiCandidateKind::RegionTranslation,
                    base_revision,
                    snapshot: Some(new_snap),
                    candidate: Some(candidate),
                    error: None,
                },
                Err(err) => DesktopEditorAiEvent {
                    request_id,
                    document_id,
                    region_id,
                    kind: AiCandidateKind::RegionTranslation,
                    base_revision,
                    snapshot: None,
                    candidate: None,
                    error: Some(DesktopError::from_editor(&err)),
                },
            };
            emit_event(event);
        });

        Ok(ack)
    }

    /// Dispatches single-region cleaning (classical OR isolated worker LaMa AI) on a background thread.
    pub fn start_region_cleaning_async<F>(
        self: &Arc<Self>,
        document_id: String,
        region_id: String,
        method: RegionCleanMethod,
        emit_event: F,
    ) -> DesktopResult<DesktopEditorAiRequestAck>
    where
        F: Fn(DesktopEditorAiEvent) + Send + Sync + 'static,
    {
        let snap = self.get_editor_snapshot(&document_id)?;
        let base_revision = snap.document.revision;
        let request_id = next_ai_request_id("cln");
        let supervisor = {
            let ctrl = self.controller.lock().map_err(|_| {
                DesktopError::internal("Denetleyici kilidi alınamadı.", "controller mutex poisoned")
            })?;
            Arc::clone(ctrl.supervisor())
        };
        let device = self
            .get_settings()
            .map(|s| s.compute_device)
            .unwrap_or(ruhmanga_inference::ComputeDevice::Auto);

        let ack = DesktopEditorAiRequestAck {
            request_id: request_id.clone(),
            document_id: document_id.clone(),
            region_id: region_id.clone(),
            base_revision,
            kind: AiCandidateKind::RegionCleaning,
        };

        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let cancel = CancellationToken::new();
            let res = this.editor.request_region_cleaning(
                &document_id,
                &region_id,
                &supervisor,
                method,
                device,
                &cancel,
            );
            let event = match res {
                Ok((new_snap, candidate)) => DesktopEditorAiEvent {
                    request_id,
                    document_id,
                    region_id,
                    kind: AiCandidateKind::RegionCleaning,
                    base_revision,
                    snapshot: Some(new_snap),
                    candidate: Some(candidate),
                    error: None,
                },
                Err(err) => DesktopEditorAiEvent {
                    request_id,
                    document_id,
                    region_id,
                    kind: AiCandidateKind::RegionCleaning,
                    base_revision,
                    snapshot: None,
                    candidate: None,
                    error: Some(DesktopError::from_editor(&err)),
                },
            };
            emit_event(event);
        });

        Ok(ack)
    }
}
