import {
  Handle,
  MarkerType,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useNodesState,
  useReactFlow,
  useReactFlowStoreApi,
  useViewport,
  useViewportStore,
  type Node,
  type NodeProps,
  type NodeTypes,
} from "@xyflow/react"
import "@xyflow/react/dist/style.css"
import { Maximize } from "lucide-react"
import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent,
  type Ref,
  type RefObject,
} from "react"
import { Button } from "@/components/ui/button"
import { boundsOf, type Rect } from "@/model/geometry"
import { isArrowKey, nextBox } from "@/model/nav"
import { AREA, groupBox, type Link } from "@/model/scene"
import { fitView, focusView, keepCentre, pinnedNames, reveal, revealIn, startView, type Size, type View } from "@/model/view"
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
  /** A newer scene is being laid out. */
  pending?: boolean
  /** Ids of the groups this scene shows open. */
  open?: string
  label: string
  nodes: CanvasNode[]
  nodeTypes: NodeTypes
  /** Arrows shown while no box is pointed at. */
  links: Link[]
  path: (link: Link) => string
  arrowsOf: (box: string) => Link[]
  selected: string | null
  /** The zoom below which the text of a box cannot be read, when a group is opened. */
  readable: number
  /** The view is never smaller than this; it then shows the beginning, or the picked box. */
  floor?: number
  /** Name and colour of the open areas, which stay at the top edge while their own head is off the screen. */
  heads?: Map<string, { name: string; hue: number }>
  /** Told whether any arrow is drawn. */
  onArrows?: (some: boolean) => void
  /** Box to move the keyboard focus to once it is on screen. */
  wanted?: string | null
  /** Filled with the function that shows the whole picture, for a `FitButton`. */
  fitRef?: Ref<() => void>
}

/** Stands beside the graph, so that it covers no box. */
export function FitButton({ fit }: { fit: RefObject<(() => void) | null> }) {
  return (
    <Button variant="outline" size="icon-lg" title="Fit the graph" aria-label="Fit the graph" onClick={() => fit.current?.()}>
      <Maximize />
    </Button>
  )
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

const areaOf = (nodes: CanvasNode[], box: CanvasNode) => nodes.find((n) => n.type === "area" && n !== box && inside(box.rect, n.rect))?.rect

const onScreen = (box: Rect, view: View, size: Size) =>
  box.x * view.zoom + view.x < size.width &&
  (box.x + box.width) * view.zoom + view.x > 0 &&
  box.y * view.zoom + view.y < size.height &&
  (box.y + box.height) * view.zoom + view.y > 0

interface Painted extends Size {
  key: string
  nodes: CanvasNode[]
}

/**
 * The view moves only when the reader opens a group or a phase, and then only as far as needed.
 * A panel or a window that changes its size keeps the centre and the zoom.
 */
function useView({ sceneKey, open, nodes, selected, readable, floor }: CanvasProps) {
  const width = useViewportStore((s) => s.width)
  const height = useViewportStore((s) => s.height)
  const { viewportStore } = useReactFlowStoreApi()
  const { setViewport, getViewport } = useReactFlow()
  const painted = useRef<Painted | null>(null)
  const [ready, setReady] = useState<string | null>(null)
  const latest = useRef({ nodes, selected, open })
  latest.current = { nodes, selected, open }
  // Where a running move ends; the viewport itself is still on the way there.
  const goal = useRef<{ view: View; until: number } | null>(null)
  const revealing = useRef(false)

  const current = useCallback(
    (): View => (goal.current && performance.now() < goal.current.until ? goal.current.view : getViewport()),
    [getViewport],
  )
  const move = useCallback(
    (view: View, animate = true) => {
      const still = !animate || matchMedia("(prefers-reduced-motion: reduce)").matches
      goal.current = { view, until: performance.now() + (still ? 0 : MOVE_MS) }
      void setViewport(view, { duration: still ? 0 : MOVE_MS })
    },
    [setViewport],
  )

  /** All of the picture, or what of it can be read. */
  const whole = useCallback(
    (boxes: CanvasNode[], size: Size) => {
      const rects = boxes.map((n) => n.rect)
      if (floor === undefined) return fitView(boundsOf(rects), size)
      return startView(rects, boxes.findIndex((n) => n.id === latest.current.selected), size, floor)
    },
    [floor],
  )

  /** An opened box with its neighbours, at a readable size. */
  const opening = useCallback(
    (boxes: CanvasNode[], box: CanvasNode, size: Size) => {
      // Boxes inside the opened one, or around it, are no neighbours of it.
      const seen = boxes.filter((n) => n === box || (!inside(n.rect, box.rect) && !inside(box.rect, n.rect)))
      const keep = boxes.find((n) => n.id === latest.current.selected && inside(n.rect, box.rect))?.rect
      return focusView(seen.map((n) => n.rect), seen.indexOf(box), size, readable, keep)
    },
    [readable],
  )

  const step = useCallback(
    (was: Painted, boxes: CanvasNode[], size: Size): View => {
      if (floor !== undefined) return whole(boxes, size)
      const areas = boxes.filter((n) => n.type === "area")
      const opened = areas.filter((a) => !was.nodes.some((n) => n.id === a.id && n.type === "area"))
      if (opened.length > 1) return whole(boxes, size)
      const box = opened[0]
      if (box) return opening(boxes, box, size)
      // A group was closed: what the reader looked at stays where it was.
      const from = keepCentre(current(), was, size)
      const same = was.nodes.filter((n) => boxes.some((m) => m.id === n.id))
      const closed = same.filter((n) => n.type === "area" && boxes.some((m) => m.id === n.id && m.type !== "area"))
      const anchor = closed.find((n) => onScreen(n.rect, from, size)) ?? closed[0] ?? same[0]
      if (!anchor) return whole(boxes, size)
      const now = boxes.find((n) => n.id === anchor.id)!
      const view = { zoom: from.zoom, x: from.x + (anchor.rect.x - now.rect.x) * from.zoom, y: from.y + (anchor.rect.y - now.rect.y) * from.zoom }
      // What was closed is brought back where the reader was far inside it.
      const seen = closed.length ? reveal(view, now.rect, size) : view
      return boxes.some((n) => onScreen(n.rect, seen, size)) ? seen : whole(boxes, size)
    },
    [floor, whole, opening, current],
  )

  // A picked box is brought into view; the size is read after the panel it opens has taken its place.
  useLayoutEffect(() => {
    if (selected === null || !painted.current) return
    revealing.current = true
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        revealing.current = false
        const was = painted.current!
        const { width, height } = viewportStore.getState()
        const size = { width, height }
        const view = keepCentre(current(), was, size)
        painted.current = { ...was, width, height }
        const box = latest.current.nodes.find((n) => n.id === selected)
        move(box ? revealIn(view, box.rect, areaOf(latest.current.nodes, box), size) : view)
      })
    })
    return () => {
      cancelAnimationFrame(frame)
      revealing.current = false
    }
  }, [selected, viewportStore, current, move])

  // Positions change only with the scene, so hovering does not move the view.
  useEffect(() => {
    if (!width || !height) return
    const size = { width, height }
    const boxes = latest.current.nodes
    const was = painted.current
    if (!was) {
      // A picture that starts with open groups starts at the last one opened.
      const last = latest.current.open?.split(",").at(-1)
      const area = last ? boxes.find((n) => n.type === "area" && n.id === groupBox(last)) : undefined
      const view = area ? opening(boxes, area, size) : whole(boxes, size)
      const box = boxes.find((n) => n.id === latest.current.selected)
      move(box ? revealIn(view, box.rect, areaOf(boxes, box), size) : view, false)
    } else if (was.key !== sceneKey) {
      move(step(was, boxes, size))
    } else if (revealing.current) {
      return
    } else if (was.width !== width || was.height !== height) {
      move(keepCentre(current(), was, size), false)
    }
    painted.current = { key: sceneKey, nodes: boxes, width, height }
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => setReady(sceneKey))
    })
    return () => cancelAnimationFrame(frame)
  }, [sceneKey, width, height, whole, opening, step, current, move])

  const fit = useCallback(() => {
    if (width && height) move(whole(latest.current.nodes, { width, height }))
  }, [width, height, whole, move])

  /** Keeps a box that the keyboard reaches on screen. */
  const show = useCallback(
    (id: string) => {
      const box = latest.current.nodes.find((n) => n.id === id)
      if (!box || !width || !height) return
      const from = current()
      // Of an open area only its head takes the focus.
      const view =
        box.type === "area"
          ? reveal(from, { ...box.rect, height: AREA.head }, { width, height })
          : revealIn(from, box.rect, areaOf(latest.current.nodes, box), { width, height })
      if (view.x !== from.x || view.y !== from.y) move(view)
    },
    [width, height, current, move],
  )

  return { ready, fit, show }
}

function PinnedNames({ nodes, heads }: { nodes: CanvasNode[]; heads: NonNullable<CanvasProps["heads"]> }) {
  const view = useViewport()
  const width = useViewportStore((s) => s.width)
  const height = useViewportStore((s) => s.height)
  return pinnedNames(
    nodes.filter((n) => n.type === "area"),
    view,
    { width, height },
  ).map(({ id, left, width }) => (
    <p
      key={id}
      aria-hidden
      data-testid="pinned-name"
      data-hue={heads.get(id)?.hue}
      className="hue-head pointer-events-none absolute top-0 z-[4] flex min-h-9 items-center border-b px-3 text-sm leading-5 font-bold [overflow-wrap:anywhere]"
      style={{ left, width }}
    >
      {heads.get(id)?.name}
    </p>
  ))
}

function Flow(props: CanvasProps) {
  const { sceneKey, pending, open, label, nodes, nodeTypes, links, path, arrowsOf, selected, wanted, floor, heads, onArrows } = props
  const [hover, setHover] = useState<string | null>(null)
  const [focus, setFocus] = useState<string | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const { ready, fit, show } = useView(props)
  useImperativeHandle(props.fitRef, () => fit, [fit])
  const placing = useRef(false)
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

  useEffect(() => {
    if (!wanted || ready !== sceneKey) return
    const held = document.activeElement
    if (held && held !== document.body && !root.current?.contains(held)) return
    // The step that asked for this focus has placed the view already.
    placing.current = true
    root.current?.querySelector<HTMLElement>(`[data-box="${CSS.escape(wanted)}"]`)?.focus({ preventScroll: true })
    placing.current = false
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
      data-pending={pending || undefined}
      data-open={open}
      className="relative size-full"
      onKeyDown={onKeyDown}
      onPointerOver={(e) => e.pointerType === "mouse" && setHover(boxOfEvent(e.target))}
      onPointerLeave={() => setHover(null)}
      onFocus={(e) => {
        const box = e.target.matches(":focus-visible") ? boxOfEvent(e.target) : null
        setFocus(box)
        if (box !== null && !placing.current) show(box)
      }}
      onBlur={() => setFocus(null)}
    >
      <ReactFlow
        nodes={live}
        onNodesChange={onNodesChange}
        edges={edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        minZoom={floor ?? MIN_ZOOM}
        maxZoom={2}
        nodesDraggable={false}
        nodesConnectable={false}
        nodesFocusable={false}
        edgesFocusable={false}
        elementsSelectable={false}
        disableKeyboardA11y
        // A focused box must not scroll the pane away from its transform.
        onScroll={(e) => e.currentTarget.scrollTo(0, 0)}
      />
      {heads && <PinnedNames nodes={nodes} heads={heads} />}
    </div>
  )
}
