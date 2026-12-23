import type { Point, Rect } from "./geometry"

/** Distance between the arrows of the two directions where they leave a box. */
const APART = 8
/** Short arrows between neighbours stay straight. */
const STRAIGHT = 120
const MAX_BEND = 40

/** Where the line from the middle of `r` towards `(dx, dy)` leaves it. */
function border(r: Rect, from: Point, dx: number, dy: number): Point {
  const tx = dx ? (dx > 0 ? r.x + r.width - from.x : r.x - from.x) / dx : Infinity
  const ty = dy ? (dy > 0 ? r.y + r.height - from.y : r.y - from.y) / dy : Infinity
  const t = Math.max(0, Math.min(tx, ty))
  return { x: from.x + dx * t, y: from.y + dy * t }
}

/**
 * The arrow from box `a` to box `b`: short, from border to border, bent to the right of its
 * direction, so that the two directions between two boxes lie apart.
 */
export function curve(a: Rect, b: Rect): string {
  const mid = (r: Rect) => ({ x: r.x + r.width / 2, y: r.y + r.height / 2 })
  const from = mid(a)
  const to = mid(b)
  const dx = to.x - from.x
  const dy = to.y - from.y
  const length = Math.hypot(dx, dy) || 1
  const normal = { x: -dy / length, y: dx / length }
  const shift = (p: Point, by: number) => ({ x: p.x + normal.x * by, y: p.y + normal.y * by })
  const start = border(a, shift(from, APART), dx, dy)
  const end = border(b, shift(to, APART), -dx, -dy)
  const bend = Math.min(MAX_BEND, Math.max(0, Math.hypot(end.x - start.x, end.y - start.y) - STRAIGHT) * 0.08)
  const control = shift({ x: (start.x + end.x) / 2, y: (start.y + end.y) / 2 }, bend)
  const n = (v: number) => Math.round(v * 10) / 10
  return `M${n(start.x)},${n(start.y)}Q${n(control.x)},${n(control.y)} ${n(end.x)},${n(end.y)}`
}

/** A route of the layered layout: a start, then groups of two control points and an end. */
export function spline(points: Point[]): string {
  const [start, ...rest] = points as [Point, ...Point[]]
  let path = `M${start.x},${start.y}`
  let i = 0
  for (; i + 2 < rest.length; i += 3) {
    const [a, b, c] = rest.slice(i, i + 3) as [Point, Point, Point]
    path += `C${a.x},${a.y} ${b.x},${b.y} ${c.x},${c.y}`
  }
  for (const p of rest.slice(i)) path += `L${p.x},${p.y}`
  return path
}
