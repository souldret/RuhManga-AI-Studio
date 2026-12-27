import { useDesktopStore } from "../stores/useDesktopStore";
import { formatBytes, memoryPressureLabel } from "../utils/format";

export function StatusBar() {
  const runtime = useDesktopStore((s) => s.runtime);
  const telemetry = useDesktopStore((s) => s.telemetry);
  const worker = useDesktopStore((s) => s.worker);
  const modelStorage = useDesktopStore((s) => s.modelStorage);
  const activeJobId = useDesktopStore((s) => s.activeJobId);

  const pressure = telemetry?.memory_pressure ?? "Normal";
  const dotColor =
    pressure === "Critical"
      ? "var(--err)"
      : pressure === "High" || pressure === "Elevated"
        ? "var(--warn)"
        : "var(--ok)";

  const gpu0 = telemetry?.telemetry.gpus[0];
  const totalRam = telemetry?.telemetry.total_ram_bytes ?? null;
  const availRam = telemetry?.telemetry.available_ram_bytes ?? null;
  const usedRam = totalRam != null && availRam != null ? Math.max(0, totalRam - availRam) : null;

  return (
    <footer className="status-bar" aria-label="Durum Çubuğu">
      <div className="status-bar-group">
        <span>
          <span className="status-dot" style={{ background: dotColor }} />
          Bellek Baskısı: <strong>{memoryPressureLabel(pressure)}</strong>
        </span>
        <span>
          Vision: <strong>{runtime?.recommended_vision_device ?? "—"}</strong> · LLM:{" "}
          <strong>{runtime?.recommended_translation_device ?? "—"}</strong>
        </span>
        <span>
          Worker: <strong>{worker?.state ?? "Idle"}</strong>
          {worker?.active_pid ? ` (PID ${worker.active_pid})` : ""}
        </span>
      </div>

      <div className="status-bar-group">
        {totalRam != null && (
          <span>
            RAM: {formatBytes(usedRam)} / {formatBytes(totalRam)}
          </span>
        )}
        {gpu0 && gpu0.total_vram_bytes != null && (
          <span>
            VRAM: {formatBytes(gpu0.used_vram_bytes)} / {formatBytes(gpu0.total_vram_bytes)}
          </span>
        )}
        <span>
          Modeller: {modelStorage?.verified_count ?? 0}/{modelStorage?.total_registered_count ?? 0}
        </span>
        {activeJobId ? (
          <span className="badge badge-info" style={{ padding: "1px 6px" }}>
            Aktif İşlem: {activeJobId}
          </span>
        ) : (
          <span style={{ color: "var(--text-muted)" }}>Hazır · Çevrimdışı</span>
        )}
      </div>
    </footer>
  );
}
