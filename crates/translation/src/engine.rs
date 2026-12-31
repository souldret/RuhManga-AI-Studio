//! Context-aware Turkish manga/manhwa translation engine (`TranslationEngine`) coordinating
//! local `llama-server` reuse, glossary matching, context budgeting, structured batching with
//! deterministic single-region fallback, controlled retries, optional 2nd-pass AI editing, and caching.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ruhmanga_models::{ModelRegistry, ModelStorage};
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::backend::{
    BackendRequest, BackendResponse, ChatMessage, OpenAiCompatibleBackend, TranslationBackend,
};
use crate::cache::{CacheKeyInputs, CachedTranslationEntry, TranslationCache, compute_cache_key};
use crate::config::{
    LowQualityOcrPolicy, TranslationConfig, TranslationLanguage, TranslationPreset,
};
use crate::error::{TranslationError, TranslationResultError};
use crate::glossary::Glossary;
use crate::local::LocalLlamaCppBackend;
use crate::normalization::{
    extract_continuation_tail, is_credits_url_or_noise, is_punctuation_only_silence,
    normalize_turkish_output, prepare_source_for_translation,
};
use crate::prompt::{
    PromptModelFamily, TranslationContextSlice, build_editing_prompt, build_single_region_prompt,
    build_structured_batch_prompt, compute_prompt_version,
};
use crate::quality::{evaluate_translation_quality, prefer_translation_b};
use crate::types::{
    OcrInputDocument, OcrInputRegion, RetryRecord, SeriesContextFile, TRANSLATION_SCHEMA_VERSION,
    TokenUsage, TranslationModelSummary, TranslationQualityReport, TranslationResult,
    TranslationReviewReason, TranslationSourceRef, TranslationStatistics, TranslationTimingMs,
    TranslationUnit, TranslationUnitStatus,
};
use crate::validation::parse_and_validate_batch_response;

/// Main orchestrator reusing a single active `TranslationBackend` process across regions and pages.
#[derive(Debug)]
pub struct TranslationEngine {
    config: TranslationConfig,
    backend: Box<dyn TranslationBackend>,
    prompt_family: PromptModelFamily,
    cache: Option<TranslationCache>,
    startup_ms: f64,
    cancel_flag: Arc<AtomicBool>,
    /// Optional handles retained only if controlled model switching for 2nd-pass editor is requested.
    registry: Option<ModelRegistry>,
    storage: Option<ModelStorage>,
}

impl TranslationEngine {
    /// Creates an engine backed by a managed local `llama-server` child process for the configured GGUF model.
    pub fn start_local(
        registry: ModelRegistry,
        storage: ModelStorage,
        mut config: TranslationConfig,
    ) -> TranslationResultError<Self> {
        config.validate()?;
        let model_id = config.effective_model_id().to_owned();
        let manifest = registry.get(&model_id)?.clone();

        let prompt_family = PromptModelFamily::from_family_str(
            manifest
                .llm_metadata
                .as_ref()
                .map(|m| m.model_family.as_str()),
            &manifest.model_id,
        );

        // Apply preset context / retry defaults cleanly without clobbering user overrides.
        if config.preset == TranslationPreset::Fast {
            config.context_prev_regions = config.context_prev_regions.min(1);
            config.context_next_regions = 0;
            config.max_retries_per_unit = config.max_retries_per_unit.min(1);
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let local = LocalLlamaCppBackend::start(
            &manifest,
            &storage,
            config.runtime.clone(),
            config.device,
            Arc::clone(&cancel_flag),
        )?;
        let startup_ms = local.startup_ms();

        let cache = if config.use_cache {
            let cache_path = TranslationCache::default_cache_path(config.cache_dir.as_deref());
            Some(TranslationCache::load(cache_path, config.cache_max_entries))
        } else {
            None
        };

        Ok(Self {
            config,
            backend: Box::new(local),
            prompt_family,
            cache,
            startup_ms,
            cancel_flag,
            registry: Some(registry),
            storage: Some(storage),
        })
    }

    /// Creates an engine backed by the explicitly opted-in external OpenAI-compatible API.
    pub fn start_external_api(config: TranslationConfig) -> TranslationResultError<Self> {
        config.validate()?;
        let backend = OpenAiCompatibleBackend::new(config.external_api.clone())?;
        let cache = if config.use_cache {
            let cache_path = TranslationCache::default_cache_path(config.cache_dir.as_deref());
            Some(TranslationCache::load(cache_path, config.cache_max_entries))
        } else {
            None
        };
        Ok(Self {
            config,
            backend: Box::new(backend),
            prompt_family: PromptModelFamily::GeneralInstruction,
            cache,
            startup_ms: 0.0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            registry: None,
            storage: None,
        })
    }

    /// Creates an engine wrapping any custom `TranslationBackend` (used by unit/integration tests).
    pub fn with_backend(
        backend: Box<dyn TranslationBackend>,
        prompt_family: PromptModelFamily,
        config: TranslationConfig,
    ) -> TranslationResultError<Self> {
        config.validate()?;
        let cache = if config.use_cache {
            let cache_path = TranslationCache::default_cache_path(config.cache_dir.as_deref());
            Some(TranslationCache::load(cache_path, config.cache_max_entries))
        } else {
            None
        };
        Ok(Self {
            config,
            backend,
            prompt_family,
            cache,
            startup_ms: 0.0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            registry: None,
            storage: None,
        })
    }

    /// Returns a cooperative cancellation handle that aborts active multi-region translation cleanly.
    #[must_use]
    pub fn cancellation_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_flag)
    }

    #[must_use]
    pub fn model_summary(&self) -> TranslationModelSummary {
        self.backend.model_summary()
    }

    /// Translates a single standalone source text string with optional glossary and context.
    pub fn translate_single_text(
        &mut self,
        source_text: &str,
        source_lang: TranslationLanguage,
        glossary: Option<&Glossary>,
        series_context: Option<&SeriesContextFile>,
    ) -> TranslationResultError<TranslationResult> {
        let doc = OcrInputDocument {
            schema_version: 1,
            image: crate::types::OcrInputImageIdentity {
                width: 0,
                height: 0,
                pixel_format: "text_only".to_owned(),
                image_fingerprint_sha256: "0".repeat(64),
                detection_fingerprint_verified: false,
            },
            language: crate::types::OcrInputLanguageSummary {
                requested: source_lang.as_str().to_owned(),
                effective: source_lang.as_str().to_owned(),
            },
            regions: vec![OcrInputRegion {
                ocr_region_id: "manual-0001".to_owned(),
                source_detection_id: "manual-0001".to_owned(),
                source_segmentation_id: None,
                parent_bubble_id: None,
                source_class: "manual_text".to_owned(),
                status: "recognized".to_owned(),
                requested_language: source_lang.as_str().to_owned(),
                effective_language: source_lang.as_str().to_owned(),
                raw_text: source_text.to_owned(),
                normalized_text: source_text.to_owned(),
                quality: None,
                reading_order_index: Some(0),
                error: None,
            }],
        };

        let mut res = self.translate_ocr_document(&doc, glossary, series_context)?;
        res.source = None;
        Ok(res)
    }

    /// Translates every region in a Task 006 `OcrInputDocument`, preserving exact IDs,
    /// parent bubbles, reading order, source text, and upstream fingerprint.
    pub fn translate_ocr_document(
        &mut self,
        ocr: &OcrInputDocument,
        glossary: Option<&Glossary>,
        series_context: Option<&SeriesContextFile>,
    ) -> TranslationResultError<TranslationResult> {
        let total_started = Instant::now();
        let model_summary = self.backend.model_summary();
        let caps = self.backend.capabilities();
        let prompt_version = compute_prompt_version(
            self.prompt_family,
            self.config.profile,
            self.config.custom_profile_instructions.as_deref(),
        );
        let glossary_identity = glossary.map(Glossary::identity_sha256);

        let page_source_lang = if self.config.source_language != TranslationLanguage::Auto {
            self.config.source_language
        } else {
            TranslationLanguage::parse_loose(&ocr.language.effective)
                .unwrap_or(TranslationLanguage::Auto)
        };

        // Order regions deterministically by Task 004/006 reading order without losing any region.
        let mut ordered: Vec<&OcrInputRegion> = ocr.regions.iter().collect();
        ordered.sort_by(
            |a, b| match (a.reading_order_index, b.reading_order_index) {
                (Some(oa), Some(ob)) => oa
                    .cmp(&ob)
                    .then_with(|| a.ocr_region_id.cmp(&b.ocr_region_id)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.ocr_region_id.cmp(&b.ocr_region_id),
            },
        );

        // Pre-collect normalized, non-silence recognized dialogues for bounded sliding-window context.
        let recognized_texts: Vec<(String, String)> = ordered
            .iter()
            .filter(|r| {
                r.status == "recognized"
                    && !r.normalized_text.trim().is_empty()
                    && !is_punctuation_only_silence(&r.normalized_text)
            })
            .map(|r| {
                let rlang = resolve_region_language(r, page_source_lang);
                (
                    r.ocr_region_id.clone(),
                    prepare_source_for_translation(&r.normalized_text, rlang),
                )
            })
            .collect();

        let mut stats = TranslationStatistics {
            total_input_regions: ordered.len(),
            ..TranslationStatistics::default()
        };
        let mut timing = TranslationTimingMs {
            runtime_startup_ms: self.startup_ms,
            ..TranslationTimingMs::default()
        };

        // Optional structured batch pre-pass ONLY when explicitly enabled AND supported by model.
        let mut precomputed_batch_map: std::collections::HashMap<String, (String, TokenUsage)> =
            std::collections::HashMap::new();
        if self.config.enable_batching
            && caps.supports_structured_output
            && caps.supports_batch_translation
            && recognized_texts.len() >= 2
        {
            for chunk in recognized_texts.chunks(self.config.max_batch_regions) {
                if self.cancel_flag.load(Ordering::Relaxed) {
                    return Err(TranslationError::Cancelled);
                }
                let batch_ctx =
                    build_batch_context(chunk, page_source_lang, glossary, series_context);
                let built = build_structured_batch_prompt(
                    chunk,
                    page_source_lang,
                    self.config.target_language,
                    self.config.profile,
                    self.config.custom_profile_instructions.as_deref(),
                    &batch_ctx,
                    self.config.generation.max_output_tokens,
                );
                let req = BackendRequest {
                    messages: build_messages(&built),
                    generation: {
                        let mut g = self.config.generation.clone();
                        g.max_output_tokens = built.recommended_max_output_tokens;
                        g
                    },
                    json_schema: Some(batch_translation_json_schema()),
                    disable_thinking: true,
                };
                if let Ok(resp) = self.backend.complete(&req) {
                    timing.inference_ms += resp.elapsed_ms;
                    let expected_ids: Vec<String> =
                        chunk.iter().map(|(id, _)| id.clone()).collect();
                    match parse_and_validate_batch_response(&resp.content, &expected_ids) {
                        Ok(validated) => {
                            let per_item_tokens = TokenUsage {
                                prompt_tokens: resp.token_usage.prompt_tokens
                                    / chunk.len().max(1) as u64,
                                completion_tokens: resp.token_usage.completion_tokens
                                    / chunk.len().max(1) as u64,
                                total_tokens: resp.token_usage.total_tokens
                                    / chunk.len().max(1) as u64,
                            };
                            for (id, txt) in validated.translations {
                                precomputed_batch_map.insert(id, (txt, per_item_tokens));
                            }
                            stats.missing_region_errors += validated.missing_ids.len();
                        }
                        Err(err) => {
                            warn!(error = %err, "Structured batch validation failed; falling back to single-region mode");
                        }
                    }
                }
            }
        }

        let mut units = Vec::with_capacity(ordered.len());
        let mut tr_counter = 0usize;

        for region in &ordered {
            if self.cancel_flag.load(Ordering::Relaxed) {
                return Err(TranslationError::Cancelled);
            }
            tr_counter += 1;
            let tr_id = format!("translation-{tr_counter:04}");
            let reg_lang = resolve_region_language(region, page_source_lang);
            let ocr_flagged = region.quality.as_ref().is_some_and(|q| q.requires_review);
            let raw_effective = if region.normalized_text.trim().is_empty() {
                region.raw_text.clone()
            } else {
                region.normalized_text.clone()
            };

            // Status policies (Phase K): never invent source text for failed/empty/skipped OCR!
            if region.status == "skipped" {
                stats.skipped_regions += 1;
                units.push(build_skipped_unit(
                    tr_id,
                    region,
                    reg_lang,
                    self.config.target_language,
                    &model_summary,
                    &prompt_version,
                    self.config.profile,
                    "upstream OCR region was skipped (e.g. Bubble container or policy)",
                ));
                continue;
            }
            if region.status == "failed" {
                stats.failed_regions += 1;
                units.push(build_failed_unit(
                    tr_id,
                    region,
                    reg_lang,
                    self.config.target_language,
                    &model_summary,
                    &prompt_version,
                    self.config.profile,
                    TranslationReviewReason::SuspiciousOcr,
                    region.error.clone().unwrap_or_else(|| {
                        "upstream OCR failed; refusing to invent source text".to_owned()
                    }),
                ));
                continue;
            }
            if raw_effective.trim().is_empty() {
                stats.skipped_regions += 1;
                units.push(build_skipped_unit(
                    tr_id,
                    region,
                    reg_lang,
                    self.config.target_language,
                    &model_summary,
                    &prompt_version,
                    self.config.profile,
                    "empty OCR source text",
                ));
                continue;
            }
            if is_punctuation_only_silence(&raw_effective) {
                stats.skipped_regions += 1;
                units.push(build_skipped_unit(
                    tr_id,
                    region,
                    reg_lang,
                    self.config.target_language,
                    &model_summary,
                    &prompt_version,
                    self.config.profile,
                    "punctuation-only silence bubble preserved (no translation required)",
                ));
                continue;
            }
            if region.source_class == "free_text" && is_credits_url_or_noise(&raw_effective) {
                stats.skipped_regions += 1;
                units.push(build_skipped_unit(
                    tr_id,
                    region,
                    reg_lang,
                    self.config.target_language,
                    &model_summary,
                    &prompt_version,
                    self.config.profile,
                    "credits/URL or isolated noise FreeText preserved (no translation required)",
                ));
                continue;
            }
            let effective_source = prepare_source_for_translation(&raw_effective, reg_lang);
            if ocr_flagged && self.config.low_quality_ocr_policy == LowQualityOcrPolicy::Skip {
                stats.skipped_regions += 1;
                units.push(build_skipped_unit(
                    tr_id,
                    region,
                    reg_lang,
                    self.config.target_language,
                    &model_summary,
                    &prompt_version,
                    self.config.profile,
                    "skipped due to low-quality OCR review flag (policy=skip)",
                ));
                continue;
            }

            let unit_started = Instant::now();

            // Build bounded context & matched glossary for this specific region.
            let t_ctx = Instant::now();
            let ctx_slice = build_region_context(
                region,
                &effective_source,
                reg_lang,
                &recognized_texts,
                self.config.context_prev_regions,
                self.config.context_next_regions,
                glossary,
                series_context,
            );
            let ctx_sig = compute_context_signature(&ctx_slice);
            timing.context_and_glossary_ms += t_ctx.elapsed().as_secs_f64() * 1000.0;

            let matched_terms: Vec<String> = ctx_slice
                .glossary_entries
                .iter()
                .map(|g| format!("{} => {}", g.source, g.target))
                .collect();

            // Context-sensitive cache lookup.
            let cache_key = compute_cache_key(&CacheKeyInputs {
                source_text: &effective_source,
                source_language: reg_lang,
                target_language: self.config.target_language,
                model_id: &model_summary.id,
                model_revision: &model_summary.revision,
                prompt_version: &prompt_version,
                generation: &self.config.generation,
                profile: self.config.profile,
                glossary_identity: glossary_identity.as_deref(),
                context_signature: &ctx_sig,
                editor_model_id: if self.config.enable_editor_pass {
                    Some(
                        self.config
                            .editor_model_id
                            .as_deref()
                            .unwrap_or(&model_summary.id),
                    )
                } else {
                    None
                },
            });

            let t_cache = Instant::now();
            let cached_entry = self.cache.as_mut().and_then(|c| c.get(&cache_key).cloned());
            timing.cache_lookup_ms += t_cache.elapsed().as_secs_f64() * 1000.0;

            if let Some(hit) = cached_entry {
                stats.cache_hits += 1;
                stats.translated_regions += 1;
                let quality = evaluate_translation_quality(
                    &effective_source,
                    &hit.final_translation,
                    reg_lang,
                    self.config.target_language,
                    self.config.profile,
                    &ctx_slice.glossary_entries,
                    Some("stop"),
                    ocr_flagged,
                );
                if quality.requires_review {
                    stats.review_required_regions += 1;
                }
                units.push(TranslationUnit {
                    translation_id: tr_id,
                    source_ocr_id: region.ocr_region_id.clone(),
                    source_detection_id: region.source_detection_id.clone(),
                    source_segmentation_id: region.source_segmentation_id.clone(),
                    parent_bubble_id: region.parent_bubble_id.clone(),
                    reading_order: region.reading_order_index,
                    source_language: reg_lang,
                    target_language: self.config.target_language,
                    raw_source_text: region.raw_text.clone(),
                    effective_source_text: effective_source,
                    raw_translation: Some(hit.raw_translation),
                    edited_translation: hit.edited_translation,
                    translated_text: Some(hit.final_translation),
                    compact_candidate: None,
                    status: if quality.requires_review {
                        TranslationUnitStatus::ReviewRequired
                    } else {
                        TranslationUnitStatus::Success
                    },
                    requires_review: quality.requires_review,
                    model_id: model_summary.id.clone(),
                    model_revision: model_summary.revision.clone(),
                    prompt_version: prompt_version.clone(),
                    profile: self.config.profile,
                    context_region_ids: ctx_slice.context_region_ids,
                    matched_glossary_terms: matched_terms,
                    quality,
                    cache_hit: true,
                    retry_history: Vec::new(),
                    token_usage: hit.token_usage,
                    processing_ms: unit_started.elapsed().as_secs_f64() * 1000.0,
                    skip_reason: None,
                    error: None,
                });
                continue;
            }
            stats.cache_misses += 1;

            // Check if a validated structured-batch translation already succeeded for this ID; else run single-region.
            let initial_attempt: TranslationResultError<(String, Option<String>, TokenUsage)> =
                if let Some((batch_txt, batch_usage)) =
                    precomputed_batch_map.remove(&region.ocr_region_id)
                {
                    Ok((batch_txt, Some("stop".to_owned()), batch_usage))
                } else {
                    self.run_single_region_call(
                        &effective_source,
                        reg_lang,
                        &ctx_slice,
                        self.config.generation.clone(),
                        &mut timing,
                    )
                };

            let (mut best_text, mut best_quality, mut unit_tokens, mut retry_history) =
                match initial_attempt {
                    Ok((txt, finish_reason, usage)) => {
                        let t_val = Instant::now();
                        let q = evaluate_translation_quality(
                            &effective_source,
                            &txt,
                            reg_lang,
                            self.config.target_language,
                            self.config.profile,
                            &ctx_slice.glossary_entries,
                            finish_reason.as_deref(),
                            ocr_flagged,
                        );
                        timing.validation_ms += t_val.elapsed().as_secs_f64() * 1000.0;
                        (txt, q, usage, Vec::new())
                    }
                    Err(err) => {
                        stats.failed_regions += 1;
                        units.push(build_failed_unit(
                            tr_id,
                            region,
                            reg_lang,
                            self.config.target_language,
                            &model_summary,
                            &prompt_version,
                            self.config.profile,
                            TranslationReviewReason::ModelInferenceFailed,
                            err.to_string(),
                        ));
                        continue;
                    }
                };

            // Controlled retries (Phase V): bounded by `max_retries_per_unit`, only on actionable quality issues.
            if needs_retry(&best_quality) && self.config.max_retries_per_unit > 0 {
                for attempt in 1..=self.config.max_retries_per_unit {
                    if self.cancel_flag.load(Ordering::Relaxed) {
                        return Err(TranslationError::Cancelled);
                    }
                    let (strategy, retry_ctx, retry_gen) = plan_retry_attempt(
                        attempt,
                        &best_quality,
                        &ctx_slice,
                        &self.config.generation,
                    );
                    let triggers = best_quality.review_reasons.clone();
                    stats.retries_executed += 1;

                    match self.run_single_region_call(
                        &effective_source,
                        reg_lang,
                        &retry_ctx,
                        retry_gen,
                        &mut timing,
                    ) {
                        Ok((cand_txt, cand_finish, cand_usage)) => {
                            unit_tokens.prompt_tokens += cand_usage.prompt_tokens;
                            unit_tokens.completion_tokens += cand_usage.completion_tokens;
                            unit_tokens.total_tokens += cand_usage.total_tokens;

                            let cand_q = evaluate_translation_quality(
                                &effective_source,
                                &cand_txt,
                                reg_lang,
                                self.config.target_language,
                                self.config.profile,
                                &ctx_slice.glossary_entries,
                                cand_finish.as_deref(),
                                ocr_flagged,
                            );
                            let improved = prefer_translation_b(&best_quality, &cand_q);
                            retry_history.push(RetryRecord {
                                attempt,
                                strategy: strategy.to_owned(),
                                trigger_reasons: triggers,
                                succeeded: improved,
                            });
                            if improved {
                                best_text = cand_txt;
                                best_quality = cand_q;
                                if !needs_retry(&best_quality) {
                                    break;
                                }
                            }
                        }
                        Err(_) => {
                            retry_history.push(RetryRecord {
                                attempt,
                                strategy: strategy.to_owned(),
                                trigger_reasons: triggers,
                                succeeded: false,
                            });
                        }
                    }
                }
            }

            // Optional source-aware second-pass AI editing (same session if capable; never blindly overwrites primary!).
            let mut edited_text: Option<String> = None;
            let mut final_text = best_text.clone();
            if self.config.enable_editor_pass
                && self.config.editor_model_id.is_none()
                && caps.supports_editing
                && !best_text.is_empty()
            {
                let t_ed = Instant::now();
                let ed_prompt = build_editing_prompt(
                    &effective_source,
                    &best_text,
                    reg_lang,
                    self.config.target_language,
                    self.config.profile,
                    self.config.custom_profile_instructions.as_deref(),
                    &ctx_slice.glossary_entries,
                    self.config.generation.max_output_tokens,
                );
                let ed_req = BackendRequest {
                    messages: build_messages(&ed_prompt),
                    generation: {
                        let mut g = self.config.generation.clone();
                        g.temperature = g.temperature.min(0.4);
                        g.max_output_tokens = ed_prompt.recommended_max_output_tokens;
                        g
                    },
                    json_schema: None,
                    disable_thinking: true,
                };
                if let Ok(ed_resp) = self.backend.complete(&ed_req) {
                    stats.editor_passes_executed += 1;
                    unit_tokens.prompt_tokens += ed_resp.token_usage.prompt_tokens;
                    unit_tokens.completion_tokens += ed_resp.token_usage.completion_tokens;
                    unit_tokens.total_tokens += ed_resp.token_usage.total_tokens;
                    let candidate = normalize_turkish_output(&ed_resp.content);
                    let ed_q = evaluate_translation_quality(
                        &effective_source,
                        &candidate,
                        reg_lang,
                        self.config.target_language,
                        self.config.profile,
                        &ctx_slice.glossary_entries,
                        ed_resp.finish_reason.as_deref(),
                        ocr_flagged,
                    );
                    edited_text = Some(candidate.clone());
                    // Accept edited output ONLY if it does not degrade quality (numbers/glossary/meaning)!
                    if !prefer_translation_b(&ed_q, &best_quality) && !candidate.is_empty() {
                        final_text = candidate;
                        best_quality = ed_q;
                    } else {
                        best_quality
                            .review_reasons
                            .push(TranslationReviewReason::EditorDegradedOutput);
                        best_quality.review_reasons.sort();
                        best_quality.review_reasons.dedup();
                        best_quality.requires_review = true;
                    }
                }
                timing.editing_ms += t_ed.elapsed().as_secs_f64() * 1000.0;
            }

            // Update aggregate quality & token counters.
            stats.translated_regions += 1;
            if best_quality.requires_review {
                stats.review_required_regions += 1;
            }
            if !best_quality.numbers_preserved {
                stats.number_mismatches += 1;
            }
            if !best_quality.locked_terms_missing.is_empty() {
                stats.glossary_mismatches += 1;
            }
            stats.total_tokens.prompt_tokens += unit_tokens.prompt_tokens;
            stats.total_tokens.completion_tokens += unit_tokens.completion_tokens;
            stats.total_tokens.total_tokens += unit_tokens.total_tokens;

            // Insert into cache ONLY if completely clean (never cache failed, truncated, or review-flagged!).
            if !best_quality.requires_review
                && !best_quality.truncated
                && let Some(ref mut cache) = self.cache
            {
                cache.insert(
                    cache_key,
                    CachedTranslationEntry {
                        raw_translation: best_text.clone(),
                        edited_translation: edited_text.clone(),
                        final_translation: final_text.clone(),
                        token_usage: unit_tokens,
                        stored_unix_secs: 0,
                    },
                );
            }

            units.push(TranslationUnit {
                translation_id: tr_id,
                source_ocr_id: region.ocr_region_id.clone(),
                source_detection_id: region.source_detection_id.clone(),
                source_segmentation_id: region.source_segmentation_id.clone(),
                parent_bubble_id: region.parent_bubble_id.clone(),
                reading_order: region.reading_order_index,
                source_language: reg_lang,
                target_language: self.config.target_language,
                raw_source_text: region.raw_text.clone(),
                effective_source_text: effective_source,
                raw_translation: Some(best_text),
                edited_translation: edited_text,
                translated_text: Some(final_text),
                compact_candidate: None,
                status: if best_quality.requires_review {
                    TranslationUnitStatus::ReviewRequired
                } else {
                    TranslationUnitStatus::Success
                },
                requires_review: best_quality.requires_review,
                model_id: model_summary.id.clone(),
                model_revision: model_summary.revision.clone(),
                prompt_version: prompt_version.clone(),
                profile: self.config.profile,
                context_region_ids: ctx_slice.context_region_ids,
                matched_glossary_terms: matched_terms,
                quality: best_quality,
                cache_hit: false,
                retry_history,
                token_usage: unit_tokens,
                processing_ms: unit_started.elapsed().as_secs_f64() * 1000.0,
                skip_reason: None,
                error: None,
            });
        }

        // Optional controlled model-switch second-pass editor when a separate `editor_model_id` was configured.
        let mut editor_model_summary: Option<TranslationModelSummary> = None;
        if self.config.enable_editor_pass
            && let Some(ed_id) = self.config.editor_model_id.clone()
            && let (Some(reg), Some(stor)) = (self.registry.clone(), self.storage.clone())
        {
            let t_ed = Instant::now();
            if let Ok(ed_manifest) = reg.get(&ed_id).cloned()
                && let Ok(mut ed_backend) = LocalLlamaCppBackend::start(
                    &ed_manifest,
                    &stor,
                    self.config.runtime.clone(),
                    self.config.device,
                    Arc::clone(&self.cancel_flag),
                )
            {
                editor_model_summary = Some(ed_backend.model_summary());
                for unit in &mut units {
                    if let Some(ref draft) = unit.raw_translation
                        && !draft.is_empty()
                    {
                        let matched = glossary
                            .map(|g| {
                                g.match_relevant(
                                    &unit.effective_source_text,
                                    unit.source_language,
                                    12,
                                )
                            })
                            .unwrap_or_default();
                        let ed_prompt = build_editing_prompt(
                            &unit.effective_source_text,
                            draft,
                            unit.source_language,
                            unit.target_language,
                            self.config.profile,
                            self.config.custom_profile_instructions.as_deref(),
                            &matched,
                            self.config.generation.max_output_tokens,
                        );
                        let ed_req = BackendRequest {
                            messages: build_messages(&ed_prompt),
                            generation: {
                                let mut g = self.config.generation.clone();
                                g.temperature = 0.3;
                                g.max_output_tokens = ed_prompt.recommended_max_output_tokens;
                                g
                            },
                            json_schema: None,
                            disable_thinking: true,
                        };
                        if let Ok(ed_resp) = ed_backend.complete(&ed_req) {
                            stats.editor_passes_executed += 1;
                            let cand = normalize_turkish_output(&ed_resp.content);
                            let ed_q = evaluate_translation_quality(
                                &unit.effective_source_text,
                                &cand,
                                unit.source_language,
                                unit.target_language,
                                self.config.profile,
                                &matched,
                                ed_resp.finish_reason.as_deref(),
                                unit.quality
                                    .review_reasons
                                    .contains(&TranslationReviewReason::SuspiciousOcr),
                            );
                            unit.edited_translation = Some(cand.clone());
                            if !prefer_translation_b(&ed_q, &unit.quality) && !cand.is_empty() {
                                unit.translated_text = Some(cand);
                                unit.quality = ed_q;
                                unit.requires_review = unit.quality.requires_review;
                            }
                        }
                    }
                }
                ed_backend.shutdown();
            }
            timing.editing_ms += t_ed.elapsed().as_secs_f64() * 1000.0;
        }

        if let Some(ref mut cache) = self.cache {
            let _ = cache.flush();
        }

        timing.total_ms = total_started.elapsed().as_secs_f64() * 1000.0;

        Ok(TranslationResult {
            schema_version: TRANSLATION_SCHEMA_VERSION,
            source: Some(TranslationSourceRef {
                image_width: ocr.image.width,
                image_height: ocr.image.height,
                image_fingerprint_sha256: ocr.image.image_fingerprint_sha256.clone(),
                ocr_schema_version: ocr.schema_version,
            }),
            source_language: page_source_lang,
            target_language: self.config.target_language,
            preset: self.config.preset,
            profile: self.config.profile,
            prompt_version,
            glossary_identity,
            generation_settings: self.config.generation.clone(),
            model: model_summary,
            editor_model: editor_model_summary,
            statistics: stats,
            timing_ms: timing,
            regions: units,
        })
    }

    fn run_single_region_call(
        &mut self,
        source_text: &str,
        source_lang: TranslationLanguage,
        ctx_slice: &TranslationContextSlice,
        mut generation: crate::config::GenerationSettings,
        timing: &mut TranslationTimingMs,
    ) -> TranslationResultError<(String, Option<String>, TokenUsage)> {
        // For specialized NMT models (Hy-MT3) translating a split-sentence continuation across
        // two English/Latin speech bubbles (e.g. "Then I'll..." -> "Go buy a whole bunch!"),
        // translating the ellipsis-joined sentence preserves grammatical person and tense
        // ("O zaman... gidip bir sürü alacağım!") without turning the 2nd bubble into an imperative.
        if self.prompt_family == PromptModelFamily::HyMt3
            && matches!(
                source_lang,
                TranslationLanguage::English | TranslationLanguage::Auto
            )
            && let Some((ref prev_line, _)) = ctx_slice.continuation_from_previous
            && (prev_line.trim_end().ends_with("...") || prev_line.trim_end().ends_with('…'))
        {
            let cur_trim = source_text.trim();
            let cont_cur =
                if cur_trim.starts_with("I ") || cur_trim.starts_with("I'") || !cur_trim.is_ascii()
                {
                    cur_trim.to_owned()
                } else {
                    let mut chs = cur_trim.chars();
                    match chs.next() {
                        Some(first) => format!("{}{}", first.to_ascii_lowercase(), chs.as_str()),
                        None => String::new(),
                    }
                };
            if !cont_cur.is_empty() {
                let joined_src = format!("{} {cont_cur}", prev_line.trim());
                let mut joined_ctx = ctx_slice.clone();
                joined_ctx.continuation_from_previous = None;
                joined_ctx.previous_dialogues.pop();
                let built = build_single_region_prompt(
                    self.prompt_family,
                    &joined_src,
                    source_lang,
                    self.config.target_language,
                    self.config.profile,
                    self.config.custom_profile_instructions.as_deref(),
                    &joined_ctx,
                    self.config.runtime.context_size as usize,
                    generation.max_output_tokens,
                );
                let mut g = generation.clone();
                g.max_output_tokens = built.recommended_max_output_tokens;
                let req = BackendRequest {
                    messages: build_messages(&built),
                    generation: g,
                    json_schema: None,
                    disable_thinking: false,
                };
                if let Ok(resp) = self.backend.complete(&req) {
                    timing.inference_ms += resp.elapsed_ms;
                    let norm_joined = normalize_turkish_output(&resp.content);
                    if let Some(tail) = extract_continuation_tail(&norm_joined) {
                        return Ok((tail, resp.finish_reason, resp.token_usage));
                    }
                }
            }
        }

        let built = build_single_region_prompt(
            self.prompt_family,
            source_text,
            source_lang,
            self.config.target_language,
            self.config.profile,
            self.config.custom_profile_instructions.as_deref(),
            ctx_slice,
            self.config.runtime.context_size as usize,
            generation.max_output_tokens,
        );

        // Verify live token count when supported by llama-server so we never silently overflow context.
        if let Some(real_tokens) = self.backend.count_tokens(&built.user_message) {
            let limit = self.config.runtime.context_size as usize;
            if real_tokens + 64 >= limit {
                return Err(TranslationError::ContextOverflow {
                    estimated_tokens: real_tokens,
                    context_limit: limit,
                    detail: "source text alone exceeds active runtime context_size".to_owned(),
                });
            }
        }

        generation.max_output_tokens = built.recommended_max_output_tokens;
        let req = BackendRequest {
            messages: build_messages(&built),
            generation,
            json_schema: None,
            disable_thinking: self.prompt_family == PromptModelFamily::GeneralInstruction,
        };
        let resp: BackendResponse = self.backend.complete(&req)?;
        timing.inference_ms += resp.elapsed_ms;
        let norm = normalize_turkish_output(&resp.content);
        Ok((norm, resp.finish_reason, resp.token_usage))
    }
}

fn build_messages(built: &crate::prompt::BuiltPrompt) -> Vec<ChatMessage> {
    let mut msgs = Vec::with_capacity(2);
    if let Some(ref sys) = built.system_message {
        msgs.push(ChatMessage {
            role: "system".to_owned(),
            content: sys.clone(),
        });
    }
    msgs.push(ChatMessage {
        role: "user".to_owned(),
        content: built.user_message.clone(),
    });
    msgs
}

fn resolve_region_language(
    region: &OcrInputRegion,
    page_fallback: TranslationLanguage,
) -> TranslationLanguage {
    if page_fallback != TranslationLanguage::Auto {
        return page_fallback;
    }
    TranslationLanguage::parse_loose(&region.effective_language)
        .filter(|&l| l != TranslationLanguage::Auto)
        .unwrap_or(page_fallback)
}

#[allow(clippy::too_many_arguments)]
fn build_region_context(
    region: &OcrInputRegion,
    effective_source: &str,
    source_lang: TranslationLanguage,
    recognized_texts: &[(String, String)],
    prev_n: usize,
    next_n: usize,
    glossary: Option<&Glossary>,
    series_context: Option<&SeriesContextFile>,
) -> TranslationContextSlice {
    let mut slice = TranslationContextSlice::default();

    if let Some(pos) = recognized_texts
        .iter()
        .position(|(id, _)| id == &region.ocr_region_id)
    {
        let start = pos.saturating_sub(prev_n);
        for (id, txt) in &recognized_texts[start..pos] {
            slice.previous_dialogues.push(txt.clone());
            slice.context_region_ids.push(id.clone());
        }
        let end = (pos + 1 + next_n).min(recognized_texts.len());
        for (id, txt) in &recognized_texts[(pos + 1)..end] {
            slice.following_dialogues.push(txt.clone());
            slice.context_region_ids.push(id.clone());
        }
    }

    // Detect split-sentence continuation when the immediately preceding bubble ends with
    // ellipsis (`...` / `…`) or an unfinished dash (`--` / `—`), e.g. "Then I'll..." -> "Go buy a whole bunch!".
    if let Some(prev) = slice.previous_dialogues.last() {
        let ptrim = prev.trim();
        let ends_incomplete = ptrim.ends_with("...")
            || ptrim.ends_with('…')
            || ptrim.ends_with("--")
            || ptrim.ends_with('—');
        if ends_incomplete && !effective_source.trim().is_empty() {
            let stem = ptrim.trim_end_matches(['.', '…', '-', '—', ' ']);
            let cur_trim = effective_source.trim();
            let cont_cur =
                if cur_trim.starts_with("I ") || cur_trim.starts_with("I'") || !cur_trim.is_ascii()
                {
                    cur_trim.to_owned()
                } else {
                    let mut chs = cur_trim.chars();
                    match chs.next() {
                        Some(first) => format!("{}{}", first.to_ascii_lowercase(), chs.as_str()),
                        None => String::new(),
                    }
                };
            if !stem.is_empty() && !cont_cur.is_empty() {
                let sep = if matches!(
                    source_lang,
                    TranslationLanguage::Japanese
                        | TranslationLanguage::ChineseSimplified
                        | TranslationLanguage::ChineseTraditional
                ) {
                    ""
                } else {
                    " "
                };
                slice.continuation_from_previous =
                    Some((ptrim.to_owned(), format!("{stem}{sep}{cont_cur}")));
            }
        }
    }

    if let Some(sc) = series_context {
        if slice.previous_dialogues.is_empty() && !sc.previous_page_dialogues.is_empty() {
            let take_from = sc.previous_page_dialogues.len().saturating_sub(prev_n);
            slice
                .previous_dialogues
                .extend(sc.previous_page_dialogues[take_from..].iter().cloned());
        }
        slice.chapter_summary = sc.chapter_summary.clone();
        slice.series_notes = sc.series_notes.clone();
        slice.character_notes = sc.character_notes.clone();
    }

    if let Some(g) = glossary {
        // Match glossary strictly against the active region's source text so locked-term QC
        // never demands terms that appeared only in preceding sliding-window context bubbles.
        slice.glossary_entries = g.match_relevant(effective_source, source_lang, 16);
    }

    slice
}

fn build_batch_context(
    chunk: &[(String, String)],
    source_lang: TranslationLanguage,
    glossary: Option<&Glossary>,
    series_context: Option<&SeriesContextFile>,
) -> TranslationContextSlice {
    let mut slice = TranslationContextSlice::default();
    if let Some(sc) = series_context {
        slice.chapter_summary = sc.chapter_summary.clone();
        slice.series_notes = sc.series_notes.clone();
        slice.character_notes = sc.character_notes.clone();
    }
    if let Some(g) = glossary {
        let combined: String = chunk
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        slice.glossary_entries = g.match_relevant(&combined, source_lang, 20);
    }
    slice
}

fn compute_context_signature(ctx: &TranslationContextSlice) -> String {
    let mut h = Sha256::new();
    for p in &ctx.previous_dialogues {
        h.update(b"P:");
        h.update(p.as_bytes());
        h.update(b"\n");
    }
    if let Some((ref prev, ref comb)) = ctx.continuation_from_previous {
        h.update(b"C:");
        h.update(prev.as_bytes());
        h.update(b"=>");
        h.update(comb.as_bytes());
        h.update(b"\n");
    }
    for n in &ctx.following_dialogues {
        h.update(b"N:");
        h.update(n.as_bytes());
        h.update(b"\n");
    }
    if let Some(ref s) = ctx.chapter_summary {
        h.update(b"S:");
        h.update(s.as_bytes());
    }
    if let Some(ref n) = ctx.series_notes {
        h.update(b"R:");
        h.update(n.as_bytes());
    }
    for g in &ctx.glossary_entries {
        h.update(b"G:");
        h.update(g.source.as_bytes());
        h.update(b"=>");
        h.update(g.target.as_bytes());
    }
    ruhmanga_models::bytes_to_lower_hex(&h.finalize())
}

fn needs_retry(q: &TranslationQualityReport) -> bool {
    q.review_reasons.iter().any(|r| {
        matches!(
            r,
            TranslationReviewReason::EmptyTranslation
                | TranslationReviewReason::WrongLanguage
                | TranslationReviewReason::UntranslatedSource
                | TranslationReviewReason::TruncatedOutput
                | TranslationReviewReason::TerminologyMismatch
                | TranslationReviewReason::NumberMismatch
                | TranslationReviewReason::PlaceholderMismatch
                | TranslationReviewReason::RepeatedOutput
                | TranslationReviewReason::UnexpectedExplanation
        )
    })
}

fn plan_retry_attempt(
    attempt: usize,
    q: &TranslationQualityReport,
    base_ctx: &TranslationContextSlice,
    base_gen: &crate::config::GenerationSettings,
) -> (
    &'static str,
    TranslationContextSlice,
    crate::config::GenerationSettings,
) {
    let mut gen_cfg = base_gen.clone();
    let mut ctx = base_ctx.clone();

    if q.truncated {
        gen_cfg.max_output_tokens = gen_cfg.max_output_tokens.saturating_mul(2).min(4096);
        gen_cfg.temperature = (gen_cfg.temperature * 0.7).max(0.2);
        return ("expand_output_budget", ctx, gen_cfg);
    }
    if attempt == 1 {
        // Lower temperature for higher fidelity on terminology/number/language errors.
        gen_cfg.temperature = 0.2;
        gen_cfg.repetition_penalty = (gen_cfg.repetition_penalty + 0.05).min(1.2);
        ("lower_temperature_high_fidelity", ctx, gen_cfg)
    } else {
        // Second retry strips noisy extra dialogue context while keeping locked glossary terms.
        ctx.previous_dialogues.clear();
        ctx.following_dialogues.clear();
        gen_cfg.temperature = 0.1;
        gen_cfg.repetition_penalty = 1.12;
        ("reduced_context_deterministic", ctx, gen_cfg)
    }
}

fn batch_translation_json_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "translations": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "text": { "type": "string" }
                    },
                    "required": ["id", "text"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["translations"],
        "additionalProperties": false
    })
}

#[allow(clippy::too_many_arguments)]
fn build_skipped_unit(
    tr_id: String,
    region: &OcrInputRegion,
    source_language: TranslationLanguage,
    target_language: TranslationLanguage,
    model: &TranslationModelSummary,
    prompt_version: &str,
    profile: crate::config::TranslationProfile,
    reason: &str,
) -> TranslationUnit {
    TranslationUnit {
        translation_id: tr_id,
        source_ocr_id: region.ocr_region_id.clone(),
        source_detection_id: region.source_detection_id.clone(),
        source_segmentation_id: region.source_segmentation_id.clone(),
        parent_bubble_id: region.parent_bubble_id.clone(),
        reading_order: region.reading_order_index,
        source_language,
        target_language,
        raw_source_text: region.raw_text.clone(),
        effective_source_text: region.normalized_text.clone(),
        raw_translation: None,
        edited_translation: None,
        translated_text: None,
        compact_candidate: None,
        status: TranslationUnitStatus::Skipped,
        requires_review: false,
        model_id: model.id.clone(),
        model_revision: model.revision.clone(),
        prompt_version: prompt_version.to_owned(),
        profile,
        context_region_ids: Vec::new(),
        matched_glossary_terms: Vec::new(),
        quality: TranslationQualityReport::default(),
        cache_hit: false,
        retry_history: Vec::new(),
        token_usage: TokenUsage::default(),
        processing_ms: 0.0,
        skip_reason: Some(reason.to_owned()),
        error: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_failed_unit(
    tr_id: String,
    region: &OcrInputRegion,
    source_language: TranslationLanguage,
    target_language: TranslationLanguage,
    model: &TranslationModelSummary,
    prompt_version: &str,
    profile: crate::config::TranslationProfile,
    review_reason: TranslationReviewReason,
    error_detail: String,
) -> TranslationUnit {
    TranslationUnit {
        translation_id: tr_id,
        source_ocr_id: region.ocr_region_id.clone(),
        source_detection_id: region.source_detection_id.clone(),
        source_segmentation_id: region.source_segmentation_id.clone(),
        parent_bubble_id: region.parent_bubble_id.clone(),
        reading_order: region.reading_order_index,
        source_language,
        target_language,
        raw_source_text: region.raw_text.clone(),
        effective_source_text: region.normalized_text.clone(),
        raw_translation: None,
        edited_translation: None,
        translated_text: None,
        compact_candidate: None,
        status: TranslationUnitStatus::Failed,
        requires_review: true,
        model_id: model.id.clone(),
        model_revision: model.revision.clone(),
        prompt_version: prompt_version.to_owned(),
        profile,
        context_region_ids: Vec::new(),
        matched_glossary_terms: Vec::new(),
        quality: TranslationQualityReport {
            requires_review: true,
            review_reasons: vec![review_reason],
            ready_for_downstream_typesetting: false,
            ..TranslationQualityReport::default()
        },
        cache_hit: false,
        retry_history: Vec::new(),
        token_usage: TokenUsage::default(),
        processing_ms: 0.0,
        skip_reason: None,
        error: Some(error_detail),
    }
}
