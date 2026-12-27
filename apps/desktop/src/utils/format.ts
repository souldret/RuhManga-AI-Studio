import tr from "../locales/tr.json";

export function formatBytes(bytes?: number | null): string {
  if (bytes == null || !Number.isFinite(bytes)) return "Bilinmiyor";
  if (bytes < 1024) return `${bytes} B`;
  const mib = bytes / (1024 * 1024);
  if (mib < 1024) return `${mib.toFixed(1)} MiB`;
  return `${(mib / 1024).toFixed(2)} GiB`;
}

export function formatDurationMs(ms?: number | null): string {
  if (ms == null || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)} sn`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return `${mins} dk ${rem} sn`;
}

export function formatDateTime(unixMs?: number | null): string {
  if (!unixMs) return "—";
  try {
    return new Date(unixMs).toLocaleString("tr-TR", {
      day: "2-digit",
      month: "2-digit",
      year: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return String(unixMs);
  }
}

export function stageLabel(stage?: string | null): string {
  if (!stage) return "Hazırlanıyor";
  return (tr.stages as Record<string, string>)[stage] ?? stage;
}

export function jobStatusLabel(status?: string | null): string {
  if (!status) return "Bilinmiyor";
  return (tr.jobStatus as Record<string, string>)[status] ?? status;
}

export function modelStatusLabel(status?: string | null): string {
  if (!status) return "Bilinmiyor";
  return (tr.modelStatus as Record<string, string>)[status] ?? status;
}

export function memoryPressureLabel(level?: string | null): string {
  if (!level) return "Bilinmiyor";
  const k = level.toLowerCase();
  return (tr.memoryPressure as Record<string, string>)[k] ?? level;
}

export function jobStatusBadgeClass(status?: string | null): string {
  switch (status) {
    case "completed":
      return "badge badge-ok";
    case "completed_with_review":
    case "partially_completed":
    case "paused":
    case "pause_requested":
    case "interrupted":
      return "badge badge-warn";
    case "failed":
    case "blocked":
    case "cancelled":
    case "cancel_requested":
      return "badge badge-err";
    case "running":
    case "preflighting":
    case "queued":
      return "badge badge-info";
    default:
      return "badge badge-neutral";
  }
}

export function fileBasename(path?: string | null): string {
  if (!path) return "—";
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}
