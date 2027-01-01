import type { Answer, Way } from "@/data/owner"

/** A span of time in the largest sensible unit. */
export function duration(seconds: number, number: (value: number) => string = String): string {
  const s = Math.max(0, Math.floor(seconds))
  if (s < 60) return `${number(s)} s`
  if (s < 3600) return `${number(Math.floor(s / 60))} min`
  if (s < 48 * 3600) return `${number(Math.floor(s / 3600))} h ${number(Math.floor((s % 3600) / 60))} min`
  return `${number(Math.floor(s / 86400))} days`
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

/** Format related GB amounts in one unit, using the largest to select the unit. */
export function storage(values: readonly number[], number = basicNumber) {
  const scale = Math.max(...values) >= 1000 ? 1000 : 1
  return { unit: scale === 1000 ? "TB" : "GB", amounts: values.map((value) => {
    const amount = value / scale
    return number(amount >= 100 ? Math.round(amount) : amount, amount < 100 && !Number.isInteger(amount) ? 1 : undefined)
  }) }
}

export const GIB = "GiB"
export const BYTES_PER_GIB = 2 ** 30

/** Keep fractional storage readings legible, including small nonzero samples. */
export const storageNumber = (locale?: string) => new Intl.NumberFormat(locale, {
  maximumFractionDigits: 2, maximumSignificantDigits: 3, roundingPriority: "morePrecision",
}).format

const formatStorage = storageNumber()

/** Format each published GiB amount independently, sharing a unit only when it matches. */
export function compactStorage(used: number, total: number | null, format = formatStorage): string {
  const amount = (gib: number) => gib >= 1024
    ? { text: format(gib / 1024), unit: "TiB" }
    : { text: format(gib), unit: GIB }
  const first = amount(used)
  if (total === null) return `${first.text} ${first.unit}`
  const last = amount(total)
  return `${first.text}${first.unit === last.unit ? "" : ` ${first.unit}`} of ${last.text} ${last.unit}`
}

/** Display bytes at a human scale while callers retain the exact number. */
export function bytes(value: number, number = basicNumber): string {
  if (value >= 100e9) {
    const { unit, amounts } = storage([value / 1e9], number)
    return `${amounts[0]} ${unit}`
  }
  if (value >= 1e9) return `${number(value / 1e9, 1)} GB`
  return `${number(Math.round(value / 1e6))} MB`
}

/** Keep the default display's precision for a count or a rounded measurement. */
export const basicNumber = (value: number, digits?: number) => digits === undefined ? String(value) : value.toFixed(digits)

/** The whole words within the first `max` characters, and "…" where something is left out. */
export function cut(text: string, max = 100): string {
  const all = Array.from(text)
  if (all.length <= max) return text
  const head = all.slice(0, max + 1).join("")
  const end = head.search(/\s\S*$/)
  return `${(end > 0 ? head.slice(0, end) : all.slice(0, max).join("")).trimEnd()}…`
}

export const plural = (n: number, one: string, many = `${one}s`, number: (value: number) => string = String) =>
  `${number(n)} ${n === 1 ? one : many}`

/** All the page says about who saved something: the login it was saved under, and when. */
/** Said wherever a saved answer belongs to an earlier wording; its options are then named by their ids. */
export const CHANGED_SINCE = "The question was changed after your answer."
const UNCHECKED_SINCE = "We could not check whether the question changed since."
/** What is said of a saved answer whose item is not known to be as it was; null while it is. */
export const changeNote = (itemChanged: boolean | null) => (itemChanged === false ? null : itemChanged ? CHANGED_SINCE : UNCHECKED_SINCE)
export const UNREADABLE = "Your answer to this is saved, but this page cannot read it yet."

export const savedUnder = (login: string, at: string, viewer: string | null, time = stamp) =>
  `Saved under ${viewer === login ? "your" : "the owner's"} login, ${login}, ${time(at)}`

/** A take by the named session says more than a line to the asker that is not taken. */
const followed = ({ way, delivery }: Answer): Way | null => (way && (way.state === "taken" || delivery !== "confirmed") ? way : null)

/** How far the line about an answer got to the session that asked. */
function askerLine({ state, to, at }: Way, time: typeof stamp): string {
  if (state === "saved") return "Saved"
  if (state === "overseer") return "Nobody has taken it yet, the overseer was told"
  const when = at ? time(at) : "a time not known"
  return state === "taken" ? `Taken at ${when}` : `Delivered to ${to} at ${when}`
}

/** One line for a row of the list; null where nothing is said of who reads it. */
export function wayLine(answer: Answer, time = stamp): string | null {
  const way = followed(answer)
  if (way) return askerLine(way, time)
  const { to, delivery } = answer
  if (!to) return null
  return delivery === "confirmed" ? `Taken by ${to}` : `Not read by ${to} yet`
}

/** The line of the item's own page and of History, with the time of the take where the service says it. */
export function timedWayLine(answer: Answer, time = stamp): string | null {
  const { to, delivery, takenAt } = answer
  if (followed(answer) || !to || delivery !== "confirmed" || takenAt === undefined) return wayLine(answer, time)
  return takenAt ? `Taken by ${to}, ${time(takenAt)}` : `Taken by ${to}, time not known`
}
