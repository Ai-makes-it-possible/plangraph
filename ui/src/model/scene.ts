import { around, crosses } from "./around"
import { curve, spline } from "./curve"
import { inside, type Point, type Rect } from "./geometry"
import { layoutGraph, linkId, type Layout, type LayoutInput } from "./layout"
import { columnsFor, pack } from "./pack"
import { isFinished } from "./counts"
import type { GroupNode, PhaseNode, Place, Tree } from "./tree"
import { PEEK, READABLE_ZOOM } from "./view"

/** All boxes of a kind are of one size: a name takes up to two lines. */
export const GROUP_SIZE = { width: 296, height: 164 }
export const PHASE_SIZE = { width: 232, height: 132 }
/** Under its title bar (`head`) an open group leaves the same distance as at its sides. */
export const AREA = { pad: 20, head: 80, header: 100, minWidth: 320 }
/** A group of more phases is drawn in rows, and arrows only for the box that is picked. */
export const ROWS_OVER = 40
const GROUP_GAP = 64
/** The box that stands for the finished phases of an open group. */
export const FOLD = { height: 48, gap: 20 }

export const groupBox = (group: string) => `g:${group}`
export const phaseBox = (phase: string) => `p:${phase}`
export const foldBox = (group: string) => `f:${group}`

export interface Box {
  id: string
  /** A closed group, an open group, a phase inside one, or the box of its finished phases. */
  kind: "group" | "area" | "phase" | "fold"
  rect: Rect
  group: GroupNode
  phase?: PhaseNode
  /** Of a fold box: how many phases it stands for, and whether they are shown below it. */
  finished?: number
  unfolded?: boolean
}

export interface Link {
  id: string
  source: string
  target: string
  /** Number of dependencies it stands for. */
  count: number
  /** Drawn as a simple curve, without a route around boxes. */
  plain?: boolean
}

export interface Scene {
  boxes: Box[]
  /** Arrows shown while no box is pointed at. */
  links: Link[]
  /** Routes of the layered layout, by link id. */
  routes: Map<string, Point[]>
}

/** Arrows from the box of a dependency to the box of the item that needs it. */
function aggregate(tree: Tree, ends: (from: Place, to: Place) => [string, string] | null): Link[] {
  const links = new Map<string, Link>()
  // A group that is not drawn has no box an arrow could start at.
  const drawn = new Set(tree.groups.map((g) => g.id))
  for (const group of tree.groups) {
    for (const phase of group.phases) {
      for (const item of phase.items) {
        const to = tree.place.get(item.key)!
        for (const dep of new Set(item.dependsOn)) {
          const from = tree.place.get(dep)
          const pair = from && drawn.has(from.group) && ends(from, to)
          if (!pair) continue
          const id = linkId(...pair)
          const link = links.get(id)
          if (link) link.count++
          else links.set(id, { id, source: pair[0], target: pair[1], count: 1 })
        }
      }
    }
  }
  return [...links.values()]
}

const largeGroups = (tree: Tree) => tree.groups.filter((g) => g.phases.length > ROWS_OVER)

/** The boxes inside large groups; no way around so many boxes is worked out for their arrows. */
const crowdedPhases = (tree: Tree) => new Set(largeGroups(tree).flatMap((g) => [foldBox(g.id), ...g.phases.map((p) => phaseBox(p.name))]))

/** The box of a place inside an open group: its phase, or the one that stands for it. */
function innerBoxes(tree: Tree, unfolded: Set<string>) {
  const hidden = new Set(
    tree.groups.filter((g) => !unfolded.has(g.id)).flatMap((g) => g.phases.filter((p) => isFinished(p.counts)).map((p) => p.name)),
  )
  return (place: Place) => (hidden.has(place.phase) ? foldBox(place.group) : phaseBox(place.phase))
}

/**
 * One arrow per direction between groups, and the arrows within each open group; within a large one
 * only when all are asked for, and then plain.
 */
export function restLinks(tree: Tree, open: Set<string>, all = false, unfolded = new Set<string>()): Link[] {
  const ids = new Set(largeGroups(tree).map((g) => g.id))
  const crowded = crowdedPhases(tree)
  const inner = innerBoxes(tree, unfolded)
  const links = aggregate(tree, (from, to) => {
    if (from.group !== to.group) return [groupBox(from.group), groupBox(to.group)]
    if (!open.has(from.group) || (!all && ids.has(from.group)) || inner(from) === inner(to)) return null
    return [inner(from), inner(to)]
  })
  return links.map((link) => (crowded.has(link.source) ? { ...link, plain: true } : link))
}

/** All arrows of one box; those into a closed group are one. */
export function linksOf(tree: Tree, open: Set<string>, box: string, unfolded = new Set<string>()): Link[] {
  if (box.startsWith("g:")) return restLinks(tree, open).filter((l) => l.source === box || l.target === box)
  const inner = innerBoxes(tree, unfolded)
  const boxOf = (place: Place) => (open.has(place.group) ? inner(place) : groupBox(place.group))
  const crowded = crowdedPhases(tree)
  return aggregate(tree, (from, to) => {
    const source = boxOf(from)
    const target = boxOf(to)
    return source !== target && (source === box || target === box) ? [source, target] : null
  }).map((link) => (crowded.has(link.source) || crowded.has(link.target) ? { ...link, plain: true } : link))
}

/** What an open area holds: the layout of the unfinished phases and, below, the finished ones. */
type Content = Layout & { fold?: { rect: Rect; finished: number; unfolded: boolean } }

/** One box for the finished phases under the others; opened, they stand in rows below it. */
function folded(laid: Layout, finished: PhaseNode[], unfolded: boolean, maxWidth: number): Content {
  const top = laid.height ? laid.height + FOLD.gap : 0
  const fold = { rect: { x: 0, y: top, width: 0, height: FOLD.height }, finished: finished.length, unfolded }
  if (!unfolded) return { ...laid, height: top + FOLD.height, fold }
  const step = { x: PHASE_SIZE.width + FOLD.gap, y: PHASE_SIZE.height + FOLD.gap }
  const fits = Math.floor((Math.max(laid.width, maxWidth) + FOLD.gap) / step.x)
  const columns = Math.max(1, Math.min(finished.length, fits, Math.max(4, Math.floor((laid.width + FOLD.gap) / step.x))))
  const positions = new Map(laid.positions)
  finished.forEach((phase, i) => {
    positions.set(phaseBox(phase.name), { x: (i % columns) * step.x, y: top + FOLD.height + FOLD.gap + Math.floor(i / columns) * step.y })
  })
  const rows = Math.ceil(finished.length / columns)
  return {
    ...laid,
    positions,
    width: Math.max(laid.width, columns * step.x - FOLD.gap),
    height: top + FOLD.height + rows * step.y,
    fold,
  }
}

export async function composeScene(
  tree: Tree,
  open: Set<string>,
  view: { width: number; height: number },
  layout: (input: LayoutInput) => Promise<Layout> = (input) => layoutGraph(() => Promise.reject(new Error("no engine")), input),
  /** Width the side panel takes from the view once a phase is opened. */
  beside = 0,
  /** True once a newer picture is asked for; then no further layout is started. */
  obsolete: () => boolean = () => false,
  /** The groups whose finished phases are shown. */
  unfolded = new Set<string>(),
): Promise<Scene> {
  const links = restLinks(tree, open, false, unfolded)
  // An open group leaves room beside it for a part of the next one, at a readable size.
  const maxWidth = (view.width - beside - PEEK - 40) / READABLE_ZOOM - GROUP_GAP - 2 * AREA.pad
  const inner = new Map<string, Content>()
  for (const group of tree.groups) {
    if (!open.has(group.id)) continue
    if (obsolete()) throw new Error("a newer picture was asked for")
    const left = group.phases.filter((p) => !isFinished(p.counts))
    const finished = group.phases.filter((p) => isFinished(p.counts))
    const ids = new Set(left.map((p) => phaseBox(p.name)))
    const laid = left.length
      ? await layout({
          nodes: left.map((p) => ({ id: phaseBox(p.name), ...PHASE_SIZE })),
          edges: links.filter((l) => ids.has(l.source) && ids.has(l.target)).map(({ source, target }) => ({ source, target })),
          aspect: view.width / Math.max(1, view.height),
          maxWidth,
        })
      : { positions: new Map<string, Point>(), routes: new Map<string, Point[]>(), width: 0, height: 0 }
    inner.set(group.id, finished.length ? folded(laid, finished, unfolded.has(group.id), maxWidth) : laid)
  }
  // In a narrow view an area is no wider than one phase needs.
  const minWidth = Math.max(PHASE_SIZE.width + 2 * AREA.pad, Math.min(AREA.minWidth, maxWidth + 2 * AREA.pad))
  const sizes = tree.groups.map((group) => {
    const content = inner.get(group.id)
    return content
      ? { id: group.id, width: Math.max(minWidth, content.width + 2 * AREA.pad), height: content.height + AREA.header + AREA.pad }
      : { id: group.id, ...GROUP_SIZE }
  })
  // From the closed size, so that opening a group does not change the columns.
  // Two columns at least, so that a neighbour stands beside an open group.
  const columns = Math.max(Math.min(2, tree.groups.length), columnsFor(tree.groups.length, GROUP_SIZE, view, GROUP_GAP))
  const packed = pack(sizes, columns, GROUP_GAP)
  const boxes: Box[] = []
  const routes = new Map<string, Point[]>()
  tree.groups.forEach((group, i) => {
    const size = sizes[i]!
    const at = packed.positions.get(group.id)!
    const content = inner.get(group.id)
    boxes.push({ id: groupBox(group.id), kind: content ? "area" : "group", rect: { ...at, width: size.width, height: size.height }, group })
    if (!content) return
    const origin = { x: at.x + AREA.pad, y: at.y + AREA.header }
    const shift = (p: Point) => ({ x: p.x + origin.x, y: p.y + origin.y })
    // Tab follows the order of the list: what is unfinished, the line of the finished ones, what it opens; each by rows.
    const placed = (finished: boolean) =>
      group.phases
        .flatMap((phase): Box[] => {
          const position = isFinished(phase.counts) === finished && content.positions.get(phaseBox(phase.name))
          return position ? [{ id: phaseBox(phase.name), kind: "phase", rect: { ...shift(position), ...PHASE_SIZE }, group, phase }] : []
        })
        .sort((a, b) => a.rect.y - b.rect.y || a.rect.x - b.rect.x)
    boxes.push(...placed(false))
    if (content.fold) {
      const { rect, finished, unfolded } = content.fold
      boxes.push({ id: foldBox(group.id), kind: "fold", rect: { ...rect, ...shift(rect), width: size.width - 2 * AREA.pad }, group, finished, unfolded })
    }
    boxes.push(...placed(true))
    for (const [id, points] of content.routes) routes.set(id, points.map(shift))
  })
  return { boxes, links, routes }
}

/** What the arrow of this link must not run across: the other boxes, and the head of an area it lies in. */
export function obstaclesOf(scene: Scene, link: Link): Rect[] {
  const ends = scene.boxes.filter((b) => b.id === link.source || b.id === link.target)
  return scene.boxes.flatMap((box) => {
    if (ends.includes(box) || ends.some((end) => inside(box.rect, end.rect))) return []
    // A little more than the title bar, so that no route runs along its edge.
    if (ends.some((end) => inside(end.rect, box.rect))) return { ...box.rect, height: AREA.head + 6 }
    return box.rect
  })
}

/** Points along a path of `curve` or `spline`, close enough to see what it runs across. */
export function samples(path: string): Point[] {
  const points: Point[] = []
  let at: Point = { x: 0, y: 0 }
  for (const [, command, values] of path.matchAll(/([MLQC])([^MLQC]+)/g)) {
    const n = values!.trim().split(/[ ,]+/).map(Number)
    const to = Array.from({ length: n.length / 2 }, (_, i) => ({ x: n[2 * i]!, y: n[2 * i + 1]! }))
    if (command === "Q" || command === "C") {
      const [b, c, d] = command === "C" ? to : [to[0]!, to[0]!, to[1]!]
      // A quadratic curve as the cubic one that is the same.
      const one = command === "C" ? b! : { x: at.x + (2 / 3) * (b!.x - at.x), y: at.y + (2 / 3) * (b!.y - at.y) }
      const two = command === "C" ? c! : { x: d!.x + (2 / 3) * (c!.x - d!.x), y: d!.y + (2 / 3) * (c!.y - d!.y) }
      for (let i = 1; i <= 16; i++) {
        const t = i / 16
        const u = 1 - t
        points.push({
          x: u ** 3 * at.x + 3 * u * u * t * one.x + 3 * u * t * t * two.x + t ** 3 * d!.x,
          y: u ** 3 * at.y + 3 * u * u * t * one.y + 3 * u * t * t * two.y + t ** 3 * d!.y,
        })
      }
    } else points.push(...to)
    at = to.at(-1)!
  }
  return points
}

/** The layout's own route or the short curve; around the boxes where that would cross one. */
export function linkPath(scene: Scene, rects: Map<string, Rect>, link: Link): string {
  const route = scene.routes.get(link.id)
  const from = rects.get(link.source)!
  const to = rects.get(link.target)!
  if (link.plain) return curve(from, to)
  const direct = route ? spline(route) : curve(from, to)
  const obstacles = obstaclesOf(scene, link)
  if (!crosses(samples(direct), obstacles)) return direct
  return around(from, to, obstacles) ?? direct
}
