import {
  BoxSelect,
  Eraser,
  Eye,
  Hand,
  Hexagon,
  MousePointer2,
  Paintbrush,
  PlusSquare,
  Shield,
  Stamp,
  Type,
} from "lucide-react";
import type { EditorToolId } from "../../../types/editor";
import { useEditorStore } from "../stores/useEditorStore";

const TOOLS: Array<{
  id: EditorToolId;
  label: string;
  shortcut: string;
  icon: typeof MousePointer2;
}> = [
  { id: "select", label: "Seçim ve Dönüştürme", shortcut: "V", icon: MousePointer2 },
  { id: "pan", label: "Görünümü Kaydır (Pan)", shortcut: "H", icon: Hand },
  { id: "text", label: "Metin Katmanı Ekle / Düzenle", shortcut: "T", icon: Type },
  { id: "brush", label: "Maske Fırçası (Silinecek Alan)", shortcut: "B", icon: Paintbrush },
  { id: "eraser", label: "Maske Silgisi", shortcut: "E", icon: Eraser },
  { id: "protect", label: "Çizim Koruma Fırçası", shortcut: "P", icon: Shield },
  { id: "rect_select", label: "Dikdörtgen Maske Seçimi", shortcut: "M", icon: BoxSelect },
  { id: "polygon_select", label: "Çokgen (Poligon) Maske Seçimi", shortcut: "L", icon: Hexagon },
  { id: "clone", label: "Klonlama Damgası (Alt+Tık Kaynak)", shortcut: "S", icon: Stamp },
  { id: "add_region", label: "Yeni Metin Bölgesi Ekle", shortcut: "R", icon: PlusSquare },
];

export function EditorToolbar() {
  const activeTool = useEditorStore((s) => s.activeTool);
  const setActiveTool = useEditorStore((s) => s.setActiveTool);
  const viewMode = useEditorStore((s) => s.viewMode);
  const setViewMode = useEditorStore((s) => s.setViewMode);
  const showRegions = useEditorStore((s) => s.showRegions);
  const showMaskOverlay = useEditorStore((s) => s.showMaskOverlay);
  const showTextBoxes = useEditorStore((s) => s.showTextBoxes);
  const setOverlayFlag = useEditorStore((s) => s.setOverlayFlag);

  return (
    <aside className="editor-toolbar" aria-label="Editör Araç Çubuğu">
      <div className="editor-tool-group">
        {TOOLS.map(({ id, label, shortcut, icon: Icon }) => (
          <button
            key={id}
            type="button"
            className={`editor-tool-btn ${activeTool === id ? "active" : ""}`}
            title={`${label} (${shortcut})`}
            aria-label={label}
            aria-pressed={activeTool === id}
            onClick={() => setActiveTool(id)}
          >
            <Icon size={16} />
            <span className="tool-key">{shortcut}</span>
          </button>
        ))}
      </div>

      <div className="editor-tool-divider" />

      <div className="editor-tool-group">
        <button
          type="button"
          className={`editor-tool-btn ${viewMode === "original" ? "active" : ""}`}
          title="Orijinal / Düzenlenmiş Görünüm Değiştir"
          aria-label="Orijinal görünüm"
          aria-pressed={viewMode === "original"}
          onClick={() => setViewMode(viewMode === "original" ? "composite" : "original")}
        >
          <Eye size={15} />
          <span className="tool-key">{viewMode === "original" ? "ORJ" : "SON"}</span>
        </button>

        <button
          type="button"
          className={`editor-tool-btn ${showRegions ? "active" : ""}`}
          title="Algılama Bölgelerini Göster/Gizle"
          aria-label="Bölgeleri göster"
          aria-pressed={showRegions}
          onClick={() => setOverlayFlag("showRegions", !showRegions)}
        >
          <span style={{ fontSize: 10, fontWeight: 700 }}>BLG</span>
        </button>

        <button
          type="button"
          className={`editor-tool-btn ${showMaskOverlay ? "active" : ""}`}
          title="Maske Katmanını Göster/Gizle"
          aria-label="Maskeyi göster"
          aria-pressed={showMaskOverlay}
          onClick={() => setOverlayFlag("showMaskOverlay", !showMaskOverlay)}
        >
          <span style={{ fontSize: 10, fontWeight: 700 }}>MSK</span>
        </button>

        <button
          type="button"
          className={`editor-tool-btn ${showTextBoxes ? "active" : ""}`}
          title="Metin Kutularını Göster/Gizle"
          aria-label="Metin kutularını göster"
          aria-pressed={showTextBoxes}
          onClick={() => setOverlayFlag("showTextBoxes", !showTextBoxes)}
        >
          <span style={{ fontSize: 10, fontWeight: 700 }}>MTN</span>
        </button>
      </div>
    </aside>
  );
}
