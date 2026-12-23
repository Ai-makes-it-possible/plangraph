import type { Item } from "@/data/plan"
import { instant } from "@/lib/format"

/** As many colours as `index.css` names. */
export const COLOURS = 12

/** The number of each project's colour: the projects by their oldest item, then by key, each take the next of the list. */
export function projectColours(items: Item[]): Map<string, number> {
  const oldest = new Map<string, number>()
  for (const item of items) {
    const made = instant(item.createdAt) || Number.MAX_SAFE_INTEGER
    oldest.set(item.project, Math.min(oldest.get(item.project) ?? Number.MAX_SAFE_INTEGER, made))
  }
  const ordered = [...oldest].sort(([a, one], [b, other]) => one - other || (a < b ? -1 : 1))
  return new Map(ordered.map(([project], place) => [project, place % COLOURS]))
}
