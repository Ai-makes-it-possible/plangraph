import { ChevronDown, ChevronRight, ChevronUp, GripVertical, Pause } from "lucide-react"
import { useLayoutEffect, useRef, useState, type DragEvent, type ReactNode } from "react"
import { Progress } from "@/components/Progress"
import { Button } from "@/components/ui/button"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import type { GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { plural } from "@/lib/format"
import { hrefOf, projectRoute } from "@/lib/route"
import { useStoredList } from "@/lib/useStored"
import { orderRows, projectRows, reorder, type ProjectRow } from "@/model/projects"

const DASH = "–"

export function ProjectList({ items, groups }: { items: Item[]; groups: GroupsFile }) {
  const [stored, store, kept] = useStoredList("plangraph-ui.project-order")
  const [finished, setFinished] = useState(false)
  const [dragged, setDragged] = useState<string | null>(null)
  const refocus = useRef<{ name: string; step: string } | null>(null)

  const rows = orderRows(projectRows(items, groups), stored, groups)
  const active = rows.filter((r) => !r.finished)
  const rest = rows.filter((r) => r.finished)
  const move = (name: string, target: string) => store(reorder(rows.map((r) => r.name), name, target))

  // Moving a row can take the focus off the button that moved it.
  useLayoutEffect(() => {
    const wanted = refocus.current
    if (!wanted) return
    refocus.current = null
    const row = document.querySelector(`[data-project="${CSS.escape(wanted.name)}"]`)
    const button = row?.querySelector<HTMLButtonElement>(`[data-testid="${wanted.step}"]:not(:disabled)`)
    ;(button ?? row?.querySelector<HTMLButtonElement>("button:not(:disabled)"))?.focus()
  }, [stored])

  const table = (list: ProjectRow[], label: string) => (
    <div className="md:overflow-hidden md:rounded-xl md:border md:bg-card md:shadow-xs">
      <Table aria-label={label} className="max-md:block">
        <TableHeader className="bg-muted/50 max-md:hidden">
          <TableRow>
            <TableHead className="w-8" />
            <TableHead>Name</TableHead>
            <TableHead className="text-right">Open</TableHead>
            <TableHead className="text-right">Running</TableHead>
            <TableHead className="text-right">Done</TableHead>
            <TableHead className="text-right">Deployed</TableHead>
            <TableHead className="text-right">Priority</TableHead>
            <TableHead className="w-48 pl-6">Share done</TableHead>
            <TableHead className="pr-3 text-right">Order</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody className="max-md:flex max-md:flex-col max-md:gap-3">
          {list.map((row, i) => (
            <Row
              key={row.name}
              row={row}
              up={list[i - 1]?.name}
              down={list[i + 1]?.name}
              dragged={dragged}
              onDragged={setDragged}
              onMove={(target, step) => {
                refocus.current = step ? { name: row.name, step } : null
                if (step) move(row.name, target)
                else if (dragged) move(dragged, row.name)
              }}
            />
          ))}
        </TableBody>
      </Table>
    </div>
  )

  return (
    <div className="mx-auto w-full max-w-5xl px-3 py-4 sm:px-6 sm:py-8">
      <h1 className="text-2xl font-semibold tracking-tight">Projects</h1>
      <p className="mt-1 mb-4 text-sm text-muted-foreground">
        {plural(active.length, "project")} with work
        {kept ? " · your order is kept in this browser." : ". This browser does not keep the order. It is lost when the page is reloaded."}
      </p>
      {active.length ? table(active, "Projects") : <p className="text-sm text-muted-foreground">No project has open or running items.</p>}
      {rest.length > 0 && (
        <>
          <Button variant="ghost" className="mt-4 h-10 gap-2" aria-expanded={finished} onClick={() => setFinished(!finished)}>
            {finished ? <ChevronDown /> : <ChevronRight />}
            Finished projects ({rest.length})
          </Button>
          {finished && <div className="mt-2">{table(rest, "Finished projects")}</div>}
        </>
      )}
    </div>
  )
}

function Row({
  row,
  up,
  down,
  dragged,
  onDragged,
  onMove,
}: {
  row: ProjectRow
  up: string | undefined
  down: string | undefined
  dragged: string | null
  onDragged: (name: string | null) => void
  onMove: (target: string, step: "move-up" | "move-down" | null) => void
}) {
  const [over, setOver] = useState(false)
  const accept = (event: DragEvent) => {
    if (!dragged || dragged === row.name) return
    event.preventDefault()
    setOver(true)
  }
  return (
    <TableRow
      data-testid="project-row"
      data-project={row.name}
      draggable
      onDragStart={(event) => {
        event.dataTransfer.effectAllowed = "move"
        event.dataTransfer.setData("text/plain", row.name)
        onDragged(row.name)
      }}
      onDragEnd={() => onDragged(null)}
      onDragOver={accept}
      onDragLeave={() => setOver(false)}
      onDrop={(event) => {
        event.preventDefault()
        setOver(false)
        onMove(row.name, null)
      }}
      className={`max-md:grid max-md:grid-cols-5 max-md:gap-y-2 max-md:rounded-xl max-md:border! max-md:bg-card max-md:p-3 max-md:shadow-xs ${over ? "bg-muted! outline-2 -outline-offset-2 outline-ring" : ""} ${dragged === row.name ? "opacity-50" : ""}`}
    >
      <TableCell className="w-8 cursor-grab text-muted-foreground max-md:hidden">
        <GripVertical className="size-4" aria-hidden />
      </TableCell>
      <TableCell className="min-w-0 whitespace-normal max-md:col-span-3 max-md:self-center max-md:p-0">
        <a
          href={hrefOf(projectRoute(row.name))}
          draggable={false}
          className="flex min-h-10 min-w-10 items-center rounded-sm text-base font-medium break-all underline-offset-4 outline-none hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50 md:text-sm"
        >
          {row.label}
        </a>
        {row.paused !== null && (
          <span data-testid="paused" className="flex items-start gap-1 text-xs text-warn">
            <Pause className="mt-0.5 size-3 shrink-0" aria-hidden />
            {row.paused ? `paused, ${row.paused}` : "paused"}
          </span>
        )}
      </TableCell>
      <Num label="Open" id="open">{row.open}</Num>
      <Num label="Running" id="running">{row.running}</Num>
      <Num label="Done" id="done">{row.done}</Num>
      <Num label="Deployed" id="deployed" title="not recorded yet">{DASH}</Num>
      <Num label="Priority" id="priority">{row.priority ?? DASH}</Num>
      <TableCell className="max-md:col-span-5 max-md:p-0 md:pl-6">
        <Progress counts={row} number />
      </TableCell>
      <TableCell className="text-right max-md:col-span-2 max-md:col-start-4 max-md:row-start-1 max-md:p-0 md:pr-3">
        <div className="inline-flex gap-1">
          <Button
            variant="outline"
            size="icon-lg"
            data-testid="move-up"
            aria-label={`Move ${row.label} up`}
            disabled={up === undefined}
            onClick={() => up !== undefined && onMove(up, "move-up")}
          >
            <ChevronUp />
          </Button>
          <Button
            variant="outline"
            size="icon-lg"
            data-testid="move-down"
            aria-label={`Move ${row.label} down`}
            disabled={down === undefined}
            onClick={() => down !== undefined && onMove(down, "move-down")}
          >
            <ChevronDown />
          </Button>
        </div>
      </TableCell>
    </TableRow>
  )
}

function Num({ label, id, title, children }: { label: string; id: string; title?: string; children: ReactNode }) {
  return (
    <TableCell
      data-label={label}
      className="text-right tabular-nums max-md:p-0 max-md:text-center max-md:text-base max-md:before:block max-md:before:text-xs max-md:before:text-muted-foreground max-md:before:content-[attr(data-label)]"
    >
      <span data-testid={id} title={title} className={title && "cursor-help text-muted-foreground"}>
        {children}
      </span>
    </TableCell>
  )
}
