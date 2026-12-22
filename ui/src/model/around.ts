import type { Point, Rect } from "./geometry"

/** Distance of a route from a box, how far the two directions lie apart, and pairs from each other. */
const MARGIN = 14
const APART = 5
const LANE = 4
const TURN = 40
const CORNER = 8

/** Whether the segment runs through the inside of the box. */
function hits(a: Point, b: Point, r: Rect): boolean {
  let from = 0
  let to = 1
  for (const [start, delta, low, high] of [
    [a.x, b.x - a.x, r.x + 1, r.x + r.width - 1],
    [a.y, b.y - a.y, r.y + 1, r.y + r.height - 1],
  ] as const) {
    if (delta === 0) {
      if (start <= low || start >= high) return false
      continue
    }
    const one = (low - start) / delta
    const two = (high - start) / delta
    from = Math.max(from, Math.min(one, two))
    to = Math.min(to, Math.max(one, two))
  }
  return from < to
}

export const crosses = (line: Point[], boxes: Rect[]) =>
  line.slice(1).some((p, i) => boxes.some((box) => hits(line[i]!, p, box)))

interface Port {
  border: Point
  out: Point
  horizontal: boolean
}

function ports(r: Rect, margin: number, shift: number): Port[] {
  const x = r.x + r.width / 2 + shift
  const y = r.y + r.height / 2 + shift
  const port = (bx: number, by: number, dx: number, dy: number): Port => ({
    border: { x: bx, y: by },
    out: { x: bx + dx * margin, y: by + dy * margin },
    horizontal: dy === 0,
  })
  return [port(r.x + r.width, y, 1, 0), port(r.x, y, -1, 0), port(x, r.y + r.height, 0, 1), port(x, r.y, 0, -1)]
}

interface State {
  x: number
  y: number
  horizontal: boolean
  cost: number
  estimate: number
  back: State | null
  border?: Point
}

/** A small binary heap, ordered by `estimate`. */
function push(heap: State[], state: State) {
  let i = heap.push(state) - 1
  while (i > 0) {
    const up = (i - 1) >> 1
    if (heap[up]!.estimate <= state.estimate) break
    heap[i] = heap[up]!
    i = up
  }
  heap[i] = state
}

function pop(heap: State[]): State {
  const top = heap[0]!
  const last = heap.pop()!
  let i = 0
  while (heap.length) {
    let next = 2 * i + 1
    if (next >= heap.length) break
    if (next + 1 < heap.length && heap[next + 1]!.estimate < heap[next]!.estimate) next++
    if (heap[next]!.estimate >= last.estimate) break
    heap[i] = heap[next]!
    i = next
  }
  if (heap.length) heap[i] = last
  return top
}

/** A path of straight runs between the boxes, from `from` to `to`; null when there is none. */
export function around(from: Rect, to: Rect, obstacles: Rect[]): string | null {
  // The two directions between two boxes take their own lanes.
  const side = from.x < to.x || (from.x === to.x && from.y < to.y) ? -1 : 1
  // By the two places, so that routes that share a way mostly lie beside each other.
  const lane = (Math.abs(Math.round(from.x + 3 * from.y + 5 * to.x + 7 * to.y)) % 3) - 1
  const margin = MARGIN + APART * side + LANE * lane
  const shift = APART * side + 2 * LANE * lane
  const all = [...obstacles, from, to]
  const starts = ports(from, margin, shift)
  const goals = ports(to, margin, shift)
  const lines = (values: number[]) => [...new Set(values)].sort((a, b) => a - b)
  const xs = lines([...all.flatMap((r) => [r.x - margin, r.x + r.width + margin]), ...[...starts, ...goals].map((p) => p.out.x)])
  const ys = lines([...all.flatMap((r) => [r.y - margin, r.y + r.height + margin]), ...[...starts, ...goals].map((p) => p.out.y)])
  const column = new Map(xs.map((x, i) => [x, i]))
  const row = new Map(ys.map((y, i) => [y, i]))
  const inColumn = xs.map((x) => all.filter((r) => x > r.x && x < r.x + r.width))
  const inRow = ys.map((y) => all.filter((r) => y > r.y && y < r.y + r.height))
  const free = (a: Point, b: Point) =>
    !(a.y === b.y ? inRow[row.get(a.y)!]! : inColumn[column.get(a.x)!]!).some((r) => hits(a, b, r))

  const distance = (p: Point) => Math.min(...goals.map((g) => Math.abs(g.out.x - p.x) + Math.abs(g.out.y - p.y)))
  const best = new Map<number, number>()
  const heap: State[] = []
  const visit = (p: Point, horizontal: boolean, cost: number, back: State | null, border?: Point) => {
    const id = (row.get(p.y)! * xs.length + column.get(p.x)!) * 2 + Number(horizontal)
    if (cost >= (best.get(id) ?? Infinity)) return
    best.set(id, cost)
    push(heap, { ...p, horizontal, cost, estimate: cost + distance(p), back, border })
  }
  for (const port of starts) {
    if (!crosses([port.border, port.out], obstacles)) visit(port.out, port.horizontal, margin, null, port.border)
  }

  while (heap.length) {
    const state = pop(heap)
    const goal = goals.find((g) => g.out.x === state.x && g.out.y === state.y && !crosses([g.border, g.out], obstacles))
    if (goal) {
      const points = [goal.border]
      let at: State | null = state
      let first = state
      for (; at; at = at.back) {
        points.push({ x: at.x, y: at.y })
        first = at
      }
      points.push(first.border!)
      return draw(points.reverse())
    }
    const i = column.get(state.x)!
    const j = row.get(state.y)!
    for (const [di, dj] of [[1, 0], [-1, 0], [0, 1], [0, -1]] as const) {
      const x = xs[i + di]
      const y = ys[j + dj]
      if (x === undefined || y === undefined || !free(state, { x, y })) continue
      const horizontal = dj === 0
      const step = Math.abs(x - state.x) + Math.abs(y - state.y)
      visit({ x, y }, horizontal, state.cost + step + (horizontal === state.horizontal ? 0 : TURN), state)
    }
  }
  return null
}

/** The runs with rounded corners. */
function draw(points: Point[]): string {
  const straight = (a: Point, b: Point, c: Point) => (a.x === b.x && b.x === c.x) || (a.y === b.y && b.y === c.y)
  const turns = points.filter((p, i) => i === 0 || i === points.length - 1 || !straight(points[i - 1]!, p, points[i + 1]!))
  const n = (v: number) => Math.round(v * 10) / 10
  const at = (p: Point) => `${n(p.x)},${n(p.y)}`
  const towards = (from: Point, to: Point) => {
    const length = Math.hypot(to.x - from.x, to.y - from.y)
    const share = length ? Math.min(CORNER, length / 2) / length : 0
    return { x: from.x + (to.x - from.x) * share, y: from.y + (to.y - from.y) * share }
  }
  let path = `M${at(turns[0]!)}`
  for (let i = 1; i < turns.length - 1; i++) {
    path += `L${at(towards(turns[i]!, turns[i - 1]!))}Q${at(turns[i]!)} ${at(towards(turns[i]!, turns[i + 1]!))}`
  }
  return `${path}L${at(turns.at(-1)!)}`
}
