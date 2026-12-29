import type { Agent, AgentsFile, Amount, Disk, Resources } from "@/data/agents"
import type { Item, HostSample } from "@/data/plan"
import { basicNumber, BYTES_PER_GIB, compactStorage, plural } from "@/lib/format"
import type { ItemIndex } from "./details"

export interface Run {
  name: string | null
  provider: string | null
  role: string | null
  project: string | null
  /** The role, or else what runs it. */
  kind: string
  model: string | null
  item: Item | undefined
  /** The item as the agent names it, when the plan does not hold it. */
  itemText: string | null
  ageS: number | null
  state: string | null
  /** It has no record of the spawner: a person or a script started it. */
  byHand: boolean
  folder: string | null
  signS: number | null
  quiet: boolean
  /** Its computer did not answer: this is what was last known of it. */
  old: boolean
  /** Tells runs of one name apart; a parent is named by it where the collector saw the parent. */
  id: string | null
  parentId: string | null
  parent: string | null
  /** What it waits for, in words. */
  wait: string | null
}

export interface HostCard {
  host: string
  readable: boolean
  reason: string | null
  collectedAt: string | null
  lastContactAt: string | null
  failed: { source: string; reason: string }[]
  /** A source of the runs was not read, so they may not be all of them. */
  partial: boolean
  /** The fleet sample of the plan. */
  load: { cpu: string | null; ram: string | null; diskFreeBytes: number | null }
  /** What the agent file says about use and allowance. */
  resources: Resources | null
  /** What limits its disk, in words. */
  limit: string | null
  runs: Run[]
  disks: (Disk & { text: string })[] | null
}

export interface Meter {
  label: string
  text: string
  compact?: string
  allowed?: number | null
  /** Used part of what is allowed, 0 to 1; null without both numbers. */
  share: number | null
}

const figure = (n: number, number: typeof basicNumber) => number(n, Number.isInteger(n) ? undefined : 1)

/** A source named after a number stands for its measurement, not for runs. */
const NUMBERS = ["cores", "memory", "disk", "places", "disks"]

/** `sample` is what the fleet sample says of this number; it stands in where the use is not measured. `cut` says that the measurement did not end: what is missing then was not read. */
function meter(label: string, unit: string, { used, allowed, total }: Amount, machine: boolean, sample: string | null, cut: boolean,
  number: typeof basicNumber, sizeNumber?: (value: number) => string): Meter {
  const missing = cut ? "not read" : "not measured"
  const describe = (amount: (value: number, limit: number | null) => string, older: string | null) =>
    used !== null && allowed !== null
      ? amount(used, allowed)
      : used !== null
        ? `${amount(used, null)} used, allowance ${missing}`
        : older !== null
          ? `${cut ? "not read, " : ""}older sample: ${older}` + (allowed === null ? "" : `, ${amount(allowed, null)} allowed`)
          : allowed !== null
            ? `use ${missing}, ${amount(allowed, null)} allowed`
            : missing
  const storage = label === "Memory" || label === "Disk"
  const sizeText = (value: number, limit: number | null) => compactStorage(value, limit, sizeNumber)
  const main = describe(storage ? (value, limit) => `${sizeText(value, limit)} ${unit}`
    : (value, limit) => `${figure(value, number)}${limit === null ? "" : ` of ${figure(limit, number)}`} ${unit}`, sample)
  const compact = storage ? describe(sizeText, sample) : main
  const size = !machine ? "" : total !== null
    ? `, machine has ${storage ? sizeText(total, null) : figure(total, number)}`
    : main === missing ? "" : `, machine size ${missing}`
  return { label, text: main + size, compact, allowed, share: used !== null && allowed !== null && allowed > 0 ? Math.min(used / allowed, 1) : null }
}

/** Describe machine totals and give storage rows compact readings. */
export function meters(r: Resources, load: HostCard["load"] = { cpu: null, ram: null, diskFreeBytes: null }, failed: HostCard["failed"] = [],
  byHand = 0, number = basicNumber, sizeNumber?: (value: number) => string): Meter[] {
  const places = meter("Places", "places", r.places, false, null, failed.some((f) => f.source === "places"), number)
  // Places count the spawner's runs alone, so the agents beside them are said with them.
  if (byHand) places.text += `, and ${plural(byHand, "agent", "agents", number)} started by hand`
  const cut = (number: string) => failed.some((f) => f.source === number)
  const disk = load.diskFreeBytes
  return [
    meter("Cores", "cores", r.cores, true, load.cpu && `${load.cpu} of CPU in use`, cut("cores"), number),
    meter("Memory", "memory", r.memoryGb, true, load.ram && `${load.ram} free`, cut("memory"), number, sizeNumber),
    meter("Disk", "disk", r.diskGb, true, disk === null ? null : `${compactStorage(disk / BYTES_PER_GIB, null, sizeNumber)} free`,
      cut("disk"), number, sizeNumber),
    places,
  ]
}

/** Every reason `pg-spawnd agents-view` writes; each sentence says only what holds wherever its word is written. */
const REASONS: Record<string, string> = {
  not_collected: "Its agents have not been collected.",
  source_unreadable: "No list of its agents was read.",
  unreadable: "Its agents are not known in full; the exact reason is not given.",
  invalid_response: "No usable answer from this computer was read.",
  no_route: "No way to reach this computer is set up.",
  ssh_failed: "Asking this computer for its agents failed.",
  timeout: "No result came in time.",
  config_unreadable: "The configuration holds no usable list of computers.",
  missing: "A file or folder of it was not found.",
  denied: "Reading a file or folder of it is not allowed.",
  invalid: "Something in it is not valid.",
  scrub_words_unavailable: "The list of words to hold back could not be used, so nothing of it is published.",
}
const RUNTIMES: Record<string, string> = { claude: "Claude session", codex: "Codex", opencode: "OpenCode", gemini: "Gemini", agy: "agy", "spawner-run": "Spawned run" }

const WAITS: Record<string, string> = {
  owner: "an answer of the owner",
  place: "a free place",
  review: "a review",
  run: "a run that it started",
  tests: "tests",
  build: "a build",
  ci: "CI of a pull request",
  merge_queue: "the merge queue",
  agents: "its agents",
}

const words = (code: string) => code.replaceAll("_", " ")
/** Use existing reason labels; a chain reason already in words can stand on its own. */
export const reasonWords = (code: string | null, verbatim = false) => {
  if (code === null) return "No reason is given."
  return Object.hasOwn(REASONS, code) ? REASONS[code]! : verbatim ? code : `Reason: ${code}`
}
export const stateWords = (state: string) => {
  const text = words(state)
  return text.charAt(0).toUpperCase() + text.slice(1)
}

function run(agent: Agent, index: ItemIndex, old: boolean): Run {
  const item = agent.item === null ? undefined : (index.byKey.get(agent.item) ?? index.byKey.get(`${agent.project}:${agent.item}`))
  return {
    name: agent.name,
    provider: agent.runtime,
    role: agent.role,
    project: agent.project ?? item?.project ?? null,
    kind: agent.role ?? (agent.runtime === null ? "Agent" : (RUNTIMES[agent.runtime] ?? agent.runtime)),
    model: agent.model,
    item,
    itemText: item ? null : agent.item,
    ageS: agent.ageS,
    state: agent.state === null ? null : stateWords(agent.state),
    byHand: agent.startedBy === "hand",
    folder: agent.folder,
    signS: agent.signS,
    quiet: agent.quiet,
    old,
    id: agent.id,
    parentId: agent.parentId,
    parent: agent.parent,
    wait: agent.wait === null ? null : (WAITS[agent.wait] ?? words(agent.wait)),
  }
}

/** Format the used, free and total disk readings independently. */
function disk(value: Disk, sizeNumber?: (value: number) => string) {
  const { usedGb, freeGb, totalGb, reason } = value
  const known = usedGb !== null && freeGb !== null && totalGb !== null
  const text = known ? `${compactStorage(usedGb, null, sizeNumber)} used, ${compactStorage(freeGb, null, sizeNumber)} free of ${compactStorage(totalGb, null, sizeNumber)}` : reasonWords(reason)
  return { ...value, text }
}

/**
 * One card per host that the agent file names; the fleet part of the plan then only gives their
 * load, by id. Where no agent file names a host, the hosts of the fleet part stand.
 */
export function hostCards(file: AgentsFile | null, fleet: HostSample[], index: ItemIndex, number = basicNumber, sizeNumber?: (value: number) => string): HostCard[] {
  const samples = new Map(fleet.map((s) => [s.host, s]))
  const load = (id: string): HostCard["load"] => {
    const s = samples.get(id)
    const size = (value: number | null | undefined) => (value == null ? null : compactStorage(value / BYTES_PER_GIB, null, sizeNumber))
    return {
      cpu: s?.cpuPercent == null ? null : `${number(Math.round(s.cpuPercent))} %`,
      ram: size(s?.ramAvailableBytes),
      diskFreeBytes: s?.diskFreeBytes ?? null,
    }
  }
  const cards: HostCard[] = (file?.hosts ?? []).map((h) => {
    // The id the file gives, else exactly the name; nothing is guessed.
    const id = h.hostId ?? h.host
    const unread = h.agents === null
    return {
      host: h.host,
      readable: h.readable && !unread,
      reason: !h.readable ? reasonWords(h.reason) : unread ? "Its agents could not be read." : null,
      collectedAt: h.collectedAt,
      lastContactAt: h.lastContactAt,
      failed: h.failedSources.map((f) => ({ source: f.source, reason: reasonWords(f.reason) })),
      partial: h.failedSources.some((f) => !NUMBERS.includes(f.source)),
      load: load(id),
      resources: h.resources,
      limit: h.limitedByDrive && `Limited by drive ${h.limitedByDrive}`,
      disks: h.disks?.map((value) => disk(value, sizeNumber)) ?? null,
      runs: (h.agents ?? []).map((a) => run(a, index, !h.readable)).sort((a, b) => (a.ageS ?? Infinity) - (b.ageS ?? Infinity)),
    }
  })
  // The fleet part may still use older names, which would show one computer twice.
  for (const { host } of cards.length ? [] : fleet) {
    const reason = file ? "No data about its agents." : "No list of agents."
    cards.push({ host, readable: false, reason, collectedAt: null, lastContactAt: null, failed: [], partial: false, load: load(host), resources: null, limit: null, runs: [], disks: null })
  }
  return cards.sort((a, b) => Number(b.readable) - Number(a.readable) || a.host.localeCompare(b.host))
}
