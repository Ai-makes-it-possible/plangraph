import type { Run } from "./now"

export const PROVIDERS = ["claude", "codex", "agy", "opencode"] as const
// Explicit prefixes precede native names because agy and OpenCode also serve Claude models.
const SPAWNER_MODELS = [
  ["agy", /^(?:omniroute[/:-])?(?:agy[/:-]|gemini[/:]).+/],
  ["opencode", /^(?:omniroute[/:-])?(?:opencode(?:-go|-zen)?|mimo)[/:-].+/],
  ["claude", /^(?:anthropic|claude)[/:].+/],
  ["codex", /^(?:omniroute[/:-])?(?:openai|codex|cx)[/:-]gpt-.+/],
  ["claude", /^(?:claude-.+|sonnet|opus|haiku|fable)$/],
  ["codex", /^gpt-\d/],
  ["agy", /^gemini-\d/],
  ["opencode", /^(?:deepseek-v\d|flint-\d|glm-\d|kimi-k\d|longcat-\d|minimax-m\d|muse-(?:ember|spark)-\d|nemotron-\d|subq-savant-\d)|^beam-free$/],
] as const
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
export const STATES = ["running", "waiting", "silent", "old", "unknown activity"] as const
export type AgentCount = typeof TYPES[number] | typeof STATES[number]

interface AgentRow {
  name: string
  runs: Run[]
  counts: { label: AgentCount; count: number }[]
}

/** The producer's role is authoritative. Unrecognised roles stay unknown. */
const typeOf = (run: Run) => (Object.hasOwn(ROLES, run.role ?? "") ? ROLES[run.role as keyof typeof ROLES] : "not known")

/** Resolve activity from the reported state and wait reason. */
export function reportedActivity(run: Run) {
  const reported = run.state?.toLowerCase()
  // The collector reports a wait for a free place independently of process liveness.
  if (reported === "unknown" && run.wait !== "a free place") return "unknown activity"
  return reported === "waiting" || run.wait ? "waiting" : "running"
}

/** Count old and silent records before using reported activity. */
const stateOf = (run: Run) => run.old ? "old" : run.quiet ? "silent" : reportedActivity(run)

/** Resolve the projected spawner runtime using its published model name. */
function providerOf(run: Run) {
  const runtime = run.provider?.toLowerCase()
  if (runtime !== "spawner-run") return runtime ?? "Not known"
  const model = run.model?.toLowerCase() ?? ""
  return SPAWNER_MODELS.find(([, pattern]) => pattern.test(model))?.[0] ?? "Not known"
}

/** Count each published run once in each grouping, keeping the four standard provider rows. */
export function agentSummary(runs: readonly Run[], grouping: AgentGroup): AgentRow[] {
  const first = grouping === "provider" ? PROVIDERS : grouping === "all" ? ["All"] : []
  const groups = new Map<string, Run[]>(first.map((name) => [name, []]))
  for (const run of runs) {
    const key = grouping === "provider" ? providerOf(run)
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
