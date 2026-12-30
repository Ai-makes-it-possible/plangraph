import { Activity, Clock, ClockAlert, Hand, Info } from "lucide-react"
import { projectName, type GroupsFile } from "@/data/groups"
import { useFormats } from "@/lib/locale"
import { hrefOf } from "@/lib/route"
import { agentSummary, GROUPS, reportedActivity, STATES, TYPES, type AgentCount, type AgentGroup } from "@/model/agentSummary"
import { waitsForOwner } from "@/model/counts"
import { jumpTo } from "@/model/jump"
import type { Run } from "@/model/now"
import { OwnerMark } from "./OwnerMark"
import { ProjectMark } from "./ProjectMark"

const MARKS: Record<AgentCount, { letter: string; tint: string; one: string; many: string }> = {
  writer: { letter: "W", tint: "text-state-done bg-state-done/10", one: "writer", many: "writers" },
  reviewer: { letter: "R", tint: "text-state-review bg-state-review/10", one: "reviewer", many: "reviewers" },
  tester: { letter: "T", tint: "text-state-open bg-state-open/10", one: "tester", many: "testers" },
  builder: { letter: "B", tint: "text-[var(--kind-ink)] bg-muted", one: "builder", many: "builders" },
  coordinator: { letter: "C", tint: "text-[var(--kind-ink)] bg-muted", one: "coordinator", many: "coordinators" },
  "not known": { letter: "?", tint: "text-muted-foreground bg-muted", one: "of unknown type", many: "of unknown type" },
  running: { letter: "R", tint: "text-state-done bg-state-done/10", one: "running", many: "running" },
  waiting: { letter: "", tint: "border border-current text-muted-foreground", one: "wait", many: "waits" },
  silent: { letter: "", tint: "text-warn bg-warn/10", one: "silent", many: "silent" },
  old: { letter: "", tint: "text-warn bg-warn/10", one: "old", many: "old" },
  "unknown activity": { letter: "U", tint: "text-muted-foreground bg-muted", one: "with unknown activity", many: "with unknown activity" },
}
const DISPLAY = { provider: "Provider", project: "Project", type: "Type", all: "All" }

function Mark({ label, count }: { label: AgentCount; count?: number }) {
  const { plural } = useFormats()
  const { letter, tint, one, many } = MARKS[label]
  return (
    <span data-kind={label === "builder" ? "disk-2" : label === "coordinator" ? "disk-1" : undefined}
      className={`inline-flex shrink-0 items-center gap-1 rounded px-1 text-xs font-semibold tabular-nums ${tint}`}
      title={count === undefined ? label : plural(count, one, many)}>
      <span aria-hidden className="inline-flex items-center gap-1">
        {label === "waiting" ? <Clock className="size-3" />
          : label === "old" ? <ClockAlert className="size-3" />
          : label === "silent" ? <span className="relative"><Activity className="size-3" />
            <span className="absolute inset-x-0 top-1/2 rotate-45 border-t border-current" /></span> : letter}
        {count}
      </span>
      {count !== undefined && <span className="sr-only">{plural(count, one, many)}</span>}
    </span>
  )
}

/** Give the shared grouping switch and a single key for its count marks. */
export function AgentGrouping({ grouping, select }: { grouping: AgentGroup; select: (group: AgentGroup) => void }) {
  const labels = grouping === "type" ? STATES : [...TYPES, ...STATES.filter((state) => state !== "running")]
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-2">
      <label className="flex flex-wrap items-center gap-2 text-xs font-medium">
        Group agents by
        <select value={grouping} onChange={(event) => select(event.target.value as AgentGroup)} className="h-10 rounded-lg border bg-card px-2 text-sm">
          {GROUPS.map((group) => <option key={group} value={group}>{DISPLAY[group]}</option>)}
        </select>
      </label>
      <ul aria-label="Agent count legend" className="flex flex-wrap gap-x-2 gap-y-1">
        {labels.map((label) => <li key={label} className="inline-flex items-center gap-1 text-xs text-muted-foreground"><Mark label={label} /> {label}</li>)}
      </ul>
    </div>
  )
}

/** Group current agents and show retained runs as a flat list when the host is unread. */
export function NowAgents({ runs, grouping, groups, readable }: { runs: Run[]; grouping: AgentGroup; groups: GroupsFile; readable: boolean }) {
  if (!readable) return <RunList runs={runs} groups={groups} />
  return (
    <div aria-label="Agents" className="divide-y border-t">
      {agentSummary(runs, grouping).map(({ name, counts, runs }) => {
        const nameText = grouping === "project" ? projectName(groups, name) : name
        return !runs.length ? <p key={name} className="flex h-7 items-center px-3 text-xs text-muted-foreground">{nameText}</p> : (
          <details key={`${grouping}:${name}`} data-agent-group={name}>
            <summary className="disclosure min-h-10 cursor-pointer list-none flex-wrap items-center gap-2 px-3 text-sm focus-visible:outline-2 focus-visible:outline-ring">
              <span className="mr-auto font-medium wrap-anywhere">{nameText}</span>
              {runs.some(({ item }) => item && waitsForOwner(item)) &&
                <Hand className="size-4 shrink-0 text-destructive" role="img" aria-label="An agent waits for the owner" />}
              {counts.map(({ label, count }) => <Mark key={label} {...{ label, count }} />)}
            </summary>
            <RunList runs={runs} groups={groups} />
          </details>
        )
      })}
    </div>
  )
}

/** Render the compact run rows for a group or an unread computer. */
function RunList({ runs, groups }: { runs: Run[]; groups: GroupsFile }) {
  return <ul className="divide-y border-t bg-muted/25">
    {runs.map((run, index) => <RunRow key={run.id ?? index} {...{ run, groups }} />)}
  </ul>
}

/** Keep the agent and its linked work together and expose reported failure details. */
function RunRow({ run, groups }: { run: Run; groups: GroupsFile }) {
  const { duration } = useFormats()
  const firstLine = [run.name, run.kind, run.model].filter(Boolean).join(" · ")
  const age = run.ageS === null ? "age unknown" : `age ${duration(run.ageS)}`
  const wait = reportedActivity(run) === "waiting" ? run.wait : null
  const state = wait ? `Waits for ${wait}` : run.state
  const quiet = run.quiet ? run.signS === null ? "Silent" : `No sign of life for ${duration(run.signS)}` : null
  const old = run.old ? "Old: last known before the computer stopped answering" : null
  const secondLine = [state, age, quiet, old].filter(Boolean).join(" · ")
  const facts = [
    wait && run.state, run.signS !== null && !run.quiet && `sign of life ${duration(run.signS)} before this data`,
    run.byHand && "Started by hand", run.parent && `Parent: ${run.parent}`, run.folder && `Folder ${run.folder}`,
  ].filter(Boolean)
  const hasItem = run.item || run.itemText
  const project = run.item && projectName(groups, run.item.project)
  return (
    <li data-testid="run" className="relative min-w-0">
      <div className={`grid min-h-10 items-center gap-1 py-1 pr-12 pl-3 text-xs ${hasItem ? "grid-cols-[minmax(0,1fr)_minmax(0,0.65fr)]" : "grid-cols-1"}`}>
        <div className="min-w-0">
          <p className="truncate font-medium" title={firstLine}>{firstLine}</p>
          <p className="truncate text-muted-foreground" title={secondLine}>
            {quiet && <span data-testid="quiet" className="font-medium text-warn">{quiet}</span>}
            {quiet && old && " · "}
            {old && <span data-testid="old" className="text-warn">{old}</span>}
            {(quiet || old) && " · "}{state && `${state} · `}{age}
          </p>
        </div>
        {hasItem && <div className="flex min-w-0 items-center">
        {run.item ? (
          <a href={hrefOf(jumpTo(run.item, groups, { page: "now" }))}
            className="inline-flex min-h-10 min-w-10 flex-1 items-center gap-1 rounded px-1 underline focus-visible:outline-2 focus-visible:outline-ring">
            <ProjectMark project={run.item.project} />
            <span className="max-w-1/2 shrink-0 truncate" title={project ?? undefined}>{project}</span>
            <span className="min-w-0 truncate" title={run.item.title}>{run.item.id} · {run.item.title}</span>
          </a>
        ) : run.itemText ? <p className="truncate text-muted-foreground" title={`Item ${run.itemText} (not in the plan)`}>Item {run.itemText} (not in the plan)</p> : null}
        {run.item && waitsForOwner(run.item) && <OwnerMark itemKey={run.item.key} compact />}
        </div>}
      </div>
      <details>
        <summary aria-label={`About ${run.name ?? run.kind}`} className="absolute top-0 right-1 flex size-10 cursor-pointer list-none items-center justify-center rounded-md text-muted-foreground hover:bg-muted">
          <Info className="size-4" aria-hidden />
        </summary>
        <div className="grid gap-1 px-3 pb-2 text-xs wrap-anywhere">
          <p>{firstLine}</p>
          <p>{secondLine}</p>
          {facts.length > 0 && <p>{facts.join(" · ")}</p>}
          {run.item && <p>{project} · {run.item.id} · {run.item.title}</p>}
          {!run.item && !run.itemText && <p>No item named.</p>}
        </div>
      </details>
    </li>
  )
}
