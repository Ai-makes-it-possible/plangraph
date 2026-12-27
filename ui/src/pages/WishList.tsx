import { ChevronDown, ChevronRight } from "lucide-react"
import { useId, useState } from "react"
import { Progress } from "@/components/Progress"
import { Button } from "@/components/ui/button"
import { Table, TableBody, TableCell, TableRow } from "@/components/ui/table"
import type { GroupsFile } from "@/data/groups"
import { useFormats } from "@/lib/locale"
import { hrefOf } from "@/lib/route"
import { isClosed } from "@/model/counts"
import { jumpTo } from "@/model/jump"
import { type WishRow } from "@/model/wishes"

const MISSING = "not recorded"

/** Render the wishes assigned to this project. */
export function WishList({ rows, groups }: { rows: WishRow[]; groups: GroupsFile }) {
  const { number } = useFormats()
  const [finished, setFinished] = useState(false)
  const finishedId = useId()
  if (!rows.length) return null
  const active = rows.filter(({ item }) => !isClosed(item))
  const rest = rows.filter(({ item }) => isClosed(item))
  const warnings = rest.filter(({ unknownProject }) => unknownProject).length

  return (
    <section className="rounded-xl border bg-card">
      {active.length > 0 && <WishTable rows={active} groups={groups} label="Open wishes" />}
      {rest.length > 0 && (
        <>
          <Button variant="ghost" className="m-2 h-10" aria-expanded={finished}
            aria-controls={finishedId} onClick={() => setFinished(!finished)}>
            {finished ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
            Finished wishes ({number(rest.length)})
            {warnings > 0 && <span className="text-xs text-warn">{number(warnings)} {warnings === 1 ? "warning" : "warnings"}</span>}
          </Button>
          <div id={finishedId} hidden={!finished}>
            {finished && <WishTable rows={rest} groups={groups} label="Finished wishes" />}
          </div>
        </>
      )}
    </section>
  )
}

/** Keep the wish summaries and their expanded fields in the same table. */
function WishTable({ rows, groups, label }: { rows: WishRow[]; groups: GroupsFile; label: string }) {
  return (
    <Table aria-label={label} className="table-fixed">
      <TableBody>
        {rows.map((row) => <WishTableRow key={row.item.key} row={row} groups={groups} />)}
      </TableBody>
    </Table>
  )
}

/** Link to the item and disclose the recorded fields independently of the work count. */
function WishTableRow({ row, groups }: { row: WishRow; groups: GroupsFile }) {
  const { number } = useFormats()
  const [open, setOpen] = useState(false)
  const detailsId = useId()
  const { item, words, result, check, state, counts } = row
  const title = item.title || item.id

  return (
    <TableRow>
      <TableCell className="px-3 pb-3 pt-1 whitespace-normal">
        <div className="flex items-start justify-between gap-2">
          <a href={hrefOf(jumpTo(item, groups, { page: "projects" }))}
            className="flex min-h-10 min-w-10 items-center rounded-sm font-medium wrap-anywhere underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-ring">
            {title}
          </a>
          <Button variant="ghost" size="icon-lg" aria-expanded={open} aria-controls={detailsId}
            aria-label={`Details for ${title}`} onClick={() => setOpen(!open)}>
            {open ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
          </Button>
        </div>
        <p className={`wrap-anywhere text-muted-foreground ${open ? "" : "line-clamp-2"}`}>{state?.text ?? MISSING}</p>
        {row.unknownProject && <p className="text-xs text-warn">Project {row.unknownProject} not known</p>}
        <div className="mt-1 flex min-w-0 flex-wrap items-center gap-2 text-xs text-muted-foreground">
          {item.state === "cancelled" && <span className="shrink-0 font-medium">Cancelled</span>}
          {counts.total ? (
            <>
              <span className="shrink-0">{number(counts.done)} of {number(counts.total)} done{counts.running > 0 && `, ${number(counts.running)} in work`}</span>
              <Progress doneOnly counts={counts} label={`Work on ${title}`} />
            </>
          ) : "no work items yet"}
        </div>
        <div id={detailsId} hidden={!open}>
          <dl className="mt-3 space-y-2 wrap-anywhere">
            <dt className="font-medium">His words</dt>
            <dd>{words ?? MISSING}</dd>
            <dt className="font-medium">He sees</dt>
            <dd>{result ?? MISSING}</dd>
            <dt className="font-medium">Check</dt>
            <dd>
              <p>{check ?? MISSING}</p>
              {check && <p>Or: his word.</p>}
            </dd>
            <dt className="font-medium">State date</dt>
            <dd>{state ? <time dateTime={state.date}>{state.date}</time> : MISSING}</dd>
          </dl>
        </div>
      </TableCell>
    </TableRow>
  )
}
