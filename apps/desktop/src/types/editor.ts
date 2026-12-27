import type {
  DesktopError,
  OcrLanguage,
  PreviewDescriptor,
  TranslationProfile,
} from "./backend";

export type EditorToolId =
  | "select"
  | "pan"
  | "text"
  | "brush"
  | "eraser"
  | "protect"
  | "rect_select"
  | "polygon_select"
  | "clone"
  | "add_region";

export type InspectorTabId =
  | "region"
  | "translation"
  | "text"
  | "mask"
  | "layers"
  | "review";

export type DetectionClass = "bubble" | "text_bubble" | "text_free";

export type EditProvenance =
  | "ai_original"
  | "user_edited"
  | "user_created"
  | "ai_reprocessed_accepted";

export type BrushShape = "round" | "square";

export type MaskStrokeMode =
  | "add_to_removal"
  | "erase_from_removal"
  | "add_to_protection"
  | "erase_from_protection";

export type MaskSelectionOperation =
  | "add_to_mask"
  | "subtract_from_mask"
  | "protect_area"
  | "unprotect_area"
  | "replace_mask"
  | "invert_within_region";

export type CloneSourcePolicy = "committed_snapshot" | "immutable_original";

export type RetranslateAction =
  | "retranslate"
  | "more_natural"
  | "shorter"
  | "more_formal"
  | "more_casual"
  | "preserve_terms"
  | "custom_instruction";

export type RegionCleanMethod =
  | "auto"
  | "solid_fill"
  | "gradient"
  | "classical_inpainting"
  | "lama_ai";

export type AiCandidateKind =
  | "region_ocr"
  | "region_translation"
  | "region_cleaning";

export type EditorLayerKind =
  | "original_image"
  | "cleaning_patch"
  | "manual_artwork_patch"
  | "translation_text"
  | "manual_text";

export interface Point2D {
  x: number;
  y: number;
}

export interface ImageRect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export interface DetectionBBox {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export interface TsRect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export type BubbleGeometry =
  | { kind: "rectangle"; rect: ImageRect; padding_px: number }
  | {
      kind: "ellipse";
      center_x: number;
      center_y: number;
      radius_x: number;
      radius_y: number;
      padding_px: number;
    }
  | { kind: "polygon"; vertices: Point2D[]; padding_px: number };

export interface EditableOcrState {
  raw_ai_text: string;
  normalized_ai_text: string;
  user_corrected_text?: string | null;
  language: OcrLanguage;
  confidence?: number | null;
  model_id?: string | null;
  stale: boolean;
  review_reasons: string[];
}

export interface EditableTranslationState {
  ai_translation?: string | null;
  user_edited_translation?: string | null;
  model_id?: string | null;
  profile: TranslationProfile;
  locked: boolean;
  approved: boolean;
  stale: boolean;
  review_reasons: string[];
}

export interface EditableMaskState {
  rect: ImageRect;
  ai_candidate_asset?: string | null;
  user_added_asset?: string | null;
  user_removed_asset?: string | null;
  protected_asset?: string | null;
  effective_asset?: string | null;
  effective_pixel_count: number;
  protected_pixel_count: number;
  manual_modified: boolean;
  cleaning_stale: boolean;
  review_required: boolean;
}

export interface EditableRegion {
  region_id: string;
  class: DetectionClass;
  bbox: DetectionBBox;
  bubble_geometry?: BubbleGeometry | null;
  parent_bubble_id?: string | null;
  reading_order?: number | null;
  provenance: EditProvenance;
  excluded: boolean;
  ocr: EditableOcrState;
  translation: EditableTranslationState;
  mask?: EditableMaskState | null;
  review_required: boolean;
  review_reasons: string[];
  human_reviewed: boolean;
}

export interface EditableCleaningPatch {
  patch_id: string;
  region_id: string;
  rect: ImageRect;
  cleaned_asset: string;
  mask_asset: string;
  strategy: string;
  model_id?: string | null;
  enabled: boolean;
  stale: boolean;
  restored_original: boolean;
  transaction_group_id?: string | null;
}

export interface EditableArtworkPatch {
  patch_id: string;
  name: string;
  rect: ImageRect;
  rgba_asset: string;
  mask_asset: string;
  source_policy: CloneSourcePolicy;
  visible: boolean;
  locked: boolean;
  opacity: number;
}

export interface StrokeStyle {
  enabled: boolean;
  width_px: number;
  color: [number, number, number];
  join: "round" | "miter" | "bevel";
}

export interface ShadowStyle {
  enabled: boolean;
  offset_x_px: number;
  offset_y_px: number;
  blur_radius_px: number;
  color: [number, number, number];
  opacity: number;
}

export interface TextStyle {
  preset: string;
  font_family?: string | null;
  font_weight: "regular" | "medium" | "semi_bold" | "bold" | "extra_bold";
  font_slant: "normal" | "italic";
  uppercase: boolean;
  horizontal_alignment: "left" | "center" | "right";
  vertical_alignment: "top" | "middle" | "bottom";
  line_spacing_multiplier: number;
  letter_spacing_px: number;
  rotation_degrees: number;
  fill_color?: [number, number, number] | null;
  stroke: StrokeStyle;
  shadow: ShadowStyle;
}

export interface EditableTextLayer {
  layer_id: string;
  name: string;
  region_id?: string | null;
  is_manual: boolean;
  text: string;
  style: TextStyle;
  bounds: TsRect;
  explicit_font_size_px?: number | null;
  fill_rgb: [number, number, number];
  opacity: number;
  visible: boolean;
  locked: boolean;
  rendered_asset?: string | null;
  rendered_rect?: TsRect | null;
  resolved_font_family?: string | null;
  fallback_used: boolean;
  overflow_detected: boolean;
  missing_glyphs: number;
  dirty: boolean;
}

export interface LayerStackEntry {
  layer_id: string;
  name: string;
  kind: EditorLayerKind;
  visible: boolean;
  locked: boolean;
  region_id?: string | null;
}

export interface AiCandidateRecord {
  candidate_id: string;
  request_id: string;
  region_id: string;
  kind: AiCandidateKind;
  base_revision: number;
  stale: boolean;
  stale_reason?: string | null;
  instruction_label: string;
  proposed_text?: string | null;
  proposed_cleaned_asset?: string | null;
  proposed_mask_asset?: string | null;
  proposed_rect?: ImageRect | null;
  proposed_strategy?: string | null;
  model_id?: string | null;
  created_unix_ms: number;
}

export interface EditorStageMetrics {
  typesetting_renders: number;
  ocr_invocations: number;
  translation_invocations: number;
  cleaner_invocations: number;
}

export interface EditorDocument {
  schema_version: number;
  document_id: string;
  job_id?: string | null;
  source_image_path: string;
  source_image_sha256: string;
  source_image_fingerprint: string;
  image_width: number;
  image_height: number;
  revision: number;
  saved_revision: number;
  dirty: boolean;
  regions: EditableRegion[];
  cleaning_patches: EditableCleaningPatch[];
  artwork_patches: EditableArtworkPatch[];
  text_layers: EditableTextLayer[];
  layer_stack: LayerStackEntry[];
  ai_candidates: AiCandidateRecord[];
  stage_metrics: EditorStageMetrics;
  created_unix_ms: number;
  updated_unix_ms: number;
}

export interface RecoveryReport {
  recovered_from_corruption: boolean;
  loaded_revision: number;
  skipped_corrupted_revisions: string[];
  warning?: string | null;
}

export interface EditorSessionSnapshot {
  document: EditorDocument;
  can_undo: boolean;
  can_redo: boolean;
  undo_count: number;
  redo_count: number;
  history_memory_bytes: number;
  recovery?: RecoveryReport | null;
}

export interface HistoryEntrySummary {
  entry_id: string;
  command_kind: string;
  label: string;
  before_revision: number;
  after_revision: number;
  timestamp_unix_ms: number;
  estimated_bytes: number;
}

export interface EditorValidationReport {
  passed: boolean;
  revision: number;
  source_file_unchanged: boolean;
  source_fingerprint_verified: boolean;
  dimensions_match: boolean;
  rolled_back_cleaning_patches: string[];
  overflow_text_layers: string[];
  stale_cleaning_regions: string[];
  review_required_regions: string[];
  outside_allowed_changed_pixels: number;
  protected_pixels_changed: number;
  issues: string[];
  warnings: string[];
}

export interface EditorExportReport {
  document_id: string;
  exported_revision: number;
  destination_path: string;
  width: number;
  height: number;
  byte_size: number;
  output_sha256: string;
  validation: EditorValidationReport;
}

export interface DesktopEditorOpenResponse {
  snapshot: EditorSessionSnapshot;
  source_preview: PreviewDescriptor;
  composite_preview: PreviewDescriptor;
  validation: EditorValidationReport;
}

export interface DesktopEditorComposeResponse {
  document_id: string;
  revision: number;
  preview: PreviewDescriptor;
  validation: EditorValidationReport;
}

export interface DesktopEditorTileResponse {
  document_id: string;
  revision: number;
  tile_rect: ImageRect;
  preview: PreviewDescriptor;
}

export interface DesktopEditorMaskOverlayResponse {
  document_id: string;
  region_id: string;
  rect: ImageRect;
  preview: PreviewDescriptor;
}

export interface DesktopEditorHistoryResponse {
  document_id: string;
  undo_entries: HistoryEntrySummary[];
  redo_entries: HistoryEntrySummary[];
}

export interface DesktopEditorAiRequestAck {
  request_id: string;
  document_id: string;
  region_id: string;
  base_revision: number;
  kind: AiCandidateKind;
}

export interface DesktopEditorAiEvent {
  request_id: string;
  document_id: string;
  region_id: string;
  kind: AiCandidateKind;
  base_revision: number;
  snapshot?: EditorSessionSnapshot | null;
  candidate?: AiCandidateRecord | null;
  error?: DesktopError | null;
}

export type EditorCommand =
  | {
      type: "create_region";
      class: DetectionClass;
      bbox: DetectionBBox;
      parent_bubble_id?: string | null;
      language?: OcrLanguage | null;
    }
  | {
      type: "update_region";
      region_id: string;
      class?: DetectionClass | null;
      bbox?: DetectionBBox | null;
      parent_bubble_id?: string | null;
      reading_order?: number | null;
      excluded?: boolean | null;
      review_required?: boolean | null;
    }
  | { type: "delete_region"; region_id: string }
  | {
      type: "set_bubble_geometry";
      region_id: string;
      geometry?: BubbleGeometry | null;
    }
  | {
      type: "apply_mask_stroke";
      stroke: {
        region_id: string;
        mode: MaskStrokeMode;
        shape: BrushShape;
        diameter_px: number;
        points: Point2D[];
      };
    }
  | {
      type: "apply_mask_selection";
      selection: {
        region_id: string;
        operation: MaskSelectionOperation;
        shape:
          | { kind: "rectangle"; rect: ImageRect }
          | { kind: "polygon"; vertices: Point2D[] };
      };
    }
  | {
      type: "apply_clone_stamp";
      stamp: {
        source_point: Point2D;
        target_points: Point2D[];
        diameter_px: number;
        opacity: number;
        hardness: number;
        aligned: boolean;
        source_policy: CloneSourcePolicy;
        allow_protected_override: boolean;
      };
    }
  | { type: "restore_original_region"; region_id: string }
  | {
      type: "update_ocr_text";
      region_id: string;
      corrected_text: string;
      language?: OcrLanguage | null;
    }
  | { type: "revert_ocr_to_ai"; region_id: string }
  | {
      type: "update_translation_text";
      region_id: string;
      translated_text: string;
      profile?: TranslationProfile | null;
    }
  | { type: "revert_translation_to_ai"; region_id: string }
  | {
      type: "set_translation_lock_and_approval";
      region_id: string;
      locked?: boolean | null;
      approved?: boolean | null;
    }
  | { type: "mark_human_reviewed"; region_id: string; reviewed: boolean }
  | {
      type: "create_manual_text_layer";
      name?: string | null;
      text: string;
      bounds: TsRect;
      style_preset?: string | null;
      font_family?: string | null;
    }
  | {
      type: "update_text_layer";
      layer_id: string;
      name?: string | null;
      text?: string | null;
      bounds?: TsRect | null;
      style?: TextStyle | null;
      explicit_font_size_px?: number | null;
      fill_rgb?: [number, number, number] | null;
      opacity?: number | null;
    }
  | { type: "duplicate_text_layer"; layer_id: string }
  | { type: "delete_layer"; layer_id: string }
  | { type: "set_layer_visibility"; layer_id: string; visible: boolean }
  | { type: "set_layer_locked"; layer_id: string; locked: boolean }
  | { type: "reorder_text_layer"; layer_id: string; new_index: number }
  | {
      type: "accept_ai_candidate";
      candidate_id: string;
      force_overwrite_locked: boolean;
    }
  | { type: "dismiss_ai_candidate"; candidate_id: string };
