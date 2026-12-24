import {
  Handle,
  MarkerType,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useNodesState,
  useViewport,
  useViewportStore,
  type Node,
  type NodeProps,
  type NodeTypes,
} from "@xyflow/react"
import "@xyflow/react/dist/style.css"
import { Maximize } from "lucide-react"
import {
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type KeyboardEvent,
  type PointerEvent,
  type Ref,
  type RefObject,
} from "react"
import { Button } from "@/components/ui/button"
import { inside } from "@/model/geometry"
import { isArrowKey, nextBox } from "@/model/nav"
import { type Link } from "@/model/scene"
import { pinnedNames } from "@/model/view"
import { FlowEdge, TONE, type FlowEdgeType } from "./FlowEdge"
import { useView, type CanvasNode } from "./useView"

export type { CanvasNode }

const MIN_ZOOM = 0.05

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
  /** Ids of the groups this scene shows open, the one opened last at the end. */
  open?: string[]
  /** The address the page stands at; told apart from the address bar while the page catches up. */
  address?: string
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
  /** Box to move the keyboard focus to once it is on screen; a new object asks anew. */
  wanted?: { box: string } | null
  /** The card of the search result chosen last; a new object asks the view for it anew. */
  picked?: { box: string } | null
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

function PinnedNames({ nodes, heads }: { nodes: CanvasNode[]; heads: NonNullable<CanvasProps["heads"]> }) {
  const view = useViewport()
  const width = useViewportStore((s) => s.width)
  const height = useViewportStore((s) => s.height)
  return pinnedNames(
    nodes.filter((n) => n.type === "area"),
    view,
    { width, height },
  ).map(({ id, left, top, width }) => (
    <p
      key={id}
      aria-hidden
      data-testid="pinned-name"
      data-hue={heads.get(id)?.hue}
      // As high as `PINNED`, which the places of the bars count on.
      className="hue-head pointer-events-none absolute z-[4] flex h-9 items-center border-b px-3 text-sm leading-4 font-bold"
      style={{ left, top, width }}
    >
      <span className="line-clamp-2 [overflow-wrap:anywhere]">{heads.get(id)?.name}</span>
    </p>
  ))
}

function Flow(props: CanvasProps) {
  const { sceneKey, pending, open, address, label, nodes, nodeTypes, links, path, arrowsOf, selected, wanted, floor, heads, onArrows } = props
  const [hover, setHover] = useState<string | null>(null)
  const [focus, setFocus] = useState<string | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const { ready, fit, show, showReturned, takeOver, ask } = useView(props)
  useImperativeHandle(props.fitRef, () => fit, [fit])
  const placing = useRef(false)
  const present = useMemo(() => new Set(nodes.map((n) => n.id)), [nodes])
  const active = [hover, focus, selected].find((id) => id !== null && present.has(id)) ?? null
  const shown = useMemo(() => (active === null ? [] : arrowsOf(active)), [active, arrowsOf])

  const connected = useMemo(() => {
    if (active === null) return null
    const ids = new Set([active, ...shown.flatMap((l) => [l.source, l.target])])
    // An open group shows what it holds.
    const opened = nodes.find((n) => n.id === active && n.type === "area")
    if (opened) for (const n of nodes) if (inside(n.rect, opened.rect)) ids.add(n.id)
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

  const returned = useRef<{ box: string } | null>(null)
  useEffect(() => {
    if (!wanted || ready !== sceneKey) return
    // A phase gets the focus back once its panel is gone, and only once.
    const back = !wanted.box.startsWith("g:")
    if (back && (selected !== null || returned.current === wanted)) return
    const held = document.activeElement
    if (held && held !== document.body && !root.current?.contains(held)) return
    // A group's head does not take the focus back from a box the reader has moved on to.
    if (!back && held?.hasAttribute("data-box") && held.getAttribute("data-box") !== wanted.box) return
    const box = root.current?.querySelector<HTMLElement>(`[data-box="${CSS.escape(wanted.box)}"]`)
    if (!box) return
    // The view is placed by the step that opened a group, or below.
    placing.current = true
    box.focus({ preventScroll: true })
    placing.current = false
    if (!back) return
    returned.current = wanted
    if (box.matches(":focus-visible")) showReturned(wanted.box)
  }, [wanted, ready, sceneKey, selected, showReturned])

  const onKeyDown = (event: KeyboardEvent) => {
    // The last input wins: after any key a resting mouse waits until it moves again.
    setHover(null)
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

  // A box that slides or is painted under a resting mouse sends `pointerover`, so that event picks
  // nothing: it only drops the held box once another one lies there.
  const onPointerOver = (event: PointerEvent) => {
    if (event.pointerType !== "mouse") return
    const box = boxOfEvent(event.target)
    setHover((held) => (box === held ? held : null))
  }
  // Where the mouse was at its last move.
  const pointer = useRef("")
  const onPointerMove = (event: PointerEvent) => {
    const at = `${event.screenX},${event.screenY}`
    if (event.pointerType !== "mouse" || at === pointer.current) return
    pointer.current = at
    setHover(boxOfEvent(event.target))
  }

  return (
    <div
      ref={root}
      role="group"
      aria-label={label}
      data-testid="graph"
      data-ready={ready ?? undefined}
      data-scene={sceneKey}
      data-address={address}
      data-pending={pending || undefined}
      data-open={open?.join(",")}
      className="relative size-full"
      onKeyDown={onKeyDown}
      onClick={(e) => {
        const box = boxOfEvent(e.target)
        if (nodes.some((n) => n.id === box && n.type === "fold" && !n.data.unfolded)) ask(box!)
      }}
      onPointerOver={onPointerOver}
      onPointerMove={onPointerMove}
      onPointerLeave={() => {
        setHover(null)
        // Coming back to the same point is a move again.
        pointer.current = ""
      }}
      onFocus={(e) => {
        const box = e.target.matches(":focus-visible") ? boxOfEvent(e.target) : null
        setFocus(box)
        // A key that brings the focus in from outside never reaches the key handler.
        if (box !== null) setHover(null)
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
        // Only a move by the reader comes with its event.
        onMove={(event) => event && takeOver()}
        // A focused box must not scroll the pane away from its transform.
        onScroll={(e) => e.currentTarget.scrollTo(0, 0)}
      />
      {heads && <PinnedNames nodes={nodes} heads={heads} />}
    </div>
  )
}
