import {
  ControlButton,
  Controls,
  Handle,
  MarkerType,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useNodesState,
  useReactFlow,
  useViewportStore,
  type Node,
  type NodeProps,
  type NodeTypes,
} from "@xyflow/react"
import "@xyflow/react/dist/style.css"
import { Maximize } from "lucide-react"
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentType, type KeyboardEvent } from "react"
import type { Rect } from "@/model/geometry"
import { isArrowKey, nextBox } from "@/model/nav"
import type { Link } from "@/model/scene"
import { focusView } from "@/model/view"
import { FlowEdge, TONE, type FlowEdgeType } from "./FlowEdge"

const MIN_ZOOM = 0.05
const MOVE_MS = 220

export interface CanvasNode {
  id: string
  type: string
  rect: Rect
  data: Record<string, unknown>
}

type BoxNode = Node<{ content: Record<string, unknown>; dim: boolean }>

export type BoxView = ComponentType<{ id: string; data: Record<string, unknown> }>

// Arrows carry their own path; the handles only let React Flow draw them.
function wrap(View: BoxView) {
  return function BoxNodeView({ id, data }: NodeProps<BoxNode>) {
    return (
      <div className={`box size-full ${data.dim ? "box-dim" : ""}`}>
        <Handle type="target" position={Position.Left} isConnectable={false} className="opacity-0!" />
        <View id={id} data={data.content} />
        <Handle type="source" position={Position.Right} isConnectable={false} className="opacity-0!" />
      </div>
    )
  }
}

export function nodeTypesOf(views: Record<string, BoxView>): NodeTypes {
  return Object.fromEntries(Object.entries(views).map(([type, view]) => [type, wrap(view)]))
}

const edgeTypes = { flow: FlowEdge }

export interface CanvasProps {
  /** Changes whenever other boxes or positions are shown. */
  sceneKey: string
  label: string
  nodes: CanvasNode[]
  nodeTypes: NodeTypes
  /** Arrows shown while no box is pointed at. */
  links: Link[]
  path: (link: Link) => string
  arrowsOf: (box: string) => Link[]
  selected: string | null
  /** The box to show when the whole would be too small to read. */
  focusBox: string | null
  /** The zoom below which the text of a box cannot be read. */
  readable: number
  /** Told whether any arrow is drawn. */
  onArrows?: (some: boolean) => void
  /** Box to move the keyboard focus to once it is on screen. */
  wanted?: string | null
}

export function Canvas(props: CanvasProps) {
  return (
    <ReactFlowProvider>
      <Flow {...props} />
    </ReactFlowProvider>
  )
}

const inside = (box: Rect, outer: Rect) =>
  box.x >= outer.x && box.y >= outer.y && box.x + box.width <= outer.x + outer.width && box.y + box.height <= outer.y + outer.height

function Flow({ sceneKey, label, nodes, nodeTypes, links, path, arrowsOf, selected, focusBox, wanted, readable, onArrows }: CanvasProps) {
  const chosen = useRef(selected)
  chosen.current = selected
  const [hover, setHover] = useState<string | null>(null)
  const [focus, setFocus] = useState<string | null>(null)
  const [ready, setReady] = useState<string | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const width = useViewportStore((s) => s.width)
  const height = useViewportStore((s) => s.height)
  const { setViewport } = useReactFlow()
  const moved = useRef(false)

  const present = useMemo(() => new Set(nodes.map((n) => n.id)), [nodes])
  const active = [hover, focus, selected].find((id) => id !== null && present.has(id)) ?? null
  const shown = useMemo(() => (active === null ? [] : arrowsOf(active)), [active, arrowsOf])

  const connected = useMemo(() => {
    if (active === null) return null
    const ids = new Set([active, ...shown.flatMap((l) => [l.source, l.target])])
    // An area stays clear while a box inside it is connected.
    for (const area of nodes.filter((n) => n.type === "area")) {
      if (nodes.some((n) => ids.has(n.id) && inside(n.rect, area.rect))) ids.add(area.id)
    }
    return ids
  }, [active, shown, nodes])

  const flowNodes = useMemo(
    () =>
      nodes.map(
        (n): BoxNode => ({
          id: n.id,
          type: n.type,
          position: { x: n.rect.x, y: n.rect.y },
          width: n.rect.width,
          height: n.rect.height,
          zIndex: n.type === "area" ? 0 : 2,
          data: { content: n.data, dim: connected !== null && !connected.has(n.id) },
        }),
      ),
    [nodes, connected],
  )
  const [live, setLive, onNodesChange] = useNodesState<BoxNode>([])
  useLayoutEffect(() => {
    setLive((old) => {
      const before = new Map(old.map((n) => [n.id, n]))
      return flowNodes.map((n) => {
        const was = before.get(n.id)
        return was && was.width === n.width && was.height === n.height && was.type === n.type ? { ...was, ...n } : n
      })
    })
  }, [flowNodes, setLive])

  const edges = useMemo(() => {
    // Arrows within a group are weighed among themselves, apart from the far heavier ones between groups.
    const within = (l: Link) => !l.source.startsWith("g:") && !l.target.startsWith("g:")
    const all = [...links, ...shown]
    const max = [false, true].map((inner) => Math.max(1, ...all.filter((l) => within(l) === inner).map((l) => l.count)))
    const edge = (link: Link, tone: keyof typeof TONE): FlowEdgeType => {
      // Squared, so that the few heavy arrows stand out and the many light ones stay faint.
      const heaviest = max[Number(within(link))]!
      const weight = heaviest > 1 ? (Math.log(link.count) / Math.log(heaviest)) ** 2 : 0.6
      const { color, opacity, gain } = TONE[tone]
      return {
        id: `${tone === "active" ? "a" : "r"}${link.id}`,
        source: link.source,
        target: link.target,
        type: "flow",
        // Over the ground of an open group and behind every box.
        zIndex: 1,
        data: { path: path(link), width: 1.2 + 4 * weight, opacity: opacity + gain * weight, tone, count: link.count },
        // The head is faded with its line.
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: tone === "active" ? color : `color-mix(in srgb, ${color} ${Math.round((opacity + gain * weight) * 100)}%, transparent)`,
          markerUnits: "userSpaceOnUse",
          width: 14,
          height: 14,
        },
      }
    }
    const own = new Set(shown.map((l) => l.id))
    return [
      ...links.filter((l) => !own.has(l.id)).map((l) => edge(l, active === null ? "rest" : "faded")),
      ...shown.map((l) => edge(l, "active")),
    ]
  }, [links, shown, active, path])

  const some = edges.length > 0
  useEffect(() => onArrows?.(some), [some, onArrows])

  const fit = useCallback(
    (focus: string | null) => {
      if (!width || !height || !nodes.length) return
      const opened = nodes.find((n) => n.id === focus)
      // Boxes inside the opened one, or around it, are no neighbours of it.
      const seen = nodes.filter((n) => n === opened || !opened || (!inside(n.rect, opened.rect) && !inside(opened.rect, n.rect)))
      // The selected box inside the opened one stays in view.
      const keep = nodes.find((n) => n.id === chosen.current && opened && inside(n.rect, opened.rect))?.rect
      const next = focusView(seen.map((n) => n.rect), opened ? seen.indexOf(opened) : -1, { width, height }, readable, keep)
      const still = matchMedia("(prefers-reduced-motion: reduce)").matches
      void setViewport(next, { duration: moved.current && !still ? MOVE_MS : 0 })
      moved.current = true
    },
    [width, height, nodes, readable, setViewport],
  )

  // Positions change only with the scene, so hovering does not refit.
  const latest = useRef(() => {})
  latest.current = () => fit(focusBox)
  useEffect(() => {
    if (!width || !height) return
    latest.current()
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => setReady(sceneKey))
    })
    return () => cancelAnimationFrame(frame)
  }, [sceneKey, width, height])

  useEffect(() => {
    if (!wanted || ready !== sceneKey) return
    const held = document.activeElement
    if (held && held !== document.body && !root.current?.contains(held)) return
    root.current?.querySelector<HTMLElement>(`[data-box="${CSS.escape(wanted)}"]`)?.focus({ preventScroll: true })
  }, [wanted, ready, sceneKey])

  const onKeyDown = (event: KeyboardEvent) => {
    const from = (event.target as HTMLElement).getAttribute("data-box")
    if (!isArrowKey(event.key) || from === null || !root.current) return
    const elements = [...root.current.querySelectorAll<HTMLElement>("[data-box]")]
    const rects = elements.map((el) => {
      const r = el.getBoundingClientRect()
      return { id: el.dataset.box!, x: r.x, y: r.y, width: r.width, height: r.height }
    })
    event.preventDefault()
    const to = nextBox(rects, from, event.key)
    elements.find((el) => el.dataset.box === to)?.focus({ preventScroll: true })
  }

  const boxOfEvent = (target: EventTarget) => (target as HTMLElement).closest("[data-box]")?.getAttribute("data-box") ?? null

  return (
    <div
      ref={root}
      role="group"
      aria-label={label}
      data-testid="graph"
      data-ready={ready ?? undefined}
      data-scene={sceneKey}
      className="size-full"
      onKeyDown={onKeyDown}
      onPointerOver={(e) => e.pointerType === "mouse" && setHover(boxOfEvent(e.target))}
      onPointerLeave={() => setHover(null)}
      onFocus={(e) => setFocus(e.target.matches(":focus-visible") ? boxOfEvent(e.target) : null)}
      onBlur={() => setFocus(null)}
    >
      <ReactFlow
        nodes={live}
        onNodesChange={onNodesChange}
        edges={edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        minZoom={MIN_ZOOM}
        maxZoom={2}
        nodesDraggable={false}
        nodesConnectable={false}
        nodesFocusable={false}
        edgesFocusable={false}
        elementsSelectable={false}
        disableKeyboardA11y
        // A focused box must not scroll the pane away from its transform.
        onScroll={(e) => e.currentTarget.scrollTo(0, 0)}
      >
        <Controls showInteractive={false} showFitView={false} showZoom={false} position="top-right">
          <ControlButton onClick={() => fit(null)} title="Fit the graph" aria-label="Fit the graph">
            <Maximize />
          </ControlButton>
        </Controls>
      </ReactFlow>
    </div>
  )
}
