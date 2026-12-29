import { useEffect, useState } from "react";
import { RotateCcw, Save } from "lucide-react";
import { DatabaseBackupPanel } from "../features/memory/panels/DatabaseBackupPanel";
import { StorageManagementPanel } from "../components/StorageManagementPanel";
import { useDesktopStore } from "../stores/useDesktopStore";
import type {
  ComputeDevice,
  DesktopOutputFormat,
  DesktopSettings,
  ExecutionMode,
  FailurePolicy,
  HardwareProfile,
  OcrLanguage,
  PipelinePreset,
  TranslationProfile,
} from "../types/backend";

export function SettingsPage() {
  const settings = useDesktopStore((s) => s.settings);
  const paths = useDesktopStore((s) => s.paths);
  const fonts = useDesktopStore((s) => s.fonts);
  const saveSettings = useDesktopStore((s) => s.saveSettings);
  const resetSettings = useDesktopStore((s) => s.resetSettings);

  const [draft, setDraft] = useState<DesktopSettings | null>(settings);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (settings) setDraft(settings);
  }, [settings]);

  if (!draft) {
    return (
      <div className="page-scroll">
        <div className="card">Ayarlar yükleniyor...</div>
      </div>
    );
  }

  const update = <K extends keyof DesktopSettings>(key: K, val: DesktopSettings[K]) => {
    setDraft((prev) => (prev ? { ...prev, [key]: val } : prev));
  };

  const handleSave = async () => {
    setSaving(true);
    await saveSettings(draft);
    setSaving(false);
  };

  const uniqueFamilies = Array.from(new Set(fonts.map((f) => f.family)));

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Ayarlar</h1>
          <p className="page-desc">
            Sürümlü yapılandırma (şema v{draft.schema_version}). Tüm değişiklikler Rust arka ucu
            tarafından doğrulanır ve atomik olarak diske kaydedilir.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" onClick={resetSettings}>
            <RotateCcw size={14} /> Varsayılanlara Sıfırla
          </button>
          <button type="button" className="btn btn-primary" disabled={saving} onClick={handleSave}>
            <Save size={14} /> {saving ? "Kaydediliyor..." : "Ayarları Kaydet"}
          </button>
        </div>
      </div>

      <div className="grid-2">
        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <h2 className="card-title">Çeviri ve Dizgi Varsayılanları</h2>

          <div className="field">
            <label htmlFor="set-lang">Varsayılan Kaynak Dil</label>
            <select
              id="set-lang"
              className="select"
              value={draft.source_language}
              onChange={(e) => update("source_language", e.target.value as OcrLanguage)}
            >
              <option value="auto">Otomatik Algıla</option>
              <option value="japanese">Japonca</option>
              <option value="korean">Korece</option>
              <option value="chinese_simplified">Basitleştirilmiş Çince</option>
              <option value="chinese_traditional">Geleneksel Çince</option>
              <option value="english">İngilizce</option>
            </select>
          </div>

          <div className="field">
            <label htmlFor="set-preset">Varsayılan İşlem Profili</label>
            <select
              id="set-preset"
              className="select"
              value={draft.preset}
              onChange={(e) => update("preset", e.target.value as PipelinePreset)}
            >
              <option value="fast">Hızlı</option>
              <option value="balanced">Dengeli</option>
              <option value="accurate">Yüksek Kalite</option>
            </select>
          </div>

          <div className="field">
            <label htmlFor="set-profile">Varsayılan Çeviri Üslubu</label>
            <select
              id="set-profile"
              className="select"
              value={draft.translation_profile}
              onChange={(e) => update("translation_profile", e.target.value as TranslationProfile)}
            >
              <option value="general">Genel Doğal Türkçe</option>
              <option value="shonen">Shonen</option>
              <option value="seinen">Seinen</option>
              <option value="romance">Romantik</option>
              <option value="webtoon_casual">Webtoon Günlük</option>
              <option value="action_fantasy">Aksiyon / Fantastik</option>
              <option value="formal">Resmî</option>
            </select>
          </div>

          <div className="field">
            <label htmlFor="set-font">Varsayılan Türkçe Yazı Tipi</label>
            <select
              id="set-font"
              className="select"
              value={draft.default_font_family}
              onChange={(e) => update("default_font_family", e.target.value)}
            >
              {(uniqueFamilies.length ? uniqueFamilies : ["Balsamiq Sans"]).map((f) => (
                <option key={f} value={f}>
                  {f}
                </option>
              ))}
            </select>
          </div>

          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label htmlFor="set-fmt">Varsayılan Çıktı Formatı</label>
              <select
                id="set-fmt"
                className="select"
                value={draft.output_format}
                onChange={(e) => update("output_format", e.target.value as DesktopOutputFormat)}
              >
                <option value="png">PNG (Kayıpsız)</option>
                <option value="webp_lossless">WebP (Kayıpsız)</option>
                <option value="jpeg">JPEG</option>
              </select>
            </div>
            <div className="field">
              <label htmlFor="set-jpg">JPEG Kalitesi (50–100)</label>
              <input
                id="set-jpg"
                type="number"
                className="input"
                min={50}
                max={100}
                value={draft.jpeg_quality}
                onChange={(e) => update("jpeg_quality", Number(e.target.value))}
              />
            </div>
          </div>
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <h2 className="card-title">Donanım, Kaynak ve Yalıtım</h2>

          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label htmlFor="set-dev">Hesaplama Cihazı</label>
              <select
                id="set-dev"
                className="select"
                value={draft.compute_device}
                onChange={(e) => update("compute_device", e.target.value as ComputeDevice)}
              >
                <option value="auto">Otomatik</option>
                <option value="cpu">CPU</option>
                <option value="cuda">NVIDIA CUDA</option>
              </select>
            </div>

            <div className="field">
              <label htmlFor="set-hw">Donanım Profili</label>
              <select
                id="set-hw"
                className="select"
                value={draft.hardware_profile}
                onChange={(e) => update("hardware_profile", e.target.value as HardwareProfile)}
              >
                <option value="auto">Otomatik Algıla</option>
                <option value="low_ram_cpu">Düşük RAM CPU</option>
                <option value="balanced_cpu">Dengeli CPU</option>
                <option value="gpu_6gb">GPU 6 GB</option>
                <option value="gpu_8gb">GPU 8 GB</option>
                <option value="gpu_12gb_plus">GPU 12 GB+</option>
              </select>
            </div>
          </div>

          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label htmlFor="set-exec">Vision Yürütme Modu</label>
              <select
                id="set-exec"
                className="select"
                value={draft.execution_mode}
                onChange={(e) => update("execution_mode", e.target.value as ExecutionMode)}
              >
                <option value="isolated_worker">Yalıtılmış Worker (Önerilen)</option>
                <option value="in_process">Süreç İçi (Hata Ayıklama)</option>
              </select>
            </div>

            <div className="field">
              <label htmlFor="set-fail">Hata Politikası</label>
              <select
                id="set-fail"
                className="select"
                value={draft.failure_policy}
                onChange={(e) => update("failure_policy", e.target.value as FailurePolicy)}
              >
                <option value="preserve_and_review">Orijinali Koru ve İncelemeye İşaretle</option>
                <option value="fail_fast">İlk Hatada Durdur</option>
              </select>
            </div>
          </div>

          <div className="grid-2" style={{ gap: 8 }}>
            <div className="field">
              <label htmlFor="set-vram">VRAM Bütçe Oranı ({Math.round(draft.vram_budget_ratio * 100)}%)</label>
              <input
                id="set-vram"
                type="range"
                min={0.3}
                max={0.92}
                step={0.02}
                value={draft.vram_budget_ratio}
                onChange={(e) => update("vram_budget_ratio", Number(e.target.value))}
              />
            </div>

            <div className="field">
              <label htmlFor="set-ram">RAM Bütçe Oranı ({Math.round(draft.ram_budget_ratio * 100)}%)</label>
              <input
                id="set-ram"
                type="range"
                min={0.3}
                max={0.9}
                step={0.02}
                value={draft.ram_budget_ratio}
                onChange={(e) => update("ram_budget_ratio", Number(e.target.value))}
              />
            </div>
          </div>

          <div className="toggle-row">
            <div>
              <div style={{ fontWeight: 500 }}>Aşama Önbelleği ve Kontrol Noktaları</div>
              <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                Yarım kalan işlemlere devam etmeyi ve önbellek kullanımını etkinleştirir.
              </div>
            </div>
            <input
              type="checkbox"
              checked={draft.cache_enabled}
              onChange={(e) => update("cache_enabled", e.target.checked)}
            />
          </div>

          <div className="toggle-row">
            <div>
              <div style={{ fontWeight: 500 }}>Sıkı Çevrimdışı Mod</div>
              <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                Açıkken model indirmeleri dahil tüm ağ erişimini engeller.
              </div>
            </div>
            <input
              type="checkbox"
              checked={draft.offline_mode_strict}
              onChange={(e) => update("offline_mode_strict", e.target.checked)}
            />
          </div>

          <div className="toggle-row">
            <div>
              <div style={{ fontWeight: 500 }}>Windows Sistem Fontlarını Dahil Et</div>
              <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                Yalnızca salt okunur keşif yapar; sistem fontlarını asla kopyalamaz.
              </div>
            </div>
            <input
              type="checkbox"
              checked={draft.include_system_fonts}
              onChange={(e) => update("include_system_fonts", e.target.checked)}
            />
          </div>
        </div>
      </div>

      {paths && (
        <div className="card">
          <h2 className="card-title">
            Depolama Konumları {paths.shared_with_cli ? "(CLI ile Ortak)" : ""}
          </h2>
          <div style={{ display: "grid", gridTemplateColumns: "150px 1fr", gap: 6, fontSize: 12 }}>
            <span style={{ color: "var(--text-secondary)" }}>Modeller:</span>
            <span className="mono">{paths.models_dir}</span>
            <span style={{ color: "var(--text-secondary)" }}>İşlemler (Jobs):</span>
            <span className="mono">{paths.jobs_dir}</span>
            <span style={{ color: "var(--text-secondary)" }}>Önizleme Önbelleği:</span>
            <span className="mono">{paths.previews_dir}</span>
            <span style={{ color: "var(--text-secondary)" }}>Ayar Dosyası:</span>
            <span className="mono">{paths.settings_file}</span>
          </div>
        </div>
      )}

      <StorageManagementPanel />

      <DatabaseBackupPanel />
    </div>
  );
}
