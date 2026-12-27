//! Reusable RT-DETR-v2 detection engine combining model verification, ONNX Runtime
//! session reuse, smart tiled inference, deduplication, bubble association, and reading order.

use std::time::{Duration, Instant};

use ruhmanga_image::{
    ImageBuffer, ImageLimits, ImageSize, PixelFormat, TileConfig, TilePlan, TilingMode,
};
use ruhmanga_inference::{
    InferenceSession, RuntimeConfig, SessionConfig, TensorInput, initialize_runtime,
};
use ruhmanga_models::{ModelManifest, ModelStorage, bytes_to_lower_hex};
use sha2::{Digest, Sha256};
use tracing::info;

use crate::association::associate_text_to_bubbles;
use crate::config::{DetectionConfig, DetectionTileMode};
use crate::deduplication::deduplicate_cross_tile;
use crate::error::DetectionResultError;
use crate::postprocessing::{CandidateDetection, InternalTileEdges, decode_rtdetr_outputs};
use crate::preprocessing::{RTDETR_INPUT_SIZE, prepare_rtdetr_input};
use crate::reading_order::assign_reading_order;
use crate::types::{
    DETECTION_SCHEMA_VERSION, DetectionClass, DetectionRegion, DetectionResult,
    DetectionStatistics, DetectionTimingMs, ExecutionSummary, ImageRefSummary, ModelRefSummary,
    TileRegionRecord,
};

/// Reusable RT-DETR-v2 ONNX detector session.
///
/// Loads the verified local model once and reuses the same ONNX Runtime session
/// across multiple tiles and multiple pages without reloading or re-hashing.
#[derive(Debug)]
pub struct RtdetrDetector {
    session: InferenceSession,
    manifest: ModelManifest,
    config: DetectionConfig,
    verification_duration: Duration,
    session_load_duration: Duration,
}

impl RtdetrDetector {
    /// Verifies the local model in `storage` (offline; never downloads) and initializes
    /// a reusable ONNX Runtime session according to `config`.
    pub fn load(
        manifest: &ModelManifest,
        storage: &ModelStorage,
        runtime_config: &RuntimeConfig,
        config: DetectionConfig,
    ) -> DetectionResultError<Self> {
        config.validate()?;

        let ver_start = Instant::now();
        let primary_path = storage.resolve_verified_primary_path(manifest)?;
        let verification_duration = ver_start.elapsed();

        let runtime = initialize_runtime(runtime_config)?;
        let session_cfg =
            SessionConfig::for_device(config.device).with_cuda_device_id(config.cuda_device_id);

        let load_start = Instant::now();
        let session = InferenceSession::from_file(&runtime, &primary_path, &session_cfg)?;
        let session_load_duration = load_start.elapsed();

        info!(
            model_id = %manifest.model_id,
            revision = %manifest.revision,
            effective_provider = %session.effective_provider(),
            verify_ms = verification_duration.as_secs_f64() * 1000.0,
            session_load_ms = session_load_duration.as_secs_f64() * 1000.0,
            "RT-DETR detector ready"
        );

        Ok(Self {
            session,
            manifest: manifest.clone(),
            config,
            verification_duration,
            session_load_duration,
        })
    }

    /// Returns the underlying verified model manifest.
    #[must_use]
    pub fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }

    /// Returns the effective ONNX Runtime execution provider bound to this session.
    #[must_use]
    pub fn effective_provider(&self) -> &ruhmanga_inference::EffectiveProvider {
        self.session.effective_provider()
    }

    /// Returns the fallback reason if `Auto` mode fell back from CUDA to CPU.
    #[must_use]
    pub fn fallback_reason(&self) -> Option<&str> {
        self.session.fallback_reason()
    }

    /// Duration spent verifying local model integrity before loading.
    #[must_use]
    pub const fn verification_duration(&self) -> Duration {
        self.verification_duration
    }

    /// Duration spent creating the ONNX Runtime session.
    #[must_use]
    pub const fn session_load_duration(&self) -> Duration {
        self.session_load_duration
    }

    /// Runs detection on `image` using the detector's configured parameters (reusing the session).
    pub fn detect(
        &mut self,
        image: &ImageBuffer,
        limits: &ImageLimits,
    ) -> DetectionResultError<DetectionResult> {
        let cfg = self.config.clone();
        self.detect_with_config(image, &cfg, limits)
    }

    /// Runs detection on `image` with per-call postprocessing/tiling overrides while reusing the session.
    pub fn detect_with_config(
        &mut self,
        image: &ImageBuffer,
        config: &DetectionConfig,
        limits: &ImageLimits,
    ) -> DetectionResultError<DetectionResult> {
        config.validate()?;
        let total_start = Instant::now();
        let img_size = image.size();

        let effective_tile_mode = resolve_effective_tile_mode(img_size, config);

        let plan_start = Instant::now();
        let tile_plan = match effective_tile_mode {
            DetectionTileMode::FullImage => None,
            DetectionTileMode::VerticalTiles => Some(TilePlan::build(
                img_size,
                image.format().bytes_per_pixel(),
                TileConfig {
                    mode: TilingMode::Vertical,
                    max_tile_width: img_size.width(),
                    max_tile_height: config.tile_height,
                    overlap_x: 0,
                    overlap_y: config.overlap_y,
                },
                limits,
            )?),
            DetectionTileMode::GridTiles => Some(TilePlan::build(
                img_size,
                image.format().bytes_per_pixel(),
                TileConfig {
                    mode: TilingMode::Grid2D,
                    max_tile_width: config.tile_width,
                    max_tile_height: config.tile_height,
                    overlap_x: config.overlap_x,
                    overlap_y: config.overlap_y,
                },
                limits,
            )?),
            DetectionTileMode::Auto => None,
        };
        let tile_planning_ms = plan_start.elapsed().as_secs_f64() * 1000.0;

        let mut all_candidates: Vec<CandidateDetection> = Vec::new();
        let mut tile_records: Vec<TileRegionRecord> = Vec::new();
        let mut raw_total = 0_usize;
        let mut rejected_total = 0_usize;
        let mut unknown_class_total = 0_usize;
        let mut query_sat_warn = false;
        let mut pre_dur = Duration::ZERO;
        let mut inf_dur = Duration::ZERO;
        let mut post_dur = Duration::ZERO;

        if let Some(ref plan) = tile_plan {
            // Sequential single-tile processing: extract one tile, run inference, drop tile buffer!
            for spec in &plan.tiles {
                tile_records.push(TileRegionRecord {
                    index: spec.index,
                    x1: spec.source_rect.x0(),
                    y1: spec.source_rect.y0(),
                    x2: spec.source_rect.x1(),
                    y2: spec.source_rect.y1(),
                });

                let t_pre = Instant::now();
                let tile_buf = plan.extract_tile(image, spec.index)?;
                let prepared = prepare_rtdetr_input(&tile_buf, limits)?;
                pre_dur += t_pre.elapsed();

                let raw_out = self.session.run_named(&[
                    (
                        "images",
                        TensorInput::Float32 {
                            shape: &prepared.image_tensor.shape,
                            data: &prepared.image_tensor.data,
                        },
                    ),
                    (
                        "orig_target_sizes",
                        TensorInput::Int64 {
                            shape: &[1, 2],
                            data: &prepared.orig_target_sizes,
                        },
                    ),
                ])?;
                inf_dur += raw_out.duration;

                let t_post = Instant::now();
                let (l_shape, labels) = raw_out.get_i64("labels")?;
                let (b_shape, boxes) = raw_out.get_f32("boxes")?;
                let (s_shape, scores) = raw_out.get_f32("scores")?;
                let internal_edges = InternalTileEdges {
                    left: spec.overlap.left > 0,
                    right: spec.overlap.right > 0,
                    top: spec.overlap.top > 0,
                    bottom: spec.overlap.bottom > 0,
                };
                let decoded = decode_rtdetr_outputs(
                    l_shape,
                    labels,
                    b_shape,
                    boxes,
                    s_shape,
                    scores,
                    spec.tile_size,
                    img_size,
                    Some(spec.tile_to_source),
                    Some(spec.id.as_str()),
                    Some(spec.index),
                    internal_edges,
                    config,
                )?;
                post_dur += t_post.elapsed();

                raw_total += decoded.raw_count;
                rejected_total += decoded.rejected_count;
                unknown_class_total += decoded.unknown_class_count;
                query_sat_warn |= decoded.query_saturation_warning;
                all_candidates.extend(decoded.candidates);
            }
        } else {
            tile_records.push(TileRegionRecord {
                index: 0,
                x1: 0,
                y1: 0,
                x2: img_size.width(),
                y2: img_size.height(),
            });

            let t_pre = Instant::now();
            let prepared = prepare_rtdetr_input(image, limits)?;
            pre_dur += t_pre.elapsed();

            let raw_out = self.session.run_named(&[
                (
                    "images",
                    TensorInput::Float32 {
                        shape: &prepared.image_tensor.shape,
                        data: &prepared.image_tensor.data,
                    },
                ),
                (
                    "orig_target_sizes",
                    TensorInput::Int64 {
                        shape: &[1, 2],
                        data: &prepared.orig_target_sizes,
                    },
                ),
            ])?;
            inf_dur += raw_out.duration;

            let t_post = Instant::now();
            let (l_shape, labels) = raw_out.get_i64("labels")?;
            let (b_shape, boxes) = raw_out.get_f32("boxes")?;
            let (s_shape, scores) = raw_out.get_f32("scores")?;
            let decoded = decode_rtdetr_outputs(
                l_shape,
                labels,
                b_shape,
                boxes,
                s_shape,
                scores,
                img_size,
                img_size,
                None,
                None,
                None,
                InternalTileEdges::default(),
                config,
            )?;
            post_dur += t_post.elapsed();

            raw_total = decoded.raw_count;
            rejected_total = decoded.rejected_count;
            unknown_class_total = decoded.unknown_class_count;
            query_sat_warn = decoded.query_saturation_warning;
            all_candidates = decoded.candidates;
        }

        let is_multi_tile = tile_records.len() > 1;
        let dedup_start = Instant::now();
        let dedup = deduplicate_cross_tile(all_candidates, is_multi_tile, &config.deduplication);
        let deduplication_ms = dedup_start.elapsed().as_secs_f64() * 1000.0;

        let mut regions: Vec<DetectionRegion> = dedup
            .kept
            .into_iter()
            .enumerate()
            .map(|(idx, c)| DetectionRegion {
                id: format!("region-{:04}", idx + 1),
                class: c.class,
                raw_class_id: c.raw_class_id,
                confidence: c.confidence,
                bbox: c.bbox,
                source_tile_id: c.source_tile_id,
                model_id: self.manifest.model_id.clone(),
                model_revision: self.manifest.revision.clone(),
                parent_bubble_id: None,
                association_confidence: None,
                reading_order_index: None,
                review_required: c.review_required,
                review_reasons: c.review_reasons,
            })
            .collect();

        let assoc_start = Instant::now();
        let assoc_stats = associate_text_to_bubbles(&mut regions);
        let association_ms = assoc_start.elapsed().as_secs_f64() * 1000.0;

        let order_start = Instant::now();
        assign_reading_order(
            &mut regions,
            config.reading_order,
            config.row_grouping_factor,
        );
        let reading_order_ms = order_start.elapsed().as_secs_f64() * 1000.0;

        let mut bubble_count = 0_usize;
        let mut text_in_bubble_count = 0_usize;
        let mut free_text_count = 0_usize;
        let mut review_candidates = 0_usize;

        for r in &regions {
            match r.class {
                DetectionClass::Bubble => bubble_count += 1,
                DetectionClass::TextInBubble => text_in_bubble_count += 1,
                DetectionClass::FreeText => free_text_count += 1,
            }
            if r.review_required {
                review_candidates += 1;
            }
        }

        let total_ms = total_start.elapsed().as_secs_f64() * 1000.0;

        Ok(DetectionResult {
            schema_version: DETECTION_SCHEMA_VERSION,
            image: ImageRefSummary {
                width: img_size.width(),
                height: img_size.height(),
                source_fingerprint: Some(compute_image_fingerprint(image)),
            },
            model: ModelRefSummary {
                id: self.manifest.model_id.clone(),
                revision: self.manifest.revision.clone(),
                sha256: self.manifest.sha256.clone(),
                architecture: self.manifest.architecture.clone(),
            },
            config: config.clone(),
            execution: ExecutionSummary {
                requested_device: config.device.to_string(),
                effective_provider: self.session.effective_provider().to_string(),
                fallback_reason: self.session.fallback_reason().map(ToOwned::to_owned),
                tile_mode_requested: config.tile_mode,
                tile_mode_effective: effective_tile_mode,
                tile_count: tile_records.len(),
                reading_order_mode: config.reading_order,
            },
            tiles: tile_records,
            statistics: DetectionStatistics {
                raw_detections: raw_total,
                accepted_detections: regions.len(),
                rejected_detections: rejected_total,
                unknown_class_rejected: unknown_class_total,
                duplicate_detections_removed: dedup.duplicates_removed,
                merged_partial_detections: dedup.merged_partials,
                review_candidates,
                bubble_count,
                text_in_bubble_count,
                free_text_count,
                associated_text_count: assoc_stats.associated_count,
                orphan_text_count: assoc_stats.orphan_count,
                ambiguous_associations: assoc_stats.ambiguous_count,
                query_saturation_warning: query_sat_warn,
            },
            timing_ms: DetectionTimingMs {
                tile_planning_ms,
                preprocessing_ms: pre_dur.as_secs_f64() * 1000.0,
                inference_ms: inf_dur.as_secs_f64() * 1000.0,
                postprocessing_ms: post_dur.as_secs_f64() * 1000.0,
                deduplication_ms,
                association_ms,
                reading_order_ms,
                total_ms,
            },
            regions,
        })
    }
}

/// Computes a deterministic SHA-256 fingerprint over canonical decoded image dimensions,
/// pixel format, and pixel bytes so downstream stages can verify exact image identity.
#[must_use]
pub fn compute_image_fingerprint(image: &ImageBuffer) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ruhmanga-img-v1\0");
    hasher.update(image.width().to_le_bytes());
    hasher.update(image.height().to_le_bytes());
    let fmt_tag: u8 = match image.format() {
        PixelFormat::Rgb8 => 1,
        PixelFormat::Rgba8 => 2,
        PixelFormat::Grayscale8 => 3,
    };
    hasher.update([fmt_tag]);
    hasher.update(image.as_bytes());
    bytes_to_lower_hex(&hasher.finalize())
}

/// Evaluates dimensions, aspect ratio, and downscale ratio to select full-image vs tiling in `Auto` mode.
#[must_use]
pub fn resolve_effective_tile_mode(size: ImageSize, config: &DetectionConfig) -> DetectionTileMode {
    match config.tile_mode {
        DetectionTileMode::Auto => {
            let w = f64::from(size.width());
            let h = f64::from(size.height());
            let aspect_h_over_w = h / w;
            let downscale_y = h / f64::from(RTDETR_INPUT_SIZE);
            let downscale_x = w / f64::from(RTDETR_INPUT_SIZE);

            // Tall webtoons (aspect >= 2.2 or > 4x vertical shrink to 640px) use vertical tiles.
            if size.height() > config.tile_height && (aspect_h_over_w >= 2.2 || downscale_y > 4.0) {
                if size.width() > config.tile_width && downscale_x > 3.5 {
                    DetectionTileMode::GridTiles
                } else {
                    DetectionTileMode::VerticalTiles
                }
            } else if size.width() > config.tile_width
                && size.height() > config.tile_height
                && (downscale_x > 3.5 || downscale_y > 3.5)
            {
                DetectionTileMode::GridTiles
            } else {
                DetectionTileMode::FullImage
            }
        }
        explicit => explicit,
    }
}
