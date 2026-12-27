import { useState } from "react";
import { Eye, Lock, Play, ShieldAlert, X } from "lucide-react";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type { ChapterRecord, ContextSnapshotRecord } from "../../../types/memory";
import { formatDateTime } from "../../../utils/format";
import { memoryApi } from "../services/memoryApi";

interface ContextInspectorModalProps {
  seriesId: string;
  chapters: ChapterRecord[];
  snapshots: ContextSnapshotRecord[];
  initialSnapshot?: ContextSnapshotRecord | null;
  onClose: () => void;
  onSnapshotCreated?: () => void;
}

export function ContextInspectorModal({
  seriesId,
  chapters,
  snapshots,
  initialSnapshot,
  onClose,
  onSnapshotCreated,
}: ContextInspectorModalProps) {
  const [selected, setSelected] = useState<ContextSnapshotRecord | null>(
    initialSnapshot ?? snapshots[0] ?? null
  );
  const [sampleText, setSampleText] = useState("");
  const [chapterId, setChapterId] = useState<string>(chapters[chapters.length - 1]?.chapter_id ?? "");
  const [includeGlossary, setIncludeGlossary] = useState(true);
  const [includeCharacters, setIncludeCharacters] = useState(true);
  const [includeTm, setIncludeTm] = useState(true);
  const [includeSummaries, setIncludeSummaries] = useState(true);
  const [includeFacts, setIncludeFacts] = useState(true);
  const [allowFuture, setAllowFuture] = useState(false);
  const [busy, setBusy] = useState(false);

  const handlePreviewRetrieval = async () => {
    const lines = sampleText
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!lines.length) return;
    setBusy(true);
    try {
      const ch = chapters.find((c) => c.chapter_id === chapterId);
      const snap = await memoryApi.retrieveContextSnapshot({
        series_id: seriesId,
        chapter_id: ch?.chapter_id ?? null,
        chapter_order: ch?.chronological_order ?? null,
        source_language: "auto",
        source_texts: lines,
        prompt_version: "desktop-inspector-v1",
        allow_future_override: allowFuture,
        include_glossary_override: includeGlossary,
        include_characters_override: includeCharacters,
        include_tm_override: includeTm,
        include_summaries_override: includeSummaries,
        include_facts_override: includeFacts,
      });
      setSelected(snap);
      onSnapshotCreated?.();
    } catch (err) {
      useDesktopStore
        .getState()
        .pushToast("err", "Bağlam alınamadı", normalizeError(err).message);
    } finally {
      setBusy(false);
    }
  };

  const budgetPct = selected
    ? Math.min(100, Math.round((selected.estimated_tokens_used / Math.max(1, selected.token_budget)) * 100))
    : 0;

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        background: "rgba(9, 11, 16, 0.72)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        zIndex: 60,
        padding: 20,
      }}
      role="dialog"
      aria-modal="true"
      aria-label="Bağlam Denetleyici — Kullanılan Hafıza"
    >
      <div
        className="card"
        style={{
          width: "min(980px, 95vw)",
          maxHeight: "90vh",
          overflowY: "auto",
          display: "flex",
          flexDirection: "column",
          gap: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <strong style={{ fontSize: 15, display: "flex", alignItems: "center", gap: 6 }}>
            <Eye size={16} /> Kullanılan Hafıza — Bağlam Denetleyici (Context Inspector)
          </strong>
          <button type="button" className="btn btn-sm" onClick={onClose}>
            <X size={13} /> Kapat
          </button>
        </div>

        {/* Live Retrieval Simulator / Category Toggles */}
        <div
          style={{
            border: "1px solid var(--border)",
            borderRadius: 8,
            padding: 10,
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          <div style={{ fontSize: 12, fontWeight: 600 }}>Canlı Bağlam Önizleme ve Kategori Seçimi</div>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>Hedef Bölüm (Spoiler Koruması İçin Sıra Sınırı)</label>
              <select
                className="select"
                value={chapterId}
                onChange={(e) => setChapterId(e.target.value)}
              >
                <option value="">Bölüm Bağımsız</option>
                {chapters.map((c) => (
                  <option key={c.chapter_id} value={c.chapter_id}>
                    #{c.chronological_order} · {c.chapter_label} {c.chapter_title ? `— ${c.chapter_title}` : ""}
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label>Örnek Kaynak Satırlar (Her satır ayrı balon)</label>
              <textarea
                className="textarea"
                rows={2}
                value={sampleText}
                onChange={(e) => setSampleText(e.target.value)}
                placeholder="Örn: 천마신교의 소교주님이 돌아오셨다!"
              />
            </div>
          </div>

          <div style={{ display: "flex", gap: 12, flexWrap: "wrap", fontSize: 12 }}>
            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <input
                type="checkbox"
                checked={includeGlossary}
                onChange={(e) => setIncludeGlossary(e.target.checked)}
              />{" "}
              Terim Sözlüğü
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <input
                type="checkbox"
                checked={includeCharacters}
                onChange={(e) => setIncludeCharacters(e.target.checked)}
              />{" "}
              Karakterler
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <input
                type="checkbox"
                checked={includeTm}
                onChange={(e) => setIncludeTm(e.target.checked)}
              />{" "}
              Çeviri Hafızası
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <input
                type="checkbox"
                checked={includeSummaries}
                onChange={(e) => setIncludeSummaries(e.target.checked)}
              />{" "}
              Bölüm Özetleri
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <input
                type="checkbox"
                checked={includeFacts}
                onChange={(e) => setIncludeFacts(e.target.checked)}
              />{" "}
              Hikâye Gerçekleri
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 4, color: "var(--warn)" }}>
              <input
                type="checkbox"
                checked={allowFuture}
                onChange={(e) => setAllowFuture(e.target.checked)}
              />{" "}
              Gelecek Bölümlere İzin Ver (Spoiler)
            </label>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              style={{ marginLeft: "auto" }}
              disabled={busy || !sampleText.trim()}
              onClick={() => void handlePreviewRetrieval()}
            >
              <Play size={12} /> {busy ? "Hesaplanıyor..." : "Anlık Bağlam Üret"}
            </button>
          </div>
        </div>

        {/* Snapshot Picker & Details */}
        <div style={{ display: "grid", gridTemplateColumns: "240px 1fr", gap: 12 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 6, maxHeight: 380, overflowY: "auto" }}>
            <div style={{ fontSize: 12, fontWeight: 600 }}>Kayıtlı Anlık Görüntüler ({snapshots.length})</div>
            {snapshots.length === 0 && (
              <div style={{ fontSize: 12, color: "var(--text-muted)" }}>Henüz kayıtlı bağlam anlık görüntüsü yok.</div>
            )}
            {snapshots.map((s) => (
              <button
                key={s.snapshot_id}
                type="button"
                className={`btn btn-sm ${selected?.snapshot_id === s.snapshot_id ? "btn-primary" : ""}`}
                style={{ justifyContent: "space-between", height: "auto", padding: "6px 8px", textAlign: "left" }}
                onClick={() => setSelected(s)}
              >
                <div>
                  <div className="mono" style={{ fontSize: 11 }}>
                    {s.snapshot_id.slice(0, 14)}
                  </div>
                  <div style={{ fontSize: 10.5, opacity: 0.85 }}>
                    {s.retrieved_entries.length} kayıt · {s.estimated_tokens_used}/{s.token_budget} tok
                  </div>
                </div>
                {s.stale && <span className="badge badge-warn">Eski</span>}
              </button>
            ))}
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {!selected ? (
              <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                İncelemek için soldan bir bağlam anlık görüntüsü seçin veya yukarıdan yeni bağlam üretin.
              </div>
            ) : (
              <>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
                  <span className="badge badge-info">Sözlük rev {selected.glossary_revision}</span>
                  <span className="badge badge-info">Karakter rev {selected.character_memory_revision}</span>
                  <span className="badge badge-info">Hikâye rev {selected.story_memory_revision}</span>
                  <span className="badge badge-info">TM rev {selected.translation_memory_revision}</span>
                  {selected.chapter_order != null && (
                    <span className="badge">Bölüm sırası ≤ #{selected.chapter_order}</span>
                  )}
                  {selected.stale && (
                    <span className="badge badge-warn" style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                      <ShieldAlert size={11} /> Güncel Değil: {selected.stale_reason ?? "Hafıza değişti"}
                    </span>
                  )}
                </div>

                <div>
                  <div style={{ display: "flex", justifyContent: "space-between", fontSize: 11.5, marginBottom: 4 }}>
                    <span>
                      Token Bütçesi Kullanımı: <strong>{selected.estimated_tokens_used}</strong> /{" "}
                      {selected.token_budget} ({budgetPct}%)
                    </span>
                    <span style={{ color: "var(--text-muted)" }}>{formatDateTime(selected.created_unix_ms)}</span>
                  </div>
                  <div className="progress-track">
                    <div className="progress-fill" style={{ width: `${budgetPct}%` }} />
                  </div>
                </div>

                <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                  Değişmez Payload SHA-256: <code className="mono">{selected.context_payload_hash.slice(0, 24)}…</code> ·
                  Bağımlılık Parmak İzi: <code className="mono">{selected.dependency_fingerprint.slice(0, 20)}…</code>
                </div>

                <div style={{ overflowX: "auto", maxHeight: 280, overflowY: "auto" }}>
                  <table className="table">
                    <thead>
                      <tr>
                        <th>Tür</th>
                        <th>Kaynak / Başlık</th>
                        <th>Değer</th>
                        <th>Seçim Nedeni</th>
                        <th>Tok</th>
                      </tr>
                    </thead>
                    <tbody>
                      {selected.retrieved_entries.map((e, idx) => (
                        <tr key={`${e.entity_id}-${idx}`}>
                          <td>
                            <span className="badge">{e.entity_kind}</span>
                          </td>
                          <td style={{ fontWeight: 500 }}>
                            {e.locked && <Lock size={11} style={{ marginRight: 4, verticalAlign: "middle" }} />}
                            {e.label}
                          </td>
                          <td>{e.value}</td>
                          <td style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>{e.reason}</td>
                          <td className="mono">{e.estimated_tokens}</td>
                        </tr>
                      ))}
                      {selected.retrieved_entries.length === 0 && (
                        <tr>
                          <td colSpan={5} style={{ color: "var(--text-muted)" }}>
                            Bu anlık görüntüde enjekte edilen hafıza kaydı yok.
                          </td>
                        </tr>
                      )}
                    </tbody>
                  </table>
                </div>
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
