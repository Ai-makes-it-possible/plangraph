import { useMemo } from "react"
import { Badge } from "@/components/ui/badge"
import type { HostHistory } from "@/data/resourceHistory"
import { ResourceHistory, useResourceHistory } from "./ResourceHistory"
import type { AgentsFile } from "@/data/agents"
import { projectName, type GroupsFile } from "@/data/groups"
import type { Loaded } from "@/data/load"
import type { PlanFile } from "@/data/plan"
import { duration, plural, secondsSince } from "@/lib/format"
import { hrefOf } from "@/lib/route"
import { useNow } from "@/lib/useNow"
import { waitsForOwner } from "@/model/counts"
import { indexItems } from "@/model/details"
import { jumpTo } from "@/model/jump"
import { hostCards, meters, type HostCard, type Meter, type Run } from "@/model/now"
import { trees } from "@/model/nowTree"
import type { BatchesFile } from "@/model/nowBatches"
import { Note } from "@/shell/Note"
import { NowTrees } from "./NowTrees"
import { BatchList } from "./NowBatches"
import { OwnerMark } from "./OwnerMark"
import { ProjectMark } from "./ProjectMark"

/** Join current cards and their published resource history by computer name. */
export function NowPage({ batches, ...props }: { plan: PlanFile | null; agents: Loaded<AgentsFile> | undefined; groups: GroupsFile; batches?: Loaded<BatchesFile> }) {
  return (
    <div className="mx-auto flex max-w-6xl flex-col gap-3 p-3 sm:p-4">
      <h1 className="sr-only">Now</h1>
      <BatchList batches={batches} />
      <AgentCards {...props} />
    </div>
  )
}

/** Keep the existing agent and computer panels visible below the batch list. */
function AgentCards({ plan, agents, groups }: { plan: PlanFile | null; agents: Loaded<AgentsFile> | undefined; groups: GroupsFile }) {
  const now = useNow()
  const history = useResourceHistory()
  // Without agents.json the older list inside the plan is all there is.
  const file = agents?.ok ? agents.data : (plan?.agentsView ?? null)
  const index = useMemo(() => indexItems(plan?.items ?? []), [plan])
  const cards = useMemo(() => hostCards(file, plan?.fleet ?? [], index), [file, plan, index])

  if (!agents) return <Note>Loading the agents…</Note>
  const failure = agents.ok ? null : agents.reason === "missing" ? "No agents.json." : "agents.json could not be read."
  const age = file && secondsSince(file.generatedAt, now)
  const allHistory = history?.ok && agents.ok && history.data.generated === agents.data.generatedAt ? history.data.hosts : []
  const byHost = new Map(allHistory.flatMap((row) => {
    const name = row.host ?? (agents.ok ? agents.data.hosts[row.index]?.host : undefined)
    return name ? [[name, row] as const] : []
  }))
  return (
    <>
      {file ? (
        <p className="text-xs text-muted-foreground">
          {failure && `${failure} This is the older list inside the plan. `}
          {age === null ? "Time of this data unknown." : `Agents as of ${duration(age)} ago. Running times are as of then.`}
        </p>
      ) : (
        <Note>{unreadable(agents, plan) || "No data about agents yet."}</Note>
      )}
      {file !== null && file.unreadable > 0 && (
        <p className="text-sm text-warn">
          {file.unreadable} entries of {agents.ok ? "agents.json" : "the list of agents in plan.json"} could not be read and are not shown.
        </p>
      )}
      {plan?.fleetUnread && <p className="text-sm text-warn">The hosts named in plan.json could not be read.</p>}
      {file && !cards.length && <Note>No host is named in the data.</Note>}
      {history && !byHost.size && <p className="text-xs text-muted-foreground">{history.ok ? history.data.reason ?? "No matching 24-hour resource history yet." : "Resource history unavailable."}</p>}
      <NowTrees trees={trees(cards)} />
      <div className="grid grid-cols-[repeat(auto-fill,minmax(min(21rem,100%),1fr))] items-start gap-3">
        {cards.map((card) => (
          <Host
            key={card.host}
            card={card}
            age={secondsSince(card.collectedAt, now)}
            contact={secondsSince(card.lastContactAt, now)}
            groups={groups}
            history={byHost.get(card.host)}
            historyDisks={file?.hosts.find((host) => host.host === card.host)?.disks ?? []}
          />
        ))}
      </div>
    </>
  )
}

/** The files that hold a list of agents and could not be read, each named. */
const unreadable = (agents: Loaded<AgentsFile>, plan: PlanFile | null) =>
  [
    !agents.ok && agents.reason !== "missing" && "agents.json could not be read.",
    plan?.agentsViewUnread && "The list of agents in plan.json could not be read.",
  ]
    .filter(Boolean)
    .join(" ")

function Bar({ meter }: { meter: Meter }) {
  return (
    <div className="flex flex-col gap-0.5">
      <p className="text-xs">
        <span className="text-muted-foreground">{meter.label}</span> <span className="font-medium">{meter.text}</span>
      </p>
      {meter.share !== null && (
        <div
          role="progressbar"
          aria-label={`${meter.label} used of what is allowed`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(meter.share * 100)}
          className="h-1.5 overflow-hidden rounded-full bg-foreground/10"
        >
          <div className="h-full bg-ring" style={{ width: `${meter.share * 100}%` }} />
        </div>
      )}
    </div>
  )
}

function Disks({ disks }: { disks: NonNullable<HostCard["disks"]> }) {
  return (
    <div className="flex flex-col gap-0.5 text-xs">
      <p className="text-muted-foreground">{plural(disks.length, "disk")}</p>
      <ul>
        {disks.map((disk) => (
          <li key={disk.name} data-testid="disk" className="flex flex-wrap gap-x-2 [overflow-wrap:anywhere]">
            <span className="min-w-0 font-mono">{disk.name}</span>
            <span className="font-medium">{disk.text}</span>
            {disk.watched && <span className="text-muted-foreground">watched by admission</span>}
          </li>
        ))}
      </ul>
    </div>
  )
}

function Host({ card, age, contact, groups, history, historyDisks }: {
  card: HostCard; age: number | null; contact: number | null; groups: GroupsFile;
  history: HostHistory | undefined; historyDisks: readonly { name: string }[];
}) {
  return (
    <section data-testid="host-card" className="min-w-0 rounded-xl border bg-card">
      <header className="flex flex-col gap-1 px-3 py-2 not-last:border-b">
        <div className="flex items-center gap-2">
          <h2 className="min-w-0 flex-1 truncate text-base font-bold">{card.host}</h2>
          {card.readable ? (
            // With a source unread, the number is only of what was read.
            <Badge variant="outline">{plural(card.runs.length, "run") + (card.partial ? " read" : "")}</Badge>
          ) : (
            <Badge variant="destructive">not read</Badge>
          )}
        </div>
        {card.resources ? (
          <div data-testid="load" className="flex flex-col gap-1">
            {meters(card.resources, card.load, card.failed, card.runs.filter((run) => run.byHand).length).map((meter) => (
              <Bar key={meter.label} meter={meter} />
            ))}
          </div>
        ) : (
          <dl data-testid="load" className="flex flex-wrap gap-x-4 text-xs">
            {(
              [
                ["CPU", card.load.cpu],
                ["Free memory", card.load.ram],
                ["Free disk", card.load.disk],
              ] as const
            ).map(([name, value]) => (
              <div key={name} className="flex gap-1">
                <dt className="text-muted-foreground">{name}</dt>
                <dd className="font-medium">{value ?? "not measured"}</dd>
              </div>
            ))}
          </dl>
        )}
        {card.disks && <Disks disks={card.disks} />}
        {history && <ResourceHistory history={history} disks={historyDisks} />}
        {card.limit && <p className="text-sm text-warn">{card.limit}</p>}
        {card.reason && <p className="text-sm text-warn [overflow-wrap:anywhere]">{card.reason}</p>}
        <p className="text-xs text-muted-foreground">
          {age !== null ? `Last data ${duration(age)} old` : card.readable ? "" : "Age of its last data unknown"}
        </p>
        {contact !== null && (
          <p data-testid="last-contact" className="text-xs text-muted-foreground">
            Last contact {duration(contact)} ago
          </p>
        )}
        {card.failed.map((f) => (
          <p key={f.source} className="text-xs text-warn [overflow-wrap:anywhere]">
            Not read: {f.source}. {f.reason}
          </p>
        ))}
      </header>
      {card.runs.length ? (
        <ul className="divide-y">
          {card.runs.map((run, i) => (
            <RunRow key={i} run={run} groups={groups} />
          ))}
        </ul>
      ) : (
        card.readable && (
          <p className="px-3 py-2 text-sm text-muted-foreground">{card.partial ? "No runs in what could be read." : "No runs in the spawner's records."}</p>
        )
      )}
    </section>
  )
}

function RunRow({ run, groups }: { run: Run; groups: GroupsFile }) {
  return (
    <li data-testid="run" className="flex flex-col gap-1 px-3 py-2">
      <p className="flex flex-wrap items-baseline gap-x-2 text-sm">
        <span className="font-medium">{run.kind}</span>
        {run.model && <span className="min-w-0 text-muted-foreground [overflow-wrap:anywhere]">{run.model}</span>}
      </p>
      <p className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
        {run.state && <span className="font-medium text-foreground">{run.state}</span>}
        <span>{run.ageS === null ? "running time unknown" : `running ${duration(run.ageS)}`}</span>
        {run.signS !== null && !run.quiet && <span>sign of life {duration(run.signS)} before this data</span>}
        {run.byHand && <span>Started by hand</span>}
        {run.parent && <span className="min-w-0 [overflow-wrap:anywhere]">Parent: {run.parent}</span>}
        {run.folder && <span className="min-w-0 [overflow-wrap:anywhere]">Folder {run.folder}</span>}
        {run.name && <span className="min-w-0 font-mono [overflow-wrap:anywhere]">{run.name}</span>}
      </p>
      {run.quiet && run.signS !== null && (
        <p data-testid="quiet" className="text-xs font-medium text-warn">
          No sign of life for {duration(run.signS)}
        </p>
      )}
      {run.wait && <p className="text-xs font-medium">Waits for {run.wait}</p>}
      {run.old && (
        <p data-testid="old" className="text-xs text-warn">
          Old: last known before the computer stopped answering
        </p>
      )}
      {run.item ? (
        <a
          href={hrefOf(jumpTo(run.item, groups, { page: "now" }))}
          className="flex min-h-11 flex-col justify-center rounded-lg border px-2.5 py-1 outline-none hover:bg-muted/60 focus-visible:ring-[3px] focus-visible:ring-ring"
        >
          <span className="flex min-w-0 items-center gap-1.5 font-mono text-xs text-muted-foreground">
            <ProjectMark project={run.item.project} />
            <span className="truncate">
              {projectName(groups, run.item.project)} · {run.item.id}
            </span>
          </span>
          <span className="line-clamp-2 text-sm [overflow-wrap:anywhere]">{run.item.title}</span>
        </a>
      ) : (
        <p className="text-sm text-muted-foreground [overflow-wrap:anywhere]">
          {run.itemText ? `Item ${run.itemText} (not in the plan)` : "No item named."}
        </p>
      )}
      {run.item && waitsForOwner(run.item) && <OwnerMark itemKey={run.item.key} />}
    </li>
  )
}
