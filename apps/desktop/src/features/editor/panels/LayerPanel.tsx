import { ArrowDown, ArrowUp, Copy, Eye, EyeOff, Lock, Trash2, Unlock } from "lucide-react";
import { useEditorStore } from "../stores/useEditorStore";

export function LayerPanel() {
  const snapshot = useEditorStore((s) => s.snapshot);
  const selectedLayerId = useEditorStore((s) => s.selectedLayerId);
  const selectLayer = useEditorStore((s) => s.selectLayer);
  const applyCommand = useEditorStore((s) => s.applyCommand);

  const doc = snapshot?.document;
  if (!doc) return null;

  // Render top-most layer first (reverse stack order)
  const ordered = [...doc.layer_stack].reverse();

  return (
    <div className="editor-panel-body">
      <div className="section-title">Katman Yığını ({doc.layer_stack.length})</div>
      <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginBottom: 8 }}>
        Orijinal görsel daima en altta kilitli olarak korunur ve asla değiştirilmez.
      </div>

      <div className="editor-layer-list">
        {ordered.map((entry) => {
          const isOrig = entry.kind === "original_image";
          const isText =
            entry.kind === "translation_text" || entry.kind === "manual_text";
          const textIndex = isText
            ? doc.text_layers.findIndex((t) => t.layer_id === entry.layer_id)
            : -1;
          const isSelected = entry.layer_id === selectedLayerId;

          return (
            <div
              key={entry.layer_id}
              className={`editor-layer-row ${isSelected ? "active" : ""}`}
              onClick={() => {
                if (isText) selectLayer(entry.layer_id);
              }}
            >
              <button
                type="button"
                className="icon-btn-xs"
                disabled={isOrig}
                title={entry.visible ? "Gizle" : "Göster"}
                aria-label={`${entry.name} görünürlük`}
                onClick={(e) => {
                  e.stopPropagation();
                  void applyCommand({
                    type: "set_layer_visibility",
                    layer_id: entry.layer_id,
                    visible: !entry.visible,
                  });
                }}
              >
                {entry.visible ? <Eye size={13} /> : <EyeOff size={13} />}
              </button>

              <div style={{ flex: 1, minWidth: 0 }}>
                <div className="editor-layer-name">{entry.name}</div>
                <div style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                  {entry.kind === "original_image"
                    ? "Orijinal Görsel (Salt Okunur)"
                    : entry.kind === "cleaning_patch"
                      ? "Temizleme Yaması"
                      : entry.kind === "manual_artwork_patch"
                        ? "Klon / Çizim Yaması"
                        : entry.kind === "manual_text"
                          ? "Manuel Metin Katmanı"
                          : "Çeviri Metin Katmanı"}
                </div>
              </div>

              {isText && (
                <>
                  <button
                    type="button"
                    className="icon-btn-xs"
                    disabled={textIndex >= doc.text_layers.length - 1}
                    title="Yukarı Taşı"
                    aria-label="Yukarı taşı"
                    onClick={(e) => {
                      e.stopPropagation();
                      void applyCommand({
                        type: "reorder_text_layer",
                        layer_id: entry.layer_id,
                        new_index: textIndex + 1,
                      });
                    }}
                  >
                    <ArrowUp size={12} />
                  </button>
                  <button
                    type="button"
                    className="icon-btn-xs"
                    disabled={textIndex <= 0}
                    title="Aşağı Taşı"
                    aria-label="Aşağı taşı"
                    onClick={(e) => {
                      e.stopPropagation();
                      void applyCommand({
                        type: "reorder_text_layer",
                        layer_id: entry.layer_id,
                        new_index: Math.max(0, textIndex - 1),
                      });
                    }}
                  >
                    <ArrowDown size={12} />
                  </button>
                  <button
                    type="button"
                    className="icon-btn-xs"
                    title="Çoğalt"
                    aria-label="Çoğalt"
                    onClick={(e) => {
                      e.stopPropagation();
                      void applyCommand({
                        type: "duplicate_text_layer",
                        layer_id: entry.layer_id,
                      });
                    }}
                  >
                    <Copy size={12} />
                  </button>
                </>
              )}

              <button
                type="button"
                className="icon-btn-xs"
                disabled={isOrig}
                title={entry.locked ? "Kilidi Aç" : "Kilitle"}
                aria-label={`${entry.name} kilidi`}
                onClick={(e) => {
                  e.stopPropagation();
                  void applyCommand({
                    type: "set_layer_locked",
                    layer_id: entry.layer_id,
                    locked: !entry.locked,
                  });
                }}
              >
                {entry.locked ? <Lock size={12} /> : <Unlock size={12} />}
              </button>

              {!isOrig && (
                <button
                  type="button"
                  className="icon-btn-xs"
                  disabled={entry.locked}
                  title="Sil / Kaldır"
                  aria-label={`${entry.name} sil`}
                  onClick={(e) => {
                    e.stopPropagation();
                    void applyCommand({ type: "delete_layer", layer_id: entry.layer_id });
                  }}
                >
                  <Trash2 size={12} />
                </button>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
