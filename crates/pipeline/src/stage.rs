//! Pipeline stage enum, stage statuses, explicit DAG dependency graph, cycle rejection,
//! topological ordering, and fine-grained downstream invalidation planning (Phases D, I, P).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::error::{ErrorSeverity, PipelineError, PipelineErrorCode, PipelineResultError};

/// Ordered stages of the RuhManga end-to-end translation pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStage {
    ValidateInput,
    Detect,
    Segment,
    Recognize,
    Translate,
    Clean,
    Typeset,
    ValidateOutput,
    Finalize,
}

impl PipelineStage {
    /// Canonical stage execution order when all dependencies are active.
    pub const ALL_ORDERED: [Self; 9] = [
        Self::ValidateInput,
        Self::Detect,
        Self::Segment,
        Self::Recognize,
        Self::Translate,
        Self::Clean,
        Self::Typeset,
        Self::ValidateOutput,
        Self::Finalize,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ValidateInput => "validate_input",
            Self::Detect => "detect",
            Self::Segment => "segment",
            Self::Recognize => "recognize",
            Self::Translate => "translate",
            Self::Clean => "clean",
            Self::Typeset => "typeset",
            Self::ValidateOutput => "validate_output",
            Self::Finalize => "finalize",
        }
    }

    /// Stage implementation version included in cache keys and checkpoints.
    #[must_use]
    pub const fn implementation_version(self) -> &'static str {
        match self {
            Self::ValidateInput => "validate_input-v1",
            Self::Detect => "detect-rtdetr-v1",
            Self::Segment => "segment-ctm-v1",
            Self::Recognize => "recognize-multilang-v1",
            Self::Translate => "translate-gguf-v1",
            Self::Clean => "clean-adaptive-lama-v1",
            Self::Typeset => "typeset-turkish-v1",
            Self::ValidateOutput => "validate_output-v1",
            Self::Finalize => "finalize-v1",
        }
    }

    /// Advisory weight used ONLY for estimated progress reporting (explicitly marked as estimate).
    #[must_use]
    pub const fn estimated_weight(self) -> f32 {
        match self {
            Self::ValidateInput => 0.02,
            Self::Detect => 0.14,
            Self::Segment => 0.14,
            Self::Recognize => 0.18,
            Self::Translate => 0.24,
            Self::Clean => 0.16,
            Self::Typeset => 0.08,
            Self::ValidateOutput => 0.02,
            Self::Finalize => 0.02,
        }
    }

    /// Parse user/CLI stage names flexibly (e.g. `translation` / `translate`, `ocr` / `recognize`).
    pub fn parse_flexible(raw: &str) -> PipelineResultError<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "validate_input" | "validate-input" | "input" => Ok(Self::ValidateInput),
            "detect" | "detection" => Ok(Self::Detect),
            "segment" | "segmentation" => Ok(Self::Segment),
            "recognize" | "ocr" => Ok(Self::Recognize),
            "translate" | "translation" => Ok(Self::Translate),
            "clean" | "cleaning" | "inpaint" => Ok(Self::Clean),
            "typeset" | "typesetting" => Ok(Self::Typeset),
            "validate_output" | "validate-output" | "validate" => Ok(Self::ValidateOutput),
            "finalize" | "commit" => Ok(Self::Finalize),
            other => Err(PipelineError::invalid_config(format!(
                "unknown pipeline stage `{other}` (expected: detect, segment, ocr, translate, clean, typeset, validate_output, finalize)"
            ))),
        }
    }
}

impl std::fmt::Display for PipelineStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Execution status of a single stage inside a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    Pending,
    Running,
    Completed,
    CacheHit,
    Skipped,
    Interrupted,
    Cancelled,
    Failed,
    Invalidated,
}

impl StageStatus {
    /// Returns `true` when the stage already has a usable completed artifact (`Completed` or `CacheHit`).
    #[must_use]
    pub const fn is_usable(self) -> bool {
        matches!(self, Self::Completed | Self::CacheHit)
    }
}

/// Explicit dependency edge in the pipeline DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageDependency {
    pub stage: PipelineStage,
    pub depends_on: Vec<PipelineStage>,
    pub optional_depends_on: Vec<PipelineStage>,
}

/// Explicit DAG representing real data dependencies between RuhManga stages (Phase I).
///
/// Key distinction:
/// - `Recognize` (OCR) depends on `Detect`, and ONLY depends on `Segment` when
///   `ocr_uses_segmentation_masks == true`!
/// - `Clean` depends on `Detect`, `Segment`, `Recognize`, and `Translate`.
/// - `Typeset` depends on `Detect`, `Translate`, and `Clean` (plus font identity).
/// - `ValidateOutput` depends on `ValidateInput`, `Detect`, `Recognize`, `Translate`, `Clean`, `Typeset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyGraph {
    pub ocr_uses_segmentation_masks: bool,
    pub edges: BTreeMap<PipelineStage, Vec<PipelineStage>>,
}

impl DependencyGraph {
    /// Constructs the real RuhManga stage dependency graph.
    #[must_use]
    pub fn build_default(ocr_uses_segmentation_masks: bool) -> Self {
        let mut edges = BTreeMap::new();
        edges.insert(PipelineStage::ValidateInput, Vec::new());
        edges.insert(PipelineStage::Detect, vec![PipelineStage::ValidateInput]);
        edges.insert(
            PipelineStage::Segment,
            vec![PipelineStage::ValidateInput, PipelineStage::Detect],
        );

        let mut ocr_deps = vec![PipelineStage::ValidateInput, PipelineStage::Detect];
        if ocr_uses_segmentation_masks {
            ocr_deps.push(PipelineStage::Segment);
        }
        edges.insert(PipelineStage::Recognize, ocr_deps);

        edges.insert(PipelineStage::Translate, vec![PipelineStage::Recognize]);
        edges.insert(
            PipelineStage::Clean,
            vec![
                PipelineStage::ValidateInput,
                PipelineStage::Detect,
                PipelineStage::Segment,
                PipelineStage::Recognize,
                PipelineStage::Translate,
            ],
        );
        edges.insert(
            PipelineStage::Typeset,
            vec![
                PipelineStage::ValidateInput,
                PipelineStage::Detect,
                PipelineStage::Translate,
                PipelineStage::Clean,
            ],
        );
        edges.insert(
            PipelineStage::ValidateOutput,
            vec![
                PipelineStage::ValidateInput,
                PipelineStage::Detect,
                PipelineStage::Recognize,
                PipelineStage::Translate,
                PipelineStage::Clean,
                PipelineStage::Typeset,
            ],
        );
        edges.insert(PipelineStage::Finalize, vec![PipelineStage::ValidateOutput]);

        Self {
            ocr_uses_segmentation_masks,
            edges,
        }
    }

    /// Builds a custom dependency graph (validated for missing nodes and cycles).
    pub fn from_edges(
        edges: BTreeMap<PipelineStage, Vec<PipelineStage>>,
        ocr_uses_segmentation_masks: bool,
    ) -> PipelineResultError<Self> {
        let g = Self {
            ocr_uses_segmentation_masks,
            edges,
        };
        let _ = g.topological_order()?;
        Ok(g)
    }

    /// Direct upstream dependencies of `stage`.
    #[must_use]
    pub fn dependencies_of(&self, stage: PipelineStage) -> &[PipelineStage] {
        self.edges.get(&stage).map_or(&[], Vec::as_slice)
    }

    /// Validates acyclicity & completeness and returns deterministic topological order (Kahn's algorithm).
    pub fn topological_order(&self) -> PipelineResultError<Vec<PipelineStage>> {
        let mut in_degree: BTreeMap<PipelineStage, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<PipelineStage, Vec<PipelineStage>> = BTreeMap::new();

        for (&node, deps) in &self.edges {
            in_degree.entry(node).or_insert(0);
            for &dep in deps {
                if !self.edges.contains_key(&dep) {
                    return Err(PipelineError::new(
                        PipelineErrorCode::InvalidConfiguration,
                        ErrorSeverity::Fatal,
                        false,
                        format!("stage `{node}` depends on missing stage `{dep}`"),
                        "Ensure all referenced dependency stages exist in the pipeline graph.",
                    ));
                }
                *in_degree.entry(node).or_insert(0) += 1;
                dependents.entry(dep).or_default().push(node);
            }
        }

        let mut queue: VecDeque<PipelineStage> = in_degree
            .iter()
            .filter_map(|(&node, &deg)| (deg == 0).then_some(node))
            .collect();
        let mut order = Vec::with_capacity(self.edges.len());

        while let Some(node) = queue.pop_front() {
            order.push(node);
            if let Some(children) = dependents.get(&node) {
                for &child in children {
                    if let Some(deg) = in_degree.get_mut(&child) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            queue.push_back(child);
                        }
                    }
                }
            }
        }

        if order.len() != self.edges.len() {
            return Err(PipelineError::new(
                PipelineErrorCode::InvalidConfiguration,
                ErrorSeverity::Fatal,
                false,
                "dependency cycle detected in pipeline stage graph",
                "Remove circular stage dependencies before running the pipeline.",
            ));
        }

        Ok(order)
    }

    /// Computes the exact transitive set of stages invalidated when `root_stage` changes
    /// (always includes `root_stage` itself and all stages that transitively depend on it,
    /// NEVER invalidating independent upstream stages).
    #[must_use]
    pub fn downstream_invalidation_set(&self, root_stage: PipelineStage) -> Vec<PipelineStage> {
        let mut invalidated = BTreeSet::new();
        invalidated.insert(root_stage);

        let mut changed = true;
        while changed {
            changed = false;
            for (&stage, deps) in &self.edges {
                if !invalidated.contains(&stage) && deps.iter().any(|d| invalidated.contains(d)) {
                    invalidated.insert(stage);
                    changed = true;
                }
            }
        }

        // Return in deterministic topological execution order.
        let ordered = self
            .topological_order()
            .unwrap_or_else(|_| PipelineStage::ALL_ORDERED.to_vec());
        ordered
            .into_iter()
            .filter(|s| invalidated.contains(s))
            .collect()
    }
}

/// Explicit incremental invalidation reason and affected stage plan (Phase P).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidationPlan {
    pub trigger: String,
    pub root_stages: Vec<PipelineStage>,
    pub invalidated_stages: Vec<PipelineStage>,
    pub preserved_stages: Vec<PipelineStage>,
    pub context_affected_region_ids: Vec<String>,
    pub notes: Vec<String>,
}

/// Computes an explicit incremental invalidation plan for common user edit / config-change scenarios.
#[must_use]
pub fn plan_incremental_invalidation(
    graph: &DependencyGraph,
    trigger: &str,
    root_stages: &[PipelineStage],
    context_affected_region_ids: Vec<String>,
    notes: Vec<String>,
) -> InvalidationPlan {
    let mut inv_set = BTreeSet::new();
    for &root in root_stages {
        for s in graph.downstream_invalidation_set(root) {
            inv_set.insert(s);
        }
    }
    let ordered = graph
        .topological_order()
        .unwrap_or_else(|_| PipelineStage::ALL_ORDERED.to_vec());

    let mut invalidated_stages = Vec::new();
    let mut preserved_stages = Vec::new();
    for s in ordered {
        if inv_set.contains(&s) {
            invalidated_stages.push(s);
        } else {
            preserved_stages.push(s);
        }
    }

    InvalidationPlan {
        trigger: trigger.to_owned(),
        root_stages: root_stages.to_vec(),
        invalidated_stages,
        preserved_stages,
        context_affected_region_ids,
        notes,
    }
}
