import { around, crosses } from "./around"
import { curve, spline } from "./curve"
import { inside, type Point, type Rect } from "./geometry"
import { layoutGraph, linkId, type Layout, type LayoutInput } from "./layout"
import { columnsFor, pack } from "./pack"
import type { GroupNode, PhaseNode, Place, Tree } from "./tree"
import { PEEK, READABLE_ZOOM } from "./view"

/** All boxes of a kind are of one size: a name takes up to two lines. */
export const GROUP_SIZE = { width: 296, height: 164 }
export const PHASE_SIZE = { width: 232, height: 132 }
/** Under its title bar (`head`) an open group leaves the same distance as at its sides. */
export const AREA = { pad: 20, head: 72, header: 92, minWidth: 320 }
/** A group of more phases is drawn in rows, and arrows only for the box that is picked. */
export const ROWS_OVER = 40
const GROUP_GAP = 64

export const groupBox = (group: string) => `g:${group}`
export const phaseBox = (phase: string) => `p:${phase}`

export interface Box {
  id: string
  /** A closed group, an open group, or a phase inside one. */
  kind: "group" | "area" | "phase"
  rect: Rect
  group: GroupNode
  phase?: PhaseNode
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
  for (const group of tree.groups) {
    for (const phase of group.phases) {
      for (const item of phase.items) {
        const to = tree.place.get(item.key)!
        for (const dep of new Set(item.dependsOn)) {
          const from = tree.place.get(dep)
          const pair = from && ends(from, to)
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

/** The phases of the large groups; no way around so many boxes is worked out for their arrows. */
const crowdedPhases = (tree: Tree) => new Set(largeGroups(tree).flatMap((g) => g.phases.map((p) => phaseBox(p.name))))

/**
 * One arrow per direction between groups, and the arrows within each open group; within a large one
 * only when all are asked for, and then plain.
 */
export function restLinks(tree: Tree, open: Set<string>, all = false): Link[] {
  const ids = new Set(largeGroups(tree).map((g) => g.id))
  const crowded = crowdedPhases(tree)
  const links = aggregate(tree, (from, to) => {
    if (from.group !== to.group) return [groupBox(from.group), groupBox(to.group)]
    if (!open.has(from.group) || (!all && ids.has(from.group)) || from.phase === to.phase) return null
    return [phaseBox(from.phase), phaseBox(to.phase)]
  })
  return links.map((link) => (crowded.has(link.source) ? { ...link, plain: true } : link))
}

/** All arrows of one box; those into a closed group are one. */
export function linksOf(tree: Tree, open: Set<string>, box: string): Link[] {
  if (box.startsWith("g:")) return restLinks(tree, open).filter((l) => l.source === box || l.target === box)
  const boxOf = (place: Place) => (open.has(place.group) ? phaseBox(place.phase) : groupBox(place.group))
  const crowded = crowdedPhases(tree)
  return aggregate(tree, (from, to) => {
    const source = boxOf(from)
    const target = boxOf(to)
    return source !== target && (source === box || target === box) ? [source, target] : null
  }).map((link) => (crowded.has(link.source) || crowded.has(link.target) ? { ...link, plain: true } : link))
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
): Promise<Scene> {
  const links = restLinks(tree, open)
  // An open group leaves room beside it for a part of the next one, at a readable size.
  const maxWidth = (view.width - beside - PEEK - 40) / READABLE_ZOOM - GROUP_GAP - 2 * AREA.pad
  const inner = new Map<string, Layout>()
  for (const group of tree.groups) {
    if (!open.has(group.id)) continue
    if (obsolete()) throw new Error("a newer picture was asked for")
    const ids = new Set(group.phases.map((p) => phaseBox(p.name)))
    inner.set(
      group.id,
      await layout({
        nodes: group.phases.map((p) => ({ id: phaseBox(p.name), ...PHASE_SIZE })),
        edges: links.filter((l) => ids.has(l.source) && ids.has(l.target)).map(({ source, target }) => ({ source, target })),
        aspect: view.width / Math.max(1, view.height),
        maxWidth,
      }),
    )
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
    for (const phase of group.phases) {
      const position = content.positions.get(phaseBox(phase.name))!
      boxes.push({ id: phaseBox(phase.name), kind: "phase", rect: { ...shift(position), ...PHASE_SIZE }, group, phase })
    }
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
