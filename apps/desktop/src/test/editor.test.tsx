import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorToolbar } from "../features/editor/panels/EditorToolbar";
import { LayerPanel } from "../features/editor/panels/LayerPanel";
import { OcrTranslationPanel } from "../features/editor/panels/OcrTranslationPanel";
import { ReviewPanel } from "../features/editor/panels/ReviewPanel";
import { useEditorStore } from "../features/editor/stores/useEditorStore";
import {
  clampRectToImage,
  computeVisibleTiles,
  fitViewportToCanvas,
  isEditableInputElement,
  originalToScreen,
  screenToOriginal,
  zoomAroundScreenPoint,
} from "../features/editor/utils/coordinates";
import type { EditorSessionSnapshot } from "../types/editor";

function makeSampleSnapshot(): EditorSessionSnapshot {
  return {
    can_undo: true,
    can_redo: false,
    undo_count: 2,
    redo_count: 0,
    history_memory_bytes: 16384,
    document: {
      schema_version: 1,
      document_id: "doc-test-001",
      job_id: "job-test-001",
      source_image_path: "C:/manga/bolum1_sayfa1.png",
      source_image_sha256: "abc123",
      source_image_fingerprint: "fp123",
      image_width: 800,
      image_height: 1200,
      revision: 3,
      saved_revision: 2,
      dirty: true,
      regions: [
        {
          region_id: "reg-001",
          class: "text_bubble",
          bbox: { x1: 80, y1: 120, x2: 340, y2: 260 },
          bubble_geometry: null,
          parent_bubble_id: null,
          reading_order: 1,
          provenance: "ai_original",
          excluded: false,
          ocr: {
            raw_ai_text: "Hello world!",
            normalized_ai_text: "Hello world!",
            user_corrected_text: null,
            language: "english",
            confidence: 0.96,
            model_id: "paddle-en",
            stale: false,
            review_reasons: [],
          },
          translation: {
            ai_translation: "Merhaba dünya!",
            user_edited_translation: null,
            model_id: "hy-mt3-7b",
            profile: "general",
            locked: false,
            approved: false,
            stale: false,
            review_reasons: [],
          },
          mask: {
            rect: { x0: 70, y0: 110, x1: 350, y1: 270 },
            effective_pixel_count: 4200,
            protected_pixel_count: 150,
            manual_modified: false,
            cleaning_stale: false,
            review_required: false,
          },
          review_required: true,
          review_reasons: ["low_contrast"],
          human_reviewed: false,
        },
      ],
      cleaning_patches: [],
      artwork_patches: [],
      text_layers: [
        {
          layer_id: "tl-reg-001",
          name: "Metin (reg-001)",
          region_id: "reg-001",
          is_manual: false,
          text: "Merhaba dünya!",
          style: {
            preset: "dialogue",
            font_family: "Balsamiq Sans",
            font_weight: "regular",
            font_slant: "normal",
            uppercase: false,
            horizontal_alignment: "center",
            vertical_alignment: "middle",
            line_spacing_multiplier: 1.2,
            letter_spacing_px: 0,
            rotation_degrees: 0,
            fill_color: [18, 20, 26],
            stroke: { enabled: true, width_px: 2.0, color: [255, 255, 255], join: "round" },
            shadow: {
              enabled: false,
              offset_x_px: 1,
              offset_y_px: 1,
              blur_radius_px: 2,
              color: [0, 0, 0],
              opacity: 0.35,
            },
          },
          bounds: { x0: 80, y0: 120, x1: 340, y1: 260 },
          explicit_font_size_px: 20,
          fill_rgb: [18, 20, 26],
          opacity: 1,
          visible: true,
          locked: false,
          rendered_asset: null,
          rendered_rect: null,
          resolved_font_family: "Balsamiq Sans",
          fallback_used: false,
          overflow_detected: false,
          missing_glyphs: 0,
          dirty: false,
        },
      ],
      layer_stack: [
        {
          layer_id: "layer-original-image",
          name: "Orijinal Görsel",
          kind: "original_image",
          visible: true,
          locked: true,
          region_id: null,
        },
        {
          layer_id: "tl-reg-001",
          name: "Metin (reg-001)",
          kind: "translation_text",
          visible: true,
          locked: false,
          region_id: "reg-001",
        },
      ],
      ai_candidates: [
        {
          candidate_id: "cand-stale-1",
          request_id: "req-stale-1",
          region_id: "reg-001",
          kind: "region_translation",
          base_revision: 1,
          stale: true,
          stale_reason: "Belge rev 1 -> 3 arasında değiştirildi.",
          instruction_label: "Daha Doğal Türkçe",
          proposed_text: "Selam millet!",
          created_unix_ms: 1700000000000,
        },
      ],
      stage_metrics: {
        typesetting_renders: 1,
        ocr_invocations: 0,
        translation_invocations: 1,
        cleaner_invocations: 0,
      },
      created_unix_ms: 1700000000000,
      updated_unix_ms: 1700000000000,
    },
  };
}

describe("Editor coordinate math & long-webtoon tile culling", () => {
  it("round-trips screen <-> original image coordinates across zoom and pan", () => {
    const vp = { scale: 1.75, offsetX: -120, offsetY: 48 };
    const orig = { x: 412.5, y: 1875.25 };
    const scr = originalToScreen(orig, vp);
    const back = screenToOriginal(scr, vp);
    expect(back.x).toBeCloseTo(orig.x, 6);
    expect(back.y).toBeCloseTo(orig.y, 6);
  });

  it("keeps cursor pixel anchored during cursor-centered zoom", () => {
    const vp = { scale: 1.0, offsetX: 50, offsetY: 30 };
    const cursor = { x: 350, y: 230 };
    const before = screenToOriginal(cursor, vp);
    const zoomed = zoomAroundScreenPoint(vp, cursor, 2.5);
    const after = screenToOriginal(cursor, zoomed);
    expect(after.x).toBeCloseTo(before.x, 6);
    expect(after.y).toBeCloseTo(before.y, 6);
  });

  it("culls 1080x30000 webtoon to only visible viewport tiles", () => {
    const vp = fitViewportToCanvas(1000, 800, 1080, 30000, "fit_width");
    const visible = computeVisibleTiles(vp, 1000, 800, 1080, 30000, 1024);
    expect(visible.length).toBeGreaterThanOrEqual(1);
    expect(visible.length).toBeLessThanOrEqual(4);
    expect(visible[0]?.y0).toBe(0);
    expect(clampRectToImage(-20, 50, 1500, 900, 1080, 30000)).toEqual({
      x0: 0,
      y0: 50,
      x1: 1080,
      y1: 900,
    });
  });

  it("suppresses shortcuts when focus is inside input/textarea", () => {
    const input = document.createElement("input");
    const textarea = document.createElement("textarea");
    const div = document.createElement("div");
    expect(isEditableInputElement(input)).toBe(true);
    expect(isEditableInputElement(textarea)).toBe(true);
    expect(isEditableInputElement(div)).toBe(false);
  });
});

describe("Interactive Editor Turkish UI panels & stale AI protection", () => {
  beforeEach(() => {
    useEditorStore.setState({
      documentId: "doc-test-001",
      snapshot: makeSampleSnapshot(),
      selectedRegionId: "reg-001",
      selectedLayerId: "tl-reg-001",
      activeTool: "select",
      validation: {
        passed: true,
        revision: 3,
        source_file_unchanged: true,
        source_fingerprint_verified: true,
        dimensions_match: true,
        outside_allowed_changed_pixels: 0,
        protected_pixels_changed: 0,
        rolled_back_cleaning_patches: [],
        overflow_text_layers: [],
        stale_cleaning_regions: [],
        review_required_regions: ["reg-001"],
        warnings: [],
        issues: [],
      },
      activeAiRequests: {},
      editorError: null,
    });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("switches active tool from EditorToolbar", () => {
    render(<EditorToolbar />);
    const brushBtn = screen.getByLabelText("Maske Fırçası (Silinecek Alan)");
    fireEvent.click(brushBtn);
    expect(useEditorStore.getState().activeTool).toBe("brush");
  });

  it("renders locked original layer and editable text layer in LayerPanel", () => {
    render(<LayerPanel />);
    expect(screen.getByText("Orijinal Görsel")).toBeInTheDocument();
    expect(screen.getByText("Metin (reg-001)")).toBeInTheDocument();
    const origVisBtn = screen.getByLabelText("Orijinal Görsel görünürlük");
    expect(origVisBtn).toBeDisabled();
  });

  it("displays stale AI candidate warning clearly in OcrTranslationPanel and ignores foreign document AI events", () => {
    render(<OcrTranslationPanel />);
    expect(screen.getByText("Selam millet!")).toBeInTheDocument();
    expect(screen.getByText(/Eski Revizyon/)).toBeInTheDocument();

    // Foreign document event must NEVER overwrite the active document snapshot!
    act(() => {
      useEditorStore.getState().handleAiEvent({
        request_id: "req-foreign",
        document_id: "doc-other-999",
        region_id: "reg-999",
        kind: "region_translation",
        base_revision: 1,
        snapshot: {
          ...makeSampleSnapshot(),
          document: { ...makeSampleSnapshot().document, document_id: "doc-other-999" },
        },
        candidate: null,
        error: null,
      });
    });
    expect(useEditorStore.getState().snapshot?.document.document_id).toBe("doc-test-001");
  });

  it("renders authoritative Rust validation integrity report in ReviewPanel", () => {
    render(<ReviewPanel />);
    expect(screen.getByText("Tüm bütünlük kontrolleri geçti")).toBeInTheDocument();
    expect(screen.getByText("Doğrulandı")).toBeInTheDocument();
  });
});
