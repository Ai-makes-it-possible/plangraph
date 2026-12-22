import type { ElkExtendedEdge, ElkNode } from "elkjs/lib/elk-api.js"
import type { Point } from "./geometry"

export type Engine = (graph: ElkNode) => Promise<ElkNode>

export const linkId = (source: string, target: string) => JSON.stringify([source, target])

export interface LayoutInput {
  /** In the order unlinked nodes should appear. */
  nodes: { id: string; width: number; height: number }[]
  edges: { source: string; target: string }[]
  /** Width / height of the space the result has to fit into. */
  aspect: number
  /** Fold long chains, so that they stay readable. */
  wrap?: boolean
  /** The result is not wider than this, unless one node is. */
  maxWidth?: number
}

export interface Layout {
  /** Top left corners; the result starts at 0,0. */
  positions: Map<string, Point>
  /** By `linkId`. */
  routes: Map<string, Point[]>
  width: number
  height: number
}

const GAP = 28
/** Chains longer than this are folded. */
const LONG_CHAIN = 12

/** Number of nodes on the longest path; an edge that closes a cycle is not followed. */
export function chainLength(edges: { source: string; target: string }[]): number {
  const next = new Map<string, string[]>()
  for (const { source, target } of edges) next.set(source, [...(next.get(source) ?? []), target])
  const known = new Map<string, number>()
  const walking = new Set<string>()
  const from = (id: string): number => {
    const hit = known.get(id)
    if (hit !== undefined) return hit
    if (walking.has(id)) return 0
    walking.add(id)
    const length = 1 + Math.max(0, ...(next.get(id) ?? []).map(from))
    walking.delete(id)
    known.set(id, length)
    return length
  }
  return Math.max(0, ...[...next.keys()].map(from))
}

/** Linked nodes in layers from left to right; the others in a grid below or beside. */
export async function layoutGraph(engine: Engine, { nodes, edges, aspect, wrap, maxWidth = Infinity }: LayoutInput): Promise<Layout> {
  const linked = new Set(edges.flatMap((e) => [e.source, e.target]))
  const positions = new Map<string, Point>()
  const routes = new Map<string, Point[]>()
  const size = new Map(nodes.map((n) => [n.id, n]))
  let graph = { width: 0, height: 0 }

  if (edges.length) {
    const root = await engine({
      id: "root",
      layoutOptions: {
        "elk.algorithm": "layered",
        "elk.direction": "RIGHT",
        "elk.edgeRouting": "SPLINES",
        "elk.padding": "[top=0,left=0,bottom=0,right=0]",
        "elk.aspectRatio": String(aspect),
        "elk.spacing.nodeNode": String(GAP),
        "elk.spacing.componentComponent": String(GAP * 2),
        "elk.layered.spacing.nodeNodeBetweenLayers": "56",
        "elk.layered.nodePlacement.strategy": "LINEAR_SEGMENTS",
        "elk.layered.considerModelOrder.strategy": "NODES_AND_EDGES",
        "elk.layered.thoroughness": nodes.length > 60 ? "1" : "3",
        ...(wrap
          ? {
              // Bounds the height of a layer and folds long chains, so that the boxes stay large.
              "elk.layered.layering.strategy": "COFFMAN_GRAHAM",
              "elk.layered.layering.coffmanGraham.layerBound": String(Math.max(3, Math.ceil(Math.sqrt(nodes.length / aspect) * 1.6))),
              ...(chainLength(edges) > LONG_CHAIN
                ? { "elk.layered.wrapping.strategy": "MULTI_EDGE", "elk.layered.wrapping.additionalEdgeSpacing": "24" }
                : {}),
            }
          : {}),
      },
      children: nodes.filter((n) => linked.has(n.id)).map(({ id, width, height }) => ({ id, width, height })),
      edges: edges.map((e) => ({ id: linkId(e.source, e.target), sources: [e.source], targets: [e.target] })),
    })
    for (const child of root.children ?? []) positions.set(child.id, { x: child.x ?? 0, y: child.y ?? 0 })
    for (const edge of (root.edges ?? []) as ElkExtendedEdge[]) {
      const section = edge.sections?.[0]
      if (section) routes.set(edge.id, [section.startPoint, ...(section.bendPoints ?? []), section.endPoint])
    }
    const points = [
      ...[...positions].flatMap(([id, p]) => [p, { x: p.x + size.get(id)!.width, y: p.y + size.get(id)!.height }]),
      ...[...routes.values()].flat(),
    ]
    const left = Math.min(...points.map((p) => p.x))
    const top = Math.min(...points.map((p) => p.y))
    graph = { width: Math.max(...points.map((p) => p.x)) - left, height: Math.max(...points.map((p) => p.y)) - top }
    for (const [id, p] of positions) positions.set(id, { x: p.x - left, y: p.y - top })
    for (const [id, route] of routes) routes.set(id, route.map((p) => ({ x: p.x - left, y: p.y - top })))
  }

  let loose = nodes.filter((n) => !linked.has(n.id))
  if (graph.width > maxWidth) {
    // Too wide to read: all go into the grid, the linked ones first and in the order of their layers.
    const at = (id: string) => positions.get(id)!
    const inLayers = nodes.filter((n) => linked.has(n.id)).sort((a, b) => at(a.id).x - at(b.id).x || at(a.id).y - at(b.id).y)
    loose = [...inLayers, ...loose]
    positions.clear()
    routes.clear()
    graph = { width: 0, height: 0 }
  }
  if (!loose.length) return { positions, routes, ...graph }
  const cell = { width: Math.max(...loose.map((n) => n.width)), height: Math.max(...loose.map((n) => n.height)) }
  const between = positions.size ? GAP * 2 : 0
  let best = { zoom: 0, columns: 1, beside: false, width: 0, height: 0 }
  for (let columns = 1; columns <= loose.length; columns++) {
    const gridW = columns * (cell.width + GAP) - GAP
    const gridH = Math.ceil(loose.length / columns) * (cell.height + GAP) - GAP
    for (const beside of positions.size ? [false, true] : [false]) {
      const width = beside ? graph.width + between + gridW : Math.max(graph.width, gridW)
      const height = beside ? Math.max(graph.height, gridH) : graph.height + between + gridH
      // One column below is the last resort; nothing else may pass the limit.
      if ((columns > 1 || beside) && width > maxWidth) continue
      const zoom = Math.min(aspect / width, 1 / height)
      if (zoom > best.zoom) best = { zoom, columns, beside, width, height }
    }
  }
  const left = best.beside ? graph.width + between : 0
  const top = best.beside ? 0 : graph.height + between
  loose.forEach((node, i) =>
    positions.set(node.id, {
      x: left + (i % best.columns) * (cell.width + GAP),
      y: top + Math.floor(i / best.columns) * (cell.height + GAP),
    }),
  )
  return { positions, routes, width: best.width, height: best.height }
}
