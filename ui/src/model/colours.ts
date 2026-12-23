import type { Item } from "@/data/plan"
import { instant } from "@/lib/format"

/** As many colours as `index.css` names. */
export const COLOURS = 12

/**
 * The number of each project's colour: the projects without a creation time by name, then the others by their oldest
 * item, each take the next of the list. A new project always has a time, so it comes last and no colour moves.
 */
export function projectColours(items: Item[]): Map<string, number> {
  const oldest = new Map<string, number>()
  for (const item of items) {
    const made = instant(item.createdAt) || Infinity
    oldest.set(item.project, Math.min(oldest.get(item.project) ?? Infinity, made))
  }
  const at = (time: number) => (time === Infinity ? 0 : time)
  const ordered = [...oldest].sort(([a, one], [b, other]) => at(one) - at(other) || (a < b ? -1 : 1))
  return new Map(ordered.map(([project], place) => [project, place % COLOURS]))
}
