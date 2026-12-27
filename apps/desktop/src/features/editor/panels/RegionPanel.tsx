import { useEffect, useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import type { DetectionClass } from "../../../types/editor";
import { useEditorStore } from "../stores/useEditorStore";

export function RegionPanel() {
  const snapshot = useEditorStore((s) => s.snapshot);
  const selectedRegionId = useEditorStore((s) => s.selectedRegionId);
  const selectRegion = useEditorStore((s) => s.selectRegion);
  const applyCommand = useEditorStore((s) => s.applyCommand);

  const doc = snapshot?.document;
  const region = doc?.regions.find((r) => r.region_id === selectedRegionId) ?? null;

  const [x1, setX1] = useState(0);
  const [y1, setY1] = useState(0);
  const [x2, setX2] = useState(100);
  const [y2, setY2] = useState(100);
  const [readingOrder, setReadingOrder] = useState("");

  useEffect(() => {
    if (!region) return;
    setX1(Math.round(region.bbox.x1));
    setY1(Math.round(region.bbox.y1));
    setX2(Math.round(region.bbox.x2));
    setY2(Math.round(region.bbox.y2));
    setReadingOrder(region.reading_order != null ? String(region.reading_order) : "");
  }, [region]);

  if (!doc) return null;

  return (
    <div className="editor-panel-body">
      <div className="editor-section-row">
        <div className="section-title" style={{ marginBottom: 0 }}>
          Bölgeler ({doc.regions.length})
        </div>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() =>
            void applyCommand({
              type: "create_region",
              class: "text_bubble",
              bbox: {
                x1: Math.round(doc.image_width * 0.15),
                y1: Math.round(doc.image_height * 0.15),
                x2: Math.round(doc.image_width * 0.45),
                y2: Math.round(doc.image_height * 0.28),
              },
            })
          }
        >
          <Plus size={12} /> Yeni Bölge
        </button>
      </div>

      <div className="editor-region-list">
        {doc.regions.map((r, idx) => (
          <button
            key={r.region_id}
            type="button"
            className={`editor-list-item ${r.region_id === selectedRegionId ? "active" : ""}`}
            onClick={() => selectRegion(r.region_id)}
          >
            <span className="mono" style={{ fontSize: 11 }}>
              #{r.reading_order ?? idx + 1} · {r.region_id}
            </span>
            <span className={`badge ${r.review_required ? "badge-warn" : "badge-neutral"}`}>
              {r.class === "text_bubble"
                ? "Balon İçi"
                : r.class === "text_free"
                  ? "Serbest Metin"
                  : "Balon"}
            </span>
          </button>
        ))}
        {doc.regions.length === 0 && (
          <div style={{ fontSize: 12, color: "var(--text-muted)", padding: 8 }}>
            Henüz bölge yok. Sol araç çubuğundan <strong>R</strong> aracıyla bölge çizebilirsiniz.
          </div>
        )}
      </div>

      {region && (
        <div className="editor-subsection">
          <div className="section-title">Seçili Bölge: {region.region_id}</div>

          <div className="field">
            <label>Bölge Sınıfı</label>
            <select
              className="select"
              value={region.class}
              onChange={(e) =>
                void applyCommand({
                  type: "update_region",
                  region_id: region.region_id,
                  class: e.target.value as DetectionClass,
                })
              }
            >
              <option value="text_bubble">Balon İçi Metin (text_bubble)</option>
              <option value="text_free">Balon Dışı / Serbest Metin (text_free)</option>
              <option value="bubble">Konuşma Balonu (bubble)</option>
            </select>
          </div>

          <div className="editor-grid-2">
            <div className="field">
              <label>X1</label>
              <input
                type="number"
                className="input"
                value={x1}
                onChange={(e) => setX1(Number(e.target.value))}
              />
            </div>
            <div className="field">
              <label>Y1</label>
              <input
                type="number"
                className="input"
                value={y1}
                onChange={(e) => setY1(Number(e.target.value))}
              />
            </div>
            <div className="field">
              <label>X2</label>
              <input
                type="number"
                className="input"
                value={x2}
                onChange={(e) => setX2(Number(e.target.value))}
              />
            </div>
            <div className="field">
              <label>Y2</label>
              <input
                type="number"
                className="input"
                value={y2}
                onChange={(e) => setY2(Number(e.target.value))}
              />
            </div>
          </div>

          <button
            type="button"
            className="btn btn-sm"
            onClick={() =>
              void applyCommand({
                type: "update_region",
                region_id: region.region_id,
                bbox: { x1, y1, x2, y2 },
                reading_order: readingOrder.trim() ? Number(readingOrder) : null,
              })
            }
          >
            Koordinatları Uygula
          </button>

          <div className="field">
            <label>Balon Geometri Şekli (Dizgi Güvenli Alanı)</label>
            <div style={{ display: "flex", gap: 6 }}>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() =>
                  void applyCommand({
                    type: "set_bubble_geometry",
                    region_id: region.region_id,
                    geometry: {
                      kind: "rectangle",
                      rect: {
                        x0: Math.round(region.bbox.x1),
                        y0: Math.round(region.bbox.y1),
                        x1: Math.round(region.bbox.x2),
                        y1: Math.round(region.bbox.y2),
                      },
                      padding_px: 6,
                    },
                  })
                }
              >
                Dikdörtgen
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() =>
                  void applyCommand({
                    type: "set_bubble_geometry",
                    region_id: region.region_id,
                    geometry: {
                      kind: "ellipse",
                      center_x: (region.bbox.x1 + region.bbox.x2) / 2,
                      center_y: (region.bbox.y1 + region.bbox.y2) / 2,
                      radius_x: Math.max(12, (region.bbox.x2 - region.bbox.x1) / 2),
                      radius_y: Math.max(12, (region.bbox.y2 - region.bbox.y1) / 2),
                      padding_px: 6,
                    },
                  })
                }
              >
                Elips Balon
              </button>
            </div>
          </div>

          <div className="field">
            <label>Okuma Sırası</label>
            <input
              type="number"
              className="input"
              value={readingOrder}
              onChange={(e) => setReadingOrder(e.target.value)}
            />
          </div>

          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
            <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={region.excluded}
                onChange={(e) =>
                  void applyCommand({
                    type: "update_region",
                    region_id: region.region_id,
                    excluded: e.target.checked,
                  })
                }
              />
              İşlemden Hariç Tut
            </label>
            <button
              type="button"
              className="btn btn-sm btn-danger"
              onClick={() =>
                void applyCommand({ type: "delete_region", region_id: region.region_id })
              }
            >
              <Trash2 size={12} /> Bölgeyi Sil
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
