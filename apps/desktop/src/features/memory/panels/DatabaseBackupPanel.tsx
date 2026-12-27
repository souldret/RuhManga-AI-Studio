import { useEffect, useState } from "react";
import { CheckCircle2, Database, HardDriveDownload, RefreshCw, RotateCcw, ShieldCheck } from "lucide-react";
import { normalizeError } from "../../../services/tauriApi";
import { useDesktopStore } from "../../../stores/useDesktopStore";
import { formatBytes, formatDateTime } from "../../../utils/format";
import { memoryApi } from "../services/memoryApi";
import { useMemoryStore } from "../stores/useMemoryStore";

export function DatabaseBackupPanel() {
  const dbStatus = useMemoryStore((s) => s.dbStatus);
  const backups = useMemoryStore((s) => s.backups);
  const lastIntegrity = useMemoryStore((s) => s.lastIntegrity);
  const refreshDatabaseStatus = useMemoryStore((s) => s.refreshDatabaseStatus);
  const createBackup = useMemoryStore((s) => s.createBackup);
  const verifyIntegrity = useMemoryStore((s) => s.verifyIntegrity);
  const restoreBackup = useMemoryStore((s) => s.restoreBackup);

  const [label, setLabel] = useState("manuel");
  const [busy, setBusy] = useState(false);
  const [confirmRestorePath, setConfirmRestorePath] = useState<string | null>(null);

  useEffect(() => {
    void refreshDatabaseStatus();
  }, [refreshDatabaseStatus]);

  const handleBackup = async () => {
    setBusy(true);
    await createBackup(label.trim() || "manuel");
    setBusy(false);
  };

  const handleVerifySingleBackup = async (backupPath: string) => {
    try {
      const meta = await memoryApi.verifyDatabaseBackup(backupPath);
      useDesktopStore
        .getState()
        .pushToast(
          "ok",
          "Yedek Doğrulandı",
          `${meta.backup_id} · SHA-256 ve PRAGMA integrity_check geçerli.`
        );
    } catch (err) {
      useDesktopStore
        .getState()
        .pushToast("err", "Yedek Doğrulama Hatası", normalizeError(err).message);
    }
  };

  return (
    <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <h2 className="card-title" style={{ marginBottom: 0, display: "flex", alignItems: "center", gap: 6 }}>
          <Database size={15} /> Kalıcı SQLite Hafıza Veritabanı ve Yedekleme
        </h2>
        <div style={{ display: "flex", gap: 6 }}>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void refreshDatabaseStatus()}
          >
            <RefreshCw size={12} /> Yenile
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void verifyIntegrity()}
          >
            <ShieldCheck size={12} /> Bütünlüğü Doğrula
          </button>
        </div>
      </div>

      {dbStatus && (
        <>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(150px, 1fr))",
              gap: 8,
              fontSize: 12,
            }}
          >
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">SQLite / Şema</span>
              <strong>
                v{dbStatus.sqlite_version} · Şema v{dbStatus.schema_version}
              </strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Günlük / Bütünlük</span>
              <strong>
                {dbStatus.journal_mode.toUpperCase()} · FK {dbStatus.foreign_keys_enabled ? "Açık" : "Kapalı"} ·{" "}
                FTS5 {dbStatus.fts5_available ? "Etkin" : "Yok"}
              </strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Veritabanı Boyutu</span>
              <strong>
                {formatBytes(dbStatus.db_file_size_bytes)} (WAL: {formatBytes(dbStatus.wal_file_size_bytes)})
              </strong>
            </div>
            <div className="stat-card" style={{ padding: 10 }}>
              <span className="stat-label">Kayıt Sayıları</span>
              <strong>
                {dbStatus.series_count} seri · {dbStatus.character_count} karakter · {dbStatus.glossary_count} terim ·{" "}
                {dbStatus.translation_memory_count} TM
              </strong>
            </div>
          </div>

          <div style={{ fontSize: 11.5, color: "var(--text-secondary)", display: "flex", flexDirection: "column", gap: 3 }}>
            <span>
              Veritabanı yolu: <code className="mono">{dbStatus.db_path}</code>
            </span>
            <span>
              Gizlilik notu:{" "}
              {dbStatus.encrypted_at_rest
                ? "Veritabanı diskte şifrelenmiştir."
                : "Yerel SQLite dosyası diskte şifrelenmemiştir (yalnızca bu bilgisayarda çevrimdışı saklanır; API anahtarı veya görsel içermez)."}
            </span>
          </div>
        </>
      )}

      {lastIntegrity && (
        <div className={`alert ${lastIntegrity.ok ? "alert-ok" : "alert-warn"}`}>
          <strong style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <CheckCircle2 size={13} />
            {lastIntegrity.ok ? "Veritabanı Bütünlüğü Sağlam" : "Bütünlük Uyarısı Bulundu"}
          </strong>
          <span style={{ fontSize: 11.5 }}>
            integrity_check: {lastIntegrity.integrity_messages.join(", ")} · Yabancı anahtar ihlali:{" "}
            {lastIntegrity.foreign_key_violations.length} · FTS5:{" "}
            {lastIntegrity.fts_consistent ? "Senkron" : "Uyuşmazlık var"}
            {lastIntegrity.artifact_audit
              ? ` · İş bağlantıları: ${lastIntegrity.artifact_audit.total_job_links} (eksik: ${lastIntegrity.artifact_audit.missing_job_ids.length})`
              : ""}
          </span>
        </div>
      )}

      <div style={{ display: "flex", gap: 8, alignItems: "flex-end", flexWrap: "wrap" }}>
        <div className="field" style={{ flex: 1, minWidth: 180 }}>
          <label htmlFor="db-backup-label">Yedek Etiketi (SQLite Online Backup API)</label>
          <input
            id="db-backup-label"
            className="input"
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder="örn: bolum-10-oncesi"
          />
        </div>
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy}
          onClick={() => void handleBackup()}
        >
          <HardDriveDownload size={14} /> {busy ? "Yedekleniyor..." : "Çevrimiçi Yedek Al"}
        </button>
      </div>

      {backups.length === 0 ? (
        <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
          Henüz alınmış SQLite yedeği yok. Yukarıdan doğrulamalı çevrimiçi yedek oluşturabilirsiniz.
        </div>
      ) : (
        <div style={{ overflowX: "auto" }}>
          <table className="table">
            <thead>
              <tr>
                <th>Yedek Kimliği</th>
                <th>Etiket</th>
                <th>Şema</th>
                <th>Boyut</th>
                <th>Tarih</th>
                <th style={{ textAlign: "right" }}>İşlemler</th>
              </tr>
            </thead>
            <tbody>
              {backups.map((b) => (
                <tr key={b.backup_id}>
                  <td className="mono" style={{ fontSize: 11.5 }}>
                    {b.backup_id}
                  </td>
                  <td>{b.label}</td>
                  <td>v{b.schema_version}</td>
                  <td>{formatBytes(b.byte_size)}</td>
                  <td style={{ fontSize: 11.5 }}>{formatDateTime(b.created_unix_ms)}</td>
                  <td style={{ textAlign: "right", whiteSpace: "nowrap" }}>
                    <button
                      type="button"
                      className="btn btn-sm"
                      style={{ marginRight: 6 }}
                      onClick={() => void handleVerifySingleBackup(b.backup_path)}
                    >
                      Doğrula
                    </button>
                    {confirmRestorePath === b.backup_path ? (
                      <>
                        <button
                          type="button"
                          className="btn btn-sm btn-danger"
                          style={{ marginRight: 4 }}
                          onClick={() => {
                            setConfirmRestorePath(null);
                            void restoreBackup(b.backup_path);
                          }}
                        >
                          Onayla ve Geri Yükle
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => setConfirmRestorePath(null)}
                        >
                          Vazgeç
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => setConfirmRestorePath(b.backup_path)}
                      >
                        <RotateCcw size={12} /> Geri Yükle
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
