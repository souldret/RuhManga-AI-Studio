import { Check, Eraser, Paintbrush, RotateCcw, Shield, Sparkles, Stamp, X } from "lucide-react";
import type {
  BrushShape,
  CloneSourcePolicy,
  MaskSelectionOperation,
  RegionCleanMethod,
} from "../../../types/editor";
import { useEditorStore } from "../stores/useEditorStore";

export function MaskCleanerPanel() {
  const snapshot = useEditorStore((s) => s.snapshot);
  const selectedRegionId = useEditorStore((s) => s.selectedRegionId);
  const activeTool = useEditorStore((s) => s.activeTool);
  const brushDiameter = useEditorStore((s) => s.brushDiameter);
  const brushShape = useEditorStore((s) => s.brushShape);
  const selectionOp = useEditorStore((s) => s.selectionOp);
  const cloneSource = useEditorStore((s) => s.cloneSource);
  const clonePolicy = useEditorStore((s) => s.clonePolicy);
  const cloneOpacity = useEditorStore((s) => s.cloneOpacity);
  const showMaskOverlay = useEditorStore((s) => s.showMaskOverlay);
  const activeAiRequests = useEditorStore((s) => s.activeAiRequests);

  const setActiveTool = useEditorStore((s) => s.setActiveTool);
  const setBrushDiameter = useEditorStore((s) => s.setBrushDiameter);
  const setBrushShape = useEditorStore((s) => s.setBrushShape);
  const setSelectionOp = useEditorStore((s) => s.setSelectionOp);
  const setClonePolicy = useEditorStore((s) => s.setClonePolicy);
  const setCloneOpacity = useEditorStore((s) => s.setCloneOpacity);
  const setOverlayFlag = useEditorStore((s) => s.setOverlayFlag);
  const applyCommand = useEditorStore((s) => s.applyCommand);
  const requestRegionCleaning = useEditorStore((s) => s.requestRegionCleaning);

  const doc = snapshot?.document;
  const region = doc?.regions.find((r) => r.region_id === selectedRegionId) ?? null;
  const cleaningCandidates =
    doc?.ai_candidates.filter(
      (c) => c.kind === "region_cleaning" && (!region || c.region_id === region.region_id)
    ) ?? [];
  const busyAi =
    region != null && Object.values(activeAiRequests).some((r) => r.region_id === region.region_id);

  if (!doc) return null;

  return (
    <div className="editor-panel-body">
      <div className="editor-subsection">
        <div className="editor-section-row">
          <span className="section-title" style={{ marginBottom: 0 }}>
            Maske Boyama ve Koruma
          </span>
          <label style={{ display: "flex", alignItems: "center", gap: 5, fontSize: 11.5 }}>
            <input
              type="checkbox"
              checked={showMaskOverlay}
              onChange={(e) => setOverlayFlag("showMaskOverlay", e.target.checked)}
            />
            Maskeyi Göster
          </label>
        </div>

        <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
          <button
            type="button"
            className={`btn btn-sm ${activeTool === "brush" ? "btn-primary" : ""}`}
            onClick={() => {
              setActiveTool("brush");
              setOverlayFlag("showMaskOverlay", true);
            }}
          >
            <Paintbrush size={12} /> Fırça (B)
          </button>
          <button
            type="button"
            className={`btn btn-sm ${activeTool === "eraser" ? "btn-primary" : ""}`}
            onClick={() => {
              setActiveTool("eraser");
              setOverlayFlag("showMaskOverlay", true);
            }}
          >
            <Eraser size={12} /> Silgi (E)
          </button>
          <button
            type="button"
            className={`btn btn-sm ${activeTool === "protect" ? "btn-primary" : ""}`}
            onClick={() => {
              setActiveTool("protect");
              setOverlayFlag("showMaskOverlay", true);
            }}
          >
            <Shield size={12} /> Koruma (P)
          </button>
          <button
            type="button"
            className={`btn btn-sm ${activeTool === "clone" ? "btn-primary" : ""}`}
            onClick={() => setActiveTool("clone")}
          >
            <Stamp size={12} /> Klonla (S)
          </button>
        </div>

        <div className="editor-grid-2">
          <div className="field">
            <label>Fırça Çapı ({brushDiameter} px)</label>
            <input
              type="range"
              min={2}
              max={128}
              value={brushDiameter}
              onChange={(e) => setBrushDiameter(Number(e.target.value))}
            />
          </div>
          <div className="field">
            <label>Fırça Şekli</label>
            <select
              className="select"
              value={brushShape}
              onChange={(e) => setBrushShape(e.target.value as BrushShape)}
            >
              <option value="round">Yuvarlak</option>
              <option value="square">Kare</option>
            </select>
          </div>
        </div>

        <div className="field">
          <label>Dikdörtgen (M) / Poligon (L) Seçim İşlemi</label>
          <select
            className="select"
            value={selectionOp}
            onChange={(e) => setSelectionOp(e.target.value as MaskSelectionOperation)}
          >
            <option value="add_to_mask">Silinecek Maskeye Ekle</option>
            <option value="subtract_from_mask">Maskeden Çıkar</option>
            <option value="protect_area">Çizimi Koru (Yeşil)</option>
            <option value="unprotect_area">Korumayı Kaldır</option>
            <option value="replace_mask">Maskeyi Değiştir</option>
          </select>
        </div>

        {region && (
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
            <span className="badge badge-neutral">
              Etkin: {region.mask?.effective_pixel_count ?? 0} px
            </span>
            <span className="badge badge-ok">
              Korunan: {region.mask?.protected_pixel_count ?? 0} px
            </span>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() =>
                void applyCommand(
                  {
                    type: "apply_mask_selection",
                    selection: {
                      region_id: region.region_id,
                      operation: "invert_within_region",
                      shape: {
                        kind: "rectangle",
                        rect: {
                          x0: Math.round(region.bbox.x1),
                          y0: Math.round(region.bbox.y1),
                          x1: Math.round(region.bbox.x2),
                          y1: Math.round(region.bbox.y2),
                        },
                      },
                    },
                  },
                  region.region_id
                )
              }
            >
              Bölge İçi Ters Çevir
            </button>
          </div>
        )}
      </div>

      {/* Clone Stamp Controls */}
      <div className="editor-subsection">
        <div className="section-title">Klonlama Damgası (Tahribatsız)</div>
        <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
          Tuvalde <strong>Alt + Tık</strong> ile kaynak noktasını belirleyin, sonra sürükleyip
          boyayın.{" "}
          {cloneSource
            ? `Kaynak: (${cloneSource.x}, ${cloneSource.y})`
            : "Kaynak henüz seçilmedi."}
        </div>
        <div className="editor-grid-2">
          <div className="field">
            <label>Kaynak Politikası</label>
            <select
              className="select"
              value={clonePolicy}
              onChange={(e) => setClonePolicy(e.target.value as CloneSourcePolicy)}
            >
              <option value="immutable_original">Sadece Orijinal Görsel</option>
              <option value="committed_snapshot">Temizlenmiş Önizleme</option>
            </select>
          </div>
          <div className="field">
            <label>Opaklık ({Math.round(cloneOpacity * 100)}%)</label>
            <input
              type="range"
              min={0.1}
              max={1}
              step={0.05}
              value={cloneOpacity}
              onChange={(e) => setCloneOpacity(Number(e.target.value))}
            />
          </div>
        </div>
      </div>

      {/* Region Cleaning & Original Restoration */}
      {region && (
        <div className="editor-subsection">
          <div className="section-title">Bölgesel Temizleme ({region.region_id})</div>
          <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
            {(
              [
                ["auto", "Otomatik"],
                ["solid_fill", "Düz Dolgu"],
                ["gradient", "Gradyan"],
                ["classical_inpainting", "Klasik"],
                ["lama_ai", "LaMa Yapay Zekâ"],
              ] as Array<[RegionCleanMethod, string]>
            ).map(([m, label]) => (
              <button
                key={m}
                type="button"
                className={`btn btn-sm ${m === "lama_ai" ? "btn-primary" : ""}`}
                disabled={busyAi}
                onClick={() => void requestRegionCleaning(region.region_id, m)}
              >
                <Sparkles size={11} /> {label}
              </button>
            ))}
          </div>

          <button
            type="button"
            className="btn btn-sm"
            style={{ marginTop: 6 }}
            onClick={() =>
              void applyCommand(
                { type: "restore_original_region", region_id: region.region_id },
                region.region_id
              )
            }
          >
            <RotateCcw size={12} /> Orijinal Çizimi Geri Yükle
          </button>
        </div>
      )}

      {cleaningCandidates.length > 0 && (
        <div className="editor-subsection">
          <div className="section-title">Bekleyen Temizleme Adayları</div>
          {cleaningCandidates.map((c) => (
            <div key={c.candidate_id} className="editor-candidate-card">
              <div className="editor-section-row">
                <span className="badge badge-info">
                  {c.proposed_strategy ?? c.instruction_label}
                </span>
                {c.stale && <span className="badge badge-warn">Eski Revizyon</span>}
              </div>
              <div style={{ display: "flex", gap: 6, marginTop: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={() =>
                    void applyCommand({
                      type: "accept_ai_candidate",
                      candidate_id: c.candidate_id,
                      force_overwrite_locked: false,
                    })
                  }
                >
                  <Check size={12} /> Uygula
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    void applyCommand({
                      type: "dismiss_ai_candidate",
                      candidate_id: c.candidate_id,
                    })
                  }
                >
                  <X size={12} /> Reddet
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
