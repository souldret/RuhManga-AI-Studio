import { useDesktopStore } from "../stores/useDesktopStore";
import { formatBytes } from "../utils/format";

export function StatusBar() {
  const runtime = useDesktopStore((s) => s.runtime);
  const telemetry = useDesktopStore((s) => s.telemetry);
  const modelStorage = useDesktopStore((s) => s.modelStorage);
  const activeJobId = useDesktopStore((s) => s.activeJobId);
  const setScreen = useDesktopStore((s) => s.setScreen);

  const pressure = telemetry?.memory_pressure ?? "Normal";
  const dotColor =
    pressure === "Critical"
      ? "var(--err)"
      : pressure === "High" || pressure === "Elevated"
        ? "var(--warn)"
        : "var(--ok)";

  const gpu0 = telemetry?.telemetry.gpus[0];
  const visionLabel =
    runtime?.recommended_vision_device?.toLowerCase() === "cuda" ? "CUDA" : "CPU";
  const llmLabel =
    runtime?.recommended_translation_device?.toLowerCase() === "cuda" ? "CUDA" : "CPU";
  const deviceLabel = `Görsel: ${visionLabel} · Çeviri: ${llmLabel}`;

  return (
    <footer className="status-bar" aria-label="Durum Çubuğu">
      <div className="status-bar-group">
        <button
          type="button"
          className="status-bar-btn"
          title="Donanım ve sistem ayrıntılarını aç"
          onClick={() => setScreen("performance")}
        >
          <span className="status-dot" style={{ background: dotColor }} />
          <span>Yerel AI Hazır</span>
        </button>

        <span style={{ color: "var(--border-strong)" }}>|</span>

        <button
          type="button"
          className="status-bar-btn"
          title="Donanım izleme ekranını aç"
          onClick={() => setScreen("performance")}
        >
          <strong>{deviceLabel}</strong>
          {gpu0 && gpu0.total_vram_bytes != null && (
            <span style={{ color: "var(--text-secondary)" }}>
              · VRAM {formatBytes(gpu0.used_vram_bytes)} / {formatBytes(gpu0.total_vram_bytes)}
            </span>
          )}
        </button>
      </div>

      <div className="status-bar-group">
        <button
          type="button"
          className="status-bar-btn"
          title="Model Merkezini aç"
          onClick={() => setScreen("models")}
        >
          Modeller: <strong>{modelStorage?.verified_count ?? 0}</strong>/
          {modelStorage?.total_registered_count ?? 0}
        </button>

        {activeJobId ? (
          <span className="badge badge-info" style={{ padding: "1px 6px" }}>
            Çevriliyor
          </span>
        ) : (
          <span style={{ color: "var(--text-muted)" }}>Çevrimdışı</span>
        )}
      </div>
    </footer>
  );
}
