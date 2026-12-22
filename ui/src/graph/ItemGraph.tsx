import { Hand } from "lucide-react"
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import type { Item } from "@/data/plan"
import { spline, curve } from "@/model/curve"
import { waitsForOwner } from "@/model/counts"
import { layoutJob, workerEngine } from "@/model/engine"
import { ITEM_SIZE, itemView } from "@/model/items"
import { layoutGraph, type Layout } from "@/model/layout"
import { Recent } from "@/model/recent"
import type { Link } from "@/model/scene"
import { READABLE_ZOOM } from "@/model/view"
import { Note } from "@/shell/Note"
import { Canvas, FitButton, nodeTypesOf, type BoxView, type CanvasNode } from "./Canvas"
import { STATE } from "./states"

interface ItemData {
  item: Item
  marked: boolean
  mark: (item: Item) => void
}

const ItemCard: BoxView = ({ id, data }) => {
  const { item, marked, mark } = data as unknown as ItemData
  const state = STATE[item.state]
  return (
    <button
      type="button"
      data-box={id}
      data-testid="item-node"
      data-key={item.key}
      data-state={item.state}
      aria-current={marked || undefined}
      title={`${item.id} (${state.label})\n${item.title}`}
      onClick={() => mark(item)}
      className={`size-full cursor-pointer rounded-lg bg-card text-left outline-none focus-visible:ring-[3px] focus-visible:ring-ring ${marked ? "ring-[3px] ring-ring" : ""}`}
    >
      <span className={`flex size-full flex-col overflow-hidden rounded-lg border px-3 py-1.5 ${state.tint}`}>
        <span className="flex items-center justify-between gap-2 text-sm leading-5 text-muted-foreground">
          <span className="truncate font-mono">{item.id}</span>
          <span className="flex shrink-0 items-center gap-1">
            {waitsForOwner(item) && <Hand className="size-3 text-destructive" aria-label="waits for the owner" />}
            <span className={`size-1.5 rounded-full ${state.dot}`} />
            {state.label}
          </span>
        </span>
        <span className="mt-0.5 line-clamp-2 text-sm leading-[18px] break-words">{item.title}</span>
      </span>
    </button>
  )
}

const nodeTypes = nodeTypesOf({ item: ItemCard })
/** Laid out graphs are kept, so going back is instant. */
const kept = new Recent<Layout>()

export function ItemGraph({
  items,
  marked,
  mark,
  list,
}: {
  items: Item[]
  marked: string | null
  mark: (item: Item) => void
  /** The same items as a list, for when there is no graph. */
  list: ReactNode
}) {
  // A marked item outside the first 150 takes the last place, which changes the graph.
  const view = useMemo(() => itemView(items, marked), [items, marked])
  const key = useMemo(() => view.shown.map((i) => i.key).join(" "), [view])
  const [result, setResult] = useState<{ key: string; layout?: Layout; error?: string }>()
  const fit = useRef<() => void>(null)

  useEffect(() => {
    const aspect = Math.max(0.6, innerWidth / Math.max(1, innerHeight))
    const cache = JSON.stringify([key, aspect])
    const hit = kept.get(cache)
    if (hit) {
      setResult({ key, layout: hit })
      return
    }
    let live = true
    const job = layoutJob("items", () =>
      layoutGraph(workerEngine, {
        nodes: view.shown.map((i) => ({ id: i.key, ...ITEM_SIZE })),
        edges: view.links,
        aspect,
        wrap: true,
      }),
    )
    job.done.then(
      (layout) => {
        kept.set(cache, layout)
        if (live) setResult({ key, layout })
      },
      (error: unknown) => {
        if (live) setResult({ key, error: error instanceof Error ? error.message : String(error) })
      },
    )
    return () => {
      live = false
      job.drop()
    }
  }, [key])

  const layout = result?.key === key ? result.layout : undefined
  const nodes = useMemo(
    (): CanvasNode[] =>
      layout
        ? view.shown.map((item) => ({
            id: item.key,
            type: "item",
            rect: { ...layout.positions.get(item.key)!, ...ITEM_SIZE },
            data: { item, marked: item.key === marked, mark },
          }))
        : [],
    [layout, view, marked, mark],
  )
  const rects = useMemo(() => new Map(nodes.map((n) => [n.id, n.rect])), [nodes])
  const path = useCallback(
    (link: Link) => {
      const route = layout?.routes.get(link.id)
      return route ? spline(route) : curve(rects.get(link.source)!, rects.get(link.target)!)
    },
    [layout, rects],
  )
  const arrowsOf = useCallback((box: string) => view.links.filter((l) => l.source === box || l.target === box), [view])

  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center justify-between gap-2 border-b px-3 py-1">
        <p data-testid="item-note" className="text-xs text-muted-foreground">
          {view.hidden
            ? `Showing ${view.shown.length} of ${items.length} items · ${view.hidden} hidden (items not done come first)`
            : `All ${items.length} items shown`}
        </p>
        <FitButton fit={fit} />
      </div>
      <div className="min-h-0 flex-1">
        {result?.key === key && result.error ? (
          <div className="h-full overflow-auto">
            <Note>The graph could not be laid out: {result.error}. The list shows the same items.</Note>
            {list}
          </div>
        ) : layout ? (
          <Canvas
            sceneKey={key}
            label="Items of the phase"
            nodes={nodes}
            nodeTypes={nodeTypes}
            links={view.links}
            path={path}
            arrowsOf={arrowsOf}
            selected={marked !== null && rects.has(marked) ? marked : null}
            readable={READABLE_ZOOM}
            floor={READABLE_ZOOM}
            fitRef={fit}
          />
        ) : (
          <Note>Laying out the graph…</Note>
        )}
      </div>
    </div>
  )
}
