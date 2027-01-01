import { PageTitle } from "@/shell/PageTitle"
import { useMemo } from "react"
import { projectName, type GroupsFile } from "@/data/groups"
import type { PlanFile } from "@/data/plan"
import { stamp } from "@/lib/format"
import { hrefOf, redirect, type DecisionFilters, type DecisionsRoute } from "@/lib/route"
import { decisionsOf, decisionTime, matchingDecisions, type Decision } from "@/model/decisions"
import { jumpTo } from "@/model/jump"

const FIELD = "block h-10 w-full min-w-0 rounded-lg border bg-card px-2 text-sm outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
const LINK = "inline-flex min-h-10 min-w-10 max-w-full items-center rounded-md px-1 underline underline-offset-4 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
const TEXT = "min-w-0 whitespace-pre-wrap text-sm [overflow-wrap:anywhere]"
const WHO = { human: "Owner", agent: "Agent", unknown: "Not recorded" }

interface Props {
  plan: PlanFile
  groups: GroupsFile
  route: DecisionsRoute
}

/** List or open published decisions through the same addressable, read-only view. */
export function DecisionsPage({ plan, groups, route }: Props) {
  const rows = useMemo(() => decisionsOf(plan), [plan])
  const projects = [...new Set(rows.flatMap((row) => row.projects))].sort((a, b) => projectName(groups, a).localeCompare(projectName(groups, b)))
  const filters = route.filters ?? {}
  const projectChoices = filters.project && !projects.includes(filters.project) ? [filters.project, ...projects] : projects
  const selected = rows.find((row) => row.id === route.id)
  const shown = matchingDecisions(rows, filters)
  const replace = (change: Partial<DecisionFilters>) => redirect({ ...route, filters: { ...filters, ...change } })

  return (
    <div className="mx-auto w-full max-w-5xl px-3 py-4 sm:px-6 sm:py-8">
      <div className="mb-4"><PageTitle>Decisions</PageTitle></div>
      {route.id !== null ? (
        <>
          <a href={hrefOf({ ...route, id: null })} className={LINK}>All decisions</a>
          {selected ? <DecisionCard row={selected} groups={groups} route={route} current /> : (
            <p className={TEXT}>Decision {route.id} is not in this plan.</p>
          )}
        </>
      ) : (
        <>
          <div className="mb-4 grid grid-cols-2 gap-2 sm:grid-cols-4">
            <label className="col-span-2 min-w-0 text-sm sm:col-span-4">
              Search decisions
              <input type="search" className={FIELD} value={filters.search ?? ""} onChange={(event) => replace({ search: event.target.value })} />
            </label>
            <label className="min-w-0 text-sm">
              Project
              <select className={FIELD} value={filters.project ?? ""} onChange={(event) => replace({ project: event.target.value })}>
                <option value="">All projects</option>
                {projectChoices.map((project) => <option key={project} value={project}>{projectName(groups, project)}</option>)}
              </select>
            </label>
            <label className="min-w-0 text-sm">
              Decided by
              <select className={FIELD} value={filters.by ?? ""} onChange={(event) => {
                const by = event.target.value
                replace({ by: by === "human" || by === "agent" || by === "unknown" ? by : undefined })
              }}>
                <option value="">Anyone</option>
                {Object.entries(WHO).map(([value, name]) => <option key={value} value={value}>{name}</option>)}
              </select>
            </label>
            <label className="min-w-0 text-sm">
              From
              <input type="date" className={FIELD} value={filters.from ?? ""} onChange={(event) => replace({ from: event.target.value })} />
            </label>
            <label className="min-w-0 text-sm">
              Through
              <input type="date" className={FIELD} value={filters.through ?? ""} onChange={(event) => replace({ through: event.target.value })} />
            </label>
          </div>
          {shown.length ? (
            <ul className="flex flex-col gap-3">
              {shown.map((row) => <li key={row.id} className="min-w-0"><DecisionCard row={row} groups={groups} route={route} /></li>)}
            </ul>
          ) : (
            <p className={TEXT}>{rows.length ? "No decisions match these filters." : "There are no decisions in this plan."}</p>
          )}
        </>
      )}
    </div>
  )
}

/** Give each decision its own permalink and link only to items present in this plan. */
function DecisionCard({ row, groups, route, current = false }: {
  row: Decision; groups: GroupsFile; route: DecisionsRoute; current?: boolean
}) {
  const { at, fromEvidence } = decisionTime(row)
  const { attribute, actor, edited, superseded } = row.record ?? {}
  const names = row.projects.map((project) => projectName(groups, project)).join(" · ")
  return (
    <article data-testid="decision-row" className="rounded-xl border bg-card p-3">
      <h2 className="font-semibold">
        {current ? row.id : <a className={LINK} href={hrefOf({ ...route, id: row.id })}>{row.id}</a>}
      </h2>
      <p className={TEXT}>{row.text ?? "Decision text is not recorded."}</p>
      <p className="mt-2 flex flex-wrap gap-x-3 gap-y-1 text-sm text-muted-foreground [overflow-wrap:anywhere]">
        <span data-testid="attribution" className="min-w-0">{WHO[attribute ?? "unknown"]}{attribute && actor && ` · ${actor}`}</span>
        {at ? <time dateTime={at}>{fromEvidence ? "Evidence recorded " : ""}{stamp(at)}</time> : <span>Time not recorded</span>}
        {names && <span className="min-w-0">{names}</span>}
        {edited && <span>Edited</span>}
        {superseded && <span>Superseded</span>}
      </p>
      {row.items.length > 0 && (
        <ul aria-label="Linked items" className="mt-1 flex flex-wrap gap-x-2">
          {row.items.map((item) => (
            <li key={item.key} className="min-w-0 max-w-full">
              <a href={hrefOf(jumpTo(item, groups, route))} title={item.title} className={`${LINK} break-all`}>{item.key}</a>
            </li>
          ))}
        </ul>
      )}
    </article>
  )
}
