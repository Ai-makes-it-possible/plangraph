import { ChevronDown, ChevronRight, GripVertical, Pause } from "lucide-react"
import { useLayoutEffect, useRef, useState, type ReactNode } from "react"
import { Progress } from "@/components/Progress"
import { Button } from "@/components/ui/button"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { projectName, type GroupsFile } from "@/data/groups"
import type { DeploymentCounts } from "@/data/deployment"
import type { Item } from "@/data/plan"
import type { Owner } from "@/data/useOwner"
import { useFormats } from "@/lib/locale"
import { hrefOf, projectRoute } from "@/lib/route"
import { fullOrder, savedOrder, step } from "@/model/order"
import { deployedText, orderRows, projectRows, reorder, type ProjectRow } from "@/model/projects"
import { OrderBar } from "./OrderBar"
import { ProjectMark } from "./ProjectMark"
import { useOrderEdit } from "./useOrderEdit"
import { useRowDrag } from "./useRowDrag"
import { hiddenWishCounts, openWishCount, type WishRow } from "@/model/wishes"
import { PageTitle } from "@/shell/PageTitle"

const DASH = "–"

/** Show the wishes, projects and Keeper deployment totals for this plan. */
export function ProjectList({ items, groups, owner, deployment, wishes }: {
  items: Item[]; groups: GroupsFile; owner: Owner; deployment: Map<string, DeploymentCounts>; wishes: Map<string, WishRow[]>
}) {
  const { number, plural } = useFormats()
  const [finished, setFinished] = useState(false)
  const edit = useOrderEdit(owner)
  const refocus = useRef<{ name: string; step: string } | null>(null)
  const { draft, status } = edit

  const order = owner.state?.order ?? null
  // While there is a newer order than the one being edited, the list shows that one.
  const listed =
    status?.kind === "conflict" ? fullOrder(items, groups, order) : (draft?.order ?? savedOrder(order))
  const rows = orderRows(projectRows(items, groups), listed, groups)
  const hidden = hiddenWishCounts(wishes, rows.map(({ name }) => name))
  const hiddenTotal = hidden.reduce((sum, [, count]) => sum + count, 0)
  const active = rows.filter((r) => !r.finished)
  const rest = rows.filter((r) => r.finished)
  const drawn = active.map((r) => r.name)
  const movable = draft !== null && status?.kind !== "conflict"
  const [dragged, setDragged] = useRowDrag((name, target) => edit.change((full) => reorder(full, name, target)))

  // Moving a row can take the focus off the button that moved it.
  useLayoutEffect(() => {
    const wanted = refocus.current
    if (!wanted) return
    refocus.current = null
    const row = document.querySelector(`[data-project="${CSS.escape(wanted.name)}"]`)
    const button = row?.querySelector<HTMLButtonElement>(`[data-testid="${wanted.step}"]:not(:disabled)`)
    ;(button ?? row?.querySelector<HTMLButtonElement>("button:not(:disabled)"))?.focus()
  }, [draft?.order])

  const controls = (row: ProjectRow, i: number): Move => ({
    first: i === 0,
    last: i === active.length - 1,
    busy: edit.busy,
    dragged: dragged === row.name,
    grab: () => !edit.busy && setDragged(row.name),
    step: (by) => {
      refocus.current = { name: row.name, step: by < 0 ? "move-up" : "move-down" }
      edit.change((full) => step(full, drawn, row.name, by))
    },
  })

  const table = (list: ProjectRow[], label: string, moves: boolean) => (
    <div className="md:overflow-hidden md:rounded-xl md:border md:bg-card">
      <Table aria-label={label} className="max-md:block">
        <TableHeader className="bg-muted/50 max-md:hidden">
          <TableRow>
            {moves && <TableHead className="w-12" />}
            <TableHead>Name</TableHead>
            <TableHead className="text-right">Open</TableHead>
            <TableHead className="text-right">Running</TableHead>
            <TableHead className="text-right">Done</TableHead>
            <TableHead className="text-right">Deployed</TableHead>
            <TableHead className="text-right">Priority</TableHead>
            <TableHead className="w-48 pr-3 pl-6">Share done</TableHead>
            {moves && <TableHead className="pr-3 text-right">Order</TableHead>}
          </TableRow>
        </TableHeader>
        <TableBody className="max-md:flex max-md:flex-col max-md:gap-3">
          {list.map((row, i) => (
            <Row key={row.name} row={row} wishes={openWishCount(wishes.get(row.name))} deployment={deployment.get(row.name)} move={moves ? controls(row, i) : null} />
          ))}
        </TableBody>
      </Table>
    </div>
  )

  return (
    <div className={`mx-auto w-full max-w-5xl px-3 py-4 sm:px-6 sm:py-8 ${dragged ? "select-none" : ""}`}>
      <div className="mb-3">
        <PageTitle controls={<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p className="text-sm text-muted-foreground">{plural(active.length, "project")} with work</p>
          <OrderBar owner={owner} edit={edit} start={() => edit.start(fullOrder(items, groups, order))} />
        </div>}>Projects</PageTitle>
      </div>
      {active.length ? table(active, "Projects", movable) : <p className="text-sm text-muted-foreground">No project has open or running items.</p>}
      {hiddenTotal > 0 && (
        <details className="mt-2 text-sm text-muted-foreground">
          <summary className="disclosure flex min-h-10 cursor-pointer items-center gap-2 focus-visible:outline-2 focus-visible:outline-ring">
            {plural(hiddenTotal, "wish", "wishes")} in hidden projects
          </summary>
          <ul className="pl-6">
            {hidden.map(([project, count]) => (
              <li key={project}>
                <a href={hrefOf(projectRoute(project, { wishes: true }))} className="inline-flex min-h-10 min-w-10 items-center underline wrap-anywhere focus-visible:outline-2 focus-visible:outline-ring">
                  {projectName(groups, project)} · {plural(count, "wish", "wishes")}
                </a>
              </li>
            ))}
          </ul>
        </details>
      )}
      {rest.length > 0 && (
        <>
          <Button variant="ghost" className="mt-4 h-10 gap-2" aria-expanded={finished} onClick={() => setFinished(!finished)}>
            {finished ? <ChevronDown /> : <ChevronRight />}
            Finished projects ({number(rest.length)})
          </Button>
          {finished && <div className="mt-2">{table(rest, "Finished projects", false)}</div>}
        </>
      )}
    </div>
  )
}

/** What a row needs while the order is being changed. */
interface Move {
  first: boolean
  last: boolean
  busy: boolean
  dragged: boolean
  grab: () => void
  step: (by: -1 | 1) => void
}

/** Keep deployment availability readable in both the table and the phone cards. */
function Row({ row, move, deployment, wishes }: { row: ProjectRow; wishes: number; move: Move | null; deployment?: DeploymentCounts }) {
  const { number } = useFormats()
  const deployed = deployedText(deployment, row.done)
  return (
    <TableRow
      data-testid="project-row"
      data-project={row.name}
      className={`max-md:grid max-md:grid-cols-5 max-md:gap-y-2 max-md:rounded-xl max-md:border! max-md:bg-card max-md:p-3 ${move?.dragged ? "bg-muted! outline-2 -outline-offset-2 outline-ring" : ""}`}
    >
      {move && (
        <TableCell className="w-12 text-muted-foreground max-md:col-start-1 max-md:row-start-1 max-md:self-center max-md:p-0">
          <span
            data-testid="drag"
            aria-hidden
            onPointerDown={(event) => {
              event.preventDefault()
              move.grab()
            }}
            className="flex size-10 cursor-grab touch-none items-center justify-center rounded-md border"
          >
            <GripVertical className="size-4" />
          </span>
        </TableCell>
      )}
      <TableCell
        className={`min-w-0 whitespace-normal max-md:row-start-1 max-md:self-center max-md:p-0 ${move ? "max-md:col-span-2 max-md:col-start-2" : "max-md:col-span-5"}`}
      >
        <div className="flex flex-wrap items-center gap-x-2">
        <a
          href={hrefOf(projectRoute(row.name))}
          className="flex min-h-10 min-w-10 items-center gap-2 rounded-sm text-base font-medium break-all underline-offset-4 outline-none hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50 md:text-sm"
        >
          <ProjectMark project={row.name} />
          {row.label}
        </a>
          {wishes > 0 && <a href={hrefOf(projectRoute(row.name, { wishes: true }))} className="inline-flex min-h-10 min-w-10 items-center text-xs text-muted-foreground underline focus-visible:outline-2 focus-visible:outline-ring">{number(wishes)} {wishes === 1 ? "wish" : "wishes"}</a>}
        </div>
        {row.paused !== null && (
          <span data-testid="paused" className="flex items-start gap-1 text-xs text-warn">
            <Pause className="mt-0.5 size-3 shrink-0" aria-hidden />
            {row.paused ? `paused, ${row.paused}` : "paused"}
          </span>
        )}
      </TableCell>
      <Num label="Open" id="open">{number(row.open)}</Num>
      <Num label="Running" id="running">{number(row.running)}</Num>
      <Num label="Done" id="done">{number(row.done)}</Num>
      <Num label="Deployed" id="deployed" title={deployed.summary}>{deployed.label}</Num>
      <Num label="Priority" id="priority">{row.priority === null ? DASH : number(row.priority)}</Num>
      <TableCell className="max-md:col-span-5 max-md:p-0 md:pr-3 md:pl-6">
        <Progress counts={row} number />
      </TableCell>
      {move && (
        <TableCell className="text-right max-md:col-span-2 max-md:col-start-4 max-md:row-start-1 max-md:self-center max-md:p-0 md:pr-3">
          <div className="inline-flex gap-1">
            <Button
              variant="outline"
              className="h-10 min-w-12"
              data-testid="move-up"
              aria-label={`Move ${row.label} up`}
              disabled={move.busy || move.first}
              onClick={() => move.step(-1)}
            >
              Up
            </Button>
            <Button
              variant="outline"
              className="h-10 min-w-14"
              data-testid="move-down"
              aria-label={`Move ${row.label} down`}
              disabled={move.busy || move.last}
              onClick={() => move.step(1)}
            >
              Down
            </Button>
          </div>
        </TableCell>
      )}
    </TableRow>
  )
}

/** The table header doubles as the label in the phone card. */
function Num({ label, id, title, children }: { label: string; id: string; title?: string; children: ReactNode }) {
  return (
    <TableCell
      data-label={label}
      className="text-right tabular-nums max-md:p-0 max-md:text-center max-md:text-sm max-md:whitespace-normal max-md:before:block max-md:before:text-xs max-md:before:text-muted-foreground max-md:before:content-[attr(data-label)]"
    >
      <span data-testid={id} title={title} className={`whitespace-nowrap ${title ? "cursor-help text-muted-foreground" : ""}`}>
        {children}
      </span>
    </TableCell>
  )
}
