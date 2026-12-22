import type { Agent, AgentsFile } from "@/data/agents"
import type { Item, HostSample } from "@/data/plan"
import { bytes } from "@/lib/format"
import type { ItemIndex } from "./details"

export interface Run {
  name: string | null
  /** The role, or else what runs it. */
  kind: string
  model: string | null
  item: Item | undefined
  /** The item as the agent names it, when the plan does not hold it. */
  itemText: string | null
  ageS: number | null
  state: string | null
}

export interface HostCard {
  host: string
  readable: boolean
  reason: string | null
  collectedAt: string | null
  failed: { source: string; reason: string }[]
  load: { cpu: string | null; ram: string | null; disk: string | null }
  runs: Run[]
}

const REASONS: Record<string, string> = {
  not_collected: "Its agents have not been collected.",
  unreadable: "Its state could not be read.",
  scrub_words_unavailable: "The list of words to hold back was missing, so nothing of it is published.",
}
const RUNTIMES: Record<string, string> = { claude: "Claude session", opencode: "OpenCode", "spawner-run": "Spawned run" }

const words = (code: string) => code.replaceAll("_", " ")
export const reasonWords = (code: string | null) => (code === null ? "No reason is given." : (REASONS[code] ?? words(code)))
export const stateWords = (state: string) => {
  const text = words(state)
  return text.charAt(0).toUpperCase() + text.slice(1)
}

function run(agent: Agent, index: ItemIndex): Run {
  const item = agent.item === null ? undefined : (index.byKey.get(agent.item) ?? index.byKey.get(`${agent.project}:${agent.item}`))
  return {
    name: agent.name,
    kind: agent.role ?? (agent.runtime === null ? "Agent" : (RUNTIMES[agent.runtime] ?? agent.runtime)),
    model: agent.model,
    item,
    itemText: item ? null : agent.item,
    ageS: agent.ageS,
    state: agent.state === null ? null : stateWords(agent.state),
  }
}

/** One card per host that the agent file or the fleet part of the plan names. */
export function hostCards(file: AgentsFile, fleet: HostSample[], index: ItemIndex): HostCard[] {
  const samples = new Map(fleet.map((s) => [s.host, s]))
  const load = (host: string): HostCard["load"] => {
    const s = samples.get(host)
    const size = (value: number | null | undefined) => (value == null ? null : bytes(value))
    return {
      cpu: s?.cpuPercent == null ? null : `${Math.round(s.cpuPercent)} %`,
      ram: size(s?.ramAvailableBytes),
      disk: size(s?.diskFreeBytes),
    }
  }
  const cards: HostCard[] = file.hosts.map((h) => ({
    host: h.host,
    readable: h.readable,
    reason: h.readable ? null : reasonWords(h.reason),
    collectedAt: h.collectedAt,
    failed: h.failedSources.map((f) => ({ source: f.source, reason: reasonWords(f.reason) })),
    load: load(h.host),
    runs: h.agents.map((a) => run(a, index)).sort((a, b) => (a.ageS ?? Infinity) - (b.ageS ?? Infinity)),
  }))
  const known = new Set(cards.map((c) => c.host))
  for (const { host } of fleet) {
    if (known.has(host)) continue
    cards.push({ host, readable: false, reason: "No data about its agents.", collectedAt: null, failed: [], load: load(host), runs: [] })
  }
  return cards.sort((a, b) => Number(b.readable) - Number(a.readable) || a.host.localeCompare(b.host))
}
