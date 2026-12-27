import { useState } from "react";
import { Link2, Lock, Plus, Tag, Unlock } from "lucide-react";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type { AliasKind, CharacterRecord, RelationshipType } from "../../../types/memory";
import { memoryApi } from "../services/memoryApi";
import { useMemoryStore } from "../stores/useMemoryStore";

export function CharactersTab({
  seriesId,
  characters,
}: {
  seriesId: string;
  characters: CharacterRecord[];
}) {
  const createCharacter = useMemoryStore((s) => s.createCharacter);
  const toggleCharacterLock = useMemoryStore((s) => s.toggleCharacterLock);
  const addRelationship = useMemoryStore((s) => s.addRelationship);
  const refreshActiveSeriesData = useMemoryStore((s) => s.refreshActiveSeriesData);

  const [query, setQuery] = useState("");
  const [originalName, setOriginalName] = useState("");
  const [turkishName, setTurkishName] = useState("");
  const [speakingStyle, setSpeakingStyle] = useState("");
  const [addressing, setAddressing] = useState("");
  const [description, setDescription] = useState("");
  const [firstChapter, setFirstChapter] = useState("");
  const [locked, setLocked] = useState(true);

  const [aliasCharId, setAliasCharId] = useState("");
  const [aliasText, setAliasText] = useState("");
  const [aliasKind, setAliasKind] = useState<AliasKind>("nickname");

  const [relSource, setRelSource] = useState("");
  const [relTarget, setRelTarget] = useState("");
  const [relType, setRelType] = useState<RelationshipType>("master");
  const [relFirstOrder, setRelFirstOrder] = useState("1");

  const filtered = characters.filter((c) => {
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      c.original_name.toLowerCase().includes(q) ||
      c.approved_turkish_name.toLowerCase().includes(q) ||
      c.aliases.some((a) => a.alias_text.toLowerCase().includes(q))
    );
  });

  const handleAddCharacter = async () => {
    if (!originalName.trim() || !turkishName.trim()) return;
    await createCharacter({
      series_id: seriesId,
      original_name: originalName.trim(),
      approved_turkish_name: turkishName.trim(),
      speaking_style: speakingStyle.trim(),
      preferred_forms_of_address: addressing.trim(),
      description: description.trim(),
      first_chapter_order: firstChapter.trim() ? Number(firstChapter) : null,
      locked,
    });
    setOriginalName("");
    setTurkishName("");
    setSpeakingStyle("");
    setAddressing("");
    setDescription("");
    setFirstChapter("");
  };

  const handleAddAlias = async (characterId: string) => {
    if (!aliasText.trim()) return;
    try {
      const res = await memoryApi.addCharacterAlias({
        seriesId,
        characterId,
        aliasText: aliasText.trim(),
        aliasKind,
      });
      if (res.conflicting_character_ids.length > 0) {
        useDesktopStore
          .getState()
          .pushToast(
            "warn",
            "Belirsiz Takma Ad Tespit Edildi",
            `"${res.alias.alias_text}" birden fazla karakterle eşleşiyor; otomatik birleştirme yapılmadı.`
          );
      } else {
        useDesktopStore.getState().pushToast("ok", "Takma Ad Eklendi", res.alias.alias_text);
      }
      setAliasText("");
      setAliasCharId("");
      await refreshActiveSeriesData();
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Takma ad eklenemedi", normalizeError(err).message);
    }
  };

  const handleAddRelationship = async () => {
    if (!relSource || !relTarget || relSource === relTarget) return;
    await addRelationship({
      series_id: seriesId,
      source_character_id: relSource,
      target_character_id: relTarget,
      relationship_type: relType,
      first_chapter_order: relFirstOrder.trim() ? Number(relFirstOrder) : null,
    });
  };

  const charNameById = (id: string) =>
    characters.find((c) => c.character_id === id)?.approved_turkish_name ?? id.slice(0, 8);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div className="grid-2">
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong style={{ fontSize: 13 }}>Yeni Karakter Ekle</strong>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>Orijinal Ad (JA / KO / ZH / EN)</label>
              <input
                className="input"
                value={originalName}
                onChange={(e) => setOriginalName(e.target.value)}
                placeholder="Örn: 진무혁"
              />
            </div>
            <div className="field">
              <label>Onaylı Türkçe Ad</label>
              <input
                className="input"
                value={turkishName}
                onChange={(e) => setTurkishName(e.target.value)}
                placeholder="Örn: Jin Mu-Hyeok"
              />
            </div>
          </div>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>Konuşma Tarzı</label>
              <input
                className="input"
                value={speakingStyle}
                onChange={(e) => setSpeakingStyle(e.target.value)}
                placeholder="Örn: Soğukkanlı, kısa, mesafeli"
              />
            </div>
            <div className="field">
              <label>Hitap Biçimi (Sen / Siz)</label>
              <input
                className="input"
                value={addressing}
                onChange={(e) => setAddressing(e.target.value)}
                placeholder="Örn: Ustasına siz, rakiplerine sen"
              />
            </div>
          </div>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>Açıklama / Rol</label>
              <input
                className="input"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder="Göksel İblis Tarikatı Genç Efendisi"
              />
            </div>
            <div className="field">
              <label>İlk Göründüğü Bölüm Sırası</label>
              <input
                className="input"
                type="number"
                value={firstChapter}
                onChange={(e) => setFirstChapter(e.target.value)}
                placeholder="1"
              />
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <label style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 6 }}>
              <input type="checkbox" checked={locked} onChange={(e) => setLocked(e.target.checked)} />
              Karakter adını kilitle (AI otomatik değiştiremez)
            </label>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={!originalName.trim() || !turkishName.trim()}
              onClick={() => void handleAddCharacter()}
            >
              <Plus size={12} /> Karakter Ekle
            </button>
          </div>
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <strong style={{ fontSize: 13, display: "flex", alignItems: "center", gap: 6 }}>
            <Link2 size={14} /> Bölüm Kapsamlı Karakter İlişkisi
          </strong>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>Kaynak Karakter</label>
              <select className="select" value={relSource} onChange={(e) => setRelSource(e.target.value)}>
                <option value="">Seçin...</option>
                {characters.map((c) => (
                  <option key={c.character_id} value={c.character_id}>
                    {c.approved_turkish_name}
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label>Hedef Karakter</label>
              <select className="select" value={relTarget} onChange={(e) => setRelTarget(e.target.value)}>
                <option value="">Seçin...</option>
                {characters.map((c) => (
                  <option key={c.character_id} value={c.character_id}>
                    {c.approved_turkish_name}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label>İlişki Türü</label>
              <select
                className="select"
                value={relType}
                onChange={(e) => setRelType(e.target.value as RelationshipType)}
              >
                <option value="master">Usta</option>
                <option value="disciple">Öğrenci / Çırak</option>
                <option value="family">Aile</option>
                <option value="friend">Arkadaş</option>
                <option value="rival">Rakip</option>
                <option value="enemy">Düşman</option>
                <option value="ally">Müttefik</option>
                <option value="superior">Üst / Komutan</option>
                <option value="subordinate">Ast</option>
                <option value="custom">Özel</option>
              </select>
            </div>
            <div className="field">
              <label>Doğrulandığı İlk Bölüm Sırası</label>
              <input
                className="input"
                type="number"
                value={relFirstOrder}
                onChange={(e) => setRelFirstOrder(e.target.value)}
              />
            </div>
          </div>
          <button
            type="button"
            className="btn btn-sm"
            style={{ alignSelf: "flex-end" }}
            disabled={!relSource || !relTarget || relSource === relTarget}
            onClick={() => void handleAddRelationship()}
          >
            <Link2 size={12} /> İlişkiyi Kaydet
          </button>
        </div>
      </div>

      <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <strong style={{ fontSize: 13 }}>Seri Karakterleri ({filtered.length})</strong>
          <input
            className="input"
            style={{ maxWidth: 260 }}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Karakter veya takma ad ara..."
          />
        </div>

        {filtered.length === 0 ? (
          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
            Kayıtlı karakter yok. Yukarıdan seriye özel karakter ekleyebilirsiniz.
          </div>
        ) : (
          <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(320px, 1fr))", gap: 10 }}>
            {filtered.map((c) => (
              <div
                key={c.character_id}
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
                    <strong style={{ fontSize: 13.5 }}>{c.approved_turkish_name}</strong>{" "}
                    <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>({c.original_name})</span>
                  </div>
                  <div style={{ display: "flex", gap: 4 }}>
                    {c.locked && <span className="badge badge-info">Kilitli</span>}
                    <button
                      type="button"
                      className="btn btn-sm"
                      title={c.locked ? "Kilidi Aç" : "Kilitle"}
                      onClick={() => void toggleCharacterLock(c)}
                    >
                      {c.locked ? <Unlock size={12} /> : <Lock size={12} />}
                    </button>
                  </div>
                </div>

                {c.description && <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>{c.description}</div>}
                {c.speaking_style && (
                  <div style={{ fontSize: 11.5 }}>
                    <strong>Konuşma:</strong> {c.speaking_style}
                  </div>
                )}
                {c.preferred_forms_of_address && (
                  <div style={{ fontSize: 11.5 }}>
                    <strong>Hitap:</strong> {c.preferred_forms_of_address}
                  </div>
                )}

                <div style={{ display: "flex", gap: 4, flexWrap: "wrap", alignItems: "center" }}>
                  {c.aliases.map((a) => (
                    <span key={a.alias_id} className="badge" title={`${a.alias_kind}`}>
                      <Tag size={10} style={{ marginRight: 3 }} />
                      {a.alias_text}
                    </span>
                  ))}
                  <button
                    type="button"
                    className="btn btn-sm"
                    style={{ height: 22, padding: "0 6px", fontSize: 11 }}
                    onClick={() => setAliasCharId(aliasCharId === c.character_id ? "" : c.character_id)}
                  >
                    + Takma Ad
                  </button>
                </div>

                {aliasCharId === c.character_id && (
                  <div style={{ display: "flex", gap: 4, marginTop: 4 }}>
                    <input
                      className="input"
                      value={aliasText}
                      onChange={(e) => setAliasText(e.target.value)}
                      placeholder="Takma ad / unvan"
                    />
                    <select
                      className="select"
                      style={{ maxWidth: 110 }}
                      value={aliasKind}
                      onChange={(e) => setAliasKind(e.target.value as AliasKind)}
                    >
                      <option value="nickname">Lakap</option>
                      <option value="title">Unvan</option>
                      <option value="honorific">Saygı</option>
                      <option value="romanized">Latin</option>
                      <option value="original_script">Orijinal</option>
                    </select>
                    <button
                      type="button"
                      className="btn btn-sm btn-primary"
                      onClick={() => void handleAddAlias(c.character_id)}
                    >
                      Ekle
                    </button>
                  </div>
                )}

                {c.relationships.length > 0 && (
                  <div style={{ fontSize: 11.5, borderTop: "1px solid var(--border)", paddingTop: 5 }}>
                    <strong>İlişkiler:</strong>{" "}
                    {c.relationships.map((r) => (
                      <span key={r.relationship_id} className="badge" style={{ marginRight: 4 }}>
                        {r.relationship_type} → {charNameById(r.target_character_id)}
                        {r.first_chapter_order != null ? ` (B#${r.first_chapter_order}+)` : ""}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
