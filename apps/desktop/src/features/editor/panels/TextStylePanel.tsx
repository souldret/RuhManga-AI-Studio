import { useEffect, useState } from "react";
import { Copy, Plus, Trash2 } from "lucide-react";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import { useEditorStore } from "../stores/useEditorStore";
import { hexToRgb, rgbToHex } from "../utils/coordinates";

export function TextStylePanel() {
  const snapshot = useEditorStore((s) => s.snapshot);
  const selectedLayerId = useEditorStore((s) => s.selectedLayerId);
  const applyCommand = useEditorStore((s) => s.applyCommand);
  const fonts = useDesktopStore((s) => s.fonts);

  const doc = snapshot?.document;
  const layer = doc?.text_layers.find((t) => t.layer_id === selectedLayerId) ?? null;

  const [textDraft, setTextDraft] = useState("");
  const [fontSize, setFontSize] = useState<number>(22);
  const [rotation, setRotation] = useState<number>(0);
  const [lineSpacing, setLineSpacing] = useState<number>(1.2);
  const [letterSpacing, setLetterSpacing] = useState<number>(0);
  const [opacity, setOpacity] = useState<number>(1);
  const [fillHex, setFillHex] = useState("#12141a");
  const [strokeHex, setStrokeHex] = useState("#ffffff");
  const [strokeWidth, setStrokeWidth] = useState<number>(2.5);

  useEffect(() => {
    if (!layer) return;
    setTextDraft(layer.text);
    setFontSize(Math.round(layer.explicit_font_size_px ?? 22));
    setRotation(layer.style.rotation_degrees);
    setLineSpacing(layer.style.line_spacing_multiplier);
    setLetterSpacing(layer.style.letter_spacing_px);
    setOpacity(layer.opacity);
    setFillHex(rgbToHex(layer.fill_rgb));
    setStrokeHex(rgbToHex(layer.style.stroke.color));
    setStrokeWidth(layer.style.stroke.width_px);
  }, [layer]);

  if (!doc) return null;

  const uniqueFamilies = Array.from(new Set(fonts.map((f) => f.family)));

  const updateLayerStyle = (
    patch: Partial<NonNullable<typeof layer>["style"]>,
    extra?: {
      text?: string;
      explicit_font_size_px?: number | null;
      fill_rgb?: [number, number, number];
      opacity?: number;
    }
  ) => {
    if (!layer) return;
    void applyCommand({
      type: "update_text_layer",
      layer_id: layer.layer_id,
      text: extra?.text,
      explicit_font_size_px: extra?.explicit_font_size_px,
      fill_rgb: extra?.fill_rgb,
      opacity: extra?.opacity,
      style: { ...layer.style, ...patch },
    });
  };

  return (
    <div className="editor-panel-body">
      <div className="editor-section-row">
        <span className="section-title" style={{ marginBottom: 0 }}>
          Metin ve Tipografi
        </span>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() =>
            void applyCommand({
              type: "create_manual_text_layer",
              text: "Yeni Metin Katmanı",
              bounds: {
                x0: Math.round(doc.image_width * 0.2),
                y0: Math.round(doc.image_height * 0.2),
                x1: Math.round(doc.image_width * 0.55),
                y1: Math.round(doc.image_height * 0.32),
              },
            })
          }
        >
          <Plus size={12} /> Manuel Metin
        </button>
      </div>

      {!layer ? (
        <div style={{ color: "var(--text-muted)", fontSize: 12 }}>
          Stil düzenlemek için bir metin katmanı seçin veya yeni manuel metin ekleyin.
        </div>
      ) : (
        <div className="editor-subsection">
          <div className="editor-section-row">
            <span className="mono" style={{ fontSize: 11 }}>
              {layer.layer_id}
            </span>
            <div style={{ display: "flex", gap: 4 }}>
              {layer.overflow_detected && <span className="badge badge-err">Taşma Var</span>}
              {layer.missing_glyphs > 0 && (
                <span className="badge badge-warn">Eksik Glif: {layer.missing_glyphs}</span>
              )}
              {layer.fallback_used && <span className="badge badge-info">Yedek Font</span>}
            </div>
          </div>

          <div className="field">
            <label>Katman Metni</label>
            <textarea
              className="textarea"
              rows={3}
              value={textDraft}
              onChange={(e) => setTextDraft(e.target.value)}
            />
            <button
              type="button"
              className="btn btn-sm btn-primary"
              style={{ marginTop: 4 }}
              onClick={() => updateLayerStyle({}, { text: textDraft })}
            >
              Metni Yeniden Diz (Rust Cosmic Text)
            </button>
          </div>

          <div className="field">
            <label>Yazı Tipi (Türkçe Destekli)</label>
            <select
              className="select"
              value={layer.style.font_family ?? layer.resolved_font_family ?? ""}
              onChange={(e) => updateLayerStyle({ font_family: e.target.value || null })}
            >
              <option value="">Otomatik (Balon Stiline Göre)</option>
              {uniqueFamilies.map((fam) => (
                <option key={fam} value={fam}>
                  {fam}
                </option>
              ))}
            </select>
          </div>

          <div className="editor-grid-2">
            <div className="field">
              <label>Boyut ({fontSize} px)</label>
              <input
                type="range"
                min={11}
                max={72}
                value={fontSize}
                onChange={(e) => setFontSize(Number(e.target.value))}
                onMouseUp={() => updateLayerStyle({}, { explicit_font_size_px: fontSize })}
              />
            </div>
            <div className="field">
              <label>Döndürme ({rotation}°)</label>
              <input
                type="range"
                min={-180}
                max={180}
                value={rotation}
                onChange={(e) => setRotation(Number(e.target.value))}
                onMouseUp={() => updateLayerStyle({ rotation_degrees: rotation })}
              />
            </div>
          </div>

          <div className="editor-grid-2">
            <div className="field">
              <label>Satır Aralığı ({lineSpacing.toFixed(2)})</label>
              <input
                type="range"
                min={0.9}
                max={2.0}
                step={0.05}
                value={lineSpacing}
                onChange={(e) => setLineSpacing(Number(e.target.value))}
                onMouseUp={() => updateLayerStyle({ line_spacing_multiplier: lineSpacing })}
              />
            </div>
            <div className="field">
              <label>Harf Aralığı ({letterSpacing} px)</label>
              <input
                type="range"
                min={-2}
                max={8}
                step={0.5}
                value={letterSpacing}
                onChange={(e) => setLetterSpacing(Number(e.target.value))}
                onMouseUp={() => updateLayerStyle({ letter_spacing_px: letterSpacing })}
              />
            </div>
          </div>

          <div className="editor-grid-2">
            <div className="field">
              <label>Metin Rengi</label>
              <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="color"
                  value={fillHex}
                  onChange={(e) => {
                    setFillHex(e.target.value);
                    updateLayerStyle({}, { fill_rgb: hexToRgb(e.target.value) });
                  }}
                />
                <span className="mono" style={{ fontSize: 11 }}>
                  {fillHex}
                </span>
              </div>
            </div>
            <div className="field">
              <label>Opaklık ({Math.round(opacity * 100)}%)</label>
              <input
                type="range"
                min={0.1}
                max={1}
                step={0.05}
                value={opacity}
                onChange={(e) => setOpacity(Number(e.target.value))}
                onMouseUp={() => updateLayerStyle({}, { opacity })}
              />
            </div>
          </div>

          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            <button
              type="button"
              className={`btn btn-sm ${layer.style.font_weight === "bold" ? "btn-primary" : ""}`}
              onClick={() =>
                updateLayerStyle({
                  font_weight: layer.style.font_weight === "bold" ? "regular" : "bold",
                })
              }
            >
              Kalın
            </button>
            <button
              type="button"
              className={`btn btn-sm ${layer.style.font_slant === "italic" ? "btn-primary" : ""}`}
              onClick={() =>
                updateLayerStyle({
                  font_slant: layer.style.font_slant === "italic" ? "normal" : "italic",
                })
              }
            >
              İtalik
            </button>
            <button
              type="button"
              className={`btn btn-sm ${layer.style.uppercase ? "btn-primary" : ""}`}
              onClick={() => updateLayerStyle({ uppercase: !layer.style.uppercase })}
            >
              BÜYÜK HARF (İ/I)
            </button>
            <select
              className="select"
              style={{ width: 92 }}
              value={layer.style.horizontal_alignment}
              aria-label="Hizalama"
              onChange={(e) =>
                updateLayerStyle({
                  horizontal_alignment: e.target.value as "left" | "center" | "right",
                })
              }
            >
              <option value="left">Sol</option>
              <option value="center">Orta</option>
              <option value="right">Sağ</option>
            </select>
          </div>

          {/* Stroke & Shadow */}
          <div className="editor-grid-2">
            <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={layer.style.stroke.enabled}
                onChange={(e) =>
                  updateLayerStyle({
                    stroke: { ...layer.style.stroke, enabled: e.target.checked },
                  })
                }
              />
              Dış Çizgi ({strokeWidth}px)
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={layer.style.shadow.enabled}
                onChange={(e) =>
                  updateLayerStyle({
                    shadow: { ...layer.style.shadow, enabled: e.target.checked },
                  })
                }
              />
              Gölge
            </label>
          </div>

          {layer.style.stroke.enabled && (
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
              <input
                type="color"
                value={strokeHex}
                onChange={(e) => {
                  setStrokeHex(e.target.value);
                  updateLayerStyle({
                    stroke: { ...layer.style.stroke, color: hexToRgb(e.target.value) },
                  });
                }}
              />
              <input
                type="range"
                min={0.5}
                max={10}
                step={0.5}
                value={strokeWidth}
                onChange={(e) => setStrokeWidth(Number(e.target.value))}
                onMouseUp={() =>
                  updateLayerStyle({
                    stroke: { ...layer.style.stroke, width_px: strokeWidth },
                  })
                }
              />
            </div>
          )}

          <div style={{ display: "flex", gap: 6, paddingTop: 4 }}>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() =>
                void applyCommand({ type: "duplicate_text_layer", layer_id: layer.layer_id })
              }
            >
              <Copy size={12} /> Çoğalt
            </button>
            <button
              type="button"
              className="btn btn-sm btn-danger"
              disabled={layer.locked}
              onClick={() =>
                void applyCommand({ type: "delete_layer", layer_id: layer.layer_id })
              }
            >
              <Trash2 size={12} /> Sil
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
