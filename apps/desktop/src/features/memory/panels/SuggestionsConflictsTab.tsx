import { useState } from "react";
import { AlertTriangle, Check, Lock, Sparkles, X } from "lucide-react";
import type { MemoryCandidate, MemoryConflict } from "../../../types/memory";
import { useMemoryStore } from "../stores/useMemoryStore";

export function SuggestionsConflictsTab({
  candidates,
  conflicts,
}: {
  candidates: MemoryCandidate[];
  conflicts: MemoryConflict[];
}) {
  const approveCandidate = useMemoryStore((s) => s.approveCandidate);
  const rejectCandidate = useMemoryStore((s) => s.rejectCandidate);
  const resolveConflict = useMemoryStore((s) => s.resolveConflict);

  const [editMap, setEditMap] = useState<Record<string, string>>({});
  const [customConflictMap, setCustomConflictMap] = useState<Record<string, string>>({});

  const pendingCandidates = candidates.filter((c) => c.status === "pending_review");
  const openConflicts = conflicts.filter((c) => c.status === "open");

  return (
    <div className="grid-2">
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <strong style={{ fontSize: 13, display: "flex", alignItems: "center", gap: 6 }}>
            <Sparkles size={14} /> Bekleyen AI / Çıkarım Önerileri ({pendingCandidates.length})
          </strong>
          <span className="badge badge-warn">İnsan Onayı Zorunlu</span>
        </div>
        <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
          AI tahminleri asla otomatik olarak güvenilir hafızaya yazılmaz. Yalnızca burada onayladığınız
          öneriler sonraki bölümlerde kullanılır.
        </div>

        {pendingCandidates.length === 0 ? (
          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
            İnceleme bekleyen öneri bulunmuyor.
          </div>
        ) : (
          pendingCandidates.map((c) => {
            const editedVal = editMap[c.candidate_id] ?? c.suggested_value;
            return (
              <div
                key={c.candidate_id}
                style={{
                  border: "1px solid var(--border)",
                  borderRadius: 8,
                  padding: 10,
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <div>
                    <span className="badge badge-info" style={{ marginRight: 6 }}>
                      {c.candidate_kind}
                    </span>
                    <strong>{c.source_term}</strong>
                  </div>
                  <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                    {c.category} {c.evidence_regions.length ? `· ${c.evidence_regions.length} kanıt` : ""}
                  </span>
                </div>
                <div className="field">
                  <label>Önerilen Türkçe Karşılık (Onaylamadan önce düzenleyebilirsiniz)</label>
                  <input
                    className="input"
                    value={editedVal}
                    onChange={(e) =>
                      setEditMap((m) => ({ ...m, [c.candidate_id]: e.target.value }))
                    }
                  />
                </div>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => void approveCandidate(c.candidate_id, editedVal, false)}
                  >
                    <Check size={12} /> Onayla
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void approveCandidate(c.candidate_id, editedVal, true)}
                  >
                    <Lock size={12} /> Onayla ve Kilitle
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm btn-danger"
                    onClick={() => void rejectCandidate(c.candidate_id)}
                  >
                    <X size={12} /> Reddet
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <strong style={{ fontSize: 13, display: "flex", alignItems: "center", gap: 6 }}>
            <AlertTriangle size={14} color="var(--warn)" /> Açık Hafıza Çelişkileri ({openConflicts.length})
          </strong>
          <span className="badge">Sessiz Üzerine Yazma Yok</span>
        </div>

        {openConflicts.length === 0 ? (
          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
            Açık hafıza çelişkisi bulunmuyor.
          </div>
        ) : (
          openConflicts.map((cf) => {
            const customVal = customConflictMap[cf.conflict_id] ?? "";
            return (
              <div
                key={cf.conflict_id}
                style={{
                  border: "1px solid var(--warn)",
                  borderRadius: 8,
                  padding: 10,
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div style={{ display: "flex", justifyContent: "space-between" }}>
                  <strong>{cf.conflicting_source}</strong>
                  <span className="badge badge-warn">{cf.entity_kind}</span>
                </div>
                <div style={{ fontSize: 12 }}>
                  <div>
                    <strong>Mevcut Onaylı:</strong> {cf.existing_value}
                  </div>
                  <div>
                    <strong>Gelen Öneri:</strong> {cf.proposed_value}
                  </div>
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2 }}>
                    Neden: {cf.reason}
                  </div>
                </div>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    onClick={() => void resolveConflict(cf.conflict_id, "keep_existing")}
                  >
                    Mevcutu Koru
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void resolveConflict(cf.conflict_id, "accept_proposed")}
                  >
                    Öneriyi Kabul Et
                  </button>
                </div>
                <div style={{ display: "flex", gap: 6 }}>
                  <input
                    className="input"
                    value={customVal}
                    onChange={(e) =>
                      setCustomConflictMap((m) => ({ ...m, [cf.conflict_id]: e.target.value }))
                    }
                    placeholder="Özel birleştirilmiş Türkçe değer..."
                  />
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={!customVal.trim()}
                    onClick={() =>
                      void resolveConflict(cf.conflict_id, "custom_value", customVal.trim())
                    }
                  >
                    Özel Değer Uygula
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}
