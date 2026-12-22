import type { Item } from "@/data/plan"

export const SEARCH_LIMIT = 20

/** Items by id and title: the project on show first, id matches before title matches. */
export function search(items: Item[], query: string, project: string | null): Item[] {
  const q = query.trim().toLowerCase()
  if (q.length < 2) return []
  const found: { item: Item; score: number }[] = []
  for (const item of items) {
    if (item.state === "cancelled") continue
    const id = item.id.toLowerCase()
    const title = item.title.toLowerCase()
    const rank = id === q ? 0 : id.startsWith(q) ? 1 : id.includes(q) ? 2 : title.startsWith(q) ? 3 : title.includes(q) ? 4 : null
    if (rank === null) continue
    const score = rank + (project !== null && item.project !== project ? 10 : 0) + (item.state === "done" ? 0.5 : 0)
    found.push({ item, score })
  }
  return found
    .sort((a, b) => a.score - b.score || a.item.key.localeCompare(b.item.key))
    .slice(0, SEARCH_LIMIT)
    .map((f) => f.item)
}
