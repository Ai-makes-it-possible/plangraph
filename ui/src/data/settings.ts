import { isRaw, need, num, str, strings, type Raw } from "./check"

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
  return { generatedAt: str(file.generated_at), settings, faults: strings(file.faults), unreadable: rows.length - settings.length }
}
