import type { Run } from "./now"

export const PROVIDERS = ["claude", "codex", "agy", "opencode"] as const
const ROLES = {
  implement: "writer", writer: "writer", fix: "writer",
  review: "reviewer", reviewer: "reviewer", judge: "reviewer", research: "reviewer",
  test: "tester", tester: "tester", check: "tester",
  build: "builder", builder: "builder",
  coordinate: "coordinator", coordinator: "coordinator", orchestrate: "coordinator", drive: "coordinator",
} as const
export const GROUPS = ["provider", "project", "type", "all"] as const
export type AgentGroup = typeof GROUPS[number]
export const TYPES = ["writer", "reviewer", "tester", "builder", "coordinator", "not known"] as const
const STATES = ["running", "waiting", "silent", "old"] as const
export type AgentCount = typeof TYPES[number] | typeof STATES[number]

interface AgentRow {
  name: string
  runs: Run[]
  counts: { label: AgentCount; count: number }[]
}

/** The producer's role is authoritative. Unrecognised roles stay unknown. */
const typeOf = (run: Run) => (Object.hasOwn(ROLES, run.role ?? "") ? ROLES[run.role as keyof typeof ROLES] : "not known")

/** Assign each run to a single state, giving stale and silent records precedence over waits. */
const stateOf = (run: Run) => run.old ? "old" : run.quiet ? "silent" : run.wait ? "waiting" : "running"

/** Count each published run once in each grouping, keeping the four standard provider rows. */
export function agentSummary(runs: readonly Run[], grouping: AgentGroup): AgentRow[] {
  const first = grouping === "provider" ? PROVIDERS : grouping === "all" ? ["All"] : []
  const groups = new Map<string, Run[]>(first.map((name) => [name, []]))
  for (const run of runs) {
    const key = grouping === "provider" ? run.provider?.toLowerCase() ?? "Not known"
      : grouping === "project" ? run.project ?? "No project"
      : grouping === "type" ? typeOf(run) : "All"
    const list = groups.get(key)
    if (list) list.push(run)
    else groups.set(key, [run])
  }
  const names = [...first, ...[...groups.keys()].filter((key) => !first.some((name) => name === key)).sort()]
  return names.map((name) => {
    const agents = groups.get(name)!
    const counts = new Map<AgentCount, number>()
    for (const run of agents) {
      const state = stateOf(run)
      const label = grouping !== "type" && state === "running" ? typeOf(run) : state
      counts.set(label, (counts.get(label) ?? 0) + 1)
    }
    return { name, runs: agents, counts: [...TYPES, ...STATES].flatMap((label) =>
      counts.has(label) ? [{ label, count: counts.get(label)! }] : []) }
  })
}
