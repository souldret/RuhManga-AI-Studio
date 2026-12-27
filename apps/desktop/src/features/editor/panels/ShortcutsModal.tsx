import { X } from "lucide-react";

const SHORTCUT_ROWS: Array<[string, string]> = [
  ["V", "Seçim ve dönüştürme aracı"],
  ["H / Boşluk + Sürükle", "Görünümü kaydır (Pan)"],
  ["T", "Metin katmanı ekle / düzenle"],
  ["B", "Maske fırçası (silinecek alan)"],
  ["E", "Maske silgisi"],
  ["P", "Çizim koruma fırçası (yeşil)"],
  ["M", "Dikdörtgen maske seçimi"],
  ["L", "Çokgen (poligon) maske seçimi (çift tık kapatır)"],
  ["S (Alt + Tık)", "Klonlama damgası (Alt+Tık ile kaynak seç)"],
  ["R", "Yeni metin bölgesi çiz"],
  ["Ctrl + Z", "Geri al"],
  ["Ctrl + Shift + Z / Ctrl + Y", "Yinele"],
  ["Ctrl + S", "Editör belgesini kaydet"],
  ["Ctrl + 0 / Ctrl + 1", "Sayfayı sığdır / %100 yakınlaştır"],
  ["Delete", "Seçili metin katmanını sil"],
  ["Esc", "Aktif poligon/çizimi iptal et"],
];

export function ShortcutsModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  if (!open) return null;
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="Klavye Kısayolları">
      <div className="modal-card" style={{ maxWidth: 460 }}>
        <div className="editor-section-row" style={{ marginBottom: 10 }}>
          <h2 style={{ margin: 0, fontSize: 15 }}>Editör Klavye Kısayolları</h2>
          <button type="button" className="btn btn-sm" onClick={onClose} aria-label="Kapat">
            <X size={14} />
          </button>
        </div>
        <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginBottom: 10 }}>
          Metin kutusu veya girdi alanına yazarken tuval kısayolları otomatik olarak devre dışı
          bırakılır.
        </div>
        <table className="table">
          <tbody>
            {SHORTCUT_ROWS.map(([key, desc]) => (
              <tr key={key}>
                <td className="mono" style={{ width: 170, fontWeight: 600 }}>
                  {key}
                </td>
                <td>{desc}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
