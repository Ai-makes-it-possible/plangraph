import { readAgents, type AgentsFile } from "./agents"
import { isRaw, list, need, num, raw, str, strings, type Raw } from "./check"

export const STATES = ["open", "claimed", "in_review", "done", "cancelled"] as const
export type ItemState = (typeof STATES)[number]

export interface Evidence {
  kind: string
  at: string | null
  verified: boolean
  commit: string | null
  repo: string | null
  prs: number[]
  decision: string | null
  host: string | null
  /** The hosts a deployment reached, each with the revision it runs. */
  hosts: { host: string; revision: string | null }[]
  /** The revisions a deployment landed. */
  landings: string[]
}

export interface Review {
  reviewer: string
  family: string | null
}

export interface Item {
  project: string
  id: string
  key: string
  title: string
  description: string
  state: ItemState
  track: string | null
  priority: number | null
  dependsOn: string[]
  doneCriteria: string | null
  waitsOnOperator: boolean
  role: string | null
  /** Such as "decision": a record, which waits for nobody. */
  kind: string | null
  claimedBy: string | null
  evidence: Evidence[]
  reviews: Review[]
  createdAt: string | null
  updatedAt: string | null
  doneAt: string | null
}

export interface HostSample {
  host: string
  cpuPercent: number | null
  ramAvailableBytes: number | null
  diskFreeBytes: number | null
}

export interface PlanFile {
  generated: string | null
  headSeq: number | null
  items: Item[]
  /** Entries of `items` that could not be read. */
  unreadable: number
  fleet: HostSample[]
  /** The fleet part is there, but its hosts are no list. */
  fleetUnread: boolean
  agentsView: AgentsFile | null
  /** The plan holds a list of agents that could not be read. */
  agentsViewUnread: boolean
}

function readEvidence(value: unknown): Evidence {
  const entry = raw(value)
  const ref = raw(entry.ref)
  const prs = [ref.pr, ...list(ref.prs).map((p) => raw(p).pr)].flatMap((p) => num(p) ?? [])
  return {
    kind: str(entry.kind) ?? "evidence",
    at: str(entry.at),
    verified: entry.verified === true,
    commit: str(ref.sha) ?? str(ref.commit) ?? str(ref.merged_head),
    repo: str(ref.repo),
    prs: [...new Set(prs)],
    decision: str(ref.id)?.startsWith("D-") ? str(ref.id) : str(ref.decision_id),
    host: str(ref.host),
    hosts: Object.entries(raw(ref.hosts)).map(([host, revision]) => ({ host, revision: str(revision) })),
    landings: strings(ref.landings),
  }
}

function readItem(value: Raw): Item | null {
  const project = str(value.project)
  const key = str(value.key)
  const state = STATES.find((s) => s === value.state)
  if (!project || !key || !state) return null
  return {
    project,
    id: str(value.id) ?? key.slice(key.indexOf(":") + 1),
    key,
    title: str(value.title) ?? "",
    description: str(value.description) ?? "",
    state,
    track: str(value.track),
    priority: num(value.priority),
    dependsOn: strings(value.depends_on),
    doneCriteria: str(value.done_criteria),
    waitsOnOperator: value.waits_on_operator === true,
    role: str(value.role),
    kind: str(value.kind),
    claimedBy: str(value.claimed_by),
    evidence: list(value.evidence).map(readEvidence),
    reviews: list(value.reviews)
      .map(raw)
      .flatMap((r) => {
        const reviewer = str(r.reviewer)
        return reviewer ? { reviewer, family: str(r.family) } : []
      }),
    createdAt: str(value.created_at),
    updatedAt: str(value.updated_at),
    doneAt: str(value.done_at),
  }
}

export function readPlan(value: unknown): PlanFile {
  const file = need(value, "items")
  const entries = list(file.items)
  const items = entries.flatMap((entry) => (isRaw(entry) ? (readItem(entry) ?? []) : []))
  let agentsView: AgentsFile | null = null
  let agentsViewUnread = false
  // The older view is only a fallback: a broken one costs nothing but itself.
  if (file.agents_view !== undefined && file.agents_view !== null) {
    try {
      agentsView = readAgents(file.agents_view)
    } catch {
      agentsViewUnread = true
    }
  }
  const hosts = isRaw(file.fleet) ? file.fleet.hosts : file.fleet
  return {
    fleetUnread: hosts !== undefined && !Array.isArray(hosts),
    generated: str(file.generated),
    headSeq: num(file.head_seq),
    items,
    unreadable: entries.length - items.length,
    fleet: list(raw(file.fleet).hosts)
      .map(raw)
      .flatMap((h) => {
        const host = str(h.host_id)
        const sample = raw(h.sample)
        if (!host) return []
        return {
          host,
          cpuPercent: num(sample.cpu_percent),
          ramAvailableBytes: num(sample.ram_available_bytes),
          diskFreeBytes: num(sample.disk_free_bytes),
        }
      }),
    agentsView,
    agentsViewUnread,
  }
}
