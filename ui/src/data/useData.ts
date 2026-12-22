import { useEffect, useState } from "react"
import { readAgents, type AgentsFile } from "./agents"
import { loadFile, type Loaded } from "./load"
import { readPlan, type PlanFile } from "./plan"

export interface Data {
  plan?: Loaded<PlanFile>
  agents?: Loaded<AgentsFile>
}

const files = {
  plan: () => loadFile("./plan.json", readPlan),
  agents: () => loadFile("./agents.json", readAgents),
}

let started: { [K in keyof Data]-?: Promise<NonNullable<Data[K]>> } | undefined

/** Each file is fetched once per page load. */
export function useData(): Data {
  const [data, setData] = useState<Data>({})
  useEffect(() => {
    started ??= { plan: files.plan(), agents: files.agents() }
    for (const [name, promise] of Object.entries(started)) {
      void promise.then((value) => setData((old) => ({ ...old, [name]: value })))
    }
  }, [])
  return data
}
