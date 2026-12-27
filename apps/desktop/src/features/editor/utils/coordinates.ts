import type { ImageRect, Point2D } from "../../../types/editor";

export interface EditorViewport {
  scale: number;
  offsetX: number;
  offsetY: number;
}

export const MIN_ZOOM = 0.08;
export const MAX_ZOOM = 8.0;
export const WEBTOON_TILE_HEIGHT_PX = 1024;
export const LONG_WEBTOON_HEIGHT_THRESHOLD = 3200;

/**
 * Converts a CSS pointer position relative to the Konva Stage into canonical
 * OriginalImage pixel coordinates. Never double-applies `window.devicePixelRatio`!
 */
export function screenToOriginal(screenPt: Point2D, vp: EditorViewport): Point2D {
  const safeScale = Math.max(vp.scale, 1e-6);
  return {
    x: (screenPt.x - vp.offsetX) / safeScale,
    y: (screenPt.y - vp.offsetY) / safeScale,
  };
}

/** Converts canonical OriginalImage coordinates into Stage screen coordinates. */
export function originalToScreen(origPt: Point2D, vp: EditorViewport): Point2D {
  return {
    x: origPt.x * vp.scale + vp.offsetX,
    y: origPt.y * vp.scale + vp.offsetY,
  };
}

/** Zooms cleanly around the cursor screen point so the image pixel under the pointer stays anchored. */
export function zoomAroundScreenPoint(
  vp: EditorViewport,
  screenPt: Point2D,
  nextScaleRaw: number
): EditorViewport {
  const nextScale = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, nextScaleRaw));
  const anchor = screenToOriginal(screenPt, vp);
  return {
    scale: nextScale,
    offsetX: screenPt.x - anchor.x * nextScale,
    offsetY: screenPt.y - anchor.y * nextScale,
  };
}

/** Computes a crisp initial or preset viewport fit for the stage container. */
export function fitViewportToCanvas(
  stageW: number,
  stageH: number,
  imgW: number,
  imgH: number,
  mode: "fit" | "fit_width" | "actual" = "fit",
  paddingPx = 36
): EditorViewport {
  const availW = Math.max(64, stageW - paddingPx * 2);
  const availH = Math.max(64, stageH - paddingPx * 2);
  const safeW = Math.max(1, imgW);
  const safeH = Math.max(1, imgH);

  let scale = 1;
  if (mode === "fit") {
    // Tall webtoons fit to width so text stays readable immediately on open!
    const isTallWebtoon = safeH >= LONG_WEBTOON_HEIGHT_THRESHOLD && safeH / safeW >= 2.2;
    scale = isTallWebtoon
      ? Math.min(1.0, availW / safeW)
      : Math.min(availW / safeW, availH / safeH, 1.5);
  } else if (mode === "fit_width") {
    scale = availW / safeW;
  } else {
    scale = 1.0;
  }
  scale = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, scale));

  const renderedW = safeW * scale;
  const renderedH = safeH * scale;
  const offsetX = Math.round((stageW - renderedW) / 2);
  const offsetY =
    renderedH > availH ? paddingPx : Math.round((stageH - renderedH) / 2);

  return { scale, offsetX, offsetY };
}

/** Computes only the horizontal strip tiles intersecting the active viewport (long webtoon culling). */
export function computeVisibleTiles(
  vp: EditorViewport,
  stageW: number,
  stageH: number,
  imgW: number,
  imgH: number,
  tileHeight = WEBTOON_TILE_HEIGHT_PX
): ImageRect[] {
  if (imgW <= 0 || imgH <= 0 || stageW <= 0 || stageH <= 0) return [];
  const topLeft = screenToOriginal({ x: 0, y: 0 }, vp);
  const bottomRight = screenToOriginal({ x: stageW, y: stageH }, vp);

  const visY0 = Math.max(0, Math.floor(topLeft.y) - tileHeight / 2);
  const visY1 = Math.min(imgH, Math.ceil(bottomRight.y) + tileHeight / 2);
  if (visY1 <= visY0) return [];

  const firstTile = Math.floor(visY0 / tileHeight);
  const lastTile = Math.floor(Math.max(0, visY1 - 1) / tileHeight);
  const tiles: ImageRect[] = [];
  for (let idx = firstTile; idx <= lastTile; idx += 1) {
    const y0 = idx * tileHeight;
    const y1 = Math.min(imgH, y0 + tileHeight);
    if (y1 > y0) {
      tiles.push({ x0: 0, y0, x1: imgW, y1 });
    }
  }
  return tiles;
}

/** Clamps a user-drawn rectangle strictly inside original image bounds. */
export function clampRectToImage(
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  imgW: number,
  imgH: number
): ImageRect {
  const minX = Math.max(0, Math.min(imgW, Math.round(Math.min(x0, x1))));
  const minY = Math.max(0, Math.min(imgH, Math.round(Math.min(y0, y1))));
  const maxX = Math.max(0, Math.min(imgW, Math.round(Math.max(x0, x1))));
  const maxY = Math.max(0, Math.min(imgH, Math.round(Math.max(y0, y1))));
  return { x0: minX, y0: minY, x1: maxX, y1: maxY };
}

/** Returns true if keyboard focus is inside a text-entry control so canvas shortcuts never hijack typing. */
export function isEditableInputElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  if (tag === "input" || tag === "textarea" || tag === "select") return true;
  if (target.isContentEditable) return true;
  return false;
}

export function rgbToHex(rgb: [number, number, number]): string {
  const toHex = (n: number) =>
    Math.max(0, Math.min(255, Math.round(n)))
      .toString(16)
      .padStart(2, "0");
  return `#${toHex(rgb[0])}${toHex(rgb[1])}${toHex(rgb[2])}`;
}

export function hexToRgb(hex: string): [number, number, number] {
  const clean = hex.replace(/^#/, "");
  if (clean.length === 6) {
    const r = Number.parseInt(clean.slice(0, 2), 16);
    const g = Number.parseInt(clean.slice(2, 4), 16);
    const b = Number.parseInt(clean.slice(4, 6), 16);
    if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) {
      return [r, g, b];
    }
  }
  return [18, 20, 26];
}
