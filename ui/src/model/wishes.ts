import type { Item } from "@/data/plan"
import { count, noCounts, type Counts } from "./counts"

export interface WishRow {
  item: Item
  words: string | null
  result: string | null
  check: string | null
  state: { date: string; text: string } | null
  counts: Counts
  oldest: string | null
}

const GATE = "plangraph:OWNER-WISHES"
const WORDS = /^("[^"]+" \((\d{2}-\d{2})\)(?:(?:\s*[,;/]\s*|\s+(?:and\s+)?)"[^"]+" \((\d{2}-\d{2})\))?)$/

/** Reject dates that roll over to another day. */
function calendarDay(value: string): boolean {
  const day = new Date(`${value}T00:00:00Z`)
  return Number.isFinite(day.getTime()) && day.toISOString().slice(0, 10) === value
}

/** Prefer the most recent occurrence of a quoted month and day at the time of the state. */
function quoteDate(monthDay: string, stateDate: string): string {
  const year = Number(stateDate.slice(0, 4)) - Number(monthDay > stateDate.slice(5))
  return `${String(year).padStart(4, "0")}-${monthDay}`
}

/** Read the published wish fields and count its direct work items. */
function wishRow(item: Item, byKey: ReadonlyMap<string, Item>): WishRow {
  const lines = item.description.split(/\r?\n/).map((line) => line.trim())
  const stateLine = lines.find((line) => line.startsWith("State "))
  const [, date, text] = /^State (\d{4}-\d{2}-\d{2}): (\S.*)$/.exec(stateLine ?? "") ?? []
  const state = date && text && calendarDay(date) ? { date, text } : null
  const wordsLine = lines.find((line) => line.startsWith("His words: "))
  const [, words, first, second] = WORDS.exec(wordsLine?.slice("His words: ".length) ?? "") ?? []
  const dates = [first, second].flatMap((md) => md ? [state ? quoteDate(md, state.date) : `2000-${md}`] : [])
  const validWords = words && dates.every(calendarDay) ? words : null
  const result = lines.find((line) => line.startsWith("He sees: "))?.slice("He sees: ".length).trim() || null
  const check = /^Check: (\S[\s\S]*?)\s+Or: his word\.$/.exec(item.doneCriteria?.trim() ?? "")?.[1] ?? null
  const counts = noCounts()
  for (const key of item.dependsOn) {
    const predecessor = byKey.get(key)
    if (predecessor) count(counts, predecessor)
  }
  return { item, words: validWords, result, check, state, counts, oldest: validWords && state ? dates.sort()[0] ?? null : null }
}

/** Read the wishes named by the gate, oldest recorded words first. */
export function wishesOf(items: readonly Item[]): WishRow[] | null {
  const byKey = new Map(items.map((item) => [item.key, item]))
  const gate = byKey.get(GATE)
  if (!gate) return null
  const rows = gate.dependsOn.flatMap((key) => {
    const item = byKey.get(key)
    return item ? [wishRow(item, byKey)] : []
  })
  return rows.sort((a, b) => (a.oldest ?? "9999-99-99").localeCompare(b.oldest ?? "9999-99-99"))
}
