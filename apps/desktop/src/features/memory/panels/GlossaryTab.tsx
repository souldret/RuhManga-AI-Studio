import { useState } from "react";
import { Download, History, Lock, Plus, Unlock, Upload } from "lucide-react";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type {
  GlossaryCategory,
  GlossaryImportPolicy,
  GlossaryImportPreview,
  GlossaryRevisionRecord,
  GlossaryScope,
  PersistentGlossaryEntry,
} from "../../../types/memory";
import { formatDateTime } from "../../../utils/format";
import { memoryApi } from "../services/memoryApi";
import { useMemoryStore } from "../stores/useMemoryStore";

const CATEGORIES: Array<{ id: GlossaryCategory; label: string }> = [
  { id: "character", label: "Karakter" },
  { id: "title", label: "Unvan" },
  { id: "organization", label: "Örgüt" },
  { id: "sect", label: "Tarikat / Mezhep" },
  { id: "location", label: "Mekân" },
  { id: "skill", label: "Yetenek / Teknik" },
  { id: "item", label: "Eşya" },
  { id: "weapon", label: "Silah" },
  { id: "rank", label: "Rütbe" },
  { id: "cultivation_realm", label: "Gelişim Seviyesi" },
  { id: "system_term", label: "Sistem Terimi" },
  { id: "monster", label: "Canavar" },
  { id: "race", label: "Irk" },
  { id: "honorific", label: "Hitap" },
  { id: "custom", label: "Özel" },
];

export function GlossaryTab({
  seriesId,
  entries,
}: {
  seriesId: string;
  entries: PersistentGlossaryEntry[];
}) {
  const createGlossary = useMemoryStore((s) => s.createGlossary);
  const toggleGlossaryLock = useMemoryStore((s) => s.toggleGlossaryLock);
  const refreshActiveSeriesData = useMemoryStore((s) => s.refreshActiveSeriesData);

  const [query, setQuery] = useState("");
  const [lockedOnly, setLockedOnly] = useState(false);
  const [catFilter, setCatFilter] = useState<string>("all");

  const [scope, setScope] = useState<GlossaryScope>("series");
  const [sourceTerm, setSourceTerm] = useState("");
  const [turkishTerm, setTurkishTerm] = useState("");
  const [category, setCategory] = useState<GlossaryCategory>("sect");
  const [notes, setNotes] = useState("");
  const [locked, setLocked] = useState(true);

  const [revisions, setRevisions] = useState<{ term: string; items: GlossaryRevisionRecord[] } | null>(null);

  const [showImport, setShowImport] = useState(false);
  const [importText, setImportText] = useState("");
  const [importIsCsv, setImportIsCsv] = useState(true);
  const [importPolicy, setImportPolicy] = useState<GlossaryImportPolicy>("review_conflicts");
  const [importPreview, setImportPreview] = useState<GlossaryImportPreview | null>(null);

  const filtered = entries.filter((e) => {
    if (lockedOnly && !e.locked) return false;
    if (catFilter !== "all" && e.category !== catFilter) return false;
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      e.source_term.toLowerCase().includes(q) ||
      e.approved_turkish_term.toLowerCase().includes(q) ||
      e.notes.toLowerCase().includes(q)
    );
  });

  const handleAdd = async () => {
    if (!sourceTerm.trim() || !turkishTerm.trim()) return;
    await createGlossary({
      scope,
      series_id: scope === "global" ? null : seriesId,
      source_term: sourceTerm.trim(),
      approved_turkish_term: turkishTerm.trim(),
      category,
      notes: notes.trim(),
      locked,
    });
    setSourceTerm("");
    setTurkishTerm("");
    setNotes("");
  };

  const handleShowRevisions = async (entry: PersistentGlossaryEntry) => {
    try {
      const items = await memoryApi.listGlossaryRevisions(entry.entry_id);
      setRevisions({ term: `${entry.source_term} → ${entry.approved_turkish_term}`, items });
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Revizyon geçmişi alınamadı", normalizeError(err).message);
    }
  };

  const handleExport = async (asCsv: boolean) => {
    try {
      const dest = await memoryApi.saveGlossaryDialog(asCsv ? "sozluk.csv" : "sozluk.json", asCsv);
      if (!dest) return;
      const count = await memoryApi.exportGlossary(seriesId, dest, asCsv);
      useDesktopStore.getState().pushToast("ok", "Sözlük Dışa Aktarıldı", `${count} terim kaydedildi.`);
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Dışa aktarma hatası", normalizeError(err).message);
    }
  };

  const handleDryRunPreview = async () => {
    try {
      const prev = await memoryApi.previewGlossaryImport(seriesId, importText, importIsCsv);
      setImportPreview(prev);
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Önizleme hatası", normalizeError(err).message);
    }
  };

  const handleApplyImport = async () => {
    try {
      const rep = await memoryApi.importGlossary(seriesId, importText, importIsCsv, importPolicy);
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          "Sözlük İçe Aktarıldı",
          `Eklenen: ${rep.inserted}, Güncellenen: ${rep.updated}, Çelişki: ${rep.conflicts_created}, Kilitli korunan: ${rep.locked_protected}`
        );
      setImportPreview(null);
      setShowImport(false);
      setImportText("");
      await refreshActiveSeriesData();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "İçe aktarma hatası", normalizeError(err).message);
    }
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <strong style={{ fontSize: 13 }}>Yeni Terim Ekle (Öncelik: Kilitli &gt; Bölüm &gt; Seri &gt; Genel)</strong>
          <div style={{ display: "flex", gap: 6 }}>
            <button type="button" className="btn btn-sm" onClick={() => setShowImport((v) => !v)}>
              <Upload size={12} /> İçe Aktar (JSON/CSV)
            </button>
            <button type="button" className="btn btn-sm" onClick={() => void handleExport(false)}>
              <Download size={12} /> JSON
            </button>
            <button type="button" className="btn btn-sm" onClick={() => void handleExport(true)}>
              <Download size={12} /> CSV
            </button>
          </div>
        </div>

        <div style={{ display: "grid", gridTemplateColumns: "110px 140px 1fr 1fr 1fr", gap: 8 }}>
          <div className="field">
            <label>Kapsam</label>
            <select
              className="select"
              value={scope}
              onChange={(e) => setScope(e.target.value as GlossaryScope)}
            >
              <option value="series">Seri</option>
              <option value="global">Genel</option>
              <option value="chapter">Bölüm</option>
            </select>
          </div>
          <div className="field">
            <label>Kategori</label>
            <select
              className="select"
              value={category}
              onChange={(e) => setCategory(e.target.value as GlossaryCategory)}
            >
              {CATEGORIES.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.label}
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <label>Kaynak Terim</label>
            <input
              className="input"
              value={sourceTerm}
              onChange={(e) => setSourceTerm(e.target.value)}
              placeholder="Örn: 천마신교"
            />
          </div>
          <div className="field">
            <label>Onaylı Türkçe Karşılık</label>
            <input
              className="input"
              value={turkishTerm}
              onChange={(e) => setTurkishTerm(e.target.value)}
              placeholder="Örn: Göksel İblis Tarikatı"
            />
          </div>
          <div className="field">
            <label>Bağlam Notu</label>
            <input
              className="input"
              value={notes}
              onChange={(e) => setNotes(e.target.value)}
              placeholder="İsteğe bağlı açıklama"
            />
          </div>
        </div>

        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <label style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 6 }}>
            <input type="checkbox" checked={locked} onChange={(e) => setLocked(e.target.checked)} />
            Terimi kilitle (çeviride ve içe aktarmada otomatik üzerine yazılamaz)
          </label>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            disabled={!sourceTerm.trim() || !turkishTerm.trim()}
            onClick={() => void handleAdd()}
          >
            <Plus size={12} /> Terimi Kaydet
          </button>
        </div>

        {showImport && (
          <div style={{ borderTop: "1px solid var(--border)", paddingTop: 10, display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
              <label style={{ fontSize: 12 }}>
                <input
                  type="radio"
                  checked={importIsCsv}
                  onChange={() => setImportIsCsv(true)}
                />{" "}
                UTF-8 CSV (`source_term,approved_turkish_term,category,notes,locked`)
              </label>
              <label style={{ fontSize: 12 }}>
                <input
                  type="radio"
                  checked={!importIsCsv}
                  onChange={() => setImportIsCsv(false)}
                />{" "}
                JSON (Task 007 uyumlu)
              </label>
              <select
                className="select"
                style={{ maxWidth: 220, marginLeft: "auto" }}
                value={importPolicy}
                onChange={(e) => setImportPolicy(e.target.value as GlossaryImportPolicy)}
              >
                <option value="review_conflicts">Çelişkileri İncelemeye Al (Önerilen)</option>
                <option value="skip_existing">Mevcutları Atla</option>
                <option value="merge_non_conflicting">Çelişmeyenleri Birleştir</option>
                <option value="explicit_replace">Açık Değiştir (Kilitliler Korunur)</option>
              </select>
            </div>
            <textarea
              className="textarea mono"
              rows={4}
              value={importText}
              onChange={(e) => setImportText(e.target.value)}
              placeholder={"source_term,approved_turkish_term,category,notes,locked\n천마신교,Göksel İblis Tarikatı,sect,Ana tarikat,true"}
            />
            <div style={{ display: "flex", gap: 8 }}>
              <button type="button" className="btn btn-sm" onClick={() => void handleDryRunPreview()}>
                Ön İzleme (Dry-Run)
              </button>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={!importText.trim()}
                onClick={() => void handleApplyImport()}
              >
                İşlemsel İçe Aktar
              </button>
            </div>
            {importPreview && (
              <div className="alert alert-ok" style={{ fontSize: 12 }}>
                Toplam: {importPreview.total_rows} · Yeni: {importPreview.new_entries} · Tekrar:{" "}
                {importPreview.duplicate_entries} · Çelişki: {importPreview.conflicting_entries} · Kilitli çelişki:{" "}
                {importPreview.locked_conflicts} · Geçersiz satır: {importPreview.invalid_rows.length}
              </div>
            )}
          </div>
        )}
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
          <strong style={{ fontSize: 13 }}>Sözlük Kayıtları ({filtered.length})</strong>
          <input
            className="input"
            style={{ maxWidth: 240, marginLeft: "auto" }}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Kaynak veya Türkçe terim ara..."
          />
          <select
            className="select"
            style={{ maxWidth: 160 }}
            value={catFilter}
            onChange={(e) => setCatFilter(e.target.value)}
          >
            <option value="all">Tüm Kategoriler</option>
            {CATEGORIES.map((c) => (
              <option key={c.id} value={c.id}>
                {c.label}
              </option>
            ))}
          </select>
          <label style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 4 }}>
            <input
              type="checkbox"
              checked={lockedOnly}
              onChange={(e) => setLockedOnly(e.target.checked)}
            />{" "}
            Sadece Kilitli
          </label>
        </div>

        <div style={{ overflowX: "auto" }}>
          <table className="table">
            <thead>
              <tr>
                <th>Kapsam</th>
                <th>Kaynak Terim</th>
                <th>Onaylı Türkçe</th>
                <th>Kategori</th>
                <th>Durum</th>
                <th>Not</th>
                <th style={{ textAlign: "right" }}>İşlemler</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((e) => (
                <tr key={e.entry_id}>
                  <td>
                    <span className="badge">{e.scope === "global" ? "Genel" : e.scope === "chapter" ? "Bölüm" : "Seri"}</span>
                  </td>
                  <td style={{ fontWeight: 500 }}>{e.source_term}</td>
                  <td style={{ fontWeight: 600 }}>{e.approved_turkish_term}</td>
                  <td>{e.category}</td>
                  <td>
                    {e.locked ? (
                      <span className="badge badge-info">Kilitli · rev {e.revision}</span>
                    ) : (
                      <span className="badge badge-ok">Onaylı · rev {e.revision}</span>
                    )}
                  </td>
                  <td style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>{e.notes || "—"}</td>
                  <td style={{ textAlign: "right", whiteSpace: "nowrap" }}>
                    <button
                      type="button"
                      className="btn btn-sm"
                      style={{ marginRight: 4 }}
                      onClick={() => void handleShowRevisions(e)}
                      title="Revizyon Geçmişi"
                    >
                      <History size={12} />
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void toggleGlossaryLock(e)}
                      title={e.locked ? "Kilidi Aç" : "Kilitle"}
                    >
                      {e.locked ? <Unlock size={12} /> : <Lock size={12} />}
                    </button>
                  </td>
                </tr>
              ))}
              {filtered.length === 0 && (
                <tr>
                  <td colSpan={7} style={{ color: "var(--text-muted)" }}>
                    Filtreye uyan terim kaydı bulunamadı.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>

        {revisions && (
          <div style={{ borderTop: "1px solid var(--border)", paddingTop: 8 }}>
            <div style={{ display: "flex", justifyContent: "space-between", marginBottom: 6 }}>
              <strong style={{ fontSize: 12.5 }}>Revizyon Geçmişi: {revisions.term}</strong>
              <button type="button" className="btn btn-sm" onClick={() => setRevisions(null)}>
                Kapat
              </button>
            </div>
            {revisions.items.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--text-muted)" }}>Henüz değişiklik revizyonu yok.</div>
            ) : (
              revisions.items.map((r) => (
                <div key={r.revision_id} style={{ fontSize: 12, padding: "4px 0" }}>
                  <strong>rev {r.revision}:</strong> {r.previous_turkish_term} → {r.new_turkish_term}{" "}
                  <span style={{ color: "var(--text-muted)" }}>
                    ({r.reason || "güncelleme"} · {formatDateTime(r.changed_unix_ms)})
                  </span>
                </div>
              ))
            )}
          </div>
        )}
      </div>
    </div>
  );
}
