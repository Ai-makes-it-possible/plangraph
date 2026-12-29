import { useMemo } from "react"
import { useResourceHistory } from "@/data/resourceHistory"
import { NowHost } from "./NowHost"
import { AgentGrouping } from "./NowAgents"
import { PageTitle } from "@/shell/PageTitle"
import { usePageOptions } from "@/lib/usePageOptions"
import { GROUPS } from "@/model/agentSummary"
import type { AgentsFile } from "@/data/agents"
import { type GroupsFile } from "@/data/groups"
import type { Loaded } from "@/data/load"
import type { PlanFile } from "@/data/plan"
import { secondsSince } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { useNow } from "@/lib/useNow"
import { indexItems } from "@/model/details"
import { hostCards } from "@/model/now"
import { trees } from "@/model/nowTree"
import type { BatchesFile } from "@/model/nowBatches"
import { Note } from "@/shell/Note"
import { BatchList } from "./NowBatches"
import { NowTrees } from "./NowTrees"
import { ProjectProgress } from "./ProjectProgress"

/** Join current cards and their published resource history by computer name. */
export function NowPage({ plan, agents, groups, batches }: { plan: PlanFile | null; agents: Loaded<AgentsFile> | undefined; groups: GroupsFile; batches?: Loaded<BatchesFile> }) {
  const { duration, number, storageNumber } = useFormats()
  const now = useNow()
  const history = useResourceHistory()
  const { options, setOptions } = usePageOptions()
  const grouping = GROUPS.find((value) => value === options.get("agents")) ?? "provider"
  // Without agents.json the older list inside the plan is all there is.
  const file = agents?.ok ? agents.data : (plan?.agentsView ?? null)
  const index = useMemo(() => indexItems(plan?.items ?? []), [plan])
  const cards = useMemo(() => hostCards(file, plan?.fleet ?? [], index, number, storageNumber), [file, plan, index, number, storageNumber])

  if (!agents) return <div className="p-3"><PageTitle>Now</PageTitle><Note>Loading the agents…</Note></div>
  const failure = agents.ok ? null : agents.reason === "missing" ? "No agents.json." : "agents.json could not be read."
  const age = file && secondsSince(file.generatedAt, now)
  const allHistory = history?.ok && agents.ok && history.data.generated === agents.data.generatedAt ? history.data.hosts : []
  const byHost = new Map(allHistory.flatMap((row) => {
    const name = row.host ?? (agents.ok ? agents.data.hosts[row.index]?.host : undefined)
    return name ? [[name, row] as const] : []
  }))
  return (
    <div className="mx-auto flex max-w-7xl flex-col gap-3 p-3 sm:p-4">
      <PageTitle controls={file && <p className="text-xs text-muted-foreground" title="Running times are as of this reading.">
        {age === null ? "Data time unknown" : `${duration(age)} ago`}
      </p>}>Now</PageTitle>
      <ProjectProgress groups={groups} now={now} />
      <BatchList batches={batches} />
      {agents && !agents.ok && (file ? <p className="text-xs text-warn">{failure} This is the older list inside the plan.</p> : (
        <Note>{unreadable(agents, plan) || "No data about agents yet."}</Note>
      ))}
      {file !== null && file.unreadable > 0 && (
        <p className="text-sm text-warn">
          {number(file.unreadable)} entries of {agents.ok ? "agents.json" : "the list of agents in plan.json"} could not be read and are not shown.
        </p>
      )}
      {plan?.fleetUnread && <p className="text-sm text-warn">The hosts named in plan.json could not be read.</p>}
      {file && !cards.length && <Note>No host is named in the data.</Note>}
      {history && !byHost.size && <p className="text-xs text-warn">{history.ok ? history.data.reason ?? "No matching 24-hour resource history yet." : "Resource history unavailable."}</p>}
      {!!cards.length && <AgentGrouping grouping={grouping} select={(value) => setOptions({ agents: value })} />}
      <div className="grid items-start gap-3 md:grid-cols-2 min-[1360px]:grid-cols-4">
        {cards.map((card) => (
          <NowHost
            key={card.host}
            card={card}
            age={secondsSince(card.collectedAt, now)}
            contact={secondsSince(card.lastContactAt, now)}
            groups={groups}
            history={byHost.get(card.host)}
            grouping={grouping}
          />
        ))}
      </div>
      <NowTrees trees={trees(cards)} />
    </div>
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
