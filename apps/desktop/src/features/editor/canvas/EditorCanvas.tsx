import { useEffect, useMemo, useRef, useState } from "react";
import type Konva from "konva";
import { Circle, Group, Image as KonvaImage, Layer, Line, Rect, Stage, Transformer } from "react-konva";
import { buildPreviewUrl } from "../../../services/tauriApi";
import type { ImageRect, Point2D } from "../../../types/editor";
import { useEditorStore } from "../stores/useEditorStore";
import {
  clampRectToImage,
  computeVisibleTiles,
  fitViewportToCanvas,
  LONG_WEBTOON_HEIGHT_THRESHOLD,
  screenToOriginal,
  zoomAroundScreenPoint,
} from "../utils/coordinates";

/** Loads an HTMLImageElement from an opaque `ruhmanga-preview://` URL without CORS taint or Base64 bloat. */
function useLoadedImage(url: string | null): HTMLImageElement | null {
  const [img, setImg] = useState<HTMLImageElement | null>(null);
  useEffect(() => {
    if (!url) {
      setImg(null);
      return;
    }
    let alive = true;
    const el = new window.Image();
    el.onload = () => {
      if (alive) setImg(el);
    };
    el.onerror = () => {
      if (alive) setImg(null);
    };
    el.src = url;
    return () => {
      alive = false;
    };
  }, [url]);
  return img;
}

function LoadedOverlayImage({
  url,
  x,
  y,
  width,
  height,
  opacity = 1,
}: {
  url: string | null;
  x: number;
  y: number;
  width: number;
  height: number;
  opacity?: number;
}) {
  const img = useLoadedImage(url);
  if (!img) return null;
  return (
    <KonvaImage
      image={img}
      x={x}
      y={y}
      width={width}
      height={height}
      opacity={opacity}
      listening={false}
    />
  );
}

export interface EditorCanvasProps {
  onExposeFitFn?: (fn: (mode: "fit" | "fit_width" | "actual") => void) => void;
}

export function EditorCanvas({ onExposeFitFn }: EditorCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<Konva.Stage | null>(null);
  const transformerRef = useRef<Konva.Transformer | null>(null);
  const nodeRefs = useRef<Record<string, Konva.Rect | null>>({});

  const [stageSize, setStageSize] = useState({ width: 920, height: 640 });
  const [spacePressed, setSpacePressed] = useState(false);

  // Active pointer interaction states (never trigger unnecessary store commits during pointermove)
  const [panAnchor, setPanAnchor] = useState<{ sx: number; sy: number; ox: number; oy: number } | null>(
    null
  );
  const [strokePoints, setStrokePoints] = useState<Point2D[]>([]);
  const [dragBox, setDragBox] = useState<{ start: Point2D; current: Point2D } | null>(null);
  const [polygonPts, setPolygonPts] = useState<Point2D[]>([]);

  const snapshot = useEditorStore((s) => s.snapshot);
  const sourcePreview = useEditorStore((s) => s.sourcePreview);
  const compositePreview = useEditorStore((s) => s.compositePreview);
  const maskOverlays = useEditorStore((s) => s.maskOverlays);
  const tiles = useEditorStore((s) => s.tiles);
  const activeTool = useEditorStore((s) => s.activeTool);
  const selectedRegionId = useEditorStore((s) => s.selectedRegionId);
  const selectedLayerId = useEditorStore((s) => s.selectedLayerId);
  const viewport = useEditorStore((s) => s.viewport);
  const viewMode = useEditorStore((s) => s.viewMode);
  const showRegions = useEditorStore((s) => s.showRegions);
  const showMaskOverlay = useEditorStore((s) => s.showMaskOverlay);
  const showTextBoxes = useEditorStore((s) => s.showTextBoxes);
  const brushDiameter = useEditorStore((s) => s.brushDiameter);
  const brushShape = useEditorStore((s) => s.brushShape);
  const selectionOp = useEditorStore((s) => s.selectionOp);
  const cloneSource = useEditorStore((s) => s.cloneSource);
  const clonePolicy = useEditorStore((s) => s.clonePolicy);
  const cloneOpacity = useEditorStore((s) => s.cloneOpacity);

  const setViewport = useEditorStore((s) => s.setViewport);
  const setCursorImagePos = useEditorStore((s) => s.setCursorImagePos);
  const selectRegion = useEditorStore((s) => s.selectRegion);
  const selectLayer = useEditorStore((s) => s.selectLayer);
  const setCloneSource = useEditorStore((s) => s.setCloneSource);
  const applyCommand = useEditorStore((s) => s.applyCommand);
  const ensureViewportTiles = useEditorStore((s) => s.ensureViewportTiles);
  const setCanvasTelemetry = useEditorStore((s) => s.setCanvasTelemetry);

  const doc = snapshot?.document ?? null;
  const imgW = doc?.image_width ?? 800;
  const imgH = doc?.image_height ?? 1200;

  const activePreview = viewMode === "original" ? sourcePreview : compositePreview ?? sourcePreview;
  const baseImg = useLoadedImage(buildPreviewUrl(activePreview));

  // Observe container dimensions accurately
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width > 40 && rect.height > 40) {
        setStageSize({ width: Math.floor(rect.width), height: Math.floor(rect.height) });
      }
    };
    update();
    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(update);
      ro.observe(el);
      return () => ro.disconnect();
    }
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, []);

  // Expose Fit / Fit-Width / 100% helper to EditorPage toolbar
  useEffect(() => {
    if (!onExposeFitFn) return;
    onExposeFitFn((mode) => {
      setViewport(fitViewportToCanvas(stageSize.width, stageSize.height, imgW, imgH, mode));
    });
  }, [onExposeFitFn, stageSize.width, stageSize.height, imgW, imgH, setViewport]);

  // Fit viewport when a new document is opened
  const lastFittedDocRef = useRef<string | null>(null);
  useEffect(() => {
    if (!doc) return;
    if (lastFittedDocRef.current !== doc.document_id) {
      lastFittedDocRef.current = doc.document_id;
      setViewport(fitViewportToCanvas(stageSize.width, stageSize.height, imgW, imgH, "fit"));
    }
  }, [doc, imgW, imgH, stageSize.width, stageSize.height, setViewport]);

  // Track Spacebar for temporary Pan tool
  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      if (e.code === "Space" && !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) {
        setSpacePressed(true);
      } else if (e.key === "Escape") {
        setPolygonPts([]);
        setDragBox(null);
        setStrokePoints([]);
      }
    };
    const up = (e: KeyboardEvent) => {
      if (e.code === "Space") setSpacePressed(false);
    };
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
    };
  }, []);

  // Viewport culling for long webtoons (>= 3200 px height)
  const useTiledRendering =
    viewMode === "composite" && imgH >= LONG_WEBTOON_HEIGHT_THRESHOLD && viewport.scale >= 0.45;
  const visibleTileRects: ImageRect[] = useMemo(() => {
    if (!useTiledRendering || !doc) return [];
    return computeVisibleTiles(viewport, stageSize.width, stageSize.height, imgW, imgH);
  }, [useTiledRendering, doc, viewport, stageSize.width, stageSize.height, imgW, imgH]);

  useEffect(() => {
    if (useTiledRendering && visibleTileRects.length > 0) {
      void ensureViewportTiles(visibleTileRects);
    }
  }, [useTiledRendering, visibleTileRects, ensureViewportTiles]);

  // Attach Konva Transformer to selected unlocked text layer or region node
  useEffect(() => {
    const tr = transformerRef.current;
    if (!tr) return;
    if (activeTool !== "select" && activeTool !== "text") {
      tr.nodes([]);
      tr.getLayer()?.batchDraw();
      return;
    }
    const targetKey = selectedLayerId
      ? `layer:${selectedLayerId}`
      : selectedRegionId
        ? `region:${selectedRegionId}`
        : null;
    const node = targetKey ? nodeRefs.current[targetKey] : null;
    if (node) {
      tr.nodes([node]);
    } else {
      tr.nodes([]);
    }
    tr.getLayer()?.batchDraw();
  }, [activeTool, selectedLayerId, selectedRegionId, doc?.revision]);

  // Update visible node/tile telemetry cleanly
  useEffect(() => {
    const regionCount = showRegions ? (doc?.regions.length ?? 0) : 0;
    const textCount = showTextBoxes ? (doc?.text_layers.filter((t) => t.visible).length ?? 0) : 0;
    setCanvasTelemetry(visibleTileRects.length, regionCount + textCount + (baseImg ? 1 : 0));
  }, [showRegions, showTextBoxes, doc, visibleTileRects.length, baseImg, setCanvasTelemetry]);

  const handleWheel = (e: Konva.KonvaEventObject<WheelEvent>) => {
    e.evt.preventDefault();
    const pos = e.target.getStage()?.getPointerPosition();
    if (!pos) return;
    const factor = e.evt.deltaY < 0 ? 1.12 : 1 / 1.12;
    setViewport(zoomAroundScreenPoint(viewport, pos, viewport.scale * factor));
  };

  const handleMouseDown = (e: Konva.KonvaEventObject<MouseEvent>) => {
    if (!doc) return;
    const stage = e.target.getStage();
    const screenPos = stage?.getPointerPosition();
    if (!screenPos) return;

    // Middle-click or Spacebar or Pan tool initiates smooth pan
    if (e.evt.button === 1 || spacePressed || activeTool === "pan") {
      setPanAnchor({
        sx: screenPos.x,
        sy: screenPos.y,
        ox: viewport.offsetX,
        oy: viewport.offsetY,
      });
      return;
    }

    // Right-click cancels active polygon
    if (e.evt.button === 2) {
      setPolygonPts([]);
      return;
    }

    const orig = screenToOriginal(screenPos, viewport);

    if (activeTool === "brush" || activeTool === "eraser" || activeTool === "protect") {
      setStrokePoints([orig]);
      return;
    }

    if (activeTool === "clone") {
      if (e.evt.altKey || !cloneSource) {
        setCloneSource({ x: Math.round(orig.x), y: Math.round(orig.y) });
        return;
      }
      setStrokePoints([orig]);
      return;
    }

    if (activeTool === "rect_select" || activeTool === "add_region" || activeTool === "text") {
      // If clicking directly on an existing text node in Text tool, select it instead of drawing new
      if (activeTool === "text" && e.target !== stage && e.target.name().startsWith("layer:")) {
        return;
      }
      setDragBox({ start: orig, current: orig });
      return;
    }

    if (activeTool === "polygon_select") {
      // Close polygon if clicking close to the first vertex
      const first = polygonPts[0];
      if (polygonPts.length >= 3 && first) {
        const dist = Math.hypot(orig.x - first.x, orig.y - first.y);
        if (dist <= 14 / Math.max(viewport.scale, 0.25)) {
          void commitPolygon(polygonPts);
          return;
        }
      }
      setPolygonPts((pts) => [...pts, orig]);
      return;
    }

    // Empty stage click clears selection in Select tool
    if (activeTool === "select" && e.target === stage) {
      selectRegion(null);
      selectLayer(null);
    }
  };

  const handleMouseMove = (e: Konva.KonvaEventObject<MouseEvent>) => {
    const pos = e.target.getStage()?.getPointerPosition();
    if (!pos) return;
    const orig = screenToOriginal(pos, viewport);
    setCursorImagePos({ x: Math.round(orig.x), y: Math.round(orig.y) });

    if (panAnchor) {
      setViewport({
        scale: viewport.scale,
        offsetX: panAnchor.ox + (pos.x - panAnchor.sx),
        offsetY: panAnchor.oy + (pos.y - panAnchor.sy),
      });
      return;
    }

    const last = strokePoints[strokePoints.length - 1];
    if (last) {
      if (Math.hypot(orig.x - last.x, orig.y - last.y) >= 1.5) {
        setStrokePoints((pts) => [...pts, orig]);
      }
      return;
    }

    if (dragBox) {
      setDragBox({ ...dragBox, current: orig });
    }
  };

  const commitPolygon = async (vertices: Point2D[]) => {
    setPolygonPts([]);
    if (!doc || vertices.length < 3) return;
    const rid = selectedRegionId ?? doc.regions[0]?.region_id;
    if (!rid) return;
    await applyCommand(
      {
        type: "apply_mask_selection",
        selection: {
          region_id: rid,
          operation: selectionOp,
          shape: { kind: "polygon", vertices },
        },
      },
      rid
    );
  };

  const handleMouseUp = async () => {
    if (panAnchor) {
      setPanAnchor(null);
      return;
    }
    if (!doc) return;

    if (strokePoints.length > 0) {
      const pts = strokePoints;
      setStrokePoints([]);
      if (activeTool === "clone" && cloneSource) {
        await applyCommand({
          type: "apply_clone_stamp",
          stamp: {
            source_point: cloneSource,
            target_points: pts,
            diameter_px: brushDiameter,
            opacity: cloneOpacity,
            hardness: 0.85,
            aligned: true,
            source_policy: clonePolicy,
            allow_protected_override: false,
          },
        });
      } else if (activeTool === "brush" || activeTool === "eraser" || activeTool === "protect") {
        const rid = selectedRegionId ?? doc.regions[0]?.region_id;
        if (!rid) return;
        const mode =
          activeTool === "brush"
            ? "add_to_removal"
            : activeTool === "eraser"
              ? "erase_from_removal"
              : "add_to_protection";
        await applyCommand(
          {
            type: "apply_mask_stroke",
            stroke: {
              region_id: rid,
              mode,
              shape: brushShape,
              diameter_px: brushDiameter,
              points: pts,
            },
          },
          rid
        );
      }
      return;
    }

    if (dragBox) {
      const box = dragBox;
      setDragBox(null);
      const rect = clampRectToImage(
        box.start.x,
        box.start.y,
        box.current.x,
        box.current.y,
        imgW,
        imgH
      );
      if (rect.x1 - rect.x0 < 12 || rect.y1 - rect.y0 < 12) return;

      if (activeTool === "add_region") {
        await applyCommand({
          type: "create_region",
          class: "text_bubble",
          bbox: { x1: rect.x0, y1: rect.y0, x2: rect.x1, y2: rect.y1 },
        });
      } else if (activeTool === "text") {
        await applyCommand({
          type: "create_manual_text_layer",
          text: "Yeni Türkçe Metin",
          bounds: rect,
        });
      } else if (activeTool === "rect_select") {
        const rid = selectedRegionId ?? doc.regions[0]?.region_id;
        if (!rid) return;
        await applyCommand(
          {
            type: "apply_mask_selection",
            selection: {
              region_id: rid,
              operation: selectionOp,
              shape: { kind: "rectangle", rect },
            },
          },
          rid
        );
      }
    }
  };

  const handleDblClick = (e: Konva.KonvaEventObject<MouseEvent>) => {
    if (activeTool === "polygon_select" && polygonPts.length >= 3) {
      e.evt.preventDefault();
      void commitPolygon(polygonPts);
    }
  };

  const cursorClass =
    panAnchor || spacePressed || activeTool === "pan"
      ? "grab"
      : activeTool === "brush" ||
          activeTool === "eraser" ||
          activeTool === "protect" ||
          activeTool === "clone" ||
          activeTool === "rect_select" ||
          activeTool === "polygon_select" ||
          activeTool === "add_region" ||
          activeTool === "text"
        ? "crosshair"
        : "default";

  return (
    <div
      ref={containerRef}
      className="editor-canvas-host"
      style={{ cursor: cursorClass }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <Stage
        ref={stageRef}
        width={stageSize.width}
        height={stageSize.height}
        scaleX={viewport.scale}
        scaleY={viewport.scale}
        x={viewport.offsetX}
        y={viewport.offsetY}
        onWheel={handleWheel}
        onMouseDown={handleMouseDown}
        onMouseMove={handleMouseMove}
        onMouseUp={() => void handleMouseUp()}
        onDblClick={handleDblClick}
        onMouseLeave={() => setCursorImagePos(null)}
      >
        {/* Layer 1 (non-interactive): Base composited/original image + long-webtoon visible tiles */}
        <Layer listening={false}>
          <Rect
            x={0}
            y={0}
            width={imgW}
            height={imgH}
            fill="#0b0c10"
            shadowColor="rgba(0,0,0,0.65)"
            shadowBlur={24}
          />
          {baseImg && (
            <KonvaImage image={baseImg} x={0} y={0} width={imgW} height={imgH} listening={false} />
          )}
          {useTiledRendering &&
            doc &&
            visibleTileRects.map((rect) => {
              const key = `${doc.revision}:${rect.x0}_${rect.y0}_${rect.x1}_${rect.y1}`;
              const tile = tiles[key];
              if (!tile) return null;
              return (
                <LoadedOverlayImage
                  key={key}
                  url={buildPreviewUrl(tile.preview)}
                  x={rect.x0}
                  y={rect.y0}
                  width={rect.x1 - rect.x0}
                  height={rect.y1 - rect.y0}
                />
              );
            })}
        </Layer>

        {/* Layer 2 (non-interactive): Region-local colored RGBA mask overlays */}
        <Layer listening={false}>
          {showMaskOverlay &&
            doc &&
            Object.values(maskOverlays).map((ov) => (
              <LoadedOverlayImage
                key={`${ov.region_id}:${ov.preview.preview_id}`}
                url={buildPreviewUrl(ov.preview)}
                x={ov.rect.x0}
                y={ov.rect.y0}
                width={ov.rect.x1 - ov.rect.x0}
                height={ov.rect.y1 - ov.rect.y0}
                opacity={0.9}
              />
            ))}
        </Layer>

        {/* Layer 3 (interactive): Detection regions, editable text frames, and Konva Transformer */}
        <Layer>
          {showRegions &&
            doc?.regions.map((r) => {
              const isSelected = r.region_id === selectedRegionId;
              const strokeColor = r.review_required
                ? "#e09f3e"
                : r.class === "text_free"
                  ? "#f59e0b"
                  : r.class === "bubble"
                    ? "#38bdf8"
                    : "#9b6ef2";
              const w = Math.max(8, r.bbox.x2 - r.bbox.x1);
              const h = Math.max(8, r.bbox.y2 - r.bbox.y1);
              return (
                <Rect
                  key={r.region_id}
                  ref={(el) => {
                    nodeRefs.current[`region:${r.region_id}`] = el;
                  }}
                  name={`region:${r.region_id}`}
                  x={r.bbox.x1}
                  y={r.bbox.y1}
                  width={w}
                  height={h}
                  stroke={isSelected ? "#ffffff" : strokeColor}
                  strokeWidth={(isSelected ? 2.2 : 1.3) / Math.max(viewport.scale, 0.25)}
                  dash={r.excluded ? [6, 4] : undefined}
                  fill={isSelected ? "rgba(137, 88, 232, 0.10)" : "transparent"}
                  draggable={activeTool === "select" && !selectedLayerId}
                  onClick={(ev) => {
                    ev.cancelBubble = true;
                    selectRegion(r.region_id);
                  }}
                  onDragEnd={(ev) => {
                    const nx = Math.max(0, Math.min(imgW - w, ev.target.x()));
                    const ny = Math.max(0, Math.min(imgH - h, ev.target.y()));
                    void applyCommand({
                      type: "update_region",
                      region_id: r.region_id,
                      bbox: { x1: nx, y1: ny, x2: nx + w, y2: ny + h },
                    });
                  }}
                  onTransformEnd={(ev) => {
                    const node = ev.target;
                    const sx = node.scaleX();
                    const sy = node.scaleY();
                    node.scaleX(1);
                    node.scaleY(1);
                    const nx = Math.max(0, node.x());
                    const ny = Math.max(0, node.y());
                    const nw = Math.max(12, node.width() * sx);
                    const nh = Math.max(12, node.height() * sy);
                    void applyCommand({
                      type: "update_region",
                      region_id: r.region_id,
                      bbox: {
                        x1: nx,
                        y1: ny,
                        x2: Math.min(imgW, nx + nw),
                        y2: Math.min(imgH, ny + nh),
                      },
                    });
                  }}
                />
              );
            })}

          {showTextBoxes &&
            doc?.text_layers
              .filter((t) => t.visible)
              .map((t) => {
                const isSelected = t.layer_id === selectedLayerId;
                const w = Math.max(12, t.bounds.x1 - t.bounds.x0);
                const h = Math.max(12, t.bounds.y1 - t.bounds.y0);
                return (
                  <Rect
                    key={t.layer_id}
                    ref={(el) => {
                      nodeRefs.current[`layer:${t.layer_id}`] = el;
                    }}
                    name={`layer:${t.layer_id}`}
                    x={t.bounds.x0}
                    y={t.bounds.y0}
                    width={w}
                    height={h}
                    rotation={t.style.rotation_degrees}
                    stroke={
                      t.overflow_detected
                        ? "#e05a68"
                        : isSelected
                          ? "#38b778"
                          : "rgba(56, 183, 120, 0.55)"
                    }
                    strokeWidth={(isSelected ? 2.2 : 1.1) / Math.max(viewport.scale, 0.25)}
                    dash={[4, 3]}
                    fill={isSelected ? "rgba(56, 183, 120, 0.08)" : "transparent"}
                    draggable={(activeTool === "select" || activeTool === "text") && !t.locked}
                    onClick={(ev) => {
                      ev.cancelBubble = true;
                      selectLayer(t.layer_id);
                    }}
                    onDragEnd={(ev) => {
                      const nx = Math.max(0, Math.min(imgW - w, Math.round(ev.target.x())));
                      const ny = Math.max(0, Math.min(imgH - h, Math.round(ev.target.y())));
                      void applyCommand({
                        type: "update_text_layer",
                        layer_id: t.layer_id,
                        bounds: { x0: nx, y0: ny, x1: nx + w, y1: ny + h },
                      });
                    }}
                    onTransformEnd={(ev) => {
                      const node = ev.target;
                      const sx = node.scaleX();
                      const sy = node.scaleY();
                      const rot = Math.round(node.rotation() * 10) / 10;
                      // Reset Konva scale back to 1.0 so Rust re-renders crisp Cosmic Text at exact bounds!
                      node.scaleX(1);
                      node.scaleY(1);
                      const nx = Math.max(0, Math.round(node.x()));
                      const ny = Math.max(0, Math.round(node.y()));
                      const nw = Math.max(16, Math.round(node.width() * sx));
                      const nh = Math.max(16, Math.round(node.height() * sy));
                      void applyCommand({
                        type: "update_text_layer",
                        layer_id: t.layer_id,
                        bounds: {
                          x0: nx,
                          y0: ny,
                          x1: Math.min(imgW, nx + nw),
                          y1: Math.min(imgH, ny + nh),
                        },
                        style: { ...t.style, rotation_degrees: rot },
                      });
                    }}
                  />
                );
              })}

          <Transformer
            ref={transformerRef}
            rotateEnabled={Boolean(selectedLayerId)}
            keepRatio={false}
            borderStroke="#38b778"
            anchorFill="#15161d"
            anchorStroke="#38b778"
            anchorSize={7}
          />
        </Layer>

        {/* Layer 4 (non-interactive): Live brush strokes, selection rectangles, polygons & clone anchor */}
        <Layer listening={false}>
          {strokePoints.length > 0 && (
            <Line
              points={strokePoints.flatMap((p) => [p.x, p.y])}
              stroke={
                activeTool === "eraser"
                  ? "#4ea1f3"
                  : activeTool === "protect"
                    ? "#38b778"
                    : activeTool === "clone"
                      ? "#e09f3e"
                      : "#e05a68"
              }
              strokeWidth={brushDiameter}
              lineCap={brushShape === "round" ? "round" : "square"}
              lineJoin="round"
              opacity={0.62}
            />
          )}

          {dragBox && (
            <Rect
              x={Math.min(dragBox.start.x, dragBox.current.x)}
              y={Math.min(dragBox.start.y, dragBox.current.y)}
              width={Math.abs(dragBox.current.x - dragBox.start.x)}
              height={Math.abs(dragBox.current.y - dragBox.start.y)}
              stroke={activeTool === "text" ? "#38b778" : "#8958e8"}
              strokeWidth={1.6 / Math.max(viewport.scale, 0.25)}
              dash={[5, 4]}
              fill="rgba(137, 88, 232, 0.14)"
            />
          )}

          {polygonPts.length > 0 && (
            <Group>
              <Line
                points={polygonPts.flatMap((p) => [p.x, p.y])}
                stroke="#e09f3e"
                strokeWidth={2 / Math.max(viewport.scale, 0.25)}
              />
              {polygonPts.map((pt, i) => (
                <Circle
                  key={i}
                  x={pt.x}
                  y={pt.y}
                  radius={4 / Math.max(viewport.scale, 0.25)}
                  fill={i === 0 ? "#38b778" : "#e09f3e"}
                />
              ))}
            </Group>
          )}

          {activeTool === "clone" && cloneSource && (
            <Group x={cloneSource.x} y={cloneSource.y}>
              <Circle
                radius={Math.max(6, brushDiameter / 2)}
                stroke="#e09f3e"
                strokeWidth={1.5 / Math.max(viewport.scale, 0.25)}
                dash={[3, 3]}
              />
              <Line
                points={[-8, 0, 8, 0]}
                stroke="#e09f3e"
                strokeWidth={1.5 / Math.max(viewport.scale, 0.25)}
              />
              <Line
                points={[0, -8, 0, 8]}
                stroke="#e09f3e"
                strokeWidth={1.5 / Math.max(viewport.scale, 0.25)}
              />
            </Group>
          )}
        </Layer>
      </Stage>
    </div>
  );
}
