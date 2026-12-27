import { useEffect, useState } from "react";
import {
  AlertTriangle,
  BookMarked,
  Check,
  Lock,
  RefreshCw,
  RotateCcw,
  Sparkles,
  Tag,
  Unlock,
  UserPlus,
  X,
} from "lucide-react";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type { OcrLanguage, TranslationProfile } from "../../../types/backend";
import type { RetranslateAction } from "../../../types/editor";
import type { ConsistencyIssue } from "../../../types/memory";
import { memoryApi } from "../../memory/services/memoryApi";
import { useMemoryStore } from "../../memory/stores/useMemoryStore";
import { useEditorStore } from "../stores/useEditorStore";

const RETRANSLATE_ACTIONS: Array<{ id: RetranslateAction; label: string }> = [
  { id: "retranslate", label: "Yeniden Çevir" },
  { id: "more_natural", label: "Daha Doğal Türkçe" },
  { id: "shorter", label: "Daha Kısa Alternatif" },
  { id: "more_formal", label: "Daha Resmî" },
  { id: "more_casual", label: "Daha Samimi" },
  { id: "preserve_terms", label: "Terimleri Koru" },
];

export function OcrTranslationPanel() {
  const snapshot = useEditorStore((s) => s.snapshot);
  const selectedRegionId = useEditorStore((s) => s.selectedRegionId);
  const activeAiRequests = useEditorStore((s) => s.activeAiRequests);
  const applyCommand = useEditorStore((s) => s.applyCommand);
  const requestRegionOcr = useEditorStore((s) => s.requestRegionOcr);
  const requestRegionTranslation = useEditorStore((s) => s.requestRegionTranslation);
  const models = useDesktopStore((s) => s.models);
  const seriesList = useMemoryStore((s) => s.seriesList);
  const refreshSeriesList = useMemoryStore((s) => s.refreshSeriesList);

  const doc = snapshot?.document;
  const region = doc?.regions.find((r) => r.region_id === selectedRegionId) ?? null;

  const [ocrDraft, setOcrDraft] = useState("");
  const [ocrLang, setOcrLang] = useState<OcrLanguage>("auto");
  const [trDraft, setTrDraft] = useState("");
  const [profile, setProfile] = useState<TranslationProfile>("general");
  const [modelId, setModelId] = useState("");
  const [customInstruction, setCustomInstruction] = useState("");
  const [linkedSeriesId, setLinkedSeriesId] = useState<string>("");
  const [consistencyIssues, setConsistencyIssues] = useState<ConsistencyIssue[]>([]);

  useEffect(() => {
    void refreshSeriesList();
  }, [refreshSeriesList]);

  useEffect(() => {
    const first = seriesList[0];
    if (!linkedSeriesId && first) {
      setLinkedSeriesId(first.series.series_id);
    }
  }, [linkedSeriesId, seriesList]);

  useEffect(() => {
    if (!region) return;
    setOcrDraft(region.ocr.user_corrected_text ?? region.ocr.normalized_ai_text);
    setOcrLang(region.ocr.language);
    setTrDraft(region.translation.user_edited_translation ?? region.translation.ai_translation ?? "");
    setProfile(region.translation.profile);
  }, [region]);

  useEffect(() => {
    if (!linkedSeriesId || !region || !ocrDraft.trim() || !trDraft.trim()) {
      setConsistencyIssues([]);
      return;
    }
    let cancelled = false;
    void memoryApi
      .validateSeriesConsistency({
        seriesId: linkedSeriesId,
        regions: [[region.region_id, ocrDraft, trDraft]],
      })
      .then((issues) => {
        if (!cancelled) setConsistencyIssues(issues);
      })
      .catch(() => {
        if (!cancelled) setConsistencyIssues([]);
      });
    return () => {
      cancelled = true;
    };
  }, [linkedSeriesId, region, ocrDraft, trDraft]);

  const handleSaveToGlossary = async (lockTerm: boolean) => {
    if (!linkedSeriesId || !ocrDraft.trim() || !trDraft.trim()) return;
    try {
      await memoryApi.createGlossaryEntry({
        scope: "series",
        series_id: linkedSeriesId,
        source_term: ocrDraft.trim(),
        source_language: ocrLang,
        approved_turkish_term: trDraft.trim(),
        category: "custom",
        notes: "Görsel editörden eklendi",
        locked: lockTerm,
      });
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          lockTerm ? "Terim Sözlüğe Eklendi ve Kilitlendi" : "Terim Sözlüğüne Eklendi",
          `${ocrDraft.trim()} → ${trDraft.trim()}`
        );
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Sözlüğe eklenemedi", normalizeError(err).message);
    }
  };

  const handleSaveToCharacter = async () => {
    if (!linkedSeriesId || !ocrDraft.trim() || !trDraft.trim()) return;
    try {
      await memoryApi.createCharacter({
        series_id: linkedSeriesId,
        original_name: ocrDraft.trim(),
        approved_turkish_name: trDraft.trim(),
        locked: true,
      });
      useDesktopStore
        .getState()
        .pushToast("ok", "Karakter Olarak Kaydedildi", `${ocrDraft.trim()} → ${trDraft.trim()}`);
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Karakter kaydedilemedi", normalizeError(err).message);
    }
  };

  const handleSaveToTm = async () => {
    if (!linkedSeriesId || !region || !ocrDraft.trim() || !trDraft.trim()) return;
    try {
      await memoryApi.saveApprovedTranslation({
        series_id: linkedSeriesId,
        source_language: ocrLang,
        source_text: ocrDraft.trim(),
        approved_translation: trDraft.trim(),
        region_id: region.region_id,
        editor_document_revision: doc?.revision ?? null,
        provenance: "editor_manual_approval",
      });
      useDesktopStore
        .getState()
        .pushToast("ok", "Çeviri Hafızasına Kaydedildi", "Sonraki bölümlerde referans olarak önerilecek.");
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "TM kaydı başarısız", normalizeError(err).message);
    }
  };

  const handleSaveAsSeriesNote = async () => {
    if (!linkedSeriesId || !trDraft.trim()) return;
    try {
      await memoryApi.createStoryFact({
        series_id: linkedSeriesId,
        statement: `${ocrDraft.trim()} — ${trDraft.trim()}`,
        first_confirmed_chapter_order: 1,
        approval_status: "approved",
      });
      useDesktopStore.getState().pushToast("ok", "Seri Hikâye Notuna Eklendi");
    } catch (err) {
      useDesktopStore.getState().pushToast("err", "Seri notu eklenemedi", normalizeError(err).message);
    }
  };

  if (!doc || !region) {
    return (
      <div className="editor-panel-body" style={{ color: "var(--text-muted)" }}>
        OCR ve Türkçe çeviri düzenlemek için tuvalden veya listeden bir bölge seçin.
      </div>
    );
  }

  const regionCandidates = doc.ai_candidates.filter(
    (c) =>
      c.region_id === region.region_id &&
      (c.kind === "region_ocr" || c.kind === "region_translation")
  );
  const busyAi = Object.values(activeAiRequests).some((r) => r.region_id === region.region_id);
  const translationModels = models.filter((m) => m.kind.toLowerCase().includes("translation"));

  return (
    <div className="editor-panel-body">
      {/* OCR Section */}
      <div className="editor-subsection">
        <div className="editor-section-row">
          <span className="section-title" style={{ marginBottom: 0 }}>
            Kaynak OCR Metni
          </span>
          {region.ocr.stale && <span className="badge badge-warn">Güncel Değil</span>}
        </div>

        <div className="field">
          <label>Kaynak Dil</label>
          <select
            className="select"
            value={ocrLang}
            onChange={(e) => setOcrLang(e.target.value as OcrLanguage)}
          >
            <option value="auto">Otomatik</option>
            <option value="japanese">Japonca</option>
            <option value="korean">Korece</option>
            <option value="chinese_simplified">Basitleştirilmiş Çince</option>
            <option value="chinese_traditional">Geleneksel Çince</option>
            <option value="english">İngilizce</option>
          </select>
        </div>

        <div className="field">
          <label>Düzeltilmiş OCR Metni</label>
          <textarea
            className="textarea"
            rows={3}
            value={ocrDraft}
            onChange={(e) => setOcrDraft(e.target.value)}
            placeholder="Kaynak OCR metni..."
          />
        </div>

        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() =>
              void applyCommand({
                type: "update_ocr_text",
                region_id: region.region_id,
                corrected_text: ocrDraft,
                language: ocrLang,
              })
            }
          >
            <Check size={12} /> OCR Kaydet
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={busyAi}
            onClick={() => void requestRegionOcr(region.region_id, ocrLang)}
          >
            <RefreshCw size={12} /> Bölgesel OCR
          </button>
          {region.ocr.user_corrected_text != null && (
            <button
              type="button"
              className="btn btn-sm"
              onClick={() =>
                void applyCommand({ type: "revert_ocr_to_ai", region_id: region.region_id })
              }
            >
              <RotateCcw size={12} /> AI Metnine Dön
            </button>
          )}
        </div>
      </div>

      {/* Turkish Translation Section */}
      <div className="editor-subsection">
        <div className="editor-section-row">
          <span className="section-title" style={{ marginBottom: 0 }}>
            Türkçe Çeviri
          </span>
          <div style={{ display: "flex", gap: 4 }}>
            {region.translation.locked && <span className="badge badge-info">Kilitli</span>}
            {region.translation.approved && <span className="badge badge-ok">Onaylı</span>}
            {region.translation.stale && <span className="badge badge-warn">Eski</span>}
          </div>
        </div>

        <div className="field">
          <label>Çeviri Metni (Kaydedildiğinde yalnızca dizgi yenilenir)</label>
          <textarea
            className="textarea"
            rows={4}
            value={trDraft}
            onChange={(e) => setTrDraft(e.target.value)}
            placeholder="Doğal Türkçe çeviri..."
          />
        </div>

        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() =>
              void applyCommand({
                type: "update_translation_text",
                region_id: region.region_id,
                translated_text: trDraft,
                profile,
              })
            }
          >
            <Check size={12} /> Çeviriyi Uygula
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() =>
              void applyCommand({
                type: "set_translation_lock_and_approval",
                region_id: region.region_id,
                locked: !region.translation.locked,
              })
            }
          >
            {region.translation.locked ? <Unlock size={12} /> : <Lock size={12} />}
            {region.translation.locked ? "Kilidi Aç" : "Kilitle"}
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() =>
              void applyCommand({
                type: "set_translation_lock_and_approval",
                region_id: region.region_id,
                approved: !region.translation.approved,
              })
            }
          >
            {region.translation.approved ? "Onayı Kaldır" : "Onayla"}
          </button>
        </div>

        <div className="editor-grid-2">
          <div className="field">
            <label>Çeviri Profili</label>
            <select
              className="select"
              value={profile}
              onChange={(e) => setProfile(e.target.value as TranslationProfile)}
            >
              <option value="general">Genel</option>
              <option value="shonen">Shonen</option>
              <option value="seinen">Seinen</option>
              <option value="romance">Romantik</option>
              <option value="webtoon_casual">Webtoon Gündelik</option>
              <option value="action_fantasy">Aksiyon / Fantastik</option>
              <option value="formal">Resmî</option>
            </select>
          </div>
          <div className="field">
            <label>Yerel LLM Modeli</label>
            <select
              className="select"
              value={modelId}
              onChange={(e) => setModelId(e.target.value)}
            >
              <option value="">Varsayılan (Otomatik)</option>
              {translationModels.map((m) => (
                <option key={m.model_id} value={m.model_id}>
                  {m.display_name}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="field">
          <label>Yapay Zekâ ile Yeniden Çevir</label>
          <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
            {RETRANSLATE_ACTIONS.map((a) => (
              <button
                key={a.id}
                type="button"
                className="btn btn-sm"
                disabled={busyAi}
                onClick={() =>
                  void requestRegionTranslation(
                    region.region_id,
                    a.id,
                    undefined,
                    profile,
                    modelId || undefined
                  )
                }
              >
                <Sparkles size={11} /> {a.label}
              </button>
            ))}
          </div>
        </div>

        <div className="field">
          <label>Özel Yönerge</label>
          <div style={{ display: "flex", gap: 6 }}>
            <input
              className="input"
              value={customInstruction}
              onChange={(e) => setCustomInstruction(e.target.value)}
              placeholder="Örn: Karakter kaba konuşsun, kısa tut"
            />
            <button
              type="button"
              className="btn btn-sm"
              disabled={busyAi || !customInstruction.trim()}
              onClick={() =>
                void requestRegionTranslation(
                  region.region_id,
                  "custom_instruction",
                  customInstruction.trim(),
                  profile,
                  modelId || undefined
                )
              }
            >
              Çalıştır
            </button>
          </div>
        </div>
      </div>

      {/* Persistent Series Memory Integration (Task 014) */}
      <div className="editor-subsection">
        <div className="editor-section-row">
          <span className="section-title" style={{ marginBottom: 0, display: "flex", alignItems: "center", gap: 5 }}>
            <BookMarked size={13} /> Seri Hafızası Entegrasyonu
          </span>
          {consistencyIssues.length > 0 && (
            <span className="badge badge-warn">
              {consistencyIssues.length} Tutarlılık Uyarısı
            </span>
          )}
        </div>

        <div className="field">
          <label htmlFor="editor-memory-series">Hedef Seri</label>
          <select
            id="editor-memory-series"
            className="select"
            value={linkedSeriesId}
            onChange={(e) => setLinkedSeriesId(e.target.value)}
          >
            <option value="">Seri Seçilmedi</option>
            {seriesList.map(({ series }) => (
              <option key={series.series_id} value={series.series_id}>
                {series.turkish_title}
              </option>
            ))}
          </select>
        </div>

        {consistencyIssues.length > 0 && (
          <div className="alert alert-warn" style={{ fontSize: 11.5 }}>
            <strong style={{ display: "flex", alignItems: "center", gap: 4 }}>
              <AlertTriangle size={12} /> Kilitli Terim / Karakter Tutarlılık Uyarısı
            </strong>
            {consistencyIssues.map((iss, i) => (
              <span key={i}>
                • {iss.source_term} → beklenen: <strong>{iss.expected_term}</strong> ({iss.detail})
              </span>
            ))}
          </div>
        )}

        <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!linkedSeriesId || !ocrDraft.trim() || !trDraft.trim()}
            onClick={() => void handleSaveToGlossary(false)}
          >
            <Tag size={11} /> Terim Sözlüğüne Ekle
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!linkedSeriesId || !ocrDraft.trim() || !trDraft.trim()}
            onClick={() => void handleSaveToGlossary(true)}
          >
            <Lock size={11} /> Terimi Kilitle
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!linkedSeriesId || !ocrDraft.trim() || !trDraft.trim()}
            onClick={() => void handleSaveToCharacter()}
          >
            <UserPlus size={11} /> Karakter Olarak Kaydet
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!linkedSeriesId || !ocrDraft.trim() || !trDraft.trim()}
            onClick={() => void handleSaveToTm()}
          >
            <BookMarked size={11} /> Çeviri Hafızasına Kaydet
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!linkedSeriesId || !trDraft.trim()}
            onClick={() => void handleSaveAsSeriesNote()}
          >
            Seri Notuna Ekle
          </button>
        </div>
      </div>

      {/* Pending AI Candidates with Stale Warning & Explicit Accept/Dismiss */}
      {regionCandidates.length > 0 && (
        <div className="editor-subsection">
          <div className="section-title">Bekleyen AI Adayları ({regionCandidates.length})</div>
          {regionCandidates.map((c) => (
            <div key={c.candidate_id} className="editor-candidate-card">
              <div className="editor-section-row">
                <span className="badge badge-info">
                  {c.kind === "region_ocr" ? "OCR Adayı" : "Çeviri Adayı"}
                </span>
                {c.stale && (
                  <span className="badge badge-warn" title={c.stale_reason ?? ""}>
                    Eski Revizyon (rev {c.base_revision})
                  </span>
                )}
              </div>
              <div className="editor-candidate-text">{c.proposed_text ?? "(boş)"}</div>
              {c.stale_reason && (
                <div style={{ fontSize: 11, color: "var(--warn)" }}>{c.stale_reason}</div>
              )}
              <div style={{ display: "flex", gap: 6, marginTop: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={() =>
                    void applyCommand({
                      type: "accept_ai_candidate",
                      candidate_id: c.candidate_id,
                      force_overwrite_locked: region.translation.locked,
                    })
                  }
                >
                  <Check size={12} /> Kabul Et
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
