import { useState } from "react";
import { Activity, CheckCircle2, Cpu, HardDrive, RefreshCw, Server, Zap } from "lucide-react";
import { Sparkline } from "../components/Sparkline";
import { normalizeError, tauriApi } from "../services/tauriApi";
import { useDesktopStore } from "../stores/useDesktopStore";
import type { GpuAccelerationTestReport } from "../types/backend";
import { formatBytes, memoryPressureLabel } from "../utils/format";

export function PerformancePage() {
  const telemetry = useDesktopStore((s) => s.telemetry);
  const history = useDesktopStore((s) => s.telemetryHistory);
  const worker = useDesktopStore((s) => s.worker);
  const runtime = useDesktopStore((s) => s.runtime);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const refreshTelemetry = useDesktopStore((s) => s.refreshTelemetry);

  const [gpuTesting, setGpuTesting] = useState(false);
  const [gpuTestReport, setGpuTestReport] = useState<GpuAccelerationTestReport | null>(null);
  const [gpuTestError, setGpuTestError] = useState<string | null>(null);

  const handleTestGpu = async () => {
    setGpuTesting(true);
    setGpuTestError(null);
    try {
      const res = await tauriApi.testGpuAcceleration();
      setGpuTestReport(res);
      await refreshTelemetry();
    } catch (err) {
      setGpuTestError(normalizeError(err).message);
    } finally {
      setGpuTesting(false);
    }
  };

  const gpu0 = telemetry?.telemetry.gpus[0];
  const cpuSeries = history.map((p) => p.cpuPct);
  const ramSeries = history.map((p) => p.ramUsedGiB);
  const vramSeries = history.map((p) => p.vramUsedGiB ?? 0);
  const totalRamBytes = telemetry?.telemetry.total_ram_bytes ?? null;
  const availRamBytes = telemetry?.telemetry.available_ram_bytes ?? null;
  const usedRamBytes =
    totalRamBytes != null && availRamBytes != null ? Math.max(0, totalRamBytes - availRamBytes) : null;
  const totalRamGiB = totalRamBytes ? totalRamBytes / 1024 ** 3 : 16;
  const totalVramGiB = gpu0?.total_vram_bytes ? gpu0.total_vram_bytes / 1024 ** 3 : 12;

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Performans ve Sistem Telemetrisi</h1>
          <p className="page-desc">
            Gerçek zamanlı CPU, sistem RAM, GPU VRAM, yalıtılmış vision worker ve yüklü model
            yaşam döngüsü metrikleri.
          </p>
        </div>
        <div className="header-actions">
          <button
            type="button"
            className="btn btn-primary"
            disabled={gpuTesting}
            onClick={() => void handleTestGpu()}
          >
            <Zap size={14} /> {gpuTesting ? "GPU Test Ediliyor..." : "GPU Hızlandırmasını Test Et"}
          </button>
          <button type="button" className="btn" onClick={refreshTelemetry}>
            <RefreshCw size={14} /> Şimdi Ölç
          </button>
        </div>
      </div>

      {gpuTestError && (
        <div className="alert alert-err">
          <strong>GPU Hızlandırma Testi Başarısız</strong>
          <span>{gpuTestError}</span>
        </div>
      )}

      {gpuTestReport && (
        <div className={`alert ${gpuTestReport.success ? "alert-ok" : "alert-warn"}`}>
          <strong style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <CheckCircle2 size={14} />
            {gpuTestReport.success
              ? "GPU Hızlandırması Doğrulandı"
              : "GPU Hızlandırması Kısmi / Başlatılamadı"}
          </strong>
          <span>{gpuTestReport.summary}</span>
          <span className="mono" style={{ fontSize: 11 }}>
            GPU: {gpuTestReport.gpu_name ?? "Algılanmadı"} · Görsel:{" "}
            {gpuTestReport.effective_vision_provider} · Çeviri CUDA:{" "}
            {gpuTestReport.translation_cuda_ready ? "Hazır" : "Hazır Değil"} · Süre:{" "}
            {gpuTestReport.duration_ms.toFixed(0)} ms
            {gpuTestReport.worker_pid ? ` · Worker PID ${gpuTestReport.worker_pid}` : ""}
          </span>
          {gpuTestReport.suggested_action && (
            <span style={{ fontSize: 11.5 }}>{gpuTestReport.suggested_action}</span>
          )}
        </div>
      )}

      <div className="grid-4">
        <div className="card">
          <div className="stat-label">Bellek Baskısı</div>
          <div className="stat-value">{memoryPressureLabel(telemetry?.memory_pressure)}</div>
          <div className="stat-sub">
            OOM Kurtarma: {telemetry?.oom_recovery_count ?? 0} · Yeniden Başlatma:{" "}
            {telemetry?.worker_restart_count ?? 0}
          </div>
        </div>
        <div className="card">
          <div className="stat-label">Uygulama Süreci (RAM)</div>
          <div className="stat-value">
            {formatBytes(telemetry?.telemetry.parent_process_memory.working_set_bytes)}
          </div>
          <div className="stat-sub">
            Özel Bellek:{" "}
            {formatBytes(telemetry?.telemetry.parent_process_memory.private_commit_bytes)}
          </div>
        </div>
        <div className="card">
          <div className="stat-label">Yalıtılmış Vision Worker</div>
          <div className="stat-value" style={{ fontSize: 16 }}>
            {worker?.state ?? "Idle"}
          </div>
          <div className="stat-sub">
            {worker?.active_pid ? `PID ${worker.active_pid}` : "Talep üzerine başlatılır"} · İstek:{" "}
            {worker?.completed_requests ?? 0}
          </div>
        </div>
        <div className="card">
          <div className="stat-label">Aktif Cihaz Politikası</div>
          <div className="stat-value" style={{ fontSize: 16 }}>
            {runtime?.effective_profile ?? "Auto"}
          </div>
          <div className="stat-sub">
            Vision: {runtime?.recommended_vision_device ?? "—"} · LLM:{" "}
            {runtime?.recommended_translation_device ?? "—"}
          </div>
        </div>
      </div>

      <div className="grid-3">
        <div className="card">
          <h2 className="card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <Cpu size={15} color="var(--accent)" /> CPU Kullanımı
            </span>
            <span className="mono">
              {telemetry?.telemetry.cpu_utilization_percent != null
                ? `${telemetry.telemetry.cpu_utilization_percent.toFixed(1)}%`
                : "Bilinmiyor"}
            </span>
          </h2>
          <Sparkline values={cpuSeries} max={100} color="#8958e8" label="CPU kullanım grafiği" />
        </div>

        <div className="card">
          <h2 className="card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <HardDrive size={15} color="var(--ok)" /> Sistem RAM
            </span>
            <span className="mono">
              {formatBytes(usedRamBytes)} / {formatBytes(totalRamBytes)}
            </span>
          </h2>
          <Sparkline
            values={ramSeries}
            max={totalRamGiB}
            color="#38b778"
            label="RAM kullanım grafiği"
          />
        </div>

        <div className="card">
          <h2 className="card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <Activity size={15} color="var(--info)" /> GPU VRAM
            </span>
            <span className="mono">
              {gpu0
                ? `${formatBytes(gpu0.used_vram_bytes)} / ${formatBytes(gpu0.total_vram_bytes)}`
                : "GPU Yok"}
            </span>
          </h2>
          <Sparkline
            values={vramSeries}
            max={totalVramGiB}
            color="#4ea1f3"
            label="GPU VRAM kullanım grafiği"
          />
        </div>
      </div>

      <div className="grid-2">
        <div className="card">
          <h2 className="card-title">
            <span>GPU ve VRAM Durumu</span>
            {gpu0 ? (
              runtime?.cuda_driver_detected && runtime?.cuda_cudnn9_detected ? (
                <span className="badge badge-ok">
                  {activeJobId
                    ? "CUDA Aktif (İşlem Sürüyor)"
                    : "CUDA hazır — aktif AI işlemi yok"}
                </span>
              ) : (
                <span className="badge badge-warn">Kısmi CUDA (cuDNN 9 Eksik)</span>
              )
            ) : (
              <span className="badge badge-neutral">CPU Modu</span>
            )}
          </h2>
          {gpu0 ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 12.5 }}>
              <div>
                <strong>{gpu0.name}</strong> (Sıcaklık:{" "}
                {gpu0.temperature_celsius != null
                  ? `${gpu0.temperature_celsius.toFixed(1)} °C`
                  : "Bilinmiyor"}
                , GPU Yükü:{" "}
                {gpu0.gpu_utilization_percent != null
                  ? `%${gpu0.gpu_utilization_percent.toFixed(0)}`
                  : "Bilinmiyor"}
                )
              </div>
              <div className="grid-3" style={{ gap: 8 }}>
                <div className="stat-card">
                  <span className="stat-label">Toplam VRAM</span>
                  <strong>{formatBytes(gpu0.total_vram_bytes)}</strong>
                </div>
                <div className="stat-card">
                  <span className="stat-label">Kullanılan (Cihaz)</span>
                  <strong>{formatBytes(gpu0.used_vram_bytes)}</strong>
                </div>
                <div className="stat-card">
                  <span className="stat-label">Boş VRAM</span>
                  <strong>
                    {gpu0.total_vram_bytes != null && gpu0.used_vram_bytes != null
                      ? formatBytes(Math.max(0, gpu0.total_vram_bytes - gpu0.used_vram_bytes))
                      : "Bilinmiyor"}
                  </strong>
                </div>
              </div>
              <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                Süreç bazlı VRAM:{" "}
                {gpu0.per_process_vram_state === "unavailable"
                  ? "Windows sürücü modu nedeniyle süreç bazlı VRAM ölçülemiyor (bu GPU'nun kapalı olduğu anlamına gelmez)."
                  : gpu0.per_process_vram_state}
              </div>
              {gpu0.wddm_limitation_note && (
                <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                  Teknik not: {gpu0.wddm_limitation_note}
                </div>
              )}
            </div>
          ) : (
            <div style={{ color: "var(--text-muted)" }}>
              CUDA destekli NVIDIA GPU tespit edilmedi; sistem CPU modunda çalışıyor.
            </div>
          )}
        </div>

        <div className="card">
          <h2 className="card-title">
            <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <Server size={15} color="var(--accent)" /> Yüklü Modeller (Model Yaşam Döngüsü)
            </span>
            <span className="badge badge-neutral">
              {telemetry?.model_lifecycle.resident_count ?? 0} aktif
            </span>
          </h2>
          {!telemetry?.model_lifecycle.entries.length ? (
            <div style={{ color: "var(--text-muted)", fontSize: 12 }}>
              Şu anda bellekte tutulan model yok. Modeller yalnızca işlem sırasında tembel yüklenir.
            </div>
          ) : (
            <table className="table">
              <thead>
                <tr>
                  <th>Model</th>
                  <th>Cihaz</th>
                  <th>Durum</th>
                </tr>
              </thead>
              <tbody>
                {telemetry.model_lifecycle.entries.map((e, idx) => (
                  <tr key={`${e.key.model_id}-${idx}`}>
                    <td className="mono">{e.key.model_id}</td>
                    <td>{e.key.device}</td>
                    <td>
                      <span className="badge badge-info">{e.state}</span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}
