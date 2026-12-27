import { useState } from "react";
import { Plus, Search } from "lucide-react";
import type { ChapterRecord, TranslationMemoryEntry } from "../../../types/memory";
import { formatDateTime } from "../../../utils/format";
import { useMemoryStore } from "../stores/useMemoryStore";

export function TranslationMemoryTab({
  seriesId,
  chapters,
  entries,
}: {
  seriesId: string;
  chapters: ChapterRecord[];
  entries: TranslationMemoryEntry[];
}) {
  const saveTm = useMemoryStore((s) => s.saveTm);
  const [query, setQuery] = useState("");
  const [sourceLang, setSourceLang] = useState("korean");
  const [sourceText, setSourceText] = useState("");
  const [translation, setTranslation] = useState("");
  const [chapterId, setChapterId] = useState("");

  const filtered = entries.filter((e) => {
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      e.source_text.toLowerCase().includes(q) ||
      e.approved_translation.toLowerCase().includes(q)
    );
  });

  const handleSave = async () => {
    if (!sourceText.trim() || !translation.trim()) return;
    const ch = chapters.find((c) => c.chapter_id === chapterId);
    await saveTm({
      series_id: seriesId,
      source_language: sourceLang,
      source_text: sourceText.trim(),
      approved_translation: translation.trim(),
      chapter_id: ch?.chapter_id ?? null,
      chapter_order: ch?.chronological_order ?? null,
      provenance: "desktop_manual",
    });
    setSourceText("");
    setTranslation("");
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <strong style={{ fontSize: 13 }}>
          Onaylı Çeviri Hafızası Kaydı Ekle (Yalnızca insan onaylı kayıtlar saklanır; ham önbellekten ayrıdır)
        </strong>
        <div className="grid-2" style={{ gap: 8 }}>
          <div className="field">
            <label>Kaynak Dil</label>
            <select
              className="select"
              value={sourceLang}
              onChange={(e) => setSourceLang(e.target.value)}
            >
              <option value="korean">Korece</option>
              <option value="japanese">Japonca</option>
              <option value="chinese_simplified">Basitleştirilmiş Çince</option>
              <option value="chinese_traditional">Geleneksel Çince</option>
              <option value="english">İngilizce</option>
            </select>
          </div>
          <div className="field">
            <label>Bölüm (İsteğe Bağlı — Spoiler Koruması)</label>
            <select
              className="select"
              value={chapterId}
              onChange={(e) => setChapterId(e.target.value)}
            >
              <option value="">Bölüm Bağımsız</option>
              {chapters.map((c) => (
                <option key={c.chapter_id} value={c.chapter_id}>
                  #{c.chronological_order} · {c.chapter_label}
                </option>
              ))}
            </select>
          </div>
        </div>
        <div className="grid-2" style={{ gap: 8 }}>
          <div className="field">
            <label>Kaynak Metin</label>
            <textarea
              className="textarea"
              rows={2}
              value={sourceText}
              onChange={(e) => setSourceText(e.target.value)}
              placeholder="Kaynak balon metni..."
            />
          </div>
          <div className="field">
            <label>Onaylı Türkçe Çeviri</label>
            <textarea
              className="textarea"
              rows={2}
              value={translation}
              onChange={(e) => setTranslation(e.target.value)}
              placeholder="Onaylanmış doğal Türkçe karşılık..."
            />
          </div>
        </div>
        <button
          type="button"
          className="btn btn-sm btn-primary"
          style={{ alignSelf: "flex-end" }}
          disabled={!sourceText.trim() || !translation.trim()}
          onClick={() => void handleSave()}
        >
          <Plus size={12} /> Çeviri Hafızasına Kaydet
        </button>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <strong style={{ fontSize: 13 }}>Onaylı Çeviri Hafızası ({filtered.length})</strong>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <Search size={13} color="var(--text-muted)" />
            <input
              className="input"
              style={{ maxWidth: 260 }}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Kaynak veya Türkçe çeviri ara..."
            />
          </div>
        </div>

        <div style={{ overflowX: "auto" }}>
          <table className="table">
            <thead>
              <tr>
                <th>Dil</th>
                <th>Kaynak Metin</th>
                <th>Onaylı Türkçe</th>
                <th>Bölüm</th>
                <th>Kaynak / Durum</th>
                <th>Tarih</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((e) => (
                <tr key={e.tm_id}>
                  <td>
                    <span className="badge">{e.source_language}</span>
                  </td>
                  <td>{e.source_text}</td>
                  <td style={{ fontWeight: 500 }}>{e.approved_translation}</td>
                  <td>{e.chapter_order != null ? `#${e.chapter_order}` : "—"}</td>
                  <td style={{ fontSize: 11.5 }}>
                    <span className="badge badge-ok">{e.approval_status}</span>{" "}
                    <span style={{ color: "var(--text-muted)" }}>{e.provenance}</span>
                  </td>
                  <td style={{ fontSize: 11.5 }}>{formatDateTime(e.updated_unix_ms)}</td>
                </tr>
              ))}
              {filtered.length === 0 && (
                <tr>
                  <td colSpan={6} style={{ color: "var(--text-muted)" }}>
                    Bu seride henüz onaylı çeviri hafızası kaydı yok.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}
