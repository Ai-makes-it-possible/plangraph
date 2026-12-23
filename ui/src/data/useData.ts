import { useEffect, useState } from "react"
import { readAgents, type AgentsFile } from "./agents"
import { readGroups, type GroupsFile } from "./groups"
import { loadFile, type Loaded } from "./load"
import { readPlan, type PlanFile } from "./plan"
import { readPulls, type PullsFile } from "./pulls"

export interface Data {
  plan?: Loaded<PlanFile>
  groups?: Loaded<GroupsFile>
  agents?: Loaded<AgentsFile>
  pulls?: Loaded<PullsFile>
}

const files = {
  plan: () => loadFile("./plan.json", readPlan),
  groups: () => loadFile("./groups.json", readGroups),
  agents: () => loadFile("./agents.json", readAgents),
  pulls: () => loadFile("./pull-requests.json", readPulls),
}

let started: { [K in keyof Data]-?: Promise<NonNullable<Data[K]>> } | undefined

/** Each file is fetched once per page load. */
export function useData(): Data {
  const [data, setData] = useState<Data>({})
  useEffect(() => {
    started ??= { plan: files.plan(), groups: files.groups(), agents: files.agents(), pulls: files.pulls() }
    for (const [name, promise] of Object.entries(started)) {
      void promise.then((value) => setData((old) => ({ ...old, [name]: value })))
    }
  }, [])
  return data
}
