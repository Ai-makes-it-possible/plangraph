import { boundsOf, type Rect } from "./geometry"

export interface View {
  x: number
  y: number
  zoom: number
}

/** The smallest text in a box is 14 px; below this zoom it is under 12 px on the screen. */
export const READABLE_ZOOM = 12 / 14
/** How much of a neighbouring box shows that it is there, in screen pixels. */
export const PEEK = 56
const PADDING = 20
const MIN_ZOOM = 0.05
const MAX_ZOOM = 1.25

export function fitView(rect: Rect, size: { width: number; height: number }, maxZoom = MAX_ZOOM): View {
  const room = (length: number) => Math.max(1, length - 2 * PADDING)
  const zoom = Math.max(MIN_ZOOM, Math.min(maxZoom, room(size.width) / rect.width, room(size.height) / rect.height))
  return { zoom, x: size.width / 2 - (rect.x + rect.width / 2) * zoom, y: size.height / 2 - (rect.y + rect.height / 2) * zoom }
}

/** How far a window from `at` must move to hold `peek` of the stretch from `start`. */
function shift(at: number, window: number, start: number, length: number, peek: number): number {
  if (start + length < at + peek) return start + length - peek - at
  if (start > at + window - peek) return start + peek - at - window
  return 0
}

/**
 * All boxes while their text stays readable; else the box of the last step at a readable size,
 * with a part of a neighbour, so that the reader sees that there is more.
 */
export function focusView(
  rects: Rect[],
  focus: number,
  size: { width: number; height: number },
  readable: number,
  /** A part of the opened box that must be on screen. */
  keep?: Rect,
): View {
  const all = fitView(boundsOf(rects), size)
  const box = rects[focus]
  if (!box || all.zoom >= readable) return all
  const zoom = Math.max(readable, fitView(box, size, 1).zoom)
  const window = { width: size.width / zoom, height: size.height / zoom }
  const edge = PADDING / zoom
  const peek = PEEK / zoom
  let x = box.width + 2 * edge <= window.width ? box.x - (window.width - box.width) / 2 : box.x - edge
  let y = box.height + 2 * edge <= window.height ? box.y - (window.height - box.height) / 2 : box.y - edge
  const moves = rects
    .filter((_, i) => i !== focus)
    .map((r) => ({ x: shift(x, window.width, r.x, r.width, peek), y: shift(y, window.height, r.y, r.height, peek) }))
    // The head of the box, where its name stands, stays on screen; a box that fits stays whole sideways.
    .filter((m) => y + m.y <= box.y && x + m.x <= box.x && (box.width > window.width || x + m.x + window.width >= box.x + box.width))
    .sort((a, b) => Math.abs(a.x) + Math.abs(a.y) - (Math.abs(b.x) + Math.abs(b.y)))
  x += moves[0]?.x ?? 0
  y += moves[0]?.y ?? 0
  if (keep) {
    x = Math.max(Math.min(x, keep.x - edge), keep.x + keep.width + edge - window.width)
    y = Math.max(Math.min(y, keep.y - edge), keep.y + keep.height + edge - window.height)
  }
  return { zoom, x: -x * zoom, y: -y * zoom }
}
