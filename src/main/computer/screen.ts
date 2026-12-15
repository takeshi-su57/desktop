import { randomUUID } from 'node:crypto';
import { desktopCapturer, screen, type Display } from 'electron';
import type { Capture, DisplayInfo } from '../../shared/ipc';
import type { Point } from './input';

/** Eyes: displays, screenshots, and turning a point in a screenshot into one on the screen. */

/** Longest side of a capture. Larger images cost more and help a model little. */
const MAX_SIDE = 1568;
const JPEG_QUALITY = 80;

export function listDisplays(): DisplayInfo[] {
  const primary = screen.getPrimaryDisplay().id;
  return screen.getAllDisplays().map((display, index) => ({
    id: display.id,
    label: display.label || `Display ${String(index + 1)}`,
    primary: display.id === primary,
  }));
}

function findDisplay(displayId: number): Display {
  const display = screen.getAllDisplays().find((d) => d.id === displayId);
  if (!display) throw new Error('That display is not connected.');
  return display;
}

export async function captureDisplay(displayId: number): Promise<Capture> {
  const display = findDisplay(displayId);
  const { width, height } = display.size;
  const scale = Math.min(display.scaleFactor, MAX_SIDE / Math.max(width, height));
  const sources = await desktopCapturer.getSources({
    types: ['screen'],
    thumbnailSize: { width: Math.round(width * scale), height: Math.round(height * scale) },
  });
  // Some systems do not say which display a source is; with one of each there is no doubt.
  const source =
    sources.find((s) => s.display_id === String(displayId)) ??
    (sources.length === 1 && screen.getAllDisplays().length === 1 ? sources[0] : undefined);
  if (!source || source.thumbnail.isEmpty())
    throw new Error('The screen could not be captured. Check screen recording permission.');
  const size = source.thumbnail.getSize();
  return {
    id: randomUUID(),
    displayId,
    ...size,
    takenAt: Date.now(),
    image: `data:image/jpeg;base64,${source.thumbnail.toJPEG(JPEG_QUALITY).toString('base64')}`,
  };
}

/** A pixel of the capture → the physical screen pixel under its middle. */
export function toScreenPoint(capture: Capture, { x, y }: Point): Point {
  const { bounds } = findDisplay(capture.displayId);
  const point = screen.dipToScreenPoint({
    x: Math.floor(bounds.x + ((x + 0.5) * bounds.width) / capture.width),
    y: Math.floor(bounds.y + ((y + 0.5) * bounds.height) / capture.height),
  });
  return { x: Math.round(point.x), y: Math.round(point.y) };
}
