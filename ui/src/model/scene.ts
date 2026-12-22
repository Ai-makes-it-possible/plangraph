import { curve, spline } from "./curve"
import type { Point, Rect } from "./geometry"
import { layoutGraph, linkId, type Layout, type LayoutInput } from "./layout"
import { columnsFor, pack } from "./pack"
import type { GroupNode, PhaseNode, Place, Tree } from "./tree"

export const GROUP_SIZE = { width: 296, height: 136 }
export const PHASE_SIZE = { width: 216, height: 104 }
export const AREA = { pad: 20, header: 52, minWidth: 300 }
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

/** One arrow per direction between groups, and the arrows within each open group. */
export function restLinks(tree: Tree, open: Set<string>): Link[] {
  return aggregate(tree, (from, to) => {
    if (from.group !== to.group) return [groupBox(from.group), groupBox(to.group)]
    if (!open.has(from.group) || from.phase === to.phase) return null
    return [phaseBox(from.phase), phaseBox(to.phase)]
  })
}

/** All arrows of one box; those into a closed group are one. */
export function linksOf(tree: Tree, open: Set<string>, box: string): Link[] {
  if (box.startsWith("g:")) return restLinks(tree, open).filter((l) => l.source === box || l.target === box)
  const boxOf = (place: Place) => (open.has(place.group) ? phaseBox(place.phase) : groupBox(place.group))
  return aggregate(tree, (from, to) => {
    const source = boxOf(from)
    const target = boxOf(to)
    return source !== target && (source === box || target === box) ? [source, target] : null
  })
}

export async function composeScene(
  tree: Tree,
  open: Set<string>,
  view: { width: number; height: number },
  layout: (input: LayoutInput) => Promise<Layout> = (input) => layoutGraph(() => Promise.reject(new Error("no engine")), input),
): Promise<Scene> {
  const links = restLinks(tree, open)
  const inner = new Map<string, Layout>()
  await Promise.all(
    tree.groups
      .filter((g) => open.has(g.id))
      .map(async (group) => {
        const ids = new Set(group.phases.map((p) => phaseBox(p.name)))
        inner.set(
          group.id,
          await layout({
            nodes: group.phases.map((p) => ({ id: phaseBox(p.name), ...PHASE_SIZE })),
            edges: links.filter((l) => ids.has(l.source) && ids.has(l.target)),
            aspect: view.width / Math.max(1, view.height),
          }),
        )
      }),
  )
  const sizes = tree.groups.map((group) => {
    const content = inner.get(group.id)
    return content
      ? { id: group.id, width: Math.max(AREA.minWidth, content.width + 2 * AREA.pad), height: content.height + AREA.header + AREA.pad }
      : { id: group.id, ...GROUP_SIZE }
  })
  // From the closed size, so that opening a group does not change the columns.
  const packed = pack(sizes, columnsFor(tree.groups.length, GROUP_SIZE, view, GROUP_GAP), GROUP_GAP)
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

export function linkPath(scene: Scene, rects: Map<string, Rect>, link: Link): string {
  const route = scene.routes.get(link.id)
  if (route) return spline(route)
  return curve(rects.get(link.source)!, rects.get(link.target)!)
}
