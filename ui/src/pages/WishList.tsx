import { ChevronDown, ChevronRight } from "lucide-react"
import { useId, useState } from "react"
import { Progress } from "@/components/Progress"
import { Button } from "@/components/ui/button"
import { Table, TableBody, TableCell, TableRow } from "@/components/ui/table"
import type { GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import { useFormats } from "@/lib/locale"
import { hrefOf } from "@/lib/route"
import { isClosed } from "@/model/counts"
import { jumpTo } from "@/model/jump"
import { wishesOf, type WishRow } from "@/model/wishes"

const MISSING = "not recorded"

/** Show the wishes published with the plan above the project list. */
export function WishList({ items, groups }: { items: Item[]; groups: GroupsFile }) {
  const { number, plural } = useFormats()
  const [open, setOpen] = useState(true)
  const [finished, setFinished] = useState(false)
  const contentId = useId()
  const finishedId = useId()
  const rows = wishesOf(items)
  if (!rows) return null
  const active = rows.filter(({ item }) => !isClosed(item))
  const rest = rows.filter(({ item }) => isClosed(item))

  return (
    <section className="mb-6">
      <h2>
        <Button variant="ghost" className="mb-2 h-10 text-lg font-semibold" aria-expanded={open}
          aria-controls={contentId} onClick={() => setOpen(!open)}>
          {open ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
          Your wishes ({number(rows.length)})
        </Button>
      </h2>
      <div id={contentId} hidden={!open}>
        {rows.length > 0 && (
          <div role="region" aria-label={plural(rows.length, "wish", "wishes")} tabIndex={0}
            className="max-h-80 overflow-y-auto rounded-xl border bg-card shadow-xs focus-visible:outline-2 focus-visible:outline-ring">
            {active.length > 0 && <WishTable rows={active} groups={groups} label="Open wishes" />}
            {rest.length > 0 && (
              <>
                <Button variant="ghost" className="m-2 h-10" aria-expanded={finished}
                  aria-controls={finishedId} onClick={() => setFinished(!finished)}>
                  {finished ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
                  Finished wishes ({number(rest.length)})
                </Button>
                <div id={finishedId} hidden={!finished}>
                  {finished && <WishTable rows={rest} groups={groups} label="Finished wishes" />}
                </div>
              </>
            )}
          </div>
        )}
      </div>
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
        <div className="mt-1 flex items-center gap-3 text-xs text-muted-foreground">
          {item.state === "cancelled" && <span className="shrink-0 font-medium">Cancelled</span>}
          {counts.total ? (
            <>
              <span className="shrink-0">{number(counts.done)} of {number(counts.total)} done</span>
              <Progress counts={counts} label={`Work on ${title}`} />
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
