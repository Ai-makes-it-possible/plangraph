import type { Setting, SettingChange, SettingWish } from "@/data/settings"
import { duration, instant, secondsSince } from "@/lib/format"

/** The subjects the owner asks about first; others follow by name. */
const ORDER = ["Places and limits", "Models", "Time spans", "Who may write", "Computers", "Builds", "Page", "Routes", "Not in the list"]

export interface SettingGroup {
  subject: string
  settings: Setting[]
}

/** Every word of the query stands somewhere in the setting. */
function matches(setting: Setting, words: string[]) {
  const { subject, name, value, running, hidden, hosts, projects, file, id } = setting
  const text = [subject, name, hidden ? "hidden" : value, hidden ? null : running, hosts, projects, file, id].join("\n").toLowerCase()
  return words.every((word) => text.includes(word))
}

/** Where a subject stands in the order of the page. */
const place = (subject: string) => (ORDER.includes(subject) ? ORDER.indexOf(subject) : ORDER.length)

/** The settings that match, by subject, what differs first. */
export function matchingSettings(settings: Setting[], query: string, onlyDiffers: boolean): Setting[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  return settings.filter((setting) => (!onlyDiffers || setting.inForce === "no") && matches(setting, words))
}

/** Group the matching settings in their display order. */
export function groupSettings(settings: Setting[], query: string, onlyDiffers: boolean): SettingGroup[] {
  const groups = new Map<string, Setting[]>()
  for (const setting of matchingSettings(settings, query, onlyDiffers)) {
    const group = groups.get(setting.subject)
    if (group) group.push(setting)
    else groups.set(setting.subject, [setting])
  }
  const marked = (setting: Setting) => (setting.inForce === "no" ? 0 : 1)
  return [...groups]
    .sort(([a], [b]) => place(a) - place(b) || a.localeCompare(b))
    .map(([subject, rows]) => ({ subject, settings: rows.sort((a, b) => marked(a) - marked(b)) }))
}

export const READ_BY_COMPUTER = "Read by this computer"

/** The latest comparison with the reported value, in one line. */
export function stateOf(setting: Setting, now: number, span = duration): string {
  const on = setting.seenOn ? ` on ${setting.seenOn}` : ""
  if (setting.inForce === "yes") {
    if (!setting.registry) return `In force${on}`
    return setting.seenOn ? `${READ_BY_COMPUTER} (${setting.seenOn})` : READ_BY_COMPUTER
  }
  if (setting.inForce === "no") {
    const report = setting.registry ? "this computer read" : "the service runs with"
    return `Differs${on}: ${report} ${setting.hidden ? "hidden" : setting.running ?? "another value"}`
  }
  const age = secondsSince(setting.answeredAt, now)
  const answered = age === null ? "Never answered." : `Last answer ${span(age)} ago.`
  return `${setting.registry ? "Not known" : "Unknown"}: ${setting.reason ?? "no report"}. ${answered}`
}

/** Confirm a wish when a fresh report matches the requested file value. */
export function wishState(setting: Setting, wish: SettingWish, change: SettingChange | undefined): string {
  if (wish.unreadable) return "The saved edit could not be read."
  if (change?.state === "unknown") return `Unknown: ${change.reason ?? "the proposal could not be read"}`
  if (change?.state === "refused") return `Refused: ${change.reason ?? "the proposal was refused"}`
  if (change?.state === "undone") return "Undone"
  const value = change?.target ?? wish.value
  if ((!setting.registry || setting.inForce === "yes")
      && value !== null && setting.value === String(value) && setting.running === String(value)
      && instant(setting.answeredAt) >= instant(wish.at)) {
    return setting.registry ? READ_BY_COMPUTER : "In force"
  }
  return change?.state === "waiting" ? "Waiting" : "Saved"
}

/** Name the section from the published setting id, even when its structure is unknown. */
export function settingSection(id: string): string {
  const [path = "", key = ""] = id.split("#", 2)
  const host = /^configuration\/hosts\/([^/]+)\.toml$/.exec(path)?.[1]
    ?? (path.endsWith("hosts.json") ? /^hosts\.([^.]+)/.exec(key)?.[1] : undefined)
  if (host) return host
  if (path.endsWith("catalog/ai-registry.json")) {
    const name = /(?:^|\.)models\.([^.]+(?:\.\d[^.]*)*)/.exec(key)?.[1] ?? /^providers\.([^.]+)/.exec(key)?.[1]
    if (name) return name
  }
  const part = /^policy\.([^.]+)/.exec(key || path)?.[1]
  const segments = path.split("/")
  const file = (segments.at(-1) ?? "").replace(/(?:\.(?:example|env|timer|service|toml|json|conf))+$/, "")
  const program = part ?? (/^(policy|config|settings)$/.test(file) ? segments.at(-2) ?? file : file)
  const names: Record<string, string> = { "ai-registry": "AI registry", "disk-hygiene": "Disk cleaning", "plangraph-render": "Page", "render": "Page", "feeder-live": "Feeder", "pg-feeder": "Feeder" }
  const words = (names[program] ?? program).replace(/[-_]+/g, " ").trim()
  return words ? words[0]!.toUpperCase() + words.slice(1) : "Other"
}


/** Each setting is listed in exactly one section of its area. */
export function settingSections(settings: Setting[]) {
  const sections = new Map<string, Setting[]>()
  for (const setting of settings) {
    const name = settingSection(setting.id)
    const rows = sections.get(name)
    if (rows) rows.push(setting)
    else sections.set(name, [setting])
  }
  return sections
}


/** Keep repeated names together within their section, retaining all setting IDs. */
export function settingNames(settings: Setting[]) {
  const names = new Map<string, Setting[]>()
  for (const setting of settings) {
    const rows = names.get(setting.name)
    if (rows) rows.push(setting)
    else names.set(setting.name, [setting])
  }
  return names
}
