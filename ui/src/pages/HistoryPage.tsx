import { useEffect, useMemo, type Dispatch, type RefObject, type SetStateAction } from "react"
import { Button } from "@/components/ui/button"
import { projectName, type GroupsFile } from "@/data/groups"
import type { Item } from "@/data/plan"
import type { Owner } from "@/data/useOwner"
import { useRecorded } from "@/data/useRecorded"
import { STATE } from "@/graph/states"
import { day, plural, secondsSince, SKEW_S, stamp } from "@/lib/format"
import { hrefOf } from "@/lib/route"
import { historyOf, narrow, type Narrowing, type Past } from "@/model/history"
import { Parts } from "./Parts"
import { PastAnswer } from "./PastAnswer"
import { ProjectFilter } from "./ProjectFilter"
import { ProjectMark, useColour } from "./ProjectMark"

const PORTION = 50
const TIMES = [
  [null, "All time"],
  [7, "Last 7 days"],
  [30, "Last 30 days"],
  [90, "Last 90 days"],
] as const

export interface PastView extends Narrowing {
  /** How many rows are shown. */
  shown: number
}

export const ALL_PAST: PastView = { project: null, days: null, query: "", shown: PORTION }

interface Props {
  items: Item[]
  groups: GroupsFile
  owner: Owner
  now: number
  view: [PastView, Dispatch<SetStateAction<PastView>>]
  /** The question whose page was open last. */
  cameFrom: RefObject<string | null>
}

const FIELD = "h-10 rounded-lg border bg-card px-3 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"

export function HistoryPage({ items, groups, owner, now, view: [view, setView], cameFrom }: Props) {
  const { items: recorded, loading, readAt, failed, off } = useRecorded(!!owner.state?.canWrite)
  // Older than the two clocks may differ, or left over from before a reading that failed.
  const dated = readAt !== null && (failed || (secondsSince(readAt, now) ?? 0) > SKEW_S)
  const past = useMemo(() => historyOf(items, owner.state?.answers, owner.state?.unreadable ?? new Map(), recorded), [items, owner.state, recorded])
  const found = useMemo(() => narrow(past, view, now), [past, view, now])
  const counts = new Map(past.map((each) => [each.project, 0]))
  for (const each of narrow(past, { ...view, project: null }, now)) counts.set(each.project, counts.get(each.project)! + 1)
  const change = (over: Partial<Narrowing>) => setView({ ...view, ...over, shown: PORTION })
  useEffect(() => {
    if (cameFrom.current === null) return
    document.querySelector<HTMLElement>(`[data-testid="past"][data-key="${CSS.escape(cameFrom.current)}"] a`)?.focus()
  }, [cameFrom])

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-4 px-3 py-4 sm:px-6 sm:py-8">
      <header className="flex flex-col gap-2">
        <h1 className="text-2xl font-semibold tracking-tight">Questions</h1>
        <Parts history />
      </header>
      {loading && (
        <p role="status" data-testid="past-loading" className="text-sm text-muted-foreground">
          Older entries are still loading.
        </p>
      )}
      {failed && (
        <p role="status" data-testid="past-failed" className="text-sm text-muted-foreground">
          Older entries {off ? "are not switched on yet" : "could not be read now"}.
        </p>
      )}
      {dated && (
        <p data-testid="past-as-of" className="text-sm text-muted-foreground">
          Older entries as of {stamp(readAt)}.
        </p>
      )}
      <ProjectFilter counts={counts} groups={groups} chosen={view.project} choose={(project) => change({ project })} />
      <div className="flex flex-wrap gap-2">
        <label className="flex items-center gap-2 text-sm">
          Time
          <select
            className={FIELD}
            value={view.days ?? ""}
            onChange={(event) => change({ days: event.target.value ? Number(event.target.value) : null })}
          >
            {TIMES.map(([days, label]) => (
              <option key={label} value={days ?? ""}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label className="flex min-w-0 flex-1 items-center gap-2 text-sm">
          Search
          <input type="search" className={`${FIELD} min-w-0 flex-1`} value={view.query} onChange={(event) => change({ query: event.target.value })} />
        </label>
      </div>
      <p role="status" data-testid="past-count" className="text-sm text-muted-foreground">
        {plural(found.length, "entry", "entries")}
      </p>
      <ul aria-label="History" className="flex flex-col gap-2">
        {found.slice(0, view.shown).map((each) => (
          <Row key={each.key} past={each} name={projectName(groups, each.project)} />
        ))}
      </ul>
      {found.length > view.shown && (
        <Button variant="outline" className="h-10 self-center" onClick={() => setView({ ...view, shown: view.shown + PORTION })}>
          Show more
        </Button>
      )}
    </div>
  )
}

function Row({ past, name }: { past: Past; name: string }) {
  const options = past.item?.choices?.options ?? []
  const state = past.state ? STATE[past.state].label : "Not in the plan"
  const when = past.when && (day(past.when.at) ?? past.when.at)
  // "Done" and the day it was done are one statement.
  const once = past.when?.label === state
  return (
    <li data-testid="past" data-key={past.key}>
      <a
        href={hrefOf({ page: "questions", key: past.key })}
        data-project-colour={useColour(past.project)}
        className="project-edge flex min-h-12 flex-col gap-1 rounded-xl border bg-card px-3 py-2.5 shadow-xs outline-none hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring/50"
      >
        <span className="font-medium [overflow-wrap:anywhere]">{past.title}</span>
        <span className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <ProjectMark project={past.project} />
            {name}
          </span>
          {past.item && <span>{past.task ? "Task" : "Question"}</span>}
          <span className="flex items-center gap-1.5">
            {past.state && <span aria-hidden className={`size-2 rounded-full ${STATE[past.state].dot}`} />}
            {state}
            {once && ` ${when}`}
          </span>
          {past.asked && <span>Asked {day(past.asked) ?? past.asked}</span>}
          {past.when && !once && (
            <span>
              {past.when.label} {when}
            </span>
          )}
        </span>
        {options.length > 0 && <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">Options: {options.map((o) => o.label).join(", ")}</span>}
        <PastAnswer past={past} short />
      </a>
    </li>
  )
}
