import { useEffect, useState } from "react";
import { Save } from "lucide-react";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import type {
  BatchConfig,
  BatchFailurePolicy,
  BatchProcessingMode,
  ContextDependencyPolicy,
  MemorySnapshotPolicy,
} from "../../../types/batch";

interface Props {
  batchId: string;
  config: BatchConfig;
  disabled?: boolean;
  onSave: (batchId: string, config: BatchConfig) => Promise<void>;
}

export function BatchConfigPanel({ batchId, config, disabled, onSave }: Props) {
  const [draft, setDraft] = useState<BatchConfig>(config);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [saving, setSaving] = useState(false);
  const models = useDesktopStore((s) => s.models);

  useEffect(() => {
    setDraft(config);
  }, [batchId, config]);

  const translationModels = models.filter(
    (m) => m.kind.toLowerCase() === "translation" && m.status === "verified"
  );

  const handleSave = async () => {
    setSaving(true);
    try {
      await onSave(batchId, draft);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="panel" style={{ padding: 10, display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
        <strong style={{ fontSize: 12.5 }}>Toplu İşlem Ayarları</strong>
        <button
          type="button"
          className="btn btn-primary"
          style={{ padding: "3px 8px", fontSize: 11.5 }}
          disabled={disabled || saving}
          onClick={() => void handleSave()}
        >
          <Save size={12} /> {saving ? "Kaydediliyor..." : "Kaydet"}
        </button>
      </div>

      <label style={{ fontSize: 11.5 }}>
        Kalite Profili
        <select
          className="input"
          style={{ width: "100%", marginTop: 3 }}
          disabled={disabled}
          value={draft.preset}
          onChange={(e) => setDraft({ ...draft, preset: e.target.value as BatchConfig["preset"] })}
        >
          <option value="fast">Hızlı</option>
          <option value="balanced">Dengeli</option>
          <option value="accurate">Yüksek Kalite</option>
        </select>
      </label>

      <label style={{ fontSize: 11.5 }}>
        Hesaplama Cihazı
        <select
          className="input"
          style={{ width: "100%", marginTop: 3 }}
          disabled={disabled}
          value={draft.compute_device}
          onChange={(e) =>
            setDraft({ ...draft, compute_device: e.target.value as BatchConfig["compute_device"] })
          }
        >
          <option value="auto">Otomatik</option>
          <option value="cpu">CPU</option>
          <option value="cuda">CUDA (Katı)</option>
        </select>
      </label>

      <label style={{ fontSize: 11.5 }}>
        Çeviri Modeli
        <select
          className="input"
          style={{ width: "100%", marginTop: 3 }}
          disabled={disabled}
          value={draft.translation_model_id ?? ""}
          onChange={(e) =>
            setDraft({ ...draft, translation_model_id: e.target.value || null })
          }
        >
          <option value="">Varsayılan Doğrulanmış Model</option>
          {translationModels.map((m) => (
            <option key={m.model_id} value={m.model_id}>
              {m.display_name}
            </option>
          ))}
        </select>
      </label>

      <label style={{ fontSize: 11.5 }}>
        Hata Durumunda Davranış
        <select
          className="input"
          style={{ width: "100%", marginTop: 3 }}
          disabled={disabled}
          value={draft.failure_policy}
          onChange={(e) =>
            setDraft({ ...draft, failure_policy: e.target.value as BatchFailurePolicy })
          }
        >
          <option value="continue_with_review">İnceleme ile Devam Et</option>
          <option value="stop_current_chapter">Mevcut Bölümü Durdur</option>
          <option value="stop_entire_batch">Tüm Kuyruğu Durdur</option>
        </select>
      </label>

      <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 11.5 }}>
        <input
          type="checkbox"
          disabled={disabled}
          checked={draft.context.use_series_memory}
          onChange={(e) =>
            setDraft({
              ...draft,
              context: { ...draft.context, use_series_memory: e.target.checked },
            })
          }
        />
        Seri Hafızası & Onaylı Sözlük
      </label>

      <button
        type="button"
        className="btn"
        style={{ fontSize: 11, padding: "3px 6px" }}
        onClick={() => setShowAdvanced((v) => !v)}
      >
        {showAdvanced ? "Gelişmiş Ayarları Gizle" : "Gelişmiş Ayarlar"}
      </button>

      {showAdvanced && (
        <div style={{ display: "flex", flexDirection: "column", gap: 6, paddingTop: 4 }}>
          <label style={{ fontSize: 11.5 }}>
            İşleme Modu
            <select
              className="input"
              style={{ width: "100%", marginTop: 3 }}
              disabled={disabled}
              value={draft.processing_mode}
              onChange={(e) =>
                setDraft({ ...draft, processing_mode: e.target.value as BatchProcessingMode })
              }
            >
              <option value="auto">Otomatik</option>
              <option value="hybrid">Hibrit Pencere</option>
              <option value="page_by_page">Sayfa Sayfa</option>
            </select>
          </label>
          <label style={{ fontSize: 11.5 }}>
            Pencere Boyutu (1–16 sayfa)
            <input
              type="number"
              min={1}
              max={16}
              className="input"
              style={{ width: "100%", marginTop: 3 }}
              disabled={disabled}
              value={draft.page_window_size}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  page_window_size: Math.max(1, Math.min(16, Number(e.target.value) || 1)),
                })
              }
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            Toplam Yeniden Deneme Bütçesi (1–5)
            <input
              type="number"
              min={1}
              max={5}
              className="input"
              style={{ width: "100%", marginTop: 3 }}
              disabled={disabled}
              value={draft.total_retry_budget}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  total_retry_budget: Math.max(1, Math.min(5, Number(e.target.value) || 1)),
                })
              }
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            Hafıza Anlık Görüntü Politikası
            <select
              className="input"
              style={{ width: "100%", marginTop: 3 }}
              disabled={disabled}
              value={draft.context.snapshot_policy}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  context: {
                    ...draft.context,
                    snapshot_policy: e.target.value as MemorySnapshotPolicy,
                  },
                })
              }
            >
              <option value="frozen_chapter_snapshot">Dondurulmuş Bölüm Anlık Görüntüsü</option>
              <option value="safe_boundary_update">Güvenli Sınırda Güncelle</option>
              <option value="explicit_reprocessing">Açık Yeniden İşleme</option>
            </select>
          </label>
          <label style={{ fontSize: 11.5 }}>
            Bağlam Bağımlılık Politikası
            <select
              className="input"
              style={{ width: "100%", marginTop: 3 }}
              disabled={disabled}
              value={draft.context.dependency_policy}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  context: {
                    ...draft.context,
                    dependency_policy: e.target.value as ContextDependencyPolicy,
                  },
                })
              }
            >
              <option value="wait_for_required_context">Önceki Bölüm Bağlamını Bekle</option>
              <option value="use_approved_snapshot">Onaylı Anlık Görüntüyü Kullan</option>
              <option value="reduced_context">Azaltılmış Bağlam (Açık Onaylı)</option>
            </select>
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 11.5 }}>
            <input
              type="checkbox"
              disabled={disabled}
              checked={draft.checkpoint_enabled}
              onChange={(e) => setDraft({ ...draft, checkpoint_enabled: e.target.checked })}
            />
            Otomatik Kontrol Noktası (Checkpoint)
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 11.5 }}>
            <input
              type="checkbox"
              disabled={disabled}
              checked={draft.cache_enabled}
              onChange={(e) => setDraft({ ...draft, cache_enabled: e.target.checked })}
            />
            Aşama Önbelleği
          </label>
        </div>
      )}
    </div>
  );
}
