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

const NONE: Data = {}

const files = {
  plan: () => loadFile("./plan.json", readPlan),
  groups: () => loadFile("./groups.json", readGroups),
  agents: () => loadFile("./agents.json", readAgents),
  pulls: () => loadFile("./pull-requests.json", readPulls),
}

let started: { person: number; files: { [K in keyof Data]-?: Promise<NonNullable<Data[K]>> } } | undefined

/** Each file is fetched once per page load and login: what was read for another `person` is not given. */
export function useData(person: number): Data {
  const [held, setHeld] = useState<{ person: number; data: Data }>({ person, data: {} })
  useEffect(() => {
    if (started?.person !== person) {
      started = { person, files: { plan: files.plan(), groups: files.groups(), agents: files.agents(), pulls: files.pulls() } }
    }
    let live = true
    for (const [name, promise] of Object.entries(started.files)) {
      void promise.then((value) => {
        if (live) setHeld((old) => ({ person, data: { ...(old.person === person ? old.data : {}), [name]: value } }))
      })
    }
    return () => {
      live = false
    }
  }, [person])
  return held.person === person ? held.data : NONE
}
