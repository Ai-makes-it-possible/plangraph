import { ArrowLeft, Hand, List, Network, X } from "lucide-react"
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { countsText, Progress } from "@/components/Progress"
import { Button } from "@/components/ui/button"
import type { Item } from "@/data/plan"
import { useFormats } from "@/lib/locale"
import { waitsForOwner } from "@/model/counts"
import { listOrder } from "@/model/items"
import { UNSORTED, type PhaseNode } from "@/model/tree"
import { lazyPart, Unloaded } from "@/shell/lazyPage"
import { Note } from "@/shell/Note"
import { STATE } from "./states"

const PAGE = 100

/** The graph of one phase; the graph library and the layout come with it. */
const ItemGraph = lazyPart(
  () => import("./ItemGraph").then((m) => m.ItemGraph),
  <Note>Laying out the graph…</Note>,
  ({ list }) => (
    <>
      <Unloaded what="graph" />
      {list}
    </>
  ),
)

export interface PanelProps {
  /** A phase, or the list of what no group holds. */
  phase: PhaseNode
  /** Null for that list, which stands in no group. */
  groupName: string | null
  hue: number
  /** Key of the marked item. */
  marked: string | null
  graph: boolean
  inert: boolean
  setGraph: (graph: boolean) => void
  mark: (item: Item) => void
  /** Shown in place of the list while an item is addressed. */
  details: ReactNode
  unmark: () => void
  close: () => void
}

/** Show a phase's items or graph and suspend interaction while covered by wishes. */
export function PhasePanel({ phase, groupName, hue, marked, graph, inert, setGraph, mark, details, unmark, close }: PanelProps) {
  const { number } = useFormats()
  const ordered = useMemo(() => listOrder(phase.items), [phase.items])
  // The list keeps showing where the reader was after the details.
  const last = useRef(marked)
  last.current = marked ?? last.current
  const at = last.current
  const markedAt = at === null ? -1 : ordered.findIndex((i) => i.key === at)
  const [range, setRange] = useState({ from: 0, to: PAGE })
  // One page of the list, and the page of the marked item where that is another.
  const shownFrom = markedAt >= 0 && (markedAt < range.from || markedAt >= range.to)
  const from = shownFrom ? Math.floor(markedAt / PAGE) * PAGE : range.from
  const to = shownFrom ? from + PAGE : range.to
  const current = useRef<HTMLButtonElement>(null)

  const reading = !graph && marked !== null
  const body = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (reading) body.current?.scrollTo(0, 0)
    else current.current?.scrollIntoView({ block: "nearest" })
  }, [marked, graph])

  const list = (
    <>
      {from > 0 && (
        <div className="p-3">
          <Button variant="outline" className="h-10 w-full" onClick={() => setRange({ from: Math.max(0, from - PAGE), to })}>
            Show {Math.min(PAGE, from)} earlier of {from}
          </Button>
        </div>
      )}
      <ul data-testid="item-list" className="divide-y">
        {ordered.slice(from, to).map((item) => (
          <li key={item.key}>
            <button
              ref={item.key === at ? current : undefined}
              type="button"
              data-testid="item-row"
              data-key={item.key}
              data-state={item.state}
              aria-current={item.key === at || undefined}
              onClick={() => mark(item)}
              className="flex min-h-12 w-full flex-col gap-0.5 px-3 py-2 text-left outline-none hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring focus-visible:ring-inset aria-[current=true]:bg-ring/15"
            >
              <span className="flex w-full items-center gap-2 text-xs text-muted-foreground">
                <span className={`size-2 shrink-0 rounded-full ${STATE[item.state].dot}`} />
                <span className="shrink-0">{STATE[item.state].label}</span>
                <span className="min-w-0 truncate font-mono">{item.id}</span>
                {waitsForOwner(item) && (
                  <span className="ml-auto flex shrink-0 items-center gap-1 font-medium text-destructive">
                    <Hand className="size-3" aria-hidden /> waits for the owner
                  </span>
                )}
              </span>
              <span className="line-clamp-2 text-sm break-words">{item.title}</span>
            </button>
          </li>
        ))}
      </ul>
      {ordered.length > to && (
        <div className="p-3">
          <Button variant="outline" className="h-10 w-full" onClick={() => setRange({ from, to: to + PAGE })}>
            Show {Math.min(PAGE, ordered.length - to)} more of {ordered.length - to}
          </Button>
        </div>
      )}
    </>
  )

  return (
    <aside
      inert={inert}
      tabIndex={-1}
      data-testid="panel"
      aria-label={phase.name === UNSORTED ? phase.label : `Phase ${phase.label}`}
      className={`absolute inset-0 z-10 flex flex-col bg-card ${graph ? "" : "sm:static sm:w-80 sm:shrink-0 sm:border-l xl:w-[26rem]"}`}
    >
      <div data-hue={hue} className="hue-head flex items-start gap-2 border-b px-3 py-2">
        <div className="min-w-0 flex-1">
          {phase.title ? (
            <>
              <p data-testid="phase-key" className="font-mono text-xs break-all text-muted-foreground">
                {phase.label}
              </p>
              <h2 title={phase.full ?? phase.title} className="line-clamp-2 text-base font-bold break-words">
                {phase.title}
              </h2>
            </>
          ) : (
            <h2 className="text-base font-bold break-all">{phase.label}</h2>
          )}
          <p className="mb-1 text-xs text-muted-foreground">
            {groupName === null ? null : `${groupName} · `}
            {countsText(phase.counts, number)}
          </p>
          <Progress counts={phase.counts} label={`${phase.label}: share done`} />
        </div>
        <Button variant="outline" className="h-10" role="switch" aria-checked={graph} onClick={() => setGraph(!graph)}>
          {graph ? <List /> : <Network />}
          {graph ? "as list" : "as graph"}
        </Button>
        <Button variant="ghost" size="icon-lg" aria-label={phase.name === UNSORTED ? "Close the list" : "Close the phase"} onClick={close}>
          <X />
        </Button>
      </div>
      <div ref={body} className="min-h-0 flex-1 overflow-auto">
        {graph ? (
          <ItemGraph items={phase.items} marked={marked} mark={mark} list={list} />
        ) : reading ? (
          <>
            <Button variant="ghost" className="mx-1 mt-1 h-10" onClick={unmark}>
              <ArrowLeft /> {phase.name === UNSORTED ? "All items of the list" : "All items of the phase"}
            </Button>
            {details}
          </>
        ) : (
          list
        )}
      </div>
    </aside>
  )
}
