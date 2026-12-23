import type { Point } from "./geometry"

export interface Size {
  id: string
  width: number
  height: number
}

export interface Packed {
  positions: Map<string, Point>
  width: number
  height: number
}

const MAX_ZOOM = 1.25

/** The number of columns that shows `count` boxes of one size largest in the view. */
export function columnsFor(count: number, cell: { width: number; height: number }, view: { width: number; height: number }, gap: number): number {
  const wanted = view.width / Math.max(1, view.height)
  let best = { columns: 1, zoom: 0, off: Infinity }
  for (let columns = 1; columns <= count; columns++) {
    const width = columns * (cell.width + gap) - gap
    const height = Math.ceil(count / columns) * (cell.height + gap) - gap
    const zoom = Math.min(MAX_ZOOM, view.width / width, view.height / height)
    const off = Math.abs(Math.log(width / height / wanted))
    if (zoom > best.zoom + 0.001 || (zoom > best.zoom - 0.001 && off < best.off)) best = { columns, zoom, off }
  }
  return best.columns
}

/**
 * Columns filled in turn: a box keeps its column and its place in it when another one grows,
 * which only widens that column and moves the boxes below down.
 */
export function pack(sizes: Size[], columns: number, gap: number): Packed {
  const widths = Array.from({ length: columns }, (_, c) =>
    Math.max(0, ...sizes.filter((_, i) => i % columns === c).map((s) => s.width)),
  )
  const lefts = widths.map((_, c) => widths.slice(0, c).reduce((sum, w) => sum + w + gap, 0))
  const bottoms = widths.map(() => -gap)
  const positions = new Map<string, Point>()
  sizes.forEach((size, i) => {
    const c = i % columns
    // Left in its column, so that the next column starts near every box.
    positions.set(size.id, { x: lefts[c]!, y: bottoms[c]! + gap })
    bottoms[c]! += gap + size.height
  })
  return { positions, width: lefts.at(-1)! + widths.at(-1)!, height: Math.max(0, ...bottoms) }
}
