import { readAgents, type AgentsFile } from "./agents"
import { isClosed, isRule } from "@/model/counts"
import { isRaw, list, need, num, raw, str, strings, type Raw } from "./check"
import { readDeploymentProgress, readDeploymentStatus, type DeploymentCounts, type DeploymentStatus } from "./deployment"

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

export interface Option {
  id: string
  label: string
  /** What the option leads to; "" when the file does not say. */
  consequence: string
}

/** What a question offers to choose from. */
export interface Choices {
  options: Option[]
  default: string | null
  /** A day, YYYY-MM-DD. */
  deadline: string | null
  blocks: string | null
  /** Null while the file names none. */
  refs: string[] | null
  multiple: boolean | null
}

export interface Item {
  project: string
  id: string
  key: string
  title: string
  description: string
  state: ItemState
  deploymentStatus: DeploymentStatus
  track: string | null
  priority: number | null
  dependsOn: string[]
  doneCriteria: string | null
  waitsOnOperator: boolean
  role: string | null
  owner: string | null
  reviewTier: string | null
  estimateHours: number | null
  designRef: string | null
  knowledgeRefs: string[]
  /** Such as "decision": a record, which waits for nobody. */
  kind: string | null
  choices: Choices | null
  /** The parts that an answer is given to, as the file holds them. */
  shown: string[]
  wait: "answer" | "task" | null
  /** The first item it depends on that the plan holds, is unfinished and is no rule. */
  waitsOn: string | null
  claimedBy: string | null
  /** Marked as work of the owner; the mark stays when the item is closed. */
  operator: boolean
  /** The answer that the item records, as it was given in the chat. */
  answer: { text: string; decision: string | null } | null
  note: string | null
  evidence: Evidence[]
  reviews: Review[]
  createdAt: string | null
  updatedAt: string | null
  doneAt: string | null
  cancelReason: string | null
}

export interface HostSample {
  host: string
  cpuPercent: number | null
  ramAvailableBytes: number | null
  diskFreeBytes: number | null
}

export interface DecisionRecord {
  id: string
  text: string | null
  project: string | null
  items: string[]
  attribute: "human" | "agent" | null
  actor: string | null
  at: string | null
  edited: boolean
  superseded: boolean
}

export interface PlanFile {
  generated: string | null
  keeperReadAt: string | null
  headSeq: number | null
  items: Item[]
  deploymentProgress: Map<string, DeploymentCounts>
  /** Entries of `items` that could not be read. */
  unreadable: number
  fleet: HostSample[]
  /** The fleet part is there, but its hosts are no list. */
  fleetUnread: boolean
  agentsView: AgentsFile | null
  /** The plan holds a list of agents that could not be read. */
  agentsViewUnread: boolean
  /** The text of decisions by their id. */
  decisionText: Map<string, string>
  decisions: DecisionRecord[]
  /** "owner/name" on GitHub by the name a reference uses; the only source of an address. */
  repositories: Map<string, string>
}

export const REPOSITORY = /^[A-Za-z0-9][\w.-]*\/[A-Za-z0-9][\w.-]*$/

/** A day that exists, YYYY-MM-DD. */
export const isDay = (text: string) => /^\d{4}-\d\d-\d\d$/.test(text) && new Date(`${text}T00:00:00Z`).toJSON()?.startsWith(text) === true

/** Null when the options cannot be read; a broken part beside them counts as absent. */
function readChoices(value: unknown): Choices | null {
  if (!isRaw(value) || !(value.options === undefined || value.options === null || Array.isArray(value.options))) return null
  const ids = new Set<string>()
  const options: Option[] = []
  for (const entry of list(value.options)) {
    const { id, label, consequence } = raw(entry)
    const known = typeof id === "string" && /^[a-z0-9-]+$/.test(id) && !ids.has(id)
    if (!known || typeof label !== "string" || !label.trim()) return null
    if (!(consequence === undefined || consequence === null || typeof consequence === "string")) return null
    ids.add(id)
    options.push({ id, label, consequence: consequence?.trim() ? consequence : "" })
  }
  const text = (field: unknown) => (typeof field === "string" && field.trim() ? field : null)
  const deadline = text(value.deadline)
  return {
    options,
    default: ids.has(value.default as string) ? (value.default as string) : null,
    deadline: deadline && isDay(deadline) ? deadline : null,
    blocks: text(value.blocks),
    refs: Array.isArray(value.refs) ? strings(value.refs) : null,
    multiple: value.multiple === undefined || value.multiple === null ? null : value.multiple === true,
  }
}

/** Title, description, default and every option, as written; the service digests the same ones. */
export function shownParts(value: Raw): string[] {
  const text = (field: unknown) => (typeof field === "string" ? field : "")
  const choices = raw(value.choices)
  const options = list(choices.options).flatMap((option) => {
    const { id, label, consequence } = raw(option)
    return [text(id), text(label), text(consequence)]
  })
  return [text(value.title), text(value.description), text(choices.default), ...options]
}

/** What is asked, as `value` writes it: an entry of the file, or the question of the service. */
const readQuestion = (value: Raw) => ({
  title: str(value.title) ?? "",
  description: str(value.description) ?? "",
  choices: readChoices(value.choices),
  shown: shownParts(value),
})

/** The item with another question in place of its own. */
export const withQuestion = (item: Item, question: Raw): Item => ({ ...item, ...readQuestion(question) })

const textsBy = (value: unknown, usable: (text: string) => boolean) =>
  new Map(Object.entries(raw(value)).filter((e): e is [string, string] => typeof e[1] === "string" && usable(e[1])))

/** The published D-row identifier used by decision records, evidence and answers. */
export const isDecisionId = (id: string) => /^D-\d+$/.test(id)

/** Read attribution only from explicit fields of a published decision record. */
function readDecisions(value: unknown): DecisionRecord[] {
  return list(value).flatMap((entry) => {
    const row = raw(entry)
    const id = str(row.id)
    if (!id || !isDecisionId(id)) return []
    const attribute = row.attribute === "human" || row.attribute === "agent" ? row.attribute : null
    return [{
      id, text: str(row.text), project: str(row.project), items: strings(row.items),
      attribute, actor: str(row.actor), at: str(row.timestamp) ?? str(row.date),
      edited: row.edited === true, superseded: row.superseded === true,
    }]
  })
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

function readAnswer(value: unknown): Item["answer"] {
  const text = str(raw(value).text)?.trim()
  return text ? { text, decision: str(raw(value).decision_id) } : null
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
    ...readQuestion(value),
    state,
    deploymentStatus: readDeploymentStatus(value.deployment_status),
    track: str(value.track),
    priority: num(value.priority),
    dependsOn: strings(value.depends_on),
    doneCriteria: str(value.done_criteria),
    waitsOnOperator: value.waits_on_operator === true,
    role: str(value.role),
    owner: str(value.owner),
    reviewTier: str(value.review_tier),
    estimateHours: num(value.estimate_h),
    designRef: str(value.design_ref),
    knowledgeRefs: strings(value.kg_refs),
    kind: str(value.kind),
    wait: value.wait === "answer" || value.wait === "task" ? value.wait : null,
    waitsOn: null,
    claimedBy: str(value.claimed_by),
    operator: value.operator === true,
    answer: readAnswer(value.answer),
    note: str(value.note)?.trim() || null,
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
    cancelReason: null,
  }
}

/** The activity window may contain the reason recorded by the Keeper. */
function cancellations(activity: unknown) {
  const reasons = new Map<string, string | null>()
  for (const entry of list(activity)) {
    const { key, type, reason } = raw(entry)
    if (type === "cancelled" && typeof key === "string") reasons.set(key, str(reason)?.trim() || null)
  }
  return reasons
}

/** Read the published plan and index the facts shared by its views. */
export function readPlan(value: unknown): PlanFile {
  const file = need(value, "items")
  const entries = list(file.items)
  const read = entries.flatMap((entry) => (isRaw(entry) ? (readItem(entry) ?? []) : []))
  // A key that stands in two rows is one item, so that counts, lists and its address agree; the later row holds.
  const byKey = new Map(read.map((item) => [item.key, item]))
  const items = [...byKey.values()]
  const reasons = cancellations(file.activity)
  for (const item of items) {
    if (item.state === "cancelled") item.cancelReason = reasons.get(item.key) ?? null
    item.waitsOn =
      item.dependsOn.find((key) => {
        const on = key === item.key ? undefined : byKey.get(key)
        return on && !isClosed(on) && !isRule(on)
      }) ?? null
  }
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
    keeperReadAt: str(file.keeper_read_at),
    headSeq: num(file.head_seq),
    items,
    deploymentProgress: readDeploymentProgress(file.deployment_progress),
    unreadable: entries.length - read.length,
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
    decisionText: textsBy(file.decision_text, (text) => text.trim() !== ""),
    decisions: readDecisions(file.decisions),
    repositories: textsBy(file.repositories, (name) => REPOSITORY.test(name)),
  }
}
