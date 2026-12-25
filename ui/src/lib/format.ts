import type { Way } from "@/data/owner"

/** A span of time in the largest sensible unit. */
export function duration(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds))
  if (s < 60) return `${s} s`
  if (s < 3600) return `${Math.floor(s / 60)} min`
  if (s < 48 * 3600) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`
  return `${Math.floor(s / 86400)} days`
}

/** How far two clocks may differ. */
export const SKEW_S = 120

/** The moment a stamp names, or NaN; a clock time without an offset is read as UTC. */
export function instant(stamp: string | null): number {
  if (!stamp) return Number.NaN
  return Date.parse(/[T ]\d\d:\d\d(:\d\d(\.\d+)?)?$/.test(stamp) ? `${stamp}Z` : stamp)
}

/** Seconds between a time stamp and now; null when there is no readable stamp, or it lies ahead. */
export function secondsSince(stamp: string | null, now: number): number | null {
  const at = instant(stamp)
  const seconds = (now - at) / 1000
  return Number.isNaN(at) || seconds < -SKEW_S ? null : Math.max(0, seconds)
}

/** The day and minute of a stamp in UTC; a stamp of a day alone stays that day. */
export function day(stamp: string | null): string | null {
  const at = instant(stamp)
  if (Number.isNaN(at)) return null
  return /^\d{4}-\d\d-\d\d$/.test(stamp!) ? stamp : new Date(at).toISOString().slice(0, 16).replace("T", " ")
}

/** `day`, named as UTC; a stamp that cannot be read stays as it is. */
export const stamp = (at: string) => (day(at) ? `${day(at)} UTC` : at)

export function bytes(value: number): string {
  if (value >= 1e12) return `${(value / 1e12).toFixed(1)} TB`
  if (value >= 1e9) return `${(value / 1e9).toFixed(1)} GB`
  return `${Math.round(value / 1e6)} MB`
}

/** The whole words within the first `max` characters, and "…" where something is left out. */
export function cut(text: string, max = 100): string {
  const all = Array.from(text)
  if (all.length <= max) return text
  const head = all.slice(0, max + 1).join("")
  const end = head.search(/\s\S*$/)
  return `${(end > 0 ? head.slice(0, end) : all.slice(0, max).join("")).trimEnd()}…`
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

/** All the page says about who saved something: the login it was saved under, and when. */
/** Said wherever a saved answer belongs to an earlier wording; its options are then named by their ids. */
export const CHANGED_SINCE = "The question was changed after your answer."
const UNCHECKED_SINCE = "We could not check whether the question changed since."
/** What is said of a saved answer whose item is not known to be as it was; null while it is. */
export const changeNote = (itemChanged: boolean | null) => (itemChanged === false ? null : itemChanged ? CHANGED_SINCE : UNCHECKED_SINCE)
export const UNREADABLE = "Your answer to this is saved, but this page cannot read it yet."

export const savedUnder = (login: string, at: string, viewer: string | null) =>
  `Saved under ${viewer === login ? "your" : "the owner's"} login, ${login}, ${day(at) ? `${day(at)} UTC` : at}`

/** How far the line about an answer got to the session that asked. */
export function askerLine({ state, to, at }: Way): string {
  if (state === "saved") return "Saved"
  if (state === "overseer") return "Nobody has taken it yet, the overseer was told"
  const when = at ? stamp(at) : "a time not known"
  return state === "taken" ? `Taken at ${when}` : `Delivered to ${to} at ${when}`
}
