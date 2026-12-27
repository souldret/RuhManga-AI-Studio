import { useState } from "react";
import { BookOpen, Plus, Sparkles } from "lucide-react";
import type { ApprovalStatus, ChapterRecord, ChapterSummaryRecord, StoryFactRecord } from "../../../types/memory";
import { useMemoryStore } from "../stores/useMemoryStore";

export function StoryMemoryTab({
  seriesId,
  chapters,
  summaries,
  facts,
}: {
  seriesId: string;
  chapters: ChapterRecord[];
  summaries: ChapterSummaryRecord[];
  facts: StoryFactRecord[];
}) {
  const saveSummary = useMemoryStore((s) => s.saveSummary);
  const createFact = useMemoryStore((s) => s.createFact);

  const [chapterId, setChapterId] = useState(chapters[0]?.chapter_id ?? "");
  const [summaryText, setSummaryText] = useState("");
  const [keyEventsText, setKeyEventsText] = useState("");
  const [summaryStatus, setSummaryStatus] = useState<ApprovalStatus>("approved");

  const [factStatement, setFactStatement] = useState("");
  const [factFirstOrder, setFactFirstOrder] = useState("1");
  const [factEndOrder, setFactEndOrder] = useState("");

  const handleSaveSummary = async () => {
    if (!chapterId || !summaryText.trim()) return;
    await saveSummary({
      series_id: seriesId,
      chapter_id: chapterId,
      summary_text: summaryText.trim(),
      key_events: keyEventsText
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean),
      approval_status: summaryStatus,
    });
    setSummaryText("");
    setKeyEventsText("");
  };

  const handleAddFact = async () => {
    if (!factStatement.trim()) return;
    await createFact({
      series_id: seriesId,
      statement: factStatement.trim(),
      first_confirmed_chapter_order: Number(factFirstOrder || "1"),
      effective_to_chapter_order: factEndOrder.trim() ? Number(factEndOrder) : null,
      approval_status: "approved",
    });
    setFactStatement("");
    setFactEndOrder("");
  };

  const chapterLabel = (id: string) =>
    chapters.find((c) => c.chapter_id === id)?.chapter_label ?? id.slice(0, 8);

  return (
    <div className="grid-2">
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong style={{ fontSize: 13, display: "flex", alignItems: "center", gap: 6 }}>
            <BookOpen size={14} /> Bölüm Özeti Ekle / Güncelle
          </strong>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>Bölüm</label>
              <select className="select" value={chapterId} onChange={(e) => setChapterId(e.target.value)}>
                <option value="">Bölüm seçin...</option>
                {chapters.map((c) => (
                  <option key={c.chapter_id} value={c.chapter_id}>
                    #{c.chronological_order} · {c.chapter_label}
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label>Onay Durumu</label>
              <select
                className="select"
                value={summaryStatus}
                onChange={(e) => setSummaryStatus(e.target.value as ApprovalStatus)}
              >
                <option value="approved">Onaylı (Çeviri Bağlamına Dahil)</option>
                <option value="pending_review">Taslak / İnceleme Bekliyor (Bağlama Giremez)</option>
              </select>
            </div>
          </div>
          <div className="field">
            <label>Bölüm Özeti</label>
            <textarea
              className="textarea"
              rows={3}
              value={summaryText}
              onChange={(e) => setSummaryText(e.target.value)}
              placeholder="Bölümde kesinleşen olayların özeti (spoiler koruması için kronolojik sıraya bağlı)..."
            />
          </div>
          <div className="field">
            <label>Önemli Olaylar (Her satıra bir olay)</label>
            <textarea
              className="textarea"
              rows={2}
              value={keyEventsText}
              onChange={(e) => setKeyEventsText(e.target.value)}
              placeholder="Ana karakter Göksel İblis Tarikatı kalesine döndü."
            />
          </div>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            style={{ alignSelf: "flex-end" }}
            disabled={!chapterId || !summaryText.trim()}
            onClick={() => void handleSaveSummary()}
          >
            <Plus size={12} /> Özeti Kaydet
          </button>
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong style={{ fontSize: 13 }}>Kayıtlı Bölüm Özetleri ({summaries.length})</strong>
          {summaries.length === 0 ? (
            <div style={{ fontSize: 12, color: "var(--text-muted)" }}>Henüz bölüm özeti kaydedilmedi.</div>
          ) : (
            summaries.map((s) => (
              <div
                key={s.summary_id}
                style={{ border: "1px solid var(--border)", borderRadius: 8, padding: 10 }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 4 }}>
                  <strong>
                    #{s.chapter_order} · {chapterLabel(s.chapter_id)}
                  </strong>
                  <span
                    className={`badge ${s.approval_status === "approved" || s.approval_status === "locked" ? "badge-ok" : "badge-warn"}`}
                  >
                    {s.approval_status}
                  </span>
                </div>
                <div style={{ fontSize: 12.5 }}>{s.summary_text}</div>
                {s.key_events.length > 0 && (
                  <ul style={{ margin: "6px 0 0 16px", fontSize: 11.5, color: "var(--text-secondary)" }}>
                    {s.key_events.map((ev, i) => (
                      <li key={i}>{ev}</li>
                    ))}
                  </ul>
                )}
              </div>
            ))
          )}
        </div>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong style={{ fontSize: 13, display: "flex", alignItems: "center", gap: 6 }}>
            <Sparkles size={14} /> Doğrulanmış Hikâye Gerçeği Ekle
          </strong>
          <div className="field">
            <label>Doğrulanmış Bilgi / Kural</label>
            <textarea
              className="textarea"
              rows={3}
              value={factStatement}
              onChange={(e) => setFactStatement(e.target.value)}
              placeholder="Örn: Jin Mu-Hyeok 3. bölümden itibaren Göksel İblis Tarikatı Genç Efendisi olarak tanınır."
            />
          </div>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>İlk Doğrulanan Bölüm Sırası</label>
              <input
                className="input"
                type="number"
                value={factFirstOrder}
                onChange={(e) => setFactFirstOrder(e.target.value)}
              />
            </div>
            <div className="field">
              <label>Geçerlilik Bitiş Sırası (İsteğe Bağlı)</label>
              <input
                className="input"
                type="number"
                value={factEndOrder}
                onChange={(e) => setFactEndOrder(e.target.value)}
                placeholder="Süresiz için boş bırakın"
              />
            </div>
          </div>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            style={{ alignSelf: "flex-end" }}
            disabled={!factStatement.trim()}
            onClick={() => void handleAddFact()}
          >
            <Plus size={12} /> Hikâye Gerçeğini Kaydet
          </button>
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong style={{ fontSize: 13 }}>Doğrulanmış Hikâye Gerçekleri ({facts.length})</strong>
          {facts.length === 0 ? (
            <div style={{ fontSize: 12, color: "var(--text-muted)" }}>Henüz hikâye gerçeği kaydedilmedi.</div>
          ) : (
            facts.map((f) => (
              <div
                key={f.fact_id}
                style={{ border: "1px solid var(--border)", borderRadius: 8, padding: 10 }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 4 }}>
                  <span className="badge badge-info">
                    Bölüm #{f.first_confirmed_chapter_order}
                    {f.effective_to_chapter_order != null ? ` – #${f.effective_to_chapter_order}` : "+"}
                  </span>
                  <span className="badge badge-ok">{f.approval_status}</span>
                </div>
                <div style={{ fontSize: 12.5 }}>{f.statement}</div>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
