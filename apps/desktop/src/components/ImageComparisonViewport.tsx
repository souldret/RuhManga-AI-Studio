import { useCallback, useEffect, useState, type PointerEvent, type WheelEvent } from "react";
import { ImagePlus, Maximize2, RotateCcw, ZoomIn, ZoomOut } from "lucide-react";
import { buildPreviewUrl } from "../services/tauriApi";
import type { PreviewDescriptor } from "../types/backend";

export type CompareMode = "original" | "translated" | "side_by_side" | "slider";

interface Props {
  originalPreview?: PreviewDescriptor | null;
  translatedPreview?: PreviewDescriptor | null;
  displayName?: string;
  isLongWebtoon?: boolean;
  isDragActive?: boolean;
  onSelectFile: () => void;
}

export function ImageComparisonViewport({
  originalPreview,
  translatedPreview,
  displayName,
  isLongWebtoon,
  isDragActive,
  onSelectFile,
}: Props) {
  const [mode, setMode] = useState<CompareMode>(() => {
    const w = window as unknown as { __RUHMANGA_COMPARE_MODE__?: CompareMode };
    return w.__RUHMANGA_COMPARE_MODE__ ?? "original";
  });
  const [zoom, setZoom] = useState<number>(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [dragOrigin, setDragOrigin] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [splitPct, setSplitPct] = useState<number>(50);

  const originalUrl = buildPreviewUrl(originalPreview);
  const translatedUrl = buildPreviewUrl(translatedPreview);

  useEffect(() => {
    const w = window as unknown as { __RUHMANGA_COMPARE_MODE__?: CompareMode };
    if (translatedUrl && w.__RUHMANGA_COMPARE_MODE__) {
      setMode(w.__RUHMANGA_COMPARE_MODE__);
      return;
    }
    if (translatedUrl && mode === "original") {
      setMode("side_by_side");
    }
    if (!translatedUrl && mode !== "original") {
      setMode("original");
    }
  }, [translatedUrl, mode]);

  const resetView = useCallback(() => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey) return;
      if (e.key === "0") {
        e.preventDefault();
        resetView();
      } else if (e.key === "1") {
        e.preventDefault();
        setZoom(1);
        setPan({ x: 0, y: 0 });
      } else if (e.key === "+" || e.key === "=") {
        e.preventDefault();
        setZoom((z) => Math.min(6, Number((z * 1.2).toFixed(2))));
      } else if (e.key === "-") {
        e.preventDefault();
        setZoom((z) => Math.max(0.2, Number((z / 1.2).toFixed(2))));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [resetView]);

  const handleWheel = (e: WheelEvent) => {
    if (!originalUrl && !translatedUrl) return;
    e.preventDefault();
    const factor = e.deltaY < 0 ? 1.12 : 0.89;
    setZoom((z) => Math.min(6, Math.max(0.2, Number((z * factor).toFixed(2)))));
  };

  const handlePointerDown = (e: PointerEvent) => {
    if (e.button !== 0) return;
    setDragging(true);
    setDragOrigin({ x: e.clientX - pan.x, y: e.clientY - pan.y });
  };

  const handlePointerMove = (e: PointerEvent) => {
    if (!dragging) return;
    setPan({ x: e.clientX - dragOrigin.x, y: e.clientY - dragOrigin.y });
  };

  const handlePointerUp = () => setDragging(false);

  const imgStyle = {
    transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})`,
    maxWidth: "94%",
    maxHeight: "94%",
    objectFit: "contain" as const,
    transition: dragging ? "none" : "transform 60ms linear",
    pointerEvents: "none" as const,
    borderRadius: 4,
    boxShadow: "0 8px 32px rgba(0,0,0,0.45)",
  };

  return (
    <div className="studio-viewport-pane">
      <div className="studio-toolbar">
        <div className="segmented" role="tablist" aria-label="Karşılaştırma Modu">
          <button
            type="button"
            className={mode === "original" ? "active" : ""}
            onClick={() => setMode("original")}
            disabled={!originalUrl}
          >
            Orijinal
          </button>
          <button
            type="button"
            className={mode === "translated" ? "active" : ""}
            onClick={() => setMode("translated")}
            disabled={!translatedUrl}
          >
            Çevrilmiş
          </button>
          <button
            type="button"
            className={mode === "side_by_side" ? "active" : ""}
            onClick={() => setMode("side_by_side")}
            disabled={!originalUrl || !translatedUrl}
          >
            Yan Yana
          </button>
          <button
            type="button"
            className={mode === "slider" ? "active" : ""}
            onClick={() => setMode("slider")}
            disabled={!originalUrl || !translatedUrl}
          >
            Kaydırmalı
          </button>
        </div>

        <div className="header-actions">
          {displayName && (
            <span className="badge badge-neutral" title={displayName}>
              {displayName}
              {originalPreview
                ? ` · ${originalPreview.source_width}×${originalPreview.source_height}`
                : ""}
            </span>
          )}
          {isLongWebtoon && <span className="badge badge-info">Uzun Webtoon</span>}
          {originalPreview?.downscaled && (
            <span className="badge badge-neutral" title="Bellek koruması için ölçekli önizleme">
              Önizleme {originalPreview.preview_width}×{originalPreview.preview_height}
            </span>
          )}
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => setZoom((z) => Math.max(0.2, Number((z / 1.2).toFixed(2))))}
            title="Uzaklaştır (Ctrl+-)"
          >
            <ZoomOut size={14} />
          </button>
          <span className="mono" style={{ minWidth: 44, textAlign: "center" }}>
            {Math.round(zoom * 100)}%
          </span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => setZoom((z) => Math.min(6, Number((z * 1.2).toFixed(2))))}
            title="Yakınlaştır (Ctrl++)"
          >
            <ZoomIn size={14} />
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={resetView}
            title="Ekrana Sığdır (Ctrl+0)"
          >
            <Maximize2 size={14} />
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              setZoom(1);
              setPan({ x: 0, y: 0 });
            }}
            title="Görünümü Sıfırla"
          >
            <RotateCcw size={14} />
          </button>
        </div>
      </div>

      <div
        className={`viewport-canvas ${isDragActive ? "viewport-drop-active" : ""}`}
        onWheel={handleWheel}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerLeave={handlePointerUp}
        style={{ cursor: dragging ? "grabbing" : originalUrl ? "grab" : "default" }}
      >
        {!originalUrl && !translatedUrl ? (
          <div className="viewport-empty">
            <ImagePlus size={36} color="var(--accent)" style={{ marginBottom: 10 }} />
            <h3 style={{ margin: "0 0 6px", fontSize: 15 }}>Manga veya Webtoon Görseli Yükleyin</h3>
            <p style={{ margin: "0 0 14px", color: "var(--text-secondary)", fontSize: 12.5 }}>
              PNG, JPEG veya WebP dosyasını bu alana sürükleyip bırakın ya da dosya seçin.
              Orijinal görsel dosyası hiçbir zaman değiştirilmez.
            </p>
            <button type="button" className="btn btn-primary" onClick={onSelectFile}>
              <ImagePlus size={15} /> Görsel Seç (Ctrl+O)
            </button>
          </div>
        ) : mode === "side_by_side" && originalUrl && translatedUrl ? (
          <div className="viewport-side-by-side">
            <div className="viewport-pane-half">
              <span className="viewport-pane-label">Orijinal</span>
              <img src={originalUrl} alt="Orijinal manga sayfası" style={imgStyle} />
            </div>
            <div className="viewport-pane-half">
              <span className="viewport-pane-label">Çevrilmiş (Türkçe)</span>
              <img src={translatedUrl} alt="Türkçe çevrilmiş manga sayfası" style={imgStyle} />
            </div>
          </div>
        ) : mode === "slider" && originalUrl && translatedUrl ? (
          <div
            style={{
              position: "relative",
              width: "100%",
              height: "100%",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <img src={originalUrl} alt="Orijinal" style={{ ...imgStyle, position: "absolute" }} />
            <img
              src={translatedUrl}
              alt="Çevrilmiş"
              style={{
                ...imgStyle,
                position: "absolute",
                clipPath: `inset(0 ${100 - splitPct}% 0 0)`,
              }}
            />
            <div
              style={{
                position: "absolute",
                bottom: 16,
                left: "50%",
                transform: "translateX(-50%)",
                background: "rgba(16,17,22,0.88)",
                border: "1px solid var(--border-strong)",
                borderRadius: 8,
                padding: "6px 12px",
                display: "flex",
                alignItems: "center",
                gap: 10,
                zIndex: 5,
              }}
              onPointerDown={(e) => e.stopPropagation()}
            >
              <span style={{ fontSize: 11 }}>Çevrilmiş</span>
              <input
                type="range"
                min={0}
                max={100}
                value={splitPct}
                aria-label="Karşılaştırma kaydırıcısı"
                onChange={(e) => setSplitPct(Number(e.target.value))}
                style={{ width: 180 }}
              />
              <span style={{ fontSize: 11 }}>Orijinal ({splitPct}%)</span>
            </div>
          </div>
        ) : (
          <img
            src={mode === "translated" && translatedUrl ? translatedUrl : (originalUrl ?? "")}
            alt={mode === "translated" ? "Çevrilmiş manga sayfası" : "Orijinal manga sayfası"}
            style={imgStyle}
          />
        )}
      </div>
    </div>
  );
}
