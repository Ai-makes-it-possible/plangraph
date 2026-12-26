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
  let x = box.width <= window.width ? box.x - (window.width - box.width) / 2 : box.x - edge
  let y = box.height <= window.height ? box.y - (window.height - box.height) / 2 : box.y - edge
  const moves = rects
    .filter((_, i) => i !== focus)
    .map((r) => ({ x: shift(x, window.width, r.x, r.width, peek), y: shift(y, window.height, r.y, r.height, peek) }))
    // Keep the group's head on screen and keep either dimension whole where it fits.
    .filter((m) => (
      x + m.x <= box.x && (box.width > window.width || x + m.x + window.width >= box.x + box.width) &&
      y + m.y <= box.y && (box.height > window.height || y + m.y + window.height >= box.y + box.height)
    ))
    .sort((a, b) => Math.abs(a.x) + Math.abs(a.y) - (Math.abs(b.x) + Math.abs(b.y)))
  x += moves[0]?.x ?? 0
  y += moves[0]?.y ?? 0
  if (keep) {
    x = Math.max(Math.min(x, keep.x - edge), keep.x + keep.width + edge - window.width)
    y = Math.max(Math.min(y, keep.y - edge), keep.y + keep.height + edge - window.height)
  }
  return { zoom, x: -x * zoom, y: -y * zoom }
}

export interface Size {
  width: number
  height: number
}

/** The height of the bar that keeps an open group's name at the top edge. */
export const PINNED = 36

/** The same point of the picture stays in the middle of a window that changes its size. */
export const keepCentre = (view: View, from: Size, to: Size): View => ({
  zoom: view.zoom,
  x: view.x + (to.width - from.width) / 2,
  y: view.y + (to.height - from.height) / 2,
})

/**
 * How far what starts at `head` and ends at `end` must move up to show between `from` and `to`: all
 * of it where it fits, and never so far that the head leaves.
 */
export const liftFor = (head: number, end: number, from: number, to: number) => Math.max(0, Math.min(end - to, head - from))

/** How far a stretch must move to lie between `lo` and `hi`; of a longer one its start must show. */
function into(start: number, length: number, lo: number, hi: number): number {
  if (length > hi - lo) return start >= lo && start <= hi - PINNED ? 0 : lo - start
  if (start < lo) return lo - start
  return start + length > hi ? hi - start - length : 0
}

/** The least pan that shows `box`, keeping `top` pixels free above it. */
export function reveal(view: View, box: Rect, size: Size, top = PADDING): View {
  const x = into(box.x * view.zoom + view.x, box.width * view.zoom, PADDING, size.width - PADDING)
  const y = into(box.y * view.zoom + view.y, box.height * view.zoom, top, size.height - PADDING)
  return { zoom: view.zoom, x: view.x + x, y: view.y + y }
}

/**
 * Shows the picked box of an open area: with the start of the area's name where both fit,
 * else alone below the bar that carries the name.
 */
export function revealIn(view: View, box: Rect, area: Rect | undefined, size: Size): View {
  if (!area) return reveal(view, box, size)
  const height = box.y + box.height - area.y
  const both = { x: Math.min(area.x, box.x), y: area.y, width: box.x + box.width - Math.min(area.x, box.x), height }
  if (both.width * view.zoom <= size.width - 2 * PADDING && height * view.zoom <= size.height - 2 * PADDING) {
    return reveal(view, both, size)
  }
  return reveal(view, box, size, PINNED + 8)
}

/** The view moves to show what was opened below `head`: up, and sideways to the whole row or, of a wider one, its start. */
export function showOpened(view: View, head: Rect, opened: Rect[], size: Size): View {
  if (!opened.length) return view
  const onScreenY = (y: number) => y * view.zoom + view.y
  const end = Math.max(...opened.map((r) => r.y + r.height))
  const row = boundsOf(opened)
  const left = row.x * view.zoom + view.x
  const wide = row.width * view.zoom
  const spare = (size.width - wide) / 2
  // A row wider than the view shows its start; one without room for both margins stands in the middle.
  const sideways = spare < 0 ? PADDING - left : spare < PADDING ? spare - left : into(left, wide, PADDING, size.width - PADDING)
  return {
    ...view,
    x: view.x + sideways,
    y: view.y - liftFor(onScreenY(head.y), onScreenY(end), PINNED + 8, size.height - PADDING),
  }
}

/** All boxes while readable; else the beginning, or the marked box, at the smallest readable size. */
export function startView(boxes: Rect[], marked: number, size: Size, floor: number): View {
  const all = fitView(boundsOf(boxes), size)
  if (all.zoom >= floor || !boxes.length) return all
  const box = boxes[marked]
  if (box) return { zoom: floor, x: size.width / 2 - (box.x + box.width / 2) * floor, y: size.height / 2 - (box.y + box.height / 2) * floor }
  const first = boxes.reduce((a, b) => (b.x < a.x || (b.x === a.x && b.y < a.y) ? b : a))
  return { zoom: floor, x: PADDING - first.x * floor, y: PADDING - first.y * floor }
}

/** The least width of the bar that keeps a name on screen, however narrow its area is there. */
const NAME_WIDTH = 160

/**
 * The open areas whose head is out of view while some of the area is in it, each with the place of
 * the bar that carries its name. The bars are `PINNED` high, lie inside the view and not on one
 * another; where they do not all fit, the area the reader is in has its bar.
 */
export function pinnedNames(areas: { id: string; rect: Rect }[], view: View, size: Size) {
  const bars = areas.flatMap(({ id, rect }) => {
    const left = rect.x * view.zoom + view.x
    const top = rect.y * view.zoom + view.y
    const right = left + rect.width * view.zoom
    const bottom = top + rect.height * view.zoom
    if (right <= 0 || left >= size.width || bottom <= 0 || top >= size.height) return []
    // The head of the area itself names it.
    if (top >= -4 && left >= -4 && (right <= size.width || size.width - left >= NAME_WIDTH)) return []
    const width = Math.min(size.width, Math.max(NAME_WIDTH, Math.min(size.width, right) - Math.max(0, left)))
    // The reader is in the area at the middle of the view, else in the one that fills most of it.
    const middle = left <= size.width / 2 && right >= size.width / 2 && top <= size.height / 2 && bottom >= size.height / 2
    const filled = (Math.min(size.width, right) - Math.max(0, left)) * (Math.min(size.height, bottom) - Math.max(0, top))
    const held = middle ? Infinity : filled
    return { id, width, held, left: Math.max(0, Math.min(left, size.width - width)), top: Math.max(0, Math.min(top, size.height - PINNED)) }
  })
  const most = Math.max(...bars.map((b) => b.held))
  bars.sort((a, b) => Number(b.held === most) - Number(a.held === most) || a.top - b.top || a.left - b.left)
  const placed: typeof bars = []
  for (const bar of bars) {
    const under = () => placed.find((o) => bar.left < o.left + o.width && o.left < bar.left + bar.width && Math.abs(bar.top - o.top) < PINNED)
    for (let other; (other = under()); ) bar.top = other.top + PINNED
    if (bar.top <= Math.max(0, size.height - PINNED)) placed.push(bar)
  }
  return placed
}
