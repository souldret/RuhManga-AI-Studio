//! Tip-safe domain models for RuhManga AI Studio persistent series memory.

use ruhmanga_translation::{Glossary, SeriesContextFile, TranslationLanguage, TranslationProfile};
use serde::{Deserialize, Serialize};

pub const SERIES_EXPORT_SCHEMA_VERSION: u32 = 1;
pub const RETRIEVAL_ALGORITHM_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SeriesStatus {
    #[default]
    Active,
    Archived,
}

impl SeriesStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("archived") {
            Self::Archived
        } else {
            Self::Active
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    PendingReview,
    #[default]
    Approved,
    Rejected,
    Locked,
    Superseded,
    Conflict,
    Stale,
}

impl ApprovalStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingReview => "pending_review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Locked => "locked",
            Self::Superseded => "superseded",
            Self::Conflict => "conflict",
            Self::Stale => "stale",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "pending_review" => Self::PendingReview,
            "approved" => Self::Approved,
            "rejected" => Self::Rejected,
            "locked" => Self::Locked,
            "superseded" => Self::Superseded,
            "conflict" => Self::Conflict,
            "stale" => Self::Stale,
            _ => Self::PendingReview,
        }
    }

    /// True ONLY when explicitly approved or locked by a human operator (never unapproved AI guesses!).
    #[must_use]
    pub const fn is_trusted_for_retrieval(self) -> bool {
        matches!(self, Self::Approved | Self::Locked)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesRecord {
    pub series_id: String,
    pub turkish_title: String,
    pub original_title: String,
    pub alternative_titles: Vec<String>,
    pub source_language: String,
    pub target_language: String,
    pub genre: String,
    pub translation_profile: String,
    pub description: String,
    pub cover_image_path: Option<String>,
    pub status: SeriesStatus,
    pub memory_revision: i64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesSettings {
    pub series_id: String,
    pub default_translation_model: Option<String>,
    pub default_ocr_language: Option<String>,
    pub default_font_family: Option<String>,
    pub default_style_preset: Option<String>,
    pub context_token_budget: u32,
    pub include_glossary: bool,
    pub include_characters: bool,
    pub include_translation_memory: bool,
    pub include_chapter_summaries: bool,
    pub include_story_facts: bool,
    pub allow_future_chapter_context: bool,
    pub enforce_locked_terminology: bool,
    pub series_notes: String,
    pub updated_unix_ms: u64,
}

impl SeriesSettings {
    #[must_use]
    pub fn default_for(series_id: impl Into<String>, now_ms: u64) -> Self {
        Self {
            series_id: series_id.into(),
            default_translation_model: None,
            default_ocr_language: None,
            default_font_family: None,
            default_style_preset: None,
            context_token_budget: 1536,
            include_glossary: true,
            include_characters: true,
            include_translation_memory: true,
            include_chapter_summaries: true,
            include_story_facts: true,
            allow_future_chapter_context: false,
            enforce_locked_terminology: true,
            series_notes: String::new(),
            updated_unix_ms: now_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesDetail {
    pub series: SeriesRecord,
    pub settings: SeriesSettings,
    pub stats: SeriesStats,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesStats {
    pub chapter_count: u64,
    pub completed_chapter_count: u64,
    pub review_chapter_count: u64,
    pub page_count: u64,
    pub character_count: u64,
    pub approved_glossary_count: u64,
    pub locked_glossary_count: u64,
    pub translation_memory_count: u64,
    pub pending_candidate_count: u64,
    pub open_conflict_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesListItem {
    pub series: SeriesRecord,
    pub stats: SeriesStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSeriesInput {
    pub turkish_title: String,
    #[serde(default)]
    pub original_title: String,
    #[serde(default)]
    pub alternative_titles: Vec<String>,
    #[serde(default = "default_auto_lang")]
    pub source_language: String,
    #[serde(default = "default_turkish")]
    pub target_language: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default = "default_general_profile")]
    pub translation_profile: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cover_image_path: Option<String>,
}

fn default_auto_lang() -> String {
    "auto".to_owned()
}
fn default_turkish() -> String {
    "turkish".to_owned()
}
fn default_general_profile() -> String {
    "general".to_owned()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateSeriesInput {
    pub turkish_title: Option<String>,
    pub original_title: Option<String>,
    pub alternative_titles: Option<Vec<String>>,
    pub source_language: Option<String>,
    pub genre: Option<String>,
    pub translation_profile: Option<String>,
    pub description: Option<String>,
    pub cover_image_path: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterRecord {
    pub chapter_id: String,
    pub series_id: String,
    pub chapter_label: String,
    pub chapter_title: String,
    pub chronological_order: i64,
    pub source_language: Option<String>,
    pub translation_status: String,
    pub review_status: String,
    pub summary_status: String,
    pub page_count: u64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChapterInput {
    pub series_id: String,
    pub chapter_label: String,
    #[serde(default)]
    pub chapter_title: String,
    /// Explicit chronological integer order (NEVER float-derived; distinguishes 10.5 vs 10.10!).
    pub chronological_order: Option<i64>,
    #[serde(default)]
    pub source_language: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateChapterInput {
    pub chapter_label: Option<String>,
    pub chapter_title: Option<String>,
    pub chronological_order: Option<i64>,
    pub translation_status: Option<String>,
    pub review_status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRecord {
    pub page_id: String,
    pub series_id: String,
    pub chapter_id: String,
    pub page_order: i64,
    pub source_fingerprint: String,
    pub source_image_path: String,
    pub translation_status: String,
    pub review_status: String,
    pub linked_job_id: Option<String>,
    pub linked_editor_document_id: Option<String>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignJobToPageInput {
    pub series_id: String,
    pub chapter_id: String,
    pub job_id: String,
    pub source_fingerprint: String,
    pub source_image_path: String,
    #[serde(default)]
    pub page_order: Option<i64>,
    #[serde(default)]
    pub translation_status: Option<String>,
    #[serde(default)]
    pub editor_document_id: Option<String>,
}

// ---------------------------------------------------------------------------
// Character memory
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AliasKind {
    #[default]
    OriginalScript,
    Romanized,
    Turkish,
    Nickname,
    Title,
    Honorific,
    FormerName,
    ContextSpecific,
}

impl AliasKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OriginalScript => "original_script",
            Self::Romanized => "romanized",
            Self::Turkish => "turkish",
            Self::Nickname => "nickname",
            Self::Title => "title",
            Self::Honorific => "honorific",
            Self::FormerName => "former_name",
            Self::ContextSpecific => "context_specific",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "original_script" => Self::OriginalScript,
            "romanized" => Self::Romanized,
            "turkish" => Self::Turkish,
            "nickname" => Self::Nickname,
            "title" => Self::Title,
            "honorific" => Self::Honorific,
            "former_name" => Self::FormerName,
            "context_specific" => Self::ContextSpecific,
            _ => Self::OriginalScript,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipType {
    Family,
    Master,
    Disciple,
    Friend,
    Rival,
    Enemy,
    Ally,
    Superior,
    Subordinate,
    #[default]
    Custom,
}

impl RelationshipType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Family => "family",
            Self::Master => "master",
            Self::Disciple => "disciple",
            Self::Friend => "friend",
            Self::Rival => "rival",
            Self::Enemy => "enemy",
            Self::Ally => "ally",
            Self::Superior => "superior",
            Self::Subordinate => "subordinate",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "family" => Self::Family,
            "master" => Self::Master,
            "disciple" => Self::Disciple,
            "friend" => Self::Friend,
            "rival" => Self::Rival,
            "enemy" => Self::Enemy,
            "ally" => Self::Ally,
            "superior" => Self::Superior,
            "subordinate" => Self::Subordinate,
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterAlias {
    pub alias_id: String,
    pub series_id: String,
    pub character_id: String,
    pub alias_text: String,
    pub normalized_key: String,
    pub alias_kind: AliasKind,
    pub source_language: Option<String>,
    pub case_sensitive: bool,
    pub notes: String,
    pub created_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterRelationship {
    pub relationship_id: String,
    pub series_id: String,
    pub source_character_id: String,
    pub target_character_id: String,
    pub relationship_type: RelationshipType,
    pub custom_label: Option<String>,
    pub direction: String,
    pub first_chapter_order: Option<i64>,
    pub last_confirmed_chapter_order: Option<i64>,
    pub approval_status: ApprovalStatus,
    pub notes: String,
    pub revision: i64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterRecord {
    pub character_id: String,
    pub series_id: String,
    pub original_name: String,
    pub approved_turkish_name: String,
    pub description: String,
    pub speaking_style: String,
    pub preferred_forms_of_address: String,
    pub confirmed_gender: Option<String>,
    pub first_chapter_order: Option<i64>,
    pub last_chapter_order: Option<i64>,
    pub approval_status: ApprovalStatus,
    pub locked: bool,
    pub provenance: String,
    pub revision: i64,
    pub aliases: Vec<CharacterAlias>,
    pub relationships: Vec<CharacterRelationship>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateCharacterInput {
    pub series_id: String,
    pub original_name: String,
    pub approved_turkish_name: String,
    #[serde(default)]
    pub aliases: Vec<(String, AliasKind)>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub speaking_style: String,
    #[serde(default)]
    pub preferred_forms_of_address: String,
    #[serde(default)]
    pub confirmed_gender: Option<String>,
    #[serde(default)]
    pub first_chapter_order: Option<i64>,
    #[serde(default)]
    pub approval_status: Option<ApprovalStatus>,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateCharacterInput {
    pub original_name: Option<String>,
    pub approved_turkish_name: Option<String>,
    pub description: Option<String>,
    pub speaking_style: Option<String>,
    pub preferred_forms_of_address: Option<String>,
    pub confirmed_gender: Option<Option<String>>,
    pub approval_status: Option<ApprovalStatus>,
    pub locked: Option<bool>,
    #[serde(default)]
    pub allow_locked_override: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRelationshipInput {
    pub series_id: String,
    pub source_character_id: String,
    pub target_character_id: String,
    pub relationship_type: RelationshipType,
    #[serde(default)]
    pub custom_label: Option<String>,
    #[serde(default = "default_directed")]
    pub direction: String,
    #[serde(default)]
    pub first_chapter_order: Option<i64>,
    #[serde(default)]
    pub last_confirmed_chapter_order: Option<i64>,
    #[serde(default)]
    pub notes: String,
}

fn default_directed() -> String {
    "directed".to_owned()
}

// ---------------------------------------------------------------------------
// Glossary memory
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryScope {
    Global,
    #[default]
    Series,
    Chapter,
    ContextSpecific,
}

impl GlossaryScope {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Series => "series",
            Self::Chapter => "chapter",
            Self::ContextSpecific => "context_specific",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "global" => Self::Global,
            "series" => Self::Series,
            "chapter" => Self::Chapter,
            "context_specific" => Self::ContextSpecific,
            _ => Self::Series,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryCategory {
    Character,
    Title,
    Organization,
    Sect,
    Location,
    Skill,
    Item,
    Weapon,
    Rank,
    CultivationRealm,
    SystemTerm,
    Monster,
    Race,
    Honorific,
    #[default]
    Custom,
}

impl GlossaryCategory {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::Title => "title",
            Self::Organization => "organization",
            Self::Sect => "sect",
            Self::Location => "location",
            Self::Skill => "skill",
            Self::Item => "item",
            Self::Weapon => "weapon",
            Self::Rank => "rank",
            Self::CultivationRealm => "cultivation_realm",
            Self::SystemTerm => "system_term",
            Self::Monster => "monster",
            Self::Race => "race",
            Self::Honorific => "honorific",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "character" => Self::Character,
            "title" => Self::Title,
            "organization" => Self::Organization,
            "sect" => Self::Sect,
            "location" | "place" => Self::Location,
            "skill" => Self::Skill,
            "item" => Self::Item,
            "weapon" => Self::Weapon,
            "rank" => Self::Rank,
            "cultivation_realm" | "cultivation_level" => Self::CultivationRealm,
            "system_term" => Self::SystemTerm,
            "monster" => Self::Monster,
            "race" => Self::Race,
            "honorific" => Self::Honorific,
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentGlossaryEntry {
    pub entry_id: String,
    pub scope: GlossaryScope,
    pub series_id: Option<String>,
    pub chapter_id: Option<String>,
    pub source_term: String,
    pub normalized_source_key: String,
    pub source_language: String,
    pub approved_turkish_term: String,
    pub alternative_translations: Vec<String>,
    pub category: GlossaryCategory,
    pub notes: String,
    pub case_sensitive: bool,
    pub locked: bool,
    pub approval_status: ApprovalStatus,
    pub priority: i64,
    pub effective_from_chapter_order: Option<i64>,
    pub effective_to_chapter_order: Option<i64>,
    pub provenance: String,
    pub revision: i64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryRevisionRecord {
    pub revision_id: String,
    pub entry_id: String,
    pub revision: i64,
    pub previous_turkish_term: String,
    pub new_turkish_term: String,
    pub reason: String,
    pub changed_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateGlossaryInput {
    pub scope: GlossaryScope,
    pub series_id: Option<String>,
    #[serde(default)]
    pub chapter_id: Option<String>,
    pub source_term: String,
    #[serde(default = "default_auto_lang")]
    pub source_language: String,
    pub approved_turkish_term: String,
    #[serde(default)]
    pub alternative_translations: Vec<String>,
    #[serde(default)]
    pub category: GlossaryCategory,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub approval_status: Option<ApprovalStatus>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub effective_from_chapter_order: Option<i64>,
    #[serde(default)]
    pub effective_to_chapter_order: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateGlossaryInput {
    pub approved_turkish_term: Option<String>,
    pub alternative_translations: Option<Vec<String>>,
    pub category: Option<GlossaryCategory>,
    pub notes: Option<String>,
    pub locked: Option<bool>,
    pub approval_status: Option<ApprovalStatus>,
    pub priority: Option<i64>,
    pub effective_from_chapter_order: Option<Option<i64>>,
    pub effective_to_chapter_order: Option<Option<i64>>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub allow_locked_override: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryImportPolicy {
    #[default]
    SkipExisting,
    MergeNonConflicting,
    ReviewConflicts,
    ExplicitReplace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryImportPreview {
    pub total_rows: usize,
    pub new_entries: usize,
    pub duplicate_entries: usize,
    pub conflicting_entries: usize,
    pub locked_conflicts: usize,
    pub invalid_rows: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryImportReport {
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
    pub conflicts_created: usize,
    pub locked_protected: usize,
}

// ---------------------------------------------------------------------------
// Translation Memory
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationMemoryEntry {
    pub tm_id: String,
    pub series_id: String,
    pub source_language: String,
    pub target_language: String,
    pub source_text: String,
    pub normalized_source_text: String,
    pub approved_translation: String,
    pub context_signature: String,
    pub related_character_ids: Vec<String>,
    pub glossary_revision: i64,
    pub chapter_id: Option<String>,
    pub chapter_order: Option<i64>,
    pub page_id: Option<String>,
    pub region_id: Option<String>,
    pub editor_document_revision: Option<i64>,
    pub approval_status: ApprovalStatus,
    pub provenance: String,
    pub revision: i64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveTmInput {
    pub series_id: String,
    pub source_language: String,
    pub source_text: String,
    pub approved_translation: String,
    #[serde(default)]
    pub context_signature: String,
    #[serde(default)]
    pub related_character_ids: Vec<String>,
    #[serde(default)]
    pub chapter_id: Option<String>,
    #[serde(default)]
    pub chapter_order: Option<i64>,
    #[serde(default)]
    pub page_id: Option<String>,
    #[serde(default)]
    pub region_id: Option<String>,
    #[serde(default)]
    pub editor_document_revision: Option<i64>,
    #[serde(default)]
    pub provenance: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TmMatchKind {
    ExactContextMatch,
    ExactSourceMatch,
    NormalizedSourceMatch,
    FuzzyMatch,
    NoMatch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TmMatchResult {
    pub entry: TranslationMemoryEntry,
    pub match_kind: TmMatchKind,
    pub similarity: f64,
    pub reason: String,
}

// ---------------------------------------------------------------------------
// Story Memory, Candidates & Conflicts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterSummaryRecord {
    pub summary_id: String,
    pub series_id: String,
    pub chapter_id: String,
    pub chapter_order: i64,
    pub summary_text: String,
    pub key_events: Vec<String>,
    pub mentioned_characters: Vec<String>,
    pub new_terminology: Vec<String>,
    pub confirmed_relationships: Vec<String>,
    pub unresolved_questions: Vec<String>,
    pub approval_status: ApprovalStatus,
    pub model_provenance: Option<String>,
    pub revision: i64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveChapterSummaryInput {
    pub series_id: String,
    pub chapter_id: String,
    pub summary_text: String,
    #[serde(default)]
    pub key_events: Vec<String>,
    #[serde(default)]
    pub mentioned_characters: Vec<String>,
    #[serde(default)]
    pub new_terminology: Vec<String>,
    #[serde(default)]
    pub confirmed_relationships: Vec<String>,
    #[serde(default)]
    pub unresolved_questions: Vec<String>,
    #[serde(default)]
    pub approval_status: Option<ApprovalStatus>,
    #[serde(default)]
    pub model_provenance: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryFactRecord {
    pub fact_id: String,
    pub series_id: String,
    pub statement: String,
    pub related_characters: Vec<String>,
    pub related_organizations: Vec<String>,
    pub first_confirmed_chapter_order: i64,
    pub effective_to_chapter_order: Option<i64>,
    pub approval_status: ApprovalStatus,
    pub provenance: String,
    pub revision: i64,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateStoryFactInput {
    pub series_id: String,
    pub statement: String,
    #[serde(default)]
    pub related_characters: Vec<String>,
    #[serde(default)]
    pub related_organizations: Vec<String>,
    pub first_confirmed_chapter_order: i64,
    #[serde(default)]
    pub effective_to_chapter_order: Option<i64>,
    #[serde(default)]
    pub approval_status: Option<ApprovalStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateKind {
    Glossary,
    Character,
    Summary,
    StoryFact,
}

impl CandidateKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Glossary => "glossary",
            Self::Character => "character",
            Self::Summary => "summary",
            Self::StoryFact => "story_fact",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "glossary" => Self::Glossary,
            "character" => Self::Character,
            "summary" => Self::Summary,
            _ => Self::StoryFact,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub candidate_id: String,
    pub series_id: String,
    pub chapter_id: Option<String>,
    pub candidate_kind: CandidateKind,
    pub source_term: String,
    pub suggested_value: String,
    pub category: String,
    pub evidence_regions: Vec<String>,
    pub model_id: Option<String>,
    pub confidence: Option<f64>,
    pub status: String,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryConflict {
    pub conflict_id: String,
    pub series_id: String,
    pub entity_kind: String,
    pub existing_entity_id: String,
    pub conflicting_source: String,
    pub existing_value: String,
    pub proposed_value: String,
    pub reason: String,
    pub status: String,
    pub resolution_note: Option<String>,
    pub created_unix_ms: u64,
    pub updated_unix_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    KeepExisting,
    AcceptProposed,
    CustomValue,
}

// ---------------------------------------------------------------------------
// Context Retrieval, Immutable Snapshots & Consistency Checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievedEntryInfo {
    pub entity_kind: String,
    pub entity_id: String,
    pub revision: i64,
    pub label: String,
    pub value: String,
    pub locked: bool,
    pub reason: String,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSnapshotRecord {
    pub snapshot_id: String,
    pub series_id: String,
    pub chapter_id: Option<String>,
    pub chapter_order: Option<i64>,
    pub page_id: Option<String>,
    pub glossary_revision: i64,
    pub character_memory_revision: i64,
    pub story_memory_revision: i64,
    pub translation_memory_revision: i64,
    pub retrieved_entries: Vec<RetrievedEntryInfo>,
    pub context_payload_hash: String,
    pub dependency_fingerprint: String,
    pub prompt_version: String,
    pub token_budget: u32,
    pub estimated_tokens_used: u32,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub created_unix_ms: u64,
}

/// Complete materialization produced by `MemoryService::retrieve_context_for_translation`
/// ready to feed directly into `ruhmanga-translation`!
#[derive(Debug, Clone)]
pub struct TranslationMemoryContextBundle {
    pub snapshot: ContextSnapshotRecord,
    pub glossary: Glossary,
    pub series_context: SeriesContextFile,
    pub translation_profile: TranslationProfile,
    pub matched_glossary: Vec<PersistentGlossaryEntry>,
    pub matched_characters: Vec<CharacterRecord>,
    pub matched_tm: Vec<TmMatchResult>,
    pub excluded_future_chapters: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrieveContextInput {
    pub series_id: String,
    pub chapter_id: Option<String>,
    pub chapter_order: Option<i64>,
    pub page_id: Option<String>,
    pub source_language: String,
    pub source_texts: Vec<String>,
    #[serde(default)]
    pub context_signature: String,
    #[serde(default)]
    pub prompt_version: String,
    #[serde(default)]
    pub allow_future_override: Option<bool>,
    #[serde(default)]
    pub include_glossary_override: Option<bool>,
    #[serde(default)]
    pub include_characters_override: Option<bool>,
    #[serde(default)]
    pub include_tm_override: Option<bool>,
    #[serde(default)]
    pub include_summaries_override: Option<bool>,
    #[serde(default)]
    pub include_facts_override: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsistencyReason {
    CharacterNameMismatch,
    LockedTerminologyMismatch,
    GlossaryConflict,
    AmbiguousCharacter,
    StaleMemorySnapshot,
    UnapprovedMemoryReference,
    FutureContextViolation,
    CrossSeriesMemoryViolation,
}

impl ConsistencyReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CharacterNameMismatch => "character_name_mismatch",
            Self::LockedTerminologyMismatch => "locked_terminology_mismatch",
            Self::GlossaryConflict => "glossary_conflict",
            Self::AmbiguousCharacter => "ambiguous_character",
            Self::StaleMemorySnapshot => "stale_memory_snapshot",
            Self::UnapprovedMemoryReference => "unapproved_memory_reference",
            Self::FutureContextViolation => "future_context_violation",
            Self::CrossSeriesMemoryViolation => "cross_series_memory_violation",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsistencyIssue {
    pub region_id: String,
    pub reason: ConsistencyReason,
    pub source_term: String,
    pub expected_term: String,
    pub detail: String,
    pub locked: bool,
}

/// Selective versioned Series Memory export bundle (never includes API keys, images, or models!).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesMemoryExportBundle {
    pub schema_version: u32,
    pub exported_unix_ms: u64,
    pub series: SeriesRecord,
    pub settings: Option<SeriesSettings>,
    pub characters: Vec<CharacterRecord>,
    pub glossary_entries: Vec<PersistentGlossaryEntry>,
    pub translation_memory: Vec<TranslationMemoryEntry>,
    pub chapter_summaries: Vec<ChapterSummaryRecord>,
    pub story_facts: Vec<StoryFactRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesMemoryExportOptions {
    pub include_settings: bool,
    pub include_characters: bool,
    pub include_glossary: bool,
    pub include_translation_memory: bool,
    pub include_summaries: bool,
    pub include_story_facts: bool,
}

impl Default for SeriesMemoryExportOptions {
    fn default() -> Self {
        Self {
            include_settings: true,
            include_characters: true,
            include_glossary: true,
            include_translation_memory: true,
            include_summaries: true,
            include_story_facts: true,
        }
    }
}

/// Maps persisted string language to `ruhmanga_translation::TranslationLanguage`.
#[must_use]
pub fn parse_translation_language(lang: &str) -> Option<TranslationLanguage> {
    match lang.trim().to_ascii_lowercase().as_str() {
        "japanese" | "ja" => Some(TranslationLanguage::Japanese),
        "korean" | "ko" => Some(TranslationLanguage::Korean),
        "chinese_simplified" | "zh-hans" | "zh_hans" | "zh" => {
            Some(TranslationLanguage::ChineseSimplified)
        }
        "chinese_traditional" | "zh-hant" | "zh_hant" => {
            Some(TranslationLanguage::ChineseTraditional)
        }
        "english" | "en" => Some(TranslationLanguage::English),
        _ => None,
    }
}

/// Maps persisted string profile to `ruhmanga_translation::TranslationProfile`.
#[must_use]
pub fn parse_translation_profile(profile: &str) -> TranslationProfile {
    match profile.trim().to_ascii_lowercase().as_str() {
        "murim" | "shonen" => TranslationProfile::Murim,
        "fantasy" | "action_fantasy" => TranslationProfile::Fantasy,
        "system" => TranslationProfile::System,
        "modern" | "webtoon_casual" => TranslationProfile::Modern,
        "romance" => TranslationProfile::Romance,
        _ => TranslationProfile::General,
    }
}
