import type { Rect } from './annotation';

const lastAreaKey = 'disklens.capture.last-area';

export function pixelBounds(area: Rect): Rect {
  const x = Math.round(area.x), y = Math.round(area.y);
  return { x, y, w: Math.round(area.x + area.w) - x, h: Math.round(area.y + area.h) - y };
}

export function readLastArea(width: number, height: number): Rect | null {
  try {
    const saved = JSON.parse(localStorage.getItem(lastAreaKey) ?? 'null');
    if (!saved || saved.width !== width || saved.height !== height) return null;
    const { x, y, w, h } = saved.area ?? {};
    if (![x, y, w, h].every(Number.isInteger) || x < 0 || y < 0 || w < 4 || h < 4
      || x + w > width || y + h > height) return null;
    return { x, y, w, h };
  } catch {
    return null;
  }
}

export function rememberArea(width: number, height: number, area: Rect): void {
  try {
    localStorage.setItem(lastAreaKey, JSON.stringify({ width, height, area: pixelBounds(area) }));
  } catch {
    // Clipboard and file output remain available when preference storage is unavailable.
  }
}
