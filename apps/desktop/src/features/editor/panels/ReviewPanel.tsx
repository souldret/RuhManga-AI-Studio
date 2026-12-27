import { useMemo, useState } from "react";
import { AlertTriangle, CheckCircle2, ChevronLeft, ChevronRight, ShieldCheck } from "lucide-react";
import { useEditorStore } from "../stores/useEditorStore";

type ReviewFilter = "all" | "needs_review" | "locked" | "stale";

export function ReviewPanel() {
  const snapshot = useEditorStore((s) => s.snapshot);
  const validation = useEditorStore((s) => s.validation);
  const selectedRegionId = useEditorStore((s) => s.selectedRegionId);
  const selectRegion = useEditorStore((s) => s.selectRegion);
  const applyCommand = useEditorStore((s) => s.applyCommand);
  const validateNow = useEditorStore((s) => s.validateNow);

  const [filter, setFilter] = useState<ReviewFilter>("all");
  const doc = snapshot?.document;

  const filteredRegions = useMemo(() => {
    if (!doc) return [];
    return doc.regions.filter((r) => {
      if (filter === "needs_review") return r.review_required && !r.human_reviewed;
      if (filter === "locked") return r.translation.locked;
      if (filter === "stale")
        return r.ocr.stale || r.translation.stale || Boolean(r.mask?.cleaning_stale);
      return true;
    });
  }, [doc, filter]);

  if (!doc) return null;

  const currentIdx = filteredRegions.findIndex((r) => r.region_id === selectedRegionId);

  const jump = (delta: number) => {
    if (filteredRegions.length === 0) return;
    const next = (currentIdx + delta + filteredRegions.length) % filteredRegions.length;
    const target = filteredRegions[next];
    if (target) selectRegion(target.region_id);
  };

  return (
    <div className="editor-panel-body">
      {/* Authoritative Rust Validation Summary */}
      <div className="editor-subsection">
        <div className="editor-section-row">
          <span className="section-title" style={{ marginBottom: 0 }}>
            Bütünlük ve Doğrulama
          </span>
          <button type="button" className="btn btn-sm" onClick={() => void validateNow()}>
            <ShieldCheck size={12} /> Doğrula
          </button>
        </div>

        {validation && (
          <div className="editor-validation-box">
            <div style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
              {validation.passed ? (
                <CheckCircle2 size={14} color="var(--ok)" />
              ) : (
                <AlertTriangle size={14} color="var(--warn)" />
              )}
              {validation.passed ? "Tüm bütünlük kontrolleri geçti" : "Doğrulama dikkat gerektiriyor"}
            </div>
            <div className="editor-kv">
              <span>Orijinal dosya değişmedi</span>
              <strong>{validation.source_file_unchanged ? "Doğrulandı" : "HATA"}</strong>
            </div>
            <div className="editor-kv">
              <span>Maske dışı değişen piksel</span>
              <strong className="mono">{validation.outside_allowed_changed_pixels}</strong>
            </div>
            <div className="editor-kv">
              <span>Korunan değişen piksel</span>
              <strong className="mono">{validation.protected_pixels_changed}</strong>
            </div>
            <div className="editor-kv">
              <span>Geri alınan temizleme yaması</span>
              <strong className="mono">{validation.rolled_back_cleaning_patches.length}</strong>
            </div>
            {validation.warnings.map((w, i) => (
              <div key={i} style={{ fontSize: 11, color: "var(--warn)" }}>
                • {w}
              </div>
            ))}
            {validation.issues.map((e, i) => (
              <div key={i} style={{ fontSize: 11, color: "var(--err)" }}>
                • {e}
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Review Queue Navigator */}
      <div className="editor-subsection">
        <div className="editor-section-row">
          <span className="section-title" style={{ marginBottom: 0 }}>
            İnceleme Kuyruğu ({filteredRegions.length})
          </span>
          <div style={{ display: "flex", gap: 4 }}>
            <button
              type="button"
              className="btn btn-sm"
              aria-label="Önceki bölge"
              onClick={() => jump(-1)}
            >
              <ChevronLeft size={12} />
            </button>
            <button
              type="button"
              className="btn btn-sm"
              aria-label="Sonraki bölge"
              onClick={() => jump(1)}
            >
              <ChevronRight size={12} />
            </button>
          </div>
        </div>

        <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
          {(
            [
              ["all", "Tümü"],
              ["needs_review", "İnceleme"],
              ["stale", "Güncel Değil"],
              ["locked", "Kilitli"],
            ] as Array<[ReviewFilter, string]>
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              className={`btn btn-sm ${filter === id ? "btn-primary" : ""}`}
              onClick={() => setFilter(id)}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="editor-region-list" style={{ maxHeight: 240 }}>
          {filteredRegions.map((r) => (
            <div
              key={r.region_id}
              className={`editor-list-item ${r.region_id === selectedRegionId ? "active" : ""}`}
              onClick={() => selectRegion(r.region_id)}
              style={{ cursor: "pointer" }}
            >
              <div>
                <div className="mono" style={{ fontSize: 11 }}>
                  {r.region_id}
                </div>
                <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                  {r.translation.user_edited_translation ??
                    r.translation.ai_translation ??
                    "(çeviri yok)"}
                </div>
              </div>
              <button
                type="button"
                className={`btn btn-sm ${r.human_reviewed ? "btn-primary" : ""}`}
                onClick={(e) => {
                  e.stopPropagation();
                  void applyCommand({
                    type: "mark_human_reviewed",
                    region_id: r.region_id,
                    reviewed: !r.human_reviewed,
                  });
                }}
              >
                {r.human_reviewed ? "İncelendi" : "Onayla"}
              </button>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
