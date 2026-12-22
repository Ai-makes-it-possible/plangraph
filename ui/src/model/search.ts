import type { Item } from "@/data/plan"

export const SEARCH_LIMIT = 20

/** A second title an item is found by: the plain title of the phase it names. */
export type PlainTitle = (item: Item) => string | null

const none: PlainTitle = () => null

/** Items by id and title: the project on show first, id matches before title matches. */
export function search(items: Item[], query: string, project: string | null, plain: PlainTitle = none): Item[] {
  const q = query.trim().toLowerCase()
  if (q.length < 2) return []
  const found: { item: Item; score: number }[] = []
  for (const item of items) {
    if (item.state === "cancelled") continue
    const id = item.id.toLowerCase()
    const titles = [item.title, plain(item) ?? ""].map((t) => t.toLowerCase())
    // The full key, as the details show it.
    const rank = id === q || item.key.toLowerCase() === q ? 0 : id.startsWith(q) ? 1 : id.includes(q) ? 2 : titles.some((t) => t.startsWith(q)) ? 3 : titles.some((t) => t.includes(q)) ? 4 : null
    if (rank === null) continue
    const score = rank + (project !== null && item.project !== project ? 10 : 0) + (item.state === "done" ? 0.5 : 0)
    found.push({ item, score })
  }
  return found
    .sort((a, b) => a.score - b.score || a.item.key.localeCompare(b.item.key))
    .slice(0, SEARCH_LIMIT)
    .map((f) => f.item)
}

/** The row that Enter takes: of the results for what is typed, which the ones on screen may lag behind. */
export function chosen(
  items: Item[],
  typed: string,
  listed: { query: string; results: Item[] },
  active: number,
  project: string | null,
  plain: PlainTitle = none,
): Item | undefined {
  const row = listed.results[active]
  if (typed === listed.query) return row
  const results = search(items, typed, project, plain)
  // A row the reader moved to stays taken while it still matches.
  return active > 0 && row && results.includes(row) ? row : results[0]
}
