import type { Setting, SettingChange, SettingWish } from "@/data/settings"
import { duration, instant, secondsSince } from "@/lib/format"

/** The subjects the owner asks about first; others follow by name. */
const ORDER = ["Places and limits", "Models", "Time spans", "Who may write", "Computers", "Builds", "Page", "Routes", "Not in the list"]
/** Groups with many rows that are seldom read. */
export const CLOSED = new Set(["Routes", "Not in the list"])

export interface SettingGroup {
  subject: string
  settings: Setting[]
}

/** Every word of the query stands somewhere in the setting. */
function matches(setting: Setting, words: string[]) {
  const { subject, name, value, running, hosts, projects, file, id } = setting
  const text = [subject, name, value, running, hosts, projects, file, id].join("\n").toLowerCase()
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

/** Whether the running service uses the setting, in one line. */
export function stateOf(setting: Setting, now: number, span = duration): string {
  const on = setting.seenOn ? ` on ${setting.seenOn}` : ""
  if (setting.inForce === "yes") return `In force${on}`
  if (setting.inForce === "no") return `Differs${on}: the service runs with ${setting.running ?? "another value"}`
  const age = secondsSince(setting.answeredAt, now)
  const answered = age === null ? "Never answered." : `Last answer ${span(age)} ago.`
  return `Unknown: ${setting.reason ?? "no report"}. ${answered}`
}

/** Only a fresh running-service report can confirm this wish. */
export function wishState(setting: Setting, wish: SettingWish, change: SettingChange | undefined): string {
  if (wish.unreadable) return "The saved edit could not be read."
  if (change?.state === "unknown") return `Unknown: ${change.reason ?? "the proposal could not be read"}`
  if (change?.state === "refused") return `Refused: ${change.reason ?? "the proposal was refused"}`
  if (change?.state === "undone") return "Undone"
  const value = change?.target ?? wish.value
  if (value !== null && setting.value === String(value) && setting.running === String(value)
      && instant(setting.answeredAt) >= instant(wish.at)) {
    return "In force"
  }
  return change?.state === "waiting" ? "Waiting" : "Saved"
}
