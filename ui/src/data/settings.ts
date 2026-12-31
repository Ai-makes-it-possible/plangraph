import { isRaw, need, num, raw, str, strings, type Raw } from "./check"

export type InForce = "yes" | "no" | "unknown"

/** One setting as `plangraph settings-export` writes it. */
export interface Setting {
  id: string
  subject: string
  name: string
  value: string | null
  default: string | null
  hidden: boolean
  file: string
  line: number | null
  hosts: string
  projects: string
  inForce: InForce
  registry: boolean
  running: string | null
  reason: string | null
  /** When the service that reports this setting last answered. */
  answeredAt: string | null
  /** The computer whose service said `running`; `inForce` holds for that one. */
  seenOn: string | null
}

export interface SettingsFile {
  generatedAt: string | null
  settings: Setting[]
  /** Files that could not be read, so that their settings are missing. */
  faults: string[]
  /** Entries that are skipped because they cannot be used. */
  unreadable: number
  changes: Map<string, SettingChange>
  changesUnreadable: boolean
}

export interface SettingWish {
  seq: number
  value: number | null
  at: string | null
  unreadable: boolean
}

export interface SettingChange {
  seq: number
  target: number | null
  state: "saved" | "waiting" | "refused" | "undone" | "unknown"
  link: string | null
  reason: string | null
}

export interface EditBounds {
  min: number
  max: number
}

/** Accept the edit controls named by the owner service. */
export function readEditBounds(value: unknown): Map<string, EditBounds> {
  return new Map(Object.entries(raw(value)).flatMap(([id, entry]) => {
    const bounds = raw(entry)
    const [min, max] = [num(bounds.min), num(bounds.max)]
    return min !== null && max !== null && min <= max ? [[id, { min, max }]] : []
  }))
}

/** A Keeper wish holds its event number even when the service cannot read it. */
export function readWishes(value: unknown): Map<string, SettingWish> {
  return new Map(Object.entries(raw(value)).flatMap(([id, entry]) => {
    const wish = raw(entry)
    const seq = num(wish.seq)
    return seq === null ? [] : [[id, { seq, value: num(wish.value), at: str(wish.at), unreadable: wish.unreadable === true }]]
  }))
}

/** A forge link must be a plain HTTPS link. */
function pullLink(value: unknown): string | null {
  if (typeof value !== "string") return null
  try {
    const url = new URL(value)
    return url.protocol === "https:" && !url.username && !url.password ? url.href : null
  } catch {
    return null
  }
}

/** The most recently published forge observations, indexed by setting and Keeper event. */
function changes(value: unknown): Map<string, SettingChange> {
  return new Map(Object.entries(raw(value)).flatMap(([id, entry]) => {
    const row = raw(entry)
    const seq = num(row.seq)
    const state = row.state
    if (seq === null || (state !== "saved" && state !== "waiting" && state !== "refused" && state !== "undone" && state !== "unknown")) return []
    const link = pullLink(row.link)
    if (state === "waiting" && link === null) {
      return [[id, { seq, state: "unknown", target: null, link, reason: "the pull request link could not be read" }]]
    }
    return [[id, { seq, state, target: num(row.target), link, reason: str(row.reason) }]]
  }))
}

/** One row, or null where it has no id or name. */
function setting(row: Raw): Setting | null {
  const [id, name] = [str(row.id), str(row.name)]
  if (!id || !name) return null
  return {
    id,
    name,
    subject: str(row.subject) ?? "Other",
    value: str(row.value),
    default: str(row.default),
    hidden: row.hidden === true,
    file: str(row.file) ?? "",
    line: num(row.line),
    hosts: str(row.hosts) ?? "",
    projects: str(row.projects) ?? "",
    inForce: row.in_force === "yes" || row.in_force === "no" ? row.in_force : "unknown",
    registry: row.registry === true,
    running: str(row.running),
    reason: str(row.reason),
    answeredAt: str(row.answered_at),
    seenOn: str(row.seen_on),
  }
}

/** The whole file; one without a list is broken. */
export function readSettings(value: unknown): SettingsFile {
  const file = need(value, "settings")
  const rows = file.settings as unknown[]
  const settings = rows.flatMap((row) => (isRaw(row) ? (setting(row) ?? []) : []))
  return {
    generatedAt: str(file.generated_at), settings, faults: strings(file.faults), unreadable: rows.length - settings.length,
    changes: changes(file.changes), changesUnreadable: file.changes_unreadable === true,
  }
}
