import { isDay, type Item } from "@/data/plan"
import { count, isClosed, noCounts, type Counts } from "./counts"

export interface WishRow {
  item: Item
  words: string | null
  result: string | null
  check: string | null
  state: { date: string; text: string } | null
  counts: Counts
  oldest: string | null
  unknownProject?: string
}

/** Count wishes whose items are still open. */
export const openWishCount = (rows: readonly WishRow[] = []) => rows.filter(({ item }) => !isClosed(item)).length

/** Count open wishes for each project omitted from the project tables. */
export function hiddenWishCounts(wishes: ReadonlyMap<string, WishRow[]>, listed: readonly string[]) {
  const visible = new Set(listed)
  return [...wishes].flatMap(([project, rows]) => {
    const count = openWishCount(rows)
    return !visible.has(project) && count > 0 ? [[project, count] as const] : []
  })
}

const GATE = "plangraph:OWNER-WISHES"
const QUOTE = /"[^"]+" \((\d{2}-\d{2})\)/g
const SEPARATOR = /(?:\s*[,;/]\s*|\s+(?:and\s+)?)/
const WORDS = new RegExp(`^${QUOTE.source}(?:${SEPARATOR.source}${QUOTE.source})*\\.?$`)

/** Prefer the most recent occurrence of a quoted month and day at the time of the state. */
function quoteDate(monthDay: string, stateDate: string): string | null {
  const firstYear = Number(stateDate.slice(0, 4)) - Number(monthDay > stateDate.slice(5))
  for (let year = firstYear; year >= 0; year--) {
    const date = `${String(year).padStart(4, "0")}-${monthDay}`
    if (isDay(date)) return date
  }
  return null
}

function latestState(lines: readonly string[]): WishRow["state"] {
  let state: WishRow["state"] = null
  for (const line of lines) {
    const match = /^State (\d{4}-\d{2}-\d{2}): (\S.*)$/.exec(line)
    if (!match) continue
    const [, date, text] = match
    if (date && text && isDay(date) && (!state || date >= state.date)) state = { date, text }
  }
  return state
}

/** Read the published wish fields and count its direct work items. */
function wishRow(item: Item, byKey: ReadonlyMap<string, Item>): WishRow {
  const lines = item.description.split(/\r?\n/).map((line) => line.trim())
  const state = latestState(lines)
  const prefix = "His words: "
  const words = lines.find((line) => line.startsWith(prefix))?.slice(prefix.length) ?? ""
  const monthDays = Array.from(words.matchAll(QUOTE), ([, monthDay = ""]) => monthDay)
  // A leap year validates month and day even when a state date is unavailable.
  const validWords = WORDS.test(words) && monthDays.every((monthDay) => isDay(`2000-${monthDay}`)) ? words : null
  const dates = validWords && state
    ? monthDays.map((monthDay) => quoteDate(monthDay, state.date)).filter((date) => date !== null)
    : []
  const result = lines.find((line) => line.startsWith("He sees: "))?.slice("He sees: ".length).trim() || null
  const check = /^Check: (\S[\s\S]*?)\s+Or: his word\.$/.exec(item.doneCriteria?.trim() ?? "")?.[1] ?? null
  const counts = noCounts()
  for (const key of item.dependsOn) {
    const predecessor = byKey.get(key)
    if (predecessor) count(counts, predecessor)
  }
  return { item, words: validWords, result, check, state, counts, oldest: dates.sort()[0] ?? null }
}

/** Read the wishes named by the gate, oldest recorded words first. */
export function wishesOf(items: readonly Item[]): WishRow[] | null {
  const byKey = new Map(items.map((item) => [item.key, item]))
  const gate = byKey.get(GATE)
  if (!gate) return null
  const rows = [...new Set(gate.dependsOn)].flatMap((key) => {
    const item = byKey.get(key)
    return item ? [wishRow(item, byKey)] : []
  })
  return rows.sort((a, b) => (a.oldest ?? "9999-99-99").localeCompare(b.oldest ?? "9999-99-99"))
}

/** Assign each published wish to its named project or to the project in its key. */
export function wishesByProject(items: readonly Item[]): Map<string, WishRow[]> {
  const known = new Set(items.map((item) => item.project))
  const groups = new Map<string, WishRow[]>()
  for (const row of wishesOf(items) ?? []) {
    const named = /^[ \t]*Project:[ \t]*(\S+)[ \t]*$/m.exec(row.item.description)?.[1]
    const project = named && known.has(named) ? named : row.item.key.split(":")[0]!
    if (named && named !== project) row.unknownProject = named
    const existing = groups.get(project)
    if (existing) existing.push(row)
    else groups.set(project, [row])
  }
  return groups
}
