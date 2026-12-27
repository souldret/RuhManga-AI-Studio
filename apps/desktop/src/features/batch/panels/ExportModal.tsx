import { useState } from "react";
import { AlertTriangle, CheckCircle2, Download, FolderOpen, X } from "lucide-react";
import type {
  ArchiveCompression,
  ExportFilenamePolicy,
  ExportFormat,
  ExportPolicy,
  ExportRequest,
} from "../../../types/batch";
import { formatBytes } from "../../../utils/format";
import { batchApi } from "../services/batchApi";
import { useBatchStore } from "../stores/useBatchStore";

export function ExportModal() {
  const open = useBatchStore((s) => s.exportModalOpen);
  const targetChapterId = useBatchStore((s) => s.exportTargetChapterId);
  const selectedBatch = useBatchStore((s) => s.selectedBatch);
  const exportPlan = useBatchStore((s) => s.exportPlan);
  const lastOutcome = useBatchStore((s) => s.lastExportOutcome);

  const closeExportModal = useBatchStore((s) => s.closeExportModal);
  const planExport = useBatchStore((s) => s.planExport);
  const executeExport = useBatchStore((s) => s.executeExport);

  const [format, setFormat] = useState<ExportFormat>("zip");
  const [compression, setCompression] = useState<ArchiveCompression>("stored");
  const [filenameKind, setFilenameKind] = useState<
    "sequential" | "original_filename" | "custom_prefix"
  >("sequential");
  const [prefix, setPrefix] = useState("page_");
  const [policy, setPolicy] = useState<ExportPolicy>("only_eligible");
  const [outputDir, setOutputDir] = useState("");
  const [overwrite, setOverwrite] = useState(false);
  const [busy, setBusy] = useState(false);

  if (!open || !selectedBatch) return null;

  const buildRequest = (): ExportRequest => {
    const filename_policy: ExportFilenamePolicy =
      filenameKind === "custom_prefix"
        ? { custom_prefix: { prefix: prefix.trim() || "page_" } }
        : filenameKind;
    return {
      batch_id: selectedBatch.batch.batch_id,
      batch_chapter_ids: targetChapterId ? [targetChapterId] : null,
      format,
      output_dir: outputDir.trim(),
      filename_policy,
      compression,
      policy,
      overwrite_existing: overwrite,
    };
  };

  const handlePickFolder = async () => {
    const picked = await batchApi.pickExportFolderDialog();
    if (picked) setOutputDir(picked);
  };

  const handlePlan = async () => {
    if (!outputDir.trim()) return;
    setBusy(true);
    try {
      await planExport(buildRequest());
    } finally {
      setBusy(false);
    }
  };

  const handleExecute = async () => {
    if (!outputDir.trim()) return;
    setBusy(true);
    try {
      await executeExport(buildRequest());
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="Bölüm Dışa Aktarma">
      <div className="modal-card" style={{ width: "min(680px, 92vw)" }}>
        <div
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            paddingBottom: 10,
            borderBottom: "1px solid var(--border)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Download size={16} color="var(--accent)" />
            <h3 style={{ margin: 0, fontSize: 14.5 }}>
              {targetChapterId ? "Seçili Bölümü Dışa Aktar" : "Uygun Bölümleri Dışa Aktar"}
            </h3>
          </div>
          <button type="button" className="btn" style={{ padding: "4px 8px" }} onClick={closeExportModal}>
            <X size={14} />
          </button>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 12 }}>
          <div style={{ display: "flex", gap: 8 }}>
            <input
              className="input"
              style={{ flex: 1 }}
              value={outputDir}
              onChange={(e) => setOutputDir(e.target.value)}
              placeholder="Hedef klasör seçin..."
            />
            <button type="button" className="btn" onClick={() => void handlePickFolder()}>
              <FolderOpen size={14} /> Klasör Seç
            </button>
          </div>

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
            <label style={{ fontSize: 12 }}>
              Çıktı Biçimi
              <select
                className="input"
                style={{ width: "100%", marginTop: 4 }}
                value={format}
                onChange={(e) => setFormat(e.target.value as ExportFormat)}
              >
                <option value="zip">ZIP Arşivi (.zip)</option>
                <option value="cbz">CBZ Çizgi Roman Arşivi (.cbz)</option>
                <option value="folder">Bölüm Klasörü</option>
              </select>
            </label>
            <label style={{ fontSize: 12 }}>
              Arşiv Sıkıştırması
              <select
                className="input"
                style={{ width: "100%", marginTop: 4 }}
                value={compression}
                disabled={format === "folder"}
                onChange={(e) => setCompression(e.target.value as ArchiveCompression)}
              >
                <option value="stored">Stored (Sıkıştırmasız — PNG/WebP için en hızlı)</option>
                <option value="deflate">Deflate</option>
              </select>
            </label>
            <label style={{ fontSize: 12 }}>
              Dosya Adlandırma
              <select
                className="input"
                style={{ width: "100%", marginTop: 4 }}
                value={filenameKind}
                onChange={(e) =>
                  setFilenameKind(
                    e.target.value as "sequential" | "original_filename" | "custom_prefix"
                  )
                }
              >
                <option value="sequential">Sıralı Numaralandırma (001.png, 002.png)</option>
                <option value="original_filename">Orijinal Dosya Adı</option>
                <option value="custom_prefix">Önek + Sıralı</option>
              </select>
            </label>
            <label style={{ fontSize: 12 }}>
              Eksik / Hatalı Bölüm Politikası
              <select
                className="input"
                style={{ width: "100%", marginTop: 4 }}
                value={policy}
                onChange={(e) => setPolicy(e.target.value as ExportPolicy)}
              >
                <option value="only_eligible">Yalnızca Teknik Olarak Tam Bölümler (Önerilen)</option>
                <option value="successful_pages_only">Kısmi: Yalnızca Başarılı Sayfalar</option>
                <option value="failed_pages_as_original">Kısmi: Hatalı Sayfalarda Orijinali Koru</option>
              </select>
            </label>
          </div>

          {filenameKind === "custom_prefix" && (
            <label style={{ fontSize: 12 }}>
              Dosya Öneki
              <input
                className="input"
                style={{ width: 220, marginLeft: 8 }}
                value={prefix}
                onChange={(e) => setPrefix(e.target.value)}
              />
            </label>
          )}

          {policy !== "only_eligible" && (
            <div className="panel" style={{ padding: 8, borderColor: "var(--warn)", fontSize: 12 }}>
              <AlertTriangle size={13} color="var(--warn)" style={{ marginRight: 6 }} />
              Kısmi dışa aktarma seçildi: Eksik veya orijinal yedekli bölümler manifest içinde{" "}
              <strong>publication_ready = false</strong> olarak işaretlenir.
            </div>
          )}

          <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12 }}>
            <input
              type="checkbox"
              checked={overwrite}
              onChange={(e) => setOverwrite(e.target.checked)}
            />
            Aynı adda mevcut dışa aktarma dosyasının üzerine yazmaya açık izin ver
          </label>

          {exportPlan && (
            <div className="panel" style={{ padding: 10, fontSize: 12 }}>
              <div style={{ fontWeight: 600, marginBottom: 4 }}>
                Ön Plan: {exportPlan.chapters.length} bölüm dışa aktarılacak,{" "}
                {exportPlan.blocked_chapters.length} engellendi · Tahmini:{" "}
                {formatBytes(exportPlan.estimated_total_bytes)}
              </div>
              {exportPlan.chapters.map((ch) => (
                <div key={ch.batch_chapter_id}>
                  ✓ {ch.chapter_label} → {ch.target_name} ({ch.exportable_pages}/{ch.expected_pages}{" "}
                  sayfa{ch.partial ? ", KISMİ" : ""})
                </div>
              ))}
              {exportPlan.blocked_chapters.map((b) => (
                <div key={b.batch_chapter_id} style={{ color: "var(--warn)" }}>
                  ✕ {b.chapter_label}: {b.reasons.join("; ")}
                </div>
              ))}
            </div>
          )}

          {lastOutcome && (
            <div className="panel" style={{ padding: 10, borderColor: "var(--ok)", fontSize: 12 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 6, marginBottom: 4 }}>
                <CheckCircle2 size={14} color="var(--ok)" />
                <strong>Dışa Aktarma ve Arşiv Doğrulaması Tamamlandı</strong>
              </div>
              {lastOutcome.results.map((r) => (
                <div key={r.export_id} style={{ marginTop: 4 }}>
                  <code>{r.output_path}</code> ({r.exported_pages}/{r.expected_pages} sayfa ·{" "}
                  {r.publication_ready ? "Yayına Hazır" : "İnceleme / Kısmi"})
                </div>
              ))}
            </div>
          )}
        </div>

        <div
          style={{
            display: "flex",
            justifyContent: "flex-end",
            gap: 8,
            marginTop: 14,
            paddingTop: 10,
            borderTop: "1px solid var(--border)",
          }}
        >
          <button type="button" className="btn" onClick={closeExportModal}>
            Kapat
          </button>
          <button
            type="button"
            className="btn"
            disabled={!outputDir.trim() || busy}
            onClick={() => void handlePlan()}
          >
            Ön Planı Kontrol Et
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!outputDir.trim() || busy}
            onClick={() => void handleExecute()}
          >
            {busy ? "İşleniyor..." : "Dışa Aktar ve Doğrula"}
          </button>
        </div>
      </div>
    </div>
  );
}
