export type SeriesStatus = "active" | "archived";

export type ApprovalStatus =
  | "pending_review"
  | "approved"
  | "rejected"
  | "locked"
  | "superseded"
  | "conflict"
  | "stale";

export type SeriesTabId =
  | "overview"
  | "chapters"
  | "characters"
  | "glossary"
  | "tm"
  | "story"
  | "suggestions"
  | "settings";

export interface SeriesRecord {
  series_id: string;
  turkish_title: string;
  original_title: string;
  alternative_titles: string[];
  source_language: string;
  target_language: string;
  genre: string;
  translation_profile: string;
  description: string;
  cover_image_path?: string | null;
  status: SeriesStatus;
  memory_revision: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface SeriesSettings {
  series_id: string;
  default_translation_model?: string | null;
  default_ocr_language?: string | null;
  default_font_family?: string | null;
  default_style_preset?: string | null;
  context_token_budget: number;
  include_glossary: boolean;
  include_characters: boolean;
  include_translation_memory: boolean;
  include_chapter_summaries: boolean;
  include_story_facts: boolean;
  allow_future_chapter_context: boolean;
  enforce_locked_terminology: boolean;
  series_notes: string;
  updated_unix_ms: number;
}

export interface SeriesStats {
  chapter_count: number;
  completed_chapter_count: number;
  review_chapter_count: number;
  page_count: number;
  character_count: number;
  approved_glossary_count: number;
  locked_glossary_count: number;
  translation_memory_count: number;
  pending_candidate_count: number;
  open_conflict_count: number;
}

export interface SeriesDetail {
  series: SeriesRecord;
  settings: SeriesSettings;
  stats: SeriesStats;
}

export interface SeriesListItem {
  series: SeriesRecord;
  stats: SeriesStats;
}

export interface CreateSeriesInput {
  turkish_title: string;
  original_title?: string;
  alternative_titles?: string[];
  source_language?: string;
  target_language?: string;
  genre?: string;
  translation_profile?: string;
  description?: string;
  cover_image_path?: string | null;
}

export interface UpdateSeriesInput {
  turkish_title?: string;
  original_title?: string;
  alternative_titles?: string[];
  source_language?: string;
  genre?: string;
  translation_profile?: string;
  description?: string;
  cover_image_path?: string | null;
}

export interface ChapterRecord {
  chapter_id: string;
  series_id: string;
  chapter_label: string;
  chapter_title: string;
  chronological_order: number;
  source_language?: string | null;
  translation_status: string;
  review_status: string;
  summary_status: string;
  page_count: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface CreateChapterInput {
  series_id: string;
  chapter_label: string;
  chapter_title?: string;
  chronological_order?: number | null;
  source_language?: string | null;
}

export interface UpdateChapterInput {
  chapter_label?: string;
  chapter_title?: string;
  chronological_order?: number;
  translation_status?: string;
  review_status?: string;
}

export interface PageRecord {
  page_id: string;
  series_id: string;
  chapter_id: string;
  page_order: number;
  source_fingerprint: string;
  source_image_path: string;
  translation_status: string;
  review_status: string;
  linked_job_id?: string | null;
  linked_editor_document_id?: string | null;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface AssignJobToPageInput {
  series_id: string;
  chapter_id: string;
  job_id: string;
  source_fingerprint: string;
  source_image_path: string;
  page_order?: number | null;
  translation_status?: string | null;
  editor_document_id?: string | null;
}

export type AliasKind =
  | "original_script"
  | "romanized"
  | "turkish"
  | "nickname"
  | "title"
  | "honorific"
  | "former_name"
  | "context_specific";

export type RelationshipType =
  | "family"
  | "master"
  | "disciple"
  | "friend"
  | "rival"
  | "enemy"
  | "ally"
  | "superior"
  | "subordinate"
  | "custom";

export interface CharacterAlias {
  alias_id: string;
  series_id: string;
  character_id: string;
  alias_text: string;
  normalized_key: string;
  alias_kind: AliasKind;
  source_language?: string | null;
  case_sensitive: boolean;
  notes: string;
  created_unix_ms: number;
}

export interface CharacterRelationship {
  relationship_id: string;
  series_id: string;
  source_character_id: string;
  target_character_id: string;
  relationship_type: RelationshipType;
  custom_label?: string | null;
  direction: string;
  first_chapter_order?: number | null;
  last_confirmed_chapter_order?: number | null;
  approval_status: ApprovalStatus;
  notes: string;
  revision: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface CharacterRecord {
  character_id: string;
  series_id: string;
  original_name: string;
  approved_turkish_name: string;
  description: string;
  speaking_style: string;
  preferred_forms_of_address: string;
  confirmed_gender?: string | null;
  first_chapter_order?: number | null;
  last_chapter_order?: number | null;
  approval_status: ApprovalStatus;
  locked: boolean;
  provenance: string;
  revision: number;
  aliases: CharacterAlias[];
  relationships: CharacterRelationship[];
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface CreateCharacterInput {
  series_id: string;
  original_name: string;
  approved_turkish_name: string;
  aliases?: Array<[string, AliasKind]>;
  description?: string;
  speaking_style?: string;
  preferred_forms_of_address?: string;
  confirmed_gender?: string | null;
  first_chapter_order?: number | null;
  approval_status?: ApprovalStatus;
  locked?: boolean;
}

export interface UpdateCharacterInput {
  original_name?: string;
  approved_turkish_name?: string;
  description?: string;
  speaking_style?: string;
  preferred_forms_of_address?: string;
  confirmed_gender?: string | null;
  approval_status?: ApprovalStatus;
  locked?: boolean;
  allow_locked_override?: boolean;
}

export interface CreateRelationshipInput {
  series_id: string;
  source_character_id: string;
  target_character_id: string;
  relationship_type: RelationshipType;
  custom_label?: string | null;
  direction?: string;
  first_chapter_order?: number | null;
  last_confirmed_chapter_order?: number | null;
  notes?: string;
}

export interface AddAliasResult {
  alias: CharacterAlias;
  conflicting_character_ids: string[];
}

export type GlossaryScope = "global" | "series" | "chapter" | "context_specific";

export type GlossaryCategory =
  | "character"
  | "title"
  | "organization"
  | "sect"
  | "location"
  | "skill"
  | "item"
  | "weapon"
  | "rank"
  | "cultivation_realm"
  | "system_term"
  | "monster"
  | "race"
  | "honorific"
  | "custom";

export interface PersistentGlossaryEntry {
  entry_id: string;
  scope: GlossaryScope;
  series_id?: string | null;
  chapter_id?: string | null;
  source_term: string;
  normalized_source_key: string;
  source_language: string;
  approved_turkish_term: string;
  alternative_translations: string[];
  category: GlossaryCategory;
  notes: string;
  case_sensitive: boolean;
  locked: boolean;
  approval_status: ApprovalStatus;
  priority: number;
  effective_from_chapter_order?: number | null;
  effective_to_chapter_order?: number | null;
  provenance: string;
  revision: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface GlossaryRevisionRecord {
  revision_id: string;
  entry_id: string;
  revision: number;
  previous_turkish_term: string;
  new_turkish_term: string;
  reason: string;
  changed_unix_ms: number;
}

export interface CreateGlossaryInput {
  scope: GlossaryScope;
  series_id?: string | null;
  chapter_id?: string | null;
  source_term: string;
  source_language?: string;
  approved_turkish_term: string;
  alternative_translations?: string[];
  category?: GlossaryCategory;
  notes?: string;
  case_sensitive?: boolean;
  locked?: boolean;
  approval_status?: ApprovalStatus;
  priority?: number;
  effective_from_chapter_order?: number | null;
  effective_to_chapter_order?: number | null;
}

export interface UpdateGlossaryInput {
  approved_turkish_term?: string;
  alternative_translations?: string[];
  category?: GlossaryCategory;
  notes?: string;
  locked?: boolean;
  approval_status?: ApprovalStatus;
  priority?: number;
  effective_from_chapter_order?: number | null;
  effective_to_chapter_order?: number | null;
  reason?: string;
  allow_locked_override?: boolean;
}

export type GlossaryImportPolicy =
  | "skip_existing"
  | "merge_non_conflicting"
  | "review_conflicts"
  | "explicit_replace";

export interface GlossaryImportPreview {
  total_rows: number;
  new_entries: number;
  duplicate_entries: number;
  conflicting_entries: number;
  locked_conflicts: number;
  invalid_rows: string[];
}

export interface GlossaryImportReport {
  inserted: number;
  updated: number;
  skipped: number;
  conflicts_created: number;
  locked_protected: number;
}

export interface TranslationMemoryEntry {
  tm_id: string;
  series_id: string;
  source_language: string;
  target_language: string;
  source_text: string;
  normalized_source_text: string;
  approved_translation: string;
  context_signature: string;
  related_character_ids: string[];
  glossary_revision: number;
  chapter_id?: string | null;
  chapter_order?: number | null;
  page_id?: string | null;
  region_id?: string | null;
  editor_document_revision?: number | null;
  approval_status: ApprovalStatus;
  provenance: string;
  revision: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface SaveTmInput {
  series_id: string;
  source_language: string;
  source_text: string;
  approved_translation: string;
  context_signature?: string;
  related_character_ids?: string[];
  chapter_id?: string | null;
  chapter_order?: number | null;
  page_id?: string | null;
  region_id?: string | null;
  editor_document_revision?: number | null;
  provenance?: string | null;
}

export interface ChapterSummaryRecord {
  summary_id: string;
  series_id: string;
  chapter_id: string;
  chapter_order: number;
  summary_text: string;
  key_events: string[];
  mentioned_characters: string[];
  new_terminology: string[];
  confirmed_relationships: string[];
  unresolved_questions: string[];
  approval_status: ApprovalStatus;
  model_provenance?: string | null;
  revision: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface SaveChapterSummaryInput {
  series_id: string;
  chapter_id: string;
  summary_text: string;
  key_events?: string[];
  mentioned_characters?: string[];
  new_terminology?: string[];
  confirmed_relationships?: string[];
  unresolved_questions?: string[];
  approval_status?: ApprovalStatus;
  model_provenance?: string | null;
}

export interface StoryFactRecord {
  fact_id: string;
  series_id: string;
  statement: string;
  related_characters: string[];
  related_organizations: string[];
  first_confirmed_chapter_order: number;
  effective_to_chapter_order?: number | null;
  approval_status: ApprovalStatus;
  provenance: string;
  revision: number;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface CreateStoryFactInput {
  series_id: string;
  statement: string;
  related_characters?: string[];
  related_organizations?: string[];
  first_confirmed_chapter_order: number;
  effective_to_chapter_order?: number | null;
  approval_status?: ApprovalStatus;
}

export type CandidateKind = "glossary" | "character" | "summary" | "story_fact";

export interface MemoryCandidate {
  candidate_id: string;
  series_id: string;
  chapter_id?: string | null;
  candidate_kind: CandidateKind;
  source_term: string;
  suggested_value: string;
  category: string;
  evidence_regions: string[];
  model_id?: string | null;
  confidence?: number | null;
  status: string;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface MemoryConflict {
  conflict_id: string;
  series_id: string;
  entity_kind: string;
  existing_entity_id: string;
  conflicting_source: string;
  existing_value: string;
  proposed_value: string;
  reason: string;
  status: string;
  resolution_note?: string | null;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export type ConflictResolution = "keep_existing" | "accept_proposed" | "custom_value";

export interface RetrievedEntryInfo {
  entity_kind: string;
  entity_id: string;
  revision: number;
  label: string;
  value: string;
  locked: boolean;
  reason: string;
  estimated_tokens: number;
}

export interface ContextSnapshotRecord {
  snapshot_id: string;
  series_id: string;
  chapter_id?: string | null;
  chapter_order?: number | null;
  page_id?: string | null;
  glossary_revision: number;
  character_memory_revision: number;
  story_memory_revision: number;
  translation_memory_revision: number;
  retrieved_entries: RetrievedEntryInfo[];
  context_payload_hash: string;
  dependency_fingerprint: string;
  prompt_version: string;
  token_budget: number;
  estimated_tokens_used: number;
  stale: boolean;
  stale_reason?: string | null;
  created_unix_ms: number;
}

export interface RetrieveContextInput {
  series_id: string;
  chapter_id?: string | null;
  chapter_order?: number | null;
  page_id?: string | null;
  source_language: string;
  source_texts: string[];
  context_signature?: string;
  prompt_version?: string;
  allow_future_override?: boolean | null;
  include_glossary_override?: boolean | null;
  include_characters_override?: boolean | null;
  include_tm_override?: boolean | null;
  include_summaries_override?: boolean | null;
  include_facts_override?: boolean | null;
}

export type ConsistencyReason =
  | "character_name_mismatch"
  | "locked_terminology_mismatch"
  | "glossary_conflict"
  | "ambiguous_character"
  | "stale_memory_snapshot"
  | "unapproved_memory_reference"
  | "future_context_violation"
  | "cross_series_memory_violation";

export interface ConsistencyIssue {
  region_id: string;
  reason: ConsistencyReason;
  source_term: string;
  expected_term: string;
  detail: string;
  locked: boolean;
}

export interface SeriesMemoryExportOptions {
  include_settings: boolean;
  include_characters: boolean;
  include_glossary: boolean;
  include_translation_memory: boolean;
  include_summaries: boolean;
  include_story_facts: boolean;
}

export interface SeriesMemoryImportStats {
  characters_imported: number;
  glossary_imported: number;
  translation_memory_imported: number;
  story_facts_imported: number;
}

export interface AppliedMigration {
  version: number;
  name: string;
  checksum: string;
  applied_unix_ms: number;
}

export interface DatabaseStatusReport {
  db_path: string;
  backups_dir: string;
  sqlite_version: string;
  schema_version: number;
  latest_supported_schema_version: number;
  journal_mode: string;
  wal_fallback_used: boolean;
  foreign_keys_enabled: boolean;
  fts5_available: boolean;
  encrypted_at_rest: boolean;
  db_file_size_bytes: number;
  wal_file_size_bytes: number;
  series_count: number;
  chapter_count: number;
  character_count: number;
  glossary_count: number;
  translation_memory_count: number;
  snapshot_count: number;
  backup_count: number;
  applied_migrations: AppliedMigration[];
}

export interface ArtifactLinkAudit {
  total_job_links: number;
  missing_job_ids: string[];
  total_editor_links: number;
  missing_editor_doc_ids: string[];
}

export interface IntegrityReport {
  ok: boolean;
  integrity_messages: string[];
  foreign_key_violations: string[];
  fts_consistent: boolean;
  fts_details: string[];
  artifact_audit?: ArtifactLinkAudit | null;
}

export interface BackupMetadata {
  backup_id: string;
  label: string;
  app_version: string;
  schema_version: number;
  created_unix_ms: number;
  sha256: string;
  byte_size: number;
  integrity_ok: boolean;
  backup_path: string;
  scope_note: string;
}

export interface RestoreReport {
  restored_from: string;
  pre_restore_backup: BackupMetadata;
  restored_schema_version: number;
  integrity: IntegrityReport;
}
