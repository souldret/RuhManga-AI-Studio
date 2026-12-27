import { useEffect, useMemo, useState } from "react";
import { Check, CheckCircle2, Plus, RefreshCw, Sparkles, Type } from "lucide-react";
import { buildPreviewUrl, normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type { FontPreviewOutput } from "../types/backend";

const DEFAULT_TR_SAMPLE = "İstanbul'da Şafak! ÇĞİÖŞÜ çğıöşü — «Hızlı mı, değil mi?»";

export function FontsPage() {
  const fonts = useDesktopStore((s) => s.fonts);
  const settings = useDesktopStore((s) => s.settings);
  const refreshFonts = useDesktopStore((s) => s.refreshFonts);
  const saveSettings = useDesktopStore((s) => s.saveSettings);
  const pushToast = useDesktopStore((s) => s.pushToast);

  const uniqueFamilies = useMemo(() => {
    const map = new Map<string, (typeof fonts)[number]>();
    for (const f of fonts) {
      if (!map.has(f.family)) map.set(f.family, f);
    }
    return Array.from(map.values());
  }, [fonts]);

  const [selectedFamily, setSelectedFamily] = useState<string>(
    settings?.default_font_family ?? "Balsamiq Sans"
  );
  const [sampleText, setSampleText] = useState(DEFAULT_TR_SAMPLE);
  const [previewOut, setPreviewOut] = useState<FontPreviewOutput | null>(null);
  const [rendering, setRendering] = useState(false);

  const renderPreview = async (family: string, text: string) => {
    setRendering(true);
    try {
      const out = await tauriApi.renderFontPreview(family, text);
      setPreviewOut(out);
    } catch (err) {
      pushToast("err", "Önizleme Oluşturulamadı", normalizeError(err).message);
    } finally {
      setRendering(false);
    }
  };

  useEffect(() => {
    if (selectedFamily) {
      void renderPreview(selectedFamily, sampleText);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedFamily]);

  const handleImportFont = async () => {
    const path = await tauriApi.openFontDialog();
    if (!path) return;
    try {
      const imported = await tauriApi.importFont(path);
      await refreshFonts();
      setSelectedFamily(imported.family);
      pushToast("ok", "Yazı Tipi İçe Aktarıldı", `${imported.family} yerel kütüphaneye eklendi.`);
    } catch (err) {
      pushToast("err", "Yazı Tipi İçe Aktarılamadı", normalizeError(err).message);
    }
  };

  const handleSetDefault = async (family: string) => {
    if (!settings) return;
    await saveSettings({ ...settings, default_font_family: family });
  };

  const previewUrl = buildPreviewUrl(previewOut?.preview);

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Font Kütüphanesi</h1>
          <p className="page-desc">
            Türkçe karakter (ÇĞİÖŞÜ çğıöşü) kapsama doğrulaması ve gerçek Cosmic Text dizgi
            motoruyla canlı PNG önizleme.
          </p>
        </div>
        <div className="header-actions">
          <button type="button" className="btn" onClick={refreshFonts}>
            <RefreshCw size={14} /> Yenile
          </button>
          <button type="button" className="btn btn-primary" onClick={handleImportFont}>
            <Plus size={14} /> Yerel Font İçe Aktar
          </button>
        </div>
      </div>

      <div className="grid-2" style={{ alignItems: "start" }}>
        <div className="card" style={{ padding: 0, overflow: "hidden" }}>
          <table className="table">
            <thead>
              <tr>
                <th>Yazı Tipi Ailesi</th>
                <th>Kaynak</th>
                <th>Türkçe Destek</th>
                <th style={{ textAlign: "right" }}>Varsayılan</th>
              </tr>
            </thead>
            <tbody>
              {uniqueFamilies.map((f) => {
                const isSelected = f.family === selectedFamily;
                const isDefault = settings?.default_font_family === f.family;
                return (
                  <tr
                    key={f.family}
                    onClick={() => setSelectedFamily(f.family)}
                    style={{
                      cursor: "pointer",
                      background: isSelected ? "var(--accent-soft)" : undefined,
                    }}
                  >
                    <td>
                      <div style={{ fontWeight: 500, display: "flex", alignItems: "center", gap: 6 }}>
                        <Type size={13} color="var(--accent)" /> {f.family}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {f.license ?? "Yerel / Sistem"}
                      </div>
                    </td>
                    <td style={{ fontSize: 11.5 }}>{f.source}</td>
                    <td>
                      {f.coverage.turkish_core_complete ? (
                        <span className="badge badge-ok">
                          <CheckCircle2 size={11} /> Tam Türkçe
                        </span>
                      ) : (
                        <span className="badge badge-warn">
                          Eksik: {f.coverage.missing_core_chars.join(" ")}
                        </span>
                      )}
                    </td>
                    <td style={{ textAlign: "right" }} onClick={(e) => e.stopPropagation()}>
                      {isDefault ? (
                        <span className="badge badge-info">
                          <Check size={11} /> Varsayılan
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => handleSetDefault(f.family)}
                        >
                          Varsayılan Yap
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>

        <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <h2 className="card-title" style={{ marginBottom: 0 }}>
            <span style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <Sparkles size={15} color="var(--accent)" /> Gerçek Rust Dizgi Önizlemesi
            </span>
            <span className="badge badge-neutral">{selectedFamily}</span>
          </h2>

          <div className="field">
            <label htmlFor="font-sample-input">Önizleme Metni (Türkçe)</label>
            <textarea
              id="font-sample-input"
              className="textarea"
              value={sampleText}
              onChange={(e) => setSampleText(e.target.value)}
            />
          </div>

          <button
            type="button"
            className="btn btn-primary"
            disabled={rendering}
            onClick={() => renderPreview(selectedFamily, sampleText)}
          >
            {rendering ? "Dizgi Motoru Oluşturuyor..." : "Önizlemeyi Yeniden Oluştur"}
          </button>

          {previewOut?.fallback_used && (
            <div className="alert alert-warn">
              <strong>Yedek Yazı Tipi Kullanıldı: {previewOut.resolved_family}</strong>
              <span>{previewOut.fallback_reason}</span>
            </div>
          )}

          <div
            style={{
              background: "#f8f9fc",
              borderRadius: 8,
              border: "1px solid var(--border-strong)",
              minHeight: 160,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              overflow: "hidden",
              padding: 8,
            }}
          >
            {previewUrl ? (
              <img
                src={previewUrl}
                alt={`${selectedFamily} Türkçe dizgi önizlemesi`}
                style={{ maxWidth: "100%", height: "auto", display: "block" }}
              />
            ) : (
              <span style={{ color: "#555" }}>Önizleme hazırlanıyor...</span>
            )}
          </div>

          <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
            Bu önizleme tarayıcı CSS fontlarıyla değil, doğrudan Rust{" "}
            <span className="mono">ruhmanga-typesetting</span> (Cosmic Text + Swash + tiny-skia)
            motoruyla gerçek PNG olarak üretilmiştir.
          </div>
        </div>
      </div>
    </div>
  );
}
